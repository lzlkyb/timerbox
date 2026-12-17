"""Temporary SQLite deployment, local backup script and simulated Docker/HTTP."""

import json
import base64
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import patch

OPS = Path(__file__).resolve().parent
sys.path.insert(0, str(OPS))
import release

IDS = ["sha256:" + digit * 64 for digit in "abcd"]
A, B, C, D = IDS
REFS = ["timerbox-cloud:0.1.0", "ghcr.io/team/timerbox-cloud:0.2.0",
        "timerbox-cloud:0.3.0", "timerbox-cloud:0.4.0"]
BASE = b"# config\r\nTIMERBOX_DOMAIN=example.invalid\r\n"


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="timerbox release ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = self.root / ".env"
        self.env.write_bytes(BASE)
        self.backup_env = patch.dict(os.environ, {"TIMERBOX_BACKUP_KEY": base64.b64encode(b"B" * 32).decode()})
        self.backup_env.start()
        self.addCleanup(self.backup_env.stop)
        self.db = self.root / "data/timerbox.db"
        self.db.parent.mkdir()
        (self.root / "ops").mkdir()
        shutil.copyfile(OPS / "backup.py", self.root / "ops/backup.py")
        with closing(sqlite3.connect(self.db)) as db:
            for name in ("tenants", "devices", "tasks", "credentials", "runs", "channels", "cloud_jobs"):
                db.execute(f"CREATE TABLE {name}(id INTEGER PRIMARY KEY)")
            db.execute("CREATE TABLE _sqlx_migrations(version INTEGER PRIMARY KEY, success BOOL, checksum BLOB)")
            db.execute("INSERT INTO _sqlx_migrations VALUES(1,1,?)", (b"x" * 48,))
            db.commit()
        self.tags = dict(zip(REFS, IDS))
        self.images = {i: dict(version=ref.split(":")[1], revision=i[-40:], built_at="2026-12-01",
                               api_version=1, snapshot_schema=2,
                               migrations=[dict(version=1, checksum="78" * 48)]) for ref, i in self.tags.items()}
        self.active = A
        self.starts = []
        self.bad = {}
        self.migrate = False
        self.fixed = False
        for mocked in (patch.object(release, "ROOT", self.root), patch.object(release, "docker", self.docker),
                       patch.object(release, "fetch", self.fetch), patch.dict(os.environ)):
            mocked.start()
            self.addCleanup(mocked.stop)
        os.environ.pop(release.KEY, None)

    def docker(self, *args, image=None):
        if args[:2] == ("image", "inspect"):
            return self.tags[args[-1]]
        if args[:2] == ("image", "tag"):
            self.assertIn(args[2], self.images)
            self.tags[args[3]] = args[2]
        elif args[:2] == ("image", "rm"):
            self.assertTrue(args[-1].startswith("timerbox-cloud:release-"))
            del self.tags[args[-1]]
        elif args[0] == "run":
            self.assertIn("--pull=never", args)
            self.assertEqual(args[-1], "--version-json")
            return json.dumps(self.images[args[-2]])
        elif args == ("compose", "config", "--images", "app"):
            return "timerbox-cloud:local" if self.fixed else image
        elif args[:2] == ("compose", "--env-file"):
            text = Path(args[2]).read_text(encoding="utf-8")
            return text.split("TIMERBOX_CLOUD_IMAGE=")[1].split()[0]
        elif args == ("compose", "ps", "-q", "app"):
            return "f" * 64 if self.active else ""
        elif args[:2] == ("container", "inspect"):
            return self.active
        elif args == ("compose", "stop", "app"):
            self.active = None
        elif args[:2] == ("compose", "up"):
            self.assertEqual(args[-1], "app")
            self.assertIn("--no-build", args)
            self.assertEqual(args[args.index("--pull") + 1], "never")
            self.assertTrue(list((self.root / "backups").glob("*.db.gz.enc")))
            self.active = self.tags[image]
            self.starts.append(self.active)
            if self.active == C and self.migrate:
                with closing(sqlite3.connect(self.db)) as db:
                    db.execute("INSERT INTO _sqlx_migrations VALUES(2,1,?)", (b"y" * 48,))
                    db.execute("INSERT INTO tasks VALUES(42)")
                    db.commit()
        else:
            self.fail(args)

    def fetch(self, path):
        info = self.images[self.active]
        result = dict(version=info["version"]) if path == "/healthz" else info.copy()
        return dict(result, **self.bad.get((self.active, path), {}))

    def test_rotation_and_rollback_by_id_even_after_retag(self):
        self.env.write_bytes(BASE + b"TIMERBOX_CLOUD_IMAGE=timerbox-cloud:local\r\n")
        for ref in REFS[1:]:
            release.change(ref=ref)
        self.assertEqual(release.load()[1], [D, C, B])
        self.assertNotIn(release.pin(A), self.tags)
        self.assertEqual(self.tags[REFS[0]], A)
        self.tags[REFS[2]] = D
        self.active = None
        release.change(slot=2)
        self.assertEqual(self.starts, [B, C, D, C])
        self.assertEqual(release.load()[1], [C, D, B])
        raw = self.env.read_bytes()
        self.assertTrue(raw.startswith(BASE + b"TIMERBOX_CLOUD_IMAGE=" + release.pin(C).encode()))
        self.assertEqual(raw.count(b"TIMERBOX_CLOUD_IMAGE="), 1)

    def test_failed_probe_restores_previous_and_keeps_selection(self):
        release.change(ref=REFS[1])
        old = self.env.read_bytes()
        self.bad[C, "/api/meta"] = dict(revision="f" * 40)
        with patch.object(release.time, "monotonic", side_effect=[0, 100, 101]):
            with self.assertRaisesRegex(ValueError, "已恢复并复核"):
                release.change(ref=REFS[2])
        self.assertEqual(self.starts, [B, C, B])
        self.assertEqual(self.env.read_bytes(), old)
        self.assertNotIn(release.pin(C), self.tags)

    def test_first_switch_failure_preserves_verified_baseline(self):
        self.bad[B, "/healthz"] = dict(ok=False)
        with patch.object(release.time, "monotonic", side_effect=[0, 1, 100, 101]):
            with self.assertRaisesRegex(ValueError, "已恢复并复核"):
                release.change(ref=REFS[1])
        self.assertEqual(self.starts, [B, A])
        self.assertEqual(release.load()[1], [A])

    def test_config_commit_failure_recovers_running_image(self):
        release.change(ref=REFS[1])
        old = self.env.read_bytes()
        with patch.object(Path, "replace", side_effect=PermissionError()):
            with self.assertRaisesRegex(ValueError, "已恢复并复核"):
                release.change(slot=2)
        self.assertEqual(self.starts, [B, A, B])
        self.assertEqual(self.env.read_bytes(), old)

    def test_successful_forward_migration_blocks_old_image(self):
        self.images[C]["migrations"].append(dict(version=2, checksum="79" * 48))
        self.migrate = True
        release.change(ref=REFS[2])
        with self.assertRaisesRegex(ValueError, "迁移"):
            release.change(slot=2)
        self.assertEqual(self.starts, [C])
        self.assertEqual(release.load()[1], [C, A])

    def test_failure_after_migration_does_not_restore_snapshot_or_run_old_image(self):
        release.change(ref=REFS[1])
        self.images[C]["migrations"].append(dict(version=2, checksum="79" * 48))
        self.migrate = True
        self.bad[C, "/healthz"] = dict(version="0.1.0")
        with patch.object(release.time, "monotonic", side_effect=[0, 100]):
            with self.assertRaisesRegex(ValueError, "人工检查"):
                release.change(ref=REFS[2])
        self.assertIsNone(self.active)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT id FROM tasks").fetchall(), [(42,)])
        with self.assertRaisesRegex(ValueError, "迁移"):
            release.change(slot=2)
        self.assertEqual(self.starts, [B, C])
        self.assertEqual(release.load()[1], [B, A])

    def test_readonly_sqlx_gate_including_wal(self):
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("PRAGMA journal_mode=WAL")
            for row in [(1, 0, b"x" * 48), (1, 1, b"z" * 48), (2, 1, b"x" * 48)]:
                db.execute("DELETE FROM _sqlx_migrations")
                db.execute("INSERT INTO _sqlx_migrations VALUES(?,?,?)", row)
                db.commit()
                with self.assertRaisesRegex(ValueError, "数据库迁移"):
                    release.change(ref=REFS[1])
        self.db.unlink()
        with self.assertRaises(sqlite3.OperationalError):
            release.change(ref=REFS[1])
        self.assertFalse(self.db.exists())
        self.assertFalse(self.starts)

    def test_preflight_rejects_wrong_tag_invalid_metadata_and_fixed_compose(self):
        for ref in ["timerbox-cloud:latest", "ghcr.io/team/other:0.2.0", "--help"]:
            with self.assertRaises(ValueError):
                release.change(ref=ref)
        for bad in [dict(version="0.9.0"), dict(revision="abcd"), dict(migrations=[]),
                    dict(migrations=self.images[B]["migrations"] * 2)]:
            with patch.dict(self.images[B], bad), self.assertRaises(ValueError):
                release.change(ref=REFS[1])
        self.fixed = True
        with self.assertRaisesRegex(ValueError, "Compose"):
            release.change(ref=REFS[1])
        self.assertFalse(self.starts)

    def test_backup_failure_does_not_recreate_app(self):
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("DROP TABLE tasks")
        with self.assertRaises(subprocess.CalledProcessError):
            release.change(ref=REFS[1])
        self.assertFalse(self.starts)
        self.assertEqual(self.env.read_bytes(), BASE)

    def point_backup_env(self, path):
        # 线上默认读 /etc/timerbox/backup.env，测试改写到临时文件，避免读到宿主机配置。
        script = self.root / "ops/backup.py"
        text = script.read_text(encoding="utf-8")
        original = 'BACKUP_ENV = Path("/etc/timerbox/backup.env")'
        self.assertIn(original, text)
        script.write_text(text.replace(original, f"BACKUP_ENV = Path({str(path)!r})"), encoding="utf-8")

    def test_backup_key_falls_back_to_env_file(self):
        key_file = self.root / "backup.env"
        key_file.write_text(
            f"TIMERBOX_BACKUP_KEY={base64.b64encode(b'D' * 32).decode()}\n", encoding="utf-8")
        self.point_backup_env(key_file)
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("TIMERBOX_BACKUP_KEY", None)
            release.change(ref=REFS[1])
        self.assertEqual(self.starts, [B])
        self.assertEqual(len(list((self.root / "backups").glob("*.db.gz.enc"))), 1)

    def test_missing_backup_key_anywhere_stops_before_recreate(self):
        self.point_backup_env(self.root / "missing-backup.env")
        with patch.dict(os.environ, {}, clear=False):
            os.environ.pop("TIMERBOX_BACKUP_KEY", None)
            with self.assertRaises(subprocess.CalledProcessError):
                release.change(ref=REFS[1])
        self.assertFalse(self.starts)
        self.assertEqual(self.env.read_bytes(), BASE)

    def test_running_image_and_api_must_match(self):
        for field in ["api_version", "snapshot_schema"]:
            self.bad[A, "/api/meta"] = {field: 9}
            with self.assertRaises(ValueError):
                release.verify(A, release.manifest(A))
        self.bad.clear()
        with self.assertRaisesRegex(ValueError, "ID"):
            release.verify(B, release.manifest(A))

    def test_app_logs_survive_container_recreate(self):
        # json-file 的日志文件随 --force-recreate 一起删除，发一次版就查不到上一次的日志。
        compose = (OPS.parent / "docker-compose.yml").read_text(encoding="utf-8")
        self.assertRegex(compose, r"logging:\s*\n\s+driver:\s+journald\b")
        self.assertNotIn("driver: json-file", compose)


if __name__ == "__main__":
    unittest.main()
