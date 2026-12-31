#!/usr/bin/env python3
"""ZYGlance 插件开发工具：创建模板、构建、打包、校验。无需额外 Python 依赖。"""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parent.parent

def execute(args):
    subprocess.run(args, cwd=ROOT, check=True)

def platform_id():
    system = {"Darwin": "macos", "Windows": "windows", "Linux": "linux"}[platform.system()]
    machine = platform.machine().lower()
    architecture = {"arm64": "aarch64", "amd64": "x86_64"}.get(machine, machine)
    return system + "-" + architecture

def verify(path):
    execute(["cargo", "run", "--quiet", "-p", "zyglance-plugin-sdk", "--bin", "zyglance-plugin-check", "--", str(path.resolve()), platform_id()])

def build(source, output=None, unpacked=None):
    source = source.resolve()
    manifest = json.loads((source / "plugin.json").read_text(encoding="utf-8"))
    if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", manifest["id"]):
        raise ValueError("插件 ID 必须是小写字母、数字及连字符")
    output = output or ROOT / "target/plugin-packages" / (manifest["id"] + ".qn")
    if output.suffix.lower() != ".qn":
        raise ValueError("插件安装包必须使用 .qn 后缀")
    output = output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="zyglance-plugin-") as temporary:
        directory = Path(temporary)
        ui = directory / "ui"
        execute(["node", str(ROOT / "tools/build-plugin-ui.mjs"), str(source), str(ui)])
        if not (ui / "style.css").exists():
            (ui / "style.css").write_text("", encoding="utf-8")
        if manifest.get("backend"):
            cargo_manifest = source / "backend/Cargo.toml"
            if not cargo_manifest.is_file():
                raise ValueError("后台插件需要 backend/Cargo.toml")
            execute(["cargo", "build", "--release", "--manifest-path", str(cargo_manifest)])
            backend = PurePosixPath(manifest["backend"])
            if os.name == "nt" and backend.suffix.lower() != ".exe":
                backend = backend.with_name(backend.name + ".exe")
                manifest["backend"] = backend.as_posix()
            # 工作区内外均从 cargo metadata 的实际 target_directory 找产物。
            metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version", "1", "--manifest-path", str(cargo_manifest)], cwd=ROOT))
            executable = Path(metadata["target_directory"]) / "release" / backend.name
            destination = directory / manifest["backend"]
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(executable.read_bytes())
        manifest["platforms"] = [platform_id()]
        manifest["files"] = {p.relative_to(directory).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(directory.rglob("*")) if p.is_file()}
        (directory / "plugin.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8")
        # 新包先在临时位置完成校验，通过后才替换用户指定的输出。
        candidate = directory / "candidate.qn"
        files = [p for p in directory.rglob("*") if p.is_file()]
        with zipfile.ZipFile(candidate, "w", compression=zipfile.ZIP_STORED) as package:
            for path in sorted(files):
                name = path.relative_to(directory).as_posix()
                info = zipfile.ZipInfo(name)
                info.create_system = 3
                info.external_attr = (0o100700 if name == manifest.get("backend") else 0o100600) << 16
                package.writestr(info, path.read_bytes())
        verify(candidate)
        if unpacked:
            unpacked = unpacked.resolve()
            unpacked.mkdir(parents=True, exist_ok=True)
            for path in files:
                destination = unpacked / path.relative_to(directory)
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(path.read_bytes())
        destination = output.with_suffix(".qn.tmp")
        destination.write_bytes(candidate.read_bytes())
        os.replace(destination, output)
    print(str(output))

def create(directory, identifier):
    if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", identifier):
        raise ValueError("插件 ID 无效")
    directory.mkdir(parents=True, exist_ok=False)
    (directory / "ui").mkdir()
    manifest = dict(id=identifier, name=identifier, version="0.1.0", apiVersion="^1.0.0", dataVersion=1,
                    platforms=[], ui="ui/index.js", css="ui/style.css", backend=None, permissions=[], dependencies={},
                    contributions=[dict(id="card", slot="popover", title=identifier)], files={})
    (directory / "plugin.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    (directory / "ui/entry.ts").write_text('''import { mount as svelteMount, unmount } from "svelte";
import Card from "./Card.svelte";
export function mount(target: HTMLElement, context: { contribution: { title: string } }) {
  const app = svelteMount(Card, { target, props: { title: context.contribution.title } });
  return () => unmount(app);
}
''', encoding="utf-8")
    (directory / "ui/Card.svelte").write_text('''<script lang="ts">let { title }: { title: string } = $props();</script>
<section aria-label={title}><h2>{title}</h2><p>插件已加载。</p></section>
<style>section { color: var(--fg); background: var(--surface); border: 1px solid var(--line); border-radius: 12px; padding: 18px; } h2 { font-size: 16px; } p { color: var(--fg-dim); font-size: 13px; }</style>
''', encoding="utf-8")
    print(str(directory.resolve()))

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    new = commands.add_parser("create", help="创建纯界面 Svelte 插件模板")
    new.add_argument("directory", type=Path)
    new.add_argument("--id", required=True)
    compile_command = commands.add_parser("build", help="构建并生成可安装 .qn 插件包")
    compile_command.add_argument("directory", type=Path)
    compile_command.add_argument("--output", type=Path)
    compile_command.add_argument("--unpacked", type=Path, help="同时输出供开发目录加载的完整构建资源")
    check = commands.add_parser("check", help="按宿主相同规则校验插件包")
    check.add_argument("package", type=Path)
    arguments = parser.parse_args()
    if arguments.command == "create": create(arguments.directory, arguments.id)
    elif arguments.command == "build": build(arguments.directory, arguments.output, arguments.unpacked)
    else: verify(arguments.package)

if __name__ == "__main__":
    main()
