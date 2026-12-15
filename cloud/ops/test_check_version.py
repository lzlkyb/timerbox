"""Exercise the same Git comparisons used by pull requests, in a disposable repo."""

import subprocess
import tempfile
import unittest
from pathlib import Path

from check_version import check


class VersionTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "cloud"
        self.root.mkdir()
        self.write("Cargo.toml", '[package]\nversion = "0.2.0"')
        self.write("Cargo.lock", '[[package]]\nname = "timerbox-cloud"\nversion = "0.2.0"')
        self.write("docker-compose.yml", '  image: ${TIMERBOX_CLOUD_IMAGE:-timerbox-cloud:0.2.0}')
        self.log = "## 未发布\n\n## 0.2.0\n- 已发布功能\n"
        self.write("CHANGELOG.md", self.log)
        self.write("migrations/0002_test.sql", "SELECT 1;")
        for args in [["init", "-q"], ["add", "cloud"],
                     ["-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                      "commit", "-qm", "baseline", "--no-gpg-sign"]]:
            subprocess.run(["git", *args], cwd=self.root.parent, check=True)

    def write(self, name, value):
        path = self.root / name
        path.parent.mkdir(exist_ok=True)
        path.write_text(value, encoding="utf-8")

    def test_tag_and_notes(self):
        self.assertEqual(check(self.root, "HEAD", "cloud-v0.2.0"), "0.2.0")
        for tag in ["v0.2.0", "cloud-v0.2.1"]:
            with self.assertRaisesRegex(ValueError, "标签"):
                check(self.root, tag=tag)
        self.write("src/云端.rs", "fn main() {}")
        self.assertEqual(check(self.root, "HEAD", target="HEAD"), "0.2.0")
        with self.assertRaisesRegex(ValueError, "未发布"):
            check(self.root, "HEAD")
        self.write("CHANGELOG.md", self.log.replace("未发布", "未发布\n- 新功能"))
        check(self.root, "HEAD")
        with self.assertRaisesRegex(ValueError, "未发布"):
            check(self.root, "HEAD", "cloud-v0.2.0")

    def test_migration_history(self):
        self.write("CHANGELOG.md", self.log.replace("未发布", "未发布\n- 数据迁移"))
        self.write("migrations/0003_new.sql", "SELECT 2;")
        check(self.root, "HEAD")
        self.write("migrations/0001_old.sql", "SELECT 0;")
        with self.assertRaisesRegex(ValueError, "追加"):
            check(self.root, "HEAD")
        self.write("migrations/0002_test.sql", "SELECT 3;")
        with self.assertRaisesRegex(ValueError, "已有迁移"):
            check(self.root, "HEAD")
        (self.root / "migrations/0002_test.sql").unlink()
        with self.assertRaisesRegex(ValueError, "已有迁移"):
            check(self.root, "HEAD")

    def test_version_drift(self):
        for name in ["Cargo.lock", "CHANGELOG.md", "docker-compose.yml"]:
            original = (self.root / name).read_text(encoding="utf-8")
            self.write(name, original.replace("0.2.0", "0.1.0"))
            with self.assertRaisesRegex(ValueError, "不一致"):
                check(self.root)
            self.write(name, original)
