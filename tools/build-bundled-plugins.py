#!/usr/bin/env python3
"""使用现有工具链构建随应用分发的插件。"""
from pathlib import Path
from plugin import build
ROOT = Path(__file__).resolve().parent.parent
for identifier in ("pomodoro", "calendar", "usage", "system", "notch", "skill-usage"):
    build(ROOT / "plugins" / identifier)
