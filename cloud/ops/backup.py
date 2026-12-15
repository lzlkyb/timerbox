"""Host-side SQLite online backup and isolated restore drill for TimerBox."""

import argparse
import filecmp
import gzip
import hashlib
import os
import re
import shutil
import sqlite3
import sys
import tempfile
import time
import zlib
from contextlib import closing
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "data" / "timerbox.db"
LOCAL = ROOT / "backups"
ARCHIVE = re.compile(r"timerbox-[0-9]{8}-[0-9]{6}(?:-[0-9]{6}-([a-f0-9]{64}))?\.db\.gz")
CORE = ("tenants", "devices", "tasks", "credentials", "runs", "channels", "cloud_jobs")
CHUNK = 1024 * 1024


def snapshot(dest):
    # 在线库必须读 WAL，不能用 immutable，也不能在路径配错时创建空库。
    deadline = time.monotonic() + 300

    def progress(status, remaining, total):
        if time.monotonic() > deadline:
            raise TimeoutError("SQLite 在线快照超过 5 分钟")

    with closing(sqlite3.connect(SOURCE.as_uri() + "?mode=ro", uri=True)) as src:
        with closing(sqlite3.connect(dest)) as dst:
            src.backup(dst, pages=256, progress=progress)


def drill(archive, parent=None):
    match = ARCHIVE.fullmatch(archive.name)
    if not match:
        raise ValueError("请保留 TimerBox 原始备份文件名")
    with tempfile.TemporaryDirectory(prefix=".restore-", dir=parent) as work:
        restored = Path(work) / "timerbox.db"
        with gzip.open(archive, "rb") as src, restored.open("xb") as dst:
            shutil.copyfileobj(src, dst, CHUNK)
        if match[1]:
            digest = hashlib.sha256()
            with restored.open("rb") as src:
                while block := src.read(CHUNK):
                    digest.update(block)
            if digest.hexdigest() != match[1]:
                raise ValueError("恢复文件 SHA-256 不匹配")
        else:
            print("旧版备份无 SHA-256，仅检查 gzip 和 SQLite", file=sys.stderr)

        # 只打开解压出来的单文件，验证它不依赖原库的 WAL 或其他旁文件。
        uri = restored.resolve().as_uri() + "?mode=ro&immutable=1"
        with closing(sqlite3.connect(uri, uri=True)) as db:
            db.execute("PRAGMA trusted_schema=OFF")
            if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
                raise ValueError("SQLite integrity_check 未通过")
            if db.execute("PRAGMA foreign_key_check").fetchone():
                raise ValueError("SQLite foreign_key_check 未通过")
            tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            for table in CORE:
                if table not in tables:
                    raise ValueError(f"缺少 TimerBox 表 {table}")
                db.execute(f"SELECT id FROM {table} LIMIT 1").fetchone()


def publish(staged, directory):
    target = directory / staged.name
    if target.exists():
        raise FileExistsError(target)
    with staged.open("r+b") as f:
        os.fsync(f.fileno())
    staged.replace(target)
    if os.name == "posix":
        fd = os.open(directory, os.O_DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    print(f"已发布 {target}", flush=True)
    return target


def backup(mirror):
    with tempfile.TemporaryDirectory(prefix=".backup-", dir=LOCAL) as work:
        db = Path(work) / "snapshot.db"
        snapshot(db)
        digest = hashlib.sha256()
        packed = Path(work) / "snapshot.gz"
        with db.open("rb") as src, gzip.open(packed, "wb", compresslevel=6) as dst:
            while block := src.read(CHUNK):
                digest.update(block)
                dst.write(block)
        db.unlink()
        stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
        staged = packed.rename(Path(work) / f"timerbox-{stamp}-{digest.hexdigest()}.db.gz")
        drill(staged, work)
        local = publish(staged, LOCAL)

    # 挂载失效时仍留下本地恢复点。不能自动创建副本目录，否则可能写回系统盘。
    if mirror is not None:
        if mirror.samefile(LOCAL) or mirror.samefile(SOURCE.parent):
            raise ValueError("副本必须使用独立目录")
        with tempfile.TemporaryDirectory(prefix=".backup-", dir=mirror) as work:
            copy = Path(work) / local.name
            shutil.copyfile(local, copy)
            if not filecmp.cmp(local, copy, shallow=False):
                raise ValueError("副本与已验证的本地备份不一致")
            publish(copy, mirror)

    # 所有目标均已发布才能开始轮转。只管理本目录中能精确识别的普通文件。
    cutoff = time.time() - 14 * 86400
    for directory in (LOCAL, mirror):
        if directory is None:
            continue
        for old in directory.iterdir():
            if old.name == local.name or not ARCHIVE.fullmatch(old.name):
                continue
            if not old.is_symlink() and old.is_file() and old.stat().st_mtime < cutoff:
                old.unlink()


def main():
    parser = argparse.ArgumentParser(description="TimerBox 在线备份，默认写入 backups/")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--mirror", type=Path, help="同时复制到已挂载的专用目录")
    mode.add_argument("--drill", type=Path, help="仅隔离恢复指定 .db.gz 并校验")
    args = parser.parse_args()
    os.umask(0o077)
    if args.drill is not None:
        drill(args.drill)
        print(f"恢复演练通过 {args.drill}")
        return

    LOCAL.mkdir(exist_ok=True)
    with (LOCAL / ".backup.lock").open("a+b") as lock:
        if os.name == "posix":
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        else:
            import msvcrt
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        backup(args.mirror)


if __name__ == "__main__":
    try:
        main()
    except (OSError, EOFError, zlib.error, sqlite3.Error, ValueError) as error:
        sys.exit(f"TimerBox 备份或演练失败 ({type(error).__name__}) {error}")
