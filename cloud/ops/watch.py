"""宿主机独立探测，容器停机时仍可告警。只向告警程序传递固定状态码。"""
import http.client
import os
from pathlib import Path
import subprocess
import time

from backup import ARCHIVE, LOCAL


def fetch(path, token=None):
    conn = http.client.HTTPConnection("127.0.0.1", 3000, timeout=3)
    try:
        headers = {"Authorization": f"Bearer {token}"} if token else {}
        conn.request("GET", path, headers=headers)
        response = conn.getresponse()
        if response.status == 200:
            return response.read().decode()
    except (OSError, http.client.HTTPException, ValueError):
        pass
    finally:
        conn.close()
    return ""


def backup_recent(folder):
    try:
        return any(ARCHIVE.fullmatch(p.name) and not p.is_symlink() and p.is_file()
                   and 0 <= time.time() - p.stat().st_mtime < 26 * 3600
                   for p in folder.iterdir())
    except OSError:
        return False


def probe():
    problems = set()
    if '"timerbox-cloud"' not in fetch("/healthz"):
        problems.add("service")
    token = os.getenv("TIMERBOX_METRICS_TOKEN")
    if token:
        data = fetch("/metrics", token)
        try:
            values = dict(line.split() for line in data.splitlines() if line and not line.startswith("#"))
            if int(values["timerbox_oldest_due_seconds"]) > 60:
                problems.add("queue")
            if int(values["timerbox_start_delay_p95_seconds"]) > 3:
                problems.add("delay")
            for name in ("scheduler", "notify", "retention"):
                if values[f'timerbox_worker_up{{worker="{name}"}}'] != "1":
                    problems.add(name)
        except (KeyError, ValueError):
            problems.add("metrics")
    if not backup_recent(LOCAL):
        problems.add("backup")
    mirror = os.getenv("TIMERBOX_BACKUP_MIRROR")
    if mirror and not backup_recent(Path(mirror)):
        problems.add("mirror")
    return problems


def publish(event, issues):
    message = f"TimerBox {event} {','.join(sorted(issues))}"
    print(message, flush=True)
    hook = os.getenv("TIMERBOX_ALERT_HOOK")
    if hook:
        try:
            subprocess.run([hook], input=message + "\n", text=True, timeout=8, check=True,
                           env={"PATH": os.defpath})
        except (OSError, subprocess.SubprocessError):
            print("告警程序执行失败，将重试", flush=True)
            return False
    return True


class Monitor:
    def __init__(self):
        self.previous = self.active = set()
        self.sent_at = 0

    def check(self, now, problems):
        # 相邻两次异常才触发。指标中断时，不能把最后一次已知的积压误报成恢复。
        if "metrics" in problems:
            problems |= self.active & {"queue", "delay", "scheduler", "notify", "retention"}
        confirmed = problems & (self.previous | self.active)
        self.previous = problems
        # 故障从一个组件转到另一个组件时，等待新异常确认再变更状态。
        if problems and not confirmed:
            return
        if confirmed != self.active or (confirmed and now - self.sent_at >= 1800):
            if publish("ALERT" if confirmed else "RECOVERED", confirmed or self.active):
                self.active = confirmed
                self.sent_at = now


if __name__ == "__main__":
    monitor = Monitor()
    while True:
        monitor.check(time.monotonic(), probe())
        time.sleep(15)
