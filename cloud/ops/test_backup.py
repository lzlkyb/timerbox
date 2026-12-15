"""Exercise a throwaway deployment using only migrations and synthetic rows."""

import gzip
import hashlib
import os
import runpy
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import patch

CLOUD = Path(__file__).resolve().parents[1]
LEGACY = "timerbox-20200101-000000.db.gz"


class BackupTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="timerbox test ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.db = self.root / "data" / "timerbox.db"
        self.local = self.root / "backups"
        self.mirror = self.root / "other disk"
        self.script = self.root / "ops" / "backup.py"
        for folder in (self.db.parent, self.local, self.mirror, self.script.parent):
            folder.mkdir()
        shutil.copyfile(CLOUD / "ops" / "backup.py", self.script)
        shutil.copyfile(CLOUD / "backup.sh", self.root / "backup.sh")
        with closing(sqlite3.connect(self.db)) as db:
            for migration in sorted((CLOUD / "migrations").glob("*.sql")):
                db.executescript(migration.read_text(encoding="utf-8"))
            db.execute("INSERT INTO tenants(email,password_hash,created_at) VALUES('mock@invalid','x',1)")
            db.commit()

    def invoke(self, *args, success=True, busy=False):
        cmd = [sys.executable, "-I", self.script]
        if os.name == "posix":
            cmd = ["sh", self.root / "backup.sh"]
        result = subprocess.run(cmd + list(args), cwd=self.mirror, capture_output=True,
                                env=dict(os.environ, TMPDIR=str(self.root)), timeout=20)
        self.assertEqual(result.returncode == 0, success, result)
        self.assertNotIn(b"mock@invalid", result.stdout + result.stderr)
        if not busy:
            self.check_cleanup()
        return result.stderr

    def check_cleanup(self):
        for folder in (self.root, self.local, self.mirror):
            self.assertFalse(any(folder.glob(".backup-*")))
            self.assertFalse(any(folder.glob(".restore-*")))

    def test_wal_round_trip_and_offline_mirror_drill(self):
        with closing(sqlite3.connect(self.db)) as writer:
            writer.execute("PRAGMA journal_mode=WAL")
            writer.execute("PRAGMA wal_autocheckpoint=0")
            writer.execute("INSERT INTO devices(tenant_id,name,token_hash,created_at) VALUES(1,'mock','x',1)")
            writer.commit()
            writer.execute("DELETE FROM devices")  # 未提交的删除不能进入快照。
            self.invoke("--mirror", self.mirror)
        archive, = self.local.glob("*.db.gz")
        copy = self.mirror / archive.name
        self.assertEqual(archive.read_bytes(), copy.read_bytes())
        if os.name == "posix":
            self.assertEqual(archive.stat().st_mode & 0o077, 0)
        payload = gzip.decompress(copy.read_bytes())
        self.assertIn(hashlib.sha256(payload).hexdigest(), archive.name)
        recovered = self.root / "inspect.db"
        recovered.write_bytes(payload)
        with closing(sqlite3.connect(recovered)) as db:
            self.assertEqual(db.execute("SELECT name FROM devices").fetchall(), [("mock",)])
        self.db.unlink()
        self.invoke("--drill", copy)
        self.assertFalse(self.db.exists())

    def test_archive_damage_and_legacy(self):
        self.invoke()
        archive, = self.local.glob("*.db.gz")
        original = archive.read_bytes()
        archive.write_bytes(original[:-4])
        self.assertIn(b"EOFError", self.invoke("--drill", archive, success=False))
        archive.write_bytes(gzip.compress(b"replacement"))
        self.assertIn(b"SHA-256", self.invoke("--drill", archive, success=False))
        legacy = self.local / LEGACY
        legacy.write_bytes(original)
        self.assertIn(b"SHA-256", self.invoke("--drill", legacy))
        # gzip 与 SQLite 文件头仍有效，破坏数据库的页计数信息。
        invalid = bytearray(gzip.decompress(original))
        invalid[36:40] = (1).to_bytes(4, "big")
        legacy.write_bytes(gzip.compress(invalid))
        self.assertIn(b"integrity_check", self.invoke("--drill", legacy, success=False))

    def test_bad_sources_never_publish_or_rotate(self):
        old = self.local / LEGACY
        old.write_bytes(b"keep")
        os.utime(old, (1, 1))
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("PRAGMA foreign_keys=OFF")
            db.execute("INSERT INTO devices(tenant_id,name,token_hash,created_at) VALUES(9,'bad','x',1)")
            db.commit()
            self.assertIn(b"foreign_key_check", self.invoke(success=False))
            db.executescript("DELETE FROM devices; DROP TABLE channels;")
            self.assertIn(b"channels", self.invoke(success=False))
        self.db.write_bytes(b"broken SQLite" * 100)
        self.invoke(success=False)
        self.db.unlink()
        self.invoke(success=False)
        self.assertFalse(self.db.exists())
        self.assertEqual(list(self.local.glob("*.gz")), [old])
        self.assertEqual(old.read_bytes(), b"keep")

    def test_mirror_failure_then_rotation(self):
        for folder in (self.local, self.mirror):
            for name in (LEGACY, "timerbox-manual.db.gz"):
                (folder / name).write_bytes(b"keep")
                os.utime(folder / name, (1, 1))
        missing = self.mirror / "unmounted"
        self.invoke("--mirror", missing, success=False)
        self.assertFalse(missing.exists())
        self.assertEqual((self.local / LEGACY).read_bytes(), b"keep")
        recent, = self.local.glob("timerbox-*-*-*-*.db.gz")
        self.invoke("--mirror", self.mirror)
        self.assertTrue(recent.exists())
        for folder in (self.local, self.mirror):
            self.assertFalse((folder / LEGACY).exists())
            self.assertTrue((folder / "timerbox-manual.db.gz").exists())

    def test_interrupted_copy_blocks_overlap_and_keeps_both_histories(self):
        for folder in (self.local, self.mirror):
            old = folder / LEGACY
            old.write_bytes(b"keep")
            os.utime(old, (1, 1))

        def interrupt(source, dest):
            dest.write_bytes(b"partial")
            self.assertEqual(list(self.mirror.glob("*.gz")), [self.mirror / LEGACY])
            self.invoke(success=False, busy=True)
            raise OSError("simulated disk full")

        main = runpy.run_path(str(self.script))["main"]
        previous = os.umask(0o077)
        try:
            with patch.object(sys, "argv", [str(self.script), "--mirror", str(self.mirror)]), \
                    patch.object(shutil, "copyfile", interrupt), \
                    self.assertRaisesRegex(OSError, "simulated disk full"):
                main()
        finally:
            os.umask(previous)
        self.check_cleanup()
        self.assertEqual(list(self.mirror.glob("*.gz")), [self.mirror / LEGACY])
        for folder in (self.local, self.mirror):
            self.assertEqual((folder / LEGACY).read_bytes(), b"keep")


if __name__ == "__main__":
    unittest.main()
