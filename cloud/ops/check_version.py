"""Cloud release checks. Python 3.11+, no third-party modules."""

import argparse
import re
import subprocess
import sys
import tomllib
from pathlib import Path

CLOUD = Path(__file__).resolve().parents[1]
SEMVER = r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def git(root, *args):
    # 仓库内有中文文件名，Git 默认的八进制转义会让目录前缀匹配失效。
    return subprocess.check_output(["git", "-c", "core.quotePath=false", *args],
                                   cwd=root.parent, encoding="utf-8")


def notes(text):
    sections = re.split(r"^## (.+)$", text, flags=re.M)
    require(len(sections) >= 5 and sections[1] == "未发布", "云端更新日志需要未发布区和版本记录")
    versions = sections[3::2]
    require(all(re.fullmatch(SEMVER, v) for v in versions), "更新日志版本格式应为 X.Y.Z")
    numbers = [tuple(map(int, v.split("."))) for v in versions]
    require(numbers == sorted(set(numbers), reverse=True), "更新日志版本应严格递减")
    require(sections[4].strip(), "当前版本缺少更新说明")
    return versions[0], sections[2].strip()


def migrations(names):
    result = {}
    for name in names:
        match = re.fullmatch(r"([0-9]+)_.+\.sql", name)
        require(match and int(match[1]) > 0, f"迁移文件名无效 {name}")
        number = int(match[1])
        require(number not in result, f"重复迁移编号 {number}")
        result[number] = name
    require(result, "缺少数据库迁移")
    return result


def check(root, base=None, tag=None, target=None):
    # 推送的可能是其他分支或带注释标签，钩子只检验待推送的提交。
    if target:
        target = git(root, "rev-parse", "--verify", "--end-of-options", target + "^{commit}").strip()

    def read(name):
        if target:
            return git(root, "show", f"{target}:cloud/{name}")
        return (root / name).read_text(encoding="utf-8")

    version = tomllib.loads(read("Cargo.toml"))["package"]["version"]
    require(re.fullmatch(SEMVER, version), "云端版本应为 X.Y.Z")
    packages = tomllib.loads(read("Cargo.lock"))["package"]
    require([p["version"] for p in packages if p["name"] == "timerbox-cloud"] == [version],
            "Cargo.lock 与云端版本不一致")
    require("image: ${TIMERBOX_CLOUD_IMAGE:-timerbox-cloud:" + version + "}" in
            [line.strip() for line in read("docker-compose.yml").splitlines()], "Compose 默认镜像版本不一致")
    current, pending = notes(read("CHANGELOG.md"))
    require(version == current, "更新日志首个版本与 Cargo.toml 不一致")
    if tag is not None:
        require(tag == f"cloud-v{version}", f"云端标签应为 cloud-v{version}")
        require(not pending, "发版前请将未发布记录归入当前版本")
    if target:
        paths = git(root, "ls-tree", "--name-only", target, "--", "cloud/migrations/").splitlines()
        files = migrations(Path(p).name for p in paths if p.endswith(".sql"))
    else:
        files = migrations(p.name for p in (root / "migrations").glob("*.sql"))
    if base:
        commit = git(root, "rev-parse", "--verify", "--end-of-options", base + "^{commit}").strip()
        old = git(root, "ls-tree", "-r", "--name-only", commit, "--", "cloud/").splitlines()
        revisions = [commit, target] if target else [commit]
        changed = set(git(root, "diff", "--name-only", "--no-renames", *revisions, "--", "cloud/").splitlines())
        if not target:
            changed.update(git(root, "ls-files", "--others", "--exclude-standard", "cloud/").splitlines())
        history = {p for p in old if p.startswith("cloud/migrations/") and p.endswith(".sql")}
        require(not history.intersection(changed), "已有迁移不能修改、重命名或删除")
        highest = max((int(Path(p).name.split("_")[0]) for p in history), default=0)
        for number, name in files.items():
            require(number > highest or f"cloud/migrations/{name}" in history, "迁移编号只能追加")
        if "cloud/CHANGELOG.md" in old:
            previous, last_pending = notes(git(root, "show", f"{commit}:cloud/CHANGELOG.md"))
            if previous == version:
                if any(p.startswith(("cloud/src/", "cloud/templates/", "cloud/migrations/", "cloud/build.rs"))
                       for p in changed):
                    require(pending and pending != last_pending, "请补充云端更新日志的未发布记录")
            else:
                require(tuple(map(int, version.split("."))) > tuple(map(int, previous.split("."))),
                        "云端版本不能倒退")
    return version


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="Git base revision for migration and release note checks")
    parser.add_argument("--commit", help="Check a committed tree instead of the working directory")
    parser.add_argument("--tag", help="Expected release tag, e.g. cloud-v0.2.0")
    args = parser.parse_args()
    try:
        version = check(CLOUD, args.base, args.tag, args.commit)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit(f"云端版本检查失败 {error}")
    print(f"云端版本校验通过 {version}")


if __name__ == "__main__":
    main()
