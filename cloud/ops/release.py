"""Switch a single TimerBox Compose app between verified local images."""

import argparse
import http.client
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
KEY = "TIMERBOX_CLOUD_IMAGE"
VERSION = r"[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?"
REF = re.compile(rf"(?:ghcr\.io/(?:[a-z0-9][a-z0-9_.-]*/)+)?timerbox-cloud:({VERSION})")
IMAGE = re.compile(r"sha256:[0-9a-f]{64}")
FIELDS = ("version", "revision", "api_version", "snapshot_schema")
ERRORS = (OSError, ValueError, sqlite3.Error, subprocess.SubprocessError, http.client.HTTPException)


def docker(*args, image=None):
    env = os.environ.copy()
    if image:
        env[KEY] = image
    return subprocess.run(["docker", *args], cwd=ROOT, env=env, check=True, timeout=120,
                          stdout=subprocess.PIPE, encoding="utf-8").stdout.strip()


def manifest(image_id):
    if not IMAGE.fullmatch(image_id):
        raise ValueError("无法确定本地镜像 ID")
    raw = docker("run", "--rm", "--pull=never", "--network=none", "--entrypoint",
                 "/usr/local/bin/timerbox-cloud", image_id, "--version-json")
    info = json.loads(raw)
    if (not isinstance(info, dict)
            or not re.fullmatch(VERSION, str(info.get("version")))
            or not isinstance(info.get("revision"), str) or not re.fullmatch(r"[0-9a-f]{40}", info["revision"])
            or type(info.get("built_at")) not in (str, int) or not str(info["built_at"]).strip()
            or any(type(info.get(k)) is not int or info[k] < 1 for k in FIELDS[2:])
            or not isinstance(info.get("migrations"), list) or not info["migrations"]):
        raise ValueError("镜像版本信息不完整")
    migrations = []
    for row in info["migrations"]:
        if (not isinstance(row, dict) or type(row.get("version")) is not int
                or row["version"] <= (migrations[-1][0] if migrations else 0)
                or not isinstance(row.get("checksum"), str) or not re.fullmatch(r"[0-9a-f]{96}", row["checksum"])):
            raise ValueError("镜像迁移清单无效")
        migrations.append((row["version"], row["checksum"]))
    info["migrations"] = migrations
    return info


def check_db(info, exact=False):
    # SQLx 默认拒绝已应用但镜像中缺失的迁移。只读连接也要读到 WAL。
    uri = (ROOT / "data/timerbox.db").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        rows = db.execute("SELECT version, success, checksum FROM _sqlx_migrations ORDER BY version").fetchall()
    expected = info["migrations"]
    if not rows or (exact and len(rows) != len(expected)):
        raise ValueError("数据库迁移数量与镜像不符")
    for i, (version, success, checksum) in enumerate(rows):
        if (success != 1 or not isinstance(checksum, bytes) or i >= len(expected)
                or (version, checksum.hex()) != expected[i]):
            raise ValueError(f"数据库迁移 {version} 失败、缺失或校验和不符")


def running():
    cid = docker("compose", "ps", "-q", "app")
    if not re.fullmatch(r"[0-9a-f]{12,64}", cid):
        raise ValueError("需要一个正在运行的 app 容器")
    return docker("container", "inspect", "--format", "{{.Image}}", cid)


def fetch(path):
    with closing(http.client.HTTPConnection("127.0.0.1", 3000, timeout=3)) as conn:
        conn.request("GET", path)
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError(f"{path} HTTP {response.status}")
        return json.load(response)


def verify(image_id, info, wait=0):
    deadline = time.monotonic() + wait
    while True:
        try:
            health = fetch("/healthz")
            meta = fetch("/api/meta")
            if (not isinstance(health, dict) or health.get("version") != info["version"]
                    or health.get("ok", True) is not True or not isinstance(meta, dict)
                    or any(type(meta.get(k)) is not type(info[k]) or meta[k] != info[k] for k in FIELDS)):
                raise ValueError("健康状态或运行版本与镜像不符")
            break
        except (OSError, ValueError, http.client.HTTPException):
            if time.monotonic() >= deadline:
                raise
            time.sleep(2)
    if running() != image_id:
        raise ValueError("app 实际镜像 ID 不符")
    check_db(info, exact=True)
    print(info["version"], info["revision"], image_id, flush=True)


def pin(image_id):
    return "timerbox-cloud:release-" + image_id[7:]


def inspect(ref):
    return docker("image", "inspect", "--format", "{{.Id}}", ref)


def prepare(image_id):
    tag = pin(image_id)
    if docker("compose", "config", "--images", "app", image=tag) != tag:
        raise ValueError(f"Compose app 未采用 {KEY}")
    docker("image", "tag", image_id, tag)
    if inspect(tag) != image_id:
        raise ValueError("保留标签与镜像 ID 不符")


# 选择和历史放在同一行，一次原子替换，避免两个文件分别指向不同版本。
SETTING = re.compile(rf"(?m)^[ \t]*(?:export[ \t]+)?{KEY}[ \t]*=[^\r\n]*")
MARK = " # timerbox-history "


def load():
    path = ROOT / ".env"
    if path.is_symlink() or KEY in os.environ:
        raise ValueError(f"请使用普通 .env 文件并取消环境变量 {KEY}")
    raw = path.read_bytes().decode("utf-8")
    lines = SETTING.findall(raw)
    if len(lines) > 1:
        raise ValueError(f".env 重复设置了 {KEY}")
    if not lines:
        return raw, []
    setting, marker, tail = lines[0].partition(MARK)
    if not marker:
        if "release-" in setting or not re.fullmatch(r"[a-zA-Z0-9_./:-]+", setting.split("=", 1)[1].strip()):
            raise ValueError(f"请检查 .env 中的 {KEY} 和版本历史")
        return raw, []
    ids = tail.split()
    if (not 1 <= len(ids) <= 3 or len(set(ids)) != len(ids)
            or not all(IMAGE.fullmatch(i) for i in ids) or setting != f"{KEY}={pin(ids[0])}"):
        raise ValueError(".env 版本历史损坏")
    return raw, ids


def save(raw, ids):
    path = ROOT / ".env"
    line = f"{KEY}={pin(ids[0])}{MARK}{' '.join(ids)}"
    updated, count = SETTING.subn(line, raw)
    if not count:
        updated = raw + ("" if raw.endswith("\n") else "\n") + line + "\n"
    with tempfile.TemporaryDirectory(dir=ROOT) as work:
        staged = Path(work) / ".env"
        with staged.open("xb") as out:
            out.write(updated.encode("utf-8"))
            if os.name == "posix":
                stat = path.stat()
                os.fchown(out.fileno(), stat.st_uid, stat.st_gid)
                os.fchmod(out.fileno(), stat.st_mode & 0o777)
            out.flush()
            os.fsync(out.fileno())
        if docker("compose", "--env-file", str(staged), "config", "--images", "app") != pin(ids[0]):
            raise ValueError("Compose 无法读取新 .env 的镜像选择")
        if path.read_bytes() != raw.encode("utf-8"):
            raise ValueError("切换期间 .env 发生变化")
        staged.replace(path)
    return updated


def unpin(image_id):
    try:
        if inspect(pin(image_id)) == image_id:
            docker("image", "rm", pin(image_id))
    except ERRORS as error:
        print(f"旧标签清理失败 {error}", file=sys.stderr)


def start(image_id, info):
    docker("compose", "up", "-d", "--no-build", "--pull", "never", "--no-deps",
           "--force-recreate", "app", image=pin(image_id))
    verify(image_id, info, wait=90)


def change(ref=None, slot=None):
    raw, ids = load()
    if ref is not None:
        match = REF.fullmatch(ref)
        if not match:
            raise ValueError("需要本地 timerbox-cloud 版本标签，例如 timerbox-cloud:0.2.0")
        target = inspect(ref)
        info = manifest(target)
        if info["version"] != match[1]:
            raise ValueError("标签与镜像版本不符")
    else:
        if slot > len(ids):
            raise ValueError("没有该历史版本")
        target = ids[slot - 1]
        info = manifest(target)
    check_db(info, exact=slot is not None)
    previous = ids[0] if ids else running()
    if not ids:
        verify(previous, manifest(previous))
    prepare(previous)
    subprocess.run([sys.executable, "-I", ROOT / "ops/backup.py"], cwd=ROOT, check=True)
    if not ids:
        # 首次切换也要留下已验证的恢复点，即使新版迁移后无法启动。
        ids = [previous]
        raw = save(raw, ids)
    check_db(info, exact=slot is not None)
    prepare(target)
    history = [target] + [i for i in ids if i != target]
    try:
        start(target, info)
        save(raw, history[:3])
    except (ERRORS + (KeyboardInterrupt,)) as failure:
        # 即使 up 报错，新进程也可能已提交迁移。先阻止重启，再查旧版兼容性。
        try:
            docker("compose", "stop", "app")
            old = manifest(previous)
            check_db(old, exact=True)
            prepare(previous)
            start(previous, old)
        except ERRORS as recovery:
            raise ValueError(f"切换失败 ({failure})，未能确认恢复 ({recovery})，请人工检查数据库和 app") from recovery
        if target not in ids:
            unpin(target)
        raise ValueError(f"切换失败 ({failure})，已恢复并复核 {previous}") from failure
    for expired in history[3:]:
        unpin(expired)


def main():
    parser = argparse.ArgumentParser(description="TimerBox 本地镜像切换与回滚")
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("list", help="列出最近三个成功镜像")
    commands.add_parser("verify", help="复核当前运行版本")
    commands.add_parser("switch", help="切换到本地镜像").add_argument("image")
    commands.add_parser("rollback", help="回到历史版本，默认上一版").add_argument(
        "slot", type=int, nargs="?", choices=(1, 2, 3), default=2)
    args = parser.parse_args()
    os.umask(0o077)
    with (ROOT / ".release.lock").open("a+b") as lock:
        import fcntl
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.action == "switch":
            change(ref=args.image)
        elif args.action == "rollback":
            change(slot=args.slot)
        else:
            _, ids = load()
            if args.action == "verify":
                selected = ids[0] if ids else running()
                if ids and (docker("compose", "config", "--images", "app") != pin(selected)
                            or inspect(pin(selected)) != selected):
                    raise ValueError("Compose 或本地保留标签与历史不符")
                verify(selected, manifest(selected))
            else:
                for slot, image_id in enumerate(ids, 1):
                    info = manifest(image_id)
                    print(slot, info["version"], info["revision"], info["built_at"], image_id)


if __name__ == "__main__":
    try:
        main()
    except ERRORS as error:
        sys.exit(f"TimerBox 版本操作失败 ({type(error).__name__}) {error}")
