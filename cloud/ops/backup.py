"""Host-side SQLite online backup and isolated restore drill for TimerBox."""

import argparse
import base64
import filecmp
import gzip
import hashlib
import os
import secrets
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
BACKUP_ENV = Path("/etc/timerbox/backup.env")
ARCHIVE = re.compile(r"timerbox-[0-9]{8}-[0-9]{6}(?:-[0-9]{6}-([a-f0-9]{64}))?\.db\.gz(?:\.enc)?")
ENCRYPTED_SUFFIX = ".enc"
ENCRYPTED_MAGIC = b"TBK1"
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


def env_file_value(name):
    # 定时备份由 systemd 的 EnvironmentFile 注入密钥；从 root shell 直接跑
    # release.py 或 backup.py --drill 时没有这份环境，从同一份文件补。
    try:
        lines = BACKUP_ENV.read_text(encoding="utf-8").splitlines()
    except OSError:
        return ""
    for line in lines:
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, _, value = line.partition("=")
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        if key.strip() == name:
            return value
    return ""


def backup_key():
    raw = os.environ.get("TIMERBOX_BACKUP_KEY", "").strip()
    if not raw:
        raw = env_file_value("TIMERBOX_BACKUP_KEY")
    if not raw:
        raise ValueError(f"TIMERBOX_BACKUP_KEY 未设置（环境变量或 {BACKUP_ENV}）")
    try:
        key = base64.b64decode(raw, validate=True)
    except (ValueError, base64.binascii.Error) as error:
        raise ValueError("TIMERBOX_BACKUP_KEY 必须是 32 字节密钥的 Base64") from error
    if len(key) != 32:
        raise ValueError("TIMERBOX_BACKUP_KEY 必须解码为 32 字节")
    return key


def encrypt_gzip(source, dest):
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

    nonce = secrets.token_bytes(12)
    encryptor = Cipher(algorithms.AES(backup_key()), modes.GCM(nonce)).encryptor()
    with source.open("rb") as src, dest.open("xb") as out:
        out.write(ENCRYPTED_MAGIC + nonce)
        while block := src.read(CHUNK):
            out.write(encryptor.update(block))
        out.write(encryptor.finalize())
        out.write(encryptor.tag)


def decrypt_gzip(source, dest):
    from cryptography.exceptions import InvalidTag
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

    size = source.stat().st_size
    with source.open("rb") as src:
        header = src.read(16)
        if len(header) != 16 or header[:4] != ENCRYPTED_MAGIC or size < 32:
            raise ValueError("加密备份格式不正确")
        src.seek(-16, os.SEEK_END)
        tag = src.read(16)
        src.seek(16)
        decryptor = Cipher(algorithms.AES(backup_key()), modes.GCM(header[4:], tag)).decryptor()
        remaining = size - 32
        try:
            with dest.open("xb") as out:
                while remaining:
                    block = src.read(min(CHUNK, remaining))
                    if not block:
                        raise ValueError("加密备份被截断")
                    remaining -= len(block)
                    out.write(decryptor.update(block))
                out.write(decryptor.finalize())
        except InvalidTag as error:
            dest.unlink(missing_ok=True)
            raise ValueError("备份认证失败：密钥不匹配或文件已损坏") from error


def drill(archive, parent=None):
    match = ARCHIVE.fullmatch(archive.name)
    if not match:
        raise ValueError("请保留 TimerBox 原始备份文件名")
    with tempfile.TemporaryDirectory(prefix=".restore-", dir=parent) as work:
        restored = Path(work) / "timerbox.db"
        packed = archive
        if archive.name.endswith(ENCRYPTED_SUFFIX):
            packed = Path(work) / "snapshot.gz"
            decrypt_gzip(archive, packed)
        with gzip.open(packed, "rb") as src, restored.open("xb") as dst:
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
        encrypted = Path(work) / f"timerbox-{stamp}-{digest.hexdigest()}.db.gz.enc"
        encrypt_gzip(packed, encrypted)
        packed.unlink()
        staged = encrypted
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
