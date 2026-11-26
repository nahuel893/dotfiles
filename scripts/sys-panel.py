#!/usr/bin/env -S LD_PRELOAD=/usr/lib/libgtk4-layer-shell.so python3
"""sys-panel.py <cpu|memory|disk|network|temperature>

btop-style floating panel for a waybar module (see scripts/flyout/). Running it
again for the panel that is open closes it. Esc / q or a click outside close it too.
"""
import importlib
import os
import sys

sys.pycache_prefix = os.path.expanduser("~/.cache/dotfiles-flyout")   # bytecode cache outside the repo
sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from flyout.base import run  # noqa: E402  (re-execs with LD_PRELOAD before gi is touched)

PANELS = {
    "cpu": ("panel_cpu", "CpuPanel"),
    "memory": ("panel_mem", "MemPanel"),
    "disk": ("panel_disk", "DiskPanel"),
    "network": ("panel_net", "NetPanel"),
    "temperature": ("panel_temp", "TempPanel"),
}

if len(sys.argv) < 2 or sys.argv[1] not in PANELS:
    sys.exit(f"usage: {os.path.basename(sys.argv[0])} <{'|'.join(PANELS)}>")
module, cls = PANELS[sys.argv[1]]
run(getattr(importlib.import_module(f"flyout.{module}"), cls))
