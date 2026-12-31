#!/usr/bin/env python3
"""验证并安装本机开发包，保留旧包，统一系统选用的主程序和扩展。"""

from datetime import datetime
import hashlib
import os
from pathlib import Path
import plistlib
import shutil
import signal
import subprocess
import sys
import time


def run(*args):
    subprocess.run(args, check=True)


def install():
    if sys.platform != "darwin":
        raise SystemExit("此脚本只在 macOS 上运行。")
    root = Path(__file__).resolve().parent.parent
    source = root / "target/macos-local/QuotaNest.app"
    destination = Path.home() / "Applications/QuotaNest.app"
    extension = Path("Contents/PlugIns/QuotaNestWidget.appex")
    lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    with (source / "Contents/Info.plist").open("rb") as file:
        host_info = plistlib.load(file)
    with (source / extension / "Contents/Info.plist").open("rb") as file:
        widget_info = plistlib.load(file)
    for key in ("CFBundleShortVersionString", "CFBundleVersion"):
        if host_info[key] != widget_info[key]:
            raise SystemExit(f"主程序与扩展 {key} 不一致，停止安装。")
    run("codesign", "--verify", "--deep", "--strict", str(source))

    # 先准备完整新包；不在运行中的安装目录逐文件覆盖可执行文件。
    stamp = datetime.now().strftime("%Y%m%d-%H%M%S-%f")
    staging = destination.parent / f".QuotaNest-installing-{stamp}"
    staging.parent.mkdir(parents=True, exist_ok=True)
    run("ditto", "--norsrc", "--noextattr", str(source), str(staging))
    run("codesign", "--verify", "--deep", "--strict", str(staging))

    # 旧扩展也是常驻进程；只更新磁盘会让图库继续使用旧描述与时间线。
    executables = {
        str(app / executable)
        for app in (source, destination)
        for executable in (Path("Contents/MacOS/quotanest-desktop"), extension / "Contents/MacOS/QuotaNestWidget")
    }
    processes = subprocess.check_output(["ps", "-axo", "pid=,comm="], text=True)
    for line in processes.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2 or parts[1] not in executables:
            continue
        pid = int(parts[0])
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            continue
        for _ in range(100):
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                break
            time.sleep(0.1)
        else:
            raise SystemExit(f"进程 {pid} 未退出，保留待安装包并停止安装。")

    for app in (source, destination):
        if app.exists():
            removal = subprocess.run(["pluginkit", "-r", str(app / extension)], capture_output=True, text=True)
            if removal.returncode and "no plugin at" not in removal.stderr:
                raise RuntimeError(removal.stderr or removal.stdout)
            removal = subprocess.run([lsregister, "-u", str(app)], capture_output=True, text=True)
            # -10814 表示该路径已不在 LaunchServices 中，无需再撤销。
            if removal.returncode and "-10814" not in removal.stdout + removal.stderr:
                raise RuntimeError(removal.stderr or removal.stdout)
    backup = root / "target/macos-install-backups" / stamp / "QuotaNest.bundle-backup"
    if destination.exists():
        backup.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(destination), str(backup))
        print(f"旧安装包已保留：{backup}", flush=True)
    try:
        staging.rename(destination)
        run("codesign", "--verify", "--deep", "--strict", str(destination))
        for executable in (Path("Contents/MacOS/quotanest-desktop"), extension / "Contents/MacOS/QuotaNestWidget"):
            if hashlib.sha256((source / executable).read_bytes()).digest() != hashlib.sha256((destination / executable).read_bytes()).digest():
                raise RuntimeError(f"安装校验失败：{executable}")
        run(lsregister, "-f", str(destination))
        run("pluginkit", "-a", str(destination / extension))
    except Exception:
        # 安装失败保留现场并恢复旧包及注册，不删除用户数据。
        if destination.exists():
            destination.rename(staging)
        if backup.exists():
            shutil.move(str(backup), str(destination))
            run(lsregister, "-f", str(destination))
            run("pluginkit", "-a", str(destination / extension))
        raise
    run("open", str(destination))
    print(f"已安装并启动：{destination}，版本 {host_info['CFBundleShortVersionString']} ({host_info['CFBundleVersion']})")


if __name__ == "__main__":
    install()
