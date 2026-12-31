#!/usr/bin/env python3
"""逐个检查随附插件和它们使用的公共 UI。"""
from pathlib import Path
import subprocess
ROOT = Path(__file__).resolve().parent.parent
DESKTOP = ROOT / "apps/desktop"
for identifier in ("pomodoro", "calendar", "usage", "system", "notch", "skill-usage"):
    config = ROOT / "plugins" / identifier / "tsconfig.json"
    subprocess.run(
        ["node", str(DESKTOP / "node_modules/svelte-check/bin/svelte-check"), "--tsconfig", str(config)],
        cwd=DESKTOP,
        check=True,
    )
