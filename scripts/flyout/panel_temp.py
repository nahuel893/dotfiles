"""Temperature flyout: CPU / GPU / NVMe temperatures with history, AMD GPU stats from sysfs."""
import glob
import os
import re
import shlex
import subprocess

import psutil
from gi.repository import GLib, Gtk

from .base import Flyout
from .data import fmt_bytes, read
from .widgets import Graph, MeterRow, Table, TBox, label


def gpu_paths():
    for card in sorted(glob.glob("/sys/class/drm/card[0-9]/device")):
        if read(f"{card}/vendor") == "0x1002" and read(f"{card}/gpu_busy_percent"):
            hw = next(iter(glob.glob(f"{card}/hwmon/hwmon*")), None)
            return card, hw
    return None, None


def gpu_name(card):
    """Codename from lspci (e.g. 'AMD Renoir'), or '' when lspci is unavailable."""
    slot = os.path.basename(os.path.realpath(card))
    try:
        out = subprocess.run(["lspci", "-s", slot, "-mm"], capture_output=True, text=True, timeout=3).stdout
        parts = shlex.split(out)
        return "AMD " + re.sub(r"\s*\[.*\]", "", parts[3]) if len(parts) > 3 else ""
    except (OSError, ValueError, subprocess.SubprocessError):
        return ""


def _num(path, scale=1.0, default=0.0):
    try:
        return float(read(path)) / scale
    except ValueError:
        return default


class TempPanel(Flyout):
    name = "temperature"
    width = 720
    refresh_ms = 1000
    MINI = 52          # samples in each small graph

    def build(self, inner):
        self.gpu, self.hw = gpu_paths()
        self.stats = {}          # key -> [min, max]
        grid = Gtk.Grid(column_spacing=22, row_spacing=4, column_homogeneous=True)
        self.groups = [("cpu", "CPU", "k10temp", "Tctl"), ("gpu", "GPU", "amdgpu", "edge"),
                       ("nvme", "NVMe", "nvme", "Composite")]
        self.cur, self.minmax, self.graphs = {}, {}, {}
        for i, (key, title, _chip, _lbl) in enumerate(self.groups):
            self.cur[key] = label("", "mid")
            self.minmax[key] = label("", ("dim", "small"))
            self.graphs[key] = Graph(samples=self.MINI, rows=7, fixed_max=100,
                                     fmt=lambda v: f"{v:.0f}°C")
            col = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
            col.append(label(title, "hdr"))
            for w in (self.cur[key], self.graphs[key], self.minmax[key]):
                col.append(w)
            grid.attach(col, i, 0, 1, 1)
        inner.append(TBox("temperaturas", grid, "°C"))

        gbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.ggraph = Graph(samples=168, rows=6, fixed_max=100, fmt=lambda v: f"{v:.0f}%")
        self.g_use = MeterRow("Uso", name_w=6, val_w=18)
        self.g_vram = MeterRow("VRAM", name_w=6, val_w=18, colors=("primary", "secondary"))
        self.g_gtt = MeterRow("GTT", name_w=6, val_w=18, colors=("primary", "secondary"))
        self.g_meta = label("", ("dim", "small"))
        for w in (self.ggraph, self.g_use, self.g_vram, self.g_gtt, self.g_meta):
            gbox.append(w)
        self.gbox = TBox("gpu", gbox, ("AMD " + read(f"{self.gpu}/device")) if self.gpu else "no detectada")
        inner.append(self.gbox)
        if self.gpu:                     # lspci costs ~30 ms: name the GPU once the card is on screen
            GLib.timeout_add(150, self._name_gpu)

        self.table = Table([("Chip", 10, 0), ("Sensor", 14, 0, True), ("Actual", 9, 1),
                            ("Alta", 8, 1), ("Crítica", 8, 1)], 8)
        inner.append(TBox("sensores", self.table, "todos los hwmon"))

    def _name_gpu(self):
        name = gpu_name(self.gpu)
        if name:
            self.gbox.set_sub(name)
        return False

    def tick(self):
        temps = psutil.sensors_temperatures()
        rows = []
        for chip, entries in temps.items():
            for e in entries:
                lvl = 2 if (e.critical and e.critical < 150 and e.current >= e.critical - 5) else \
                    1 if (e.high and e.high < 150 and e.current >= e.high - 10) else 0
                hi = e.high if e.high and e.high < 150 else None      # some NVMe sensors report 0xFFFE
                cr = e.critical if e.critical and e.critical < 150 else None
                rows.append(([chip, e.label or "temp", f"{e.current:.0f}°C",
                              f"{hi:.0f}°C" if hi else "-", f"{cr:.0f}°C" if cr else "-"], lvl))
        self.table.update(rows[:8], heat_col=2)

        for key, _title, chip, lbl in self.groups:
            ent = next((e for e in temps.get(chip, []) if (e.label or "") == lbl), None)
            if not ent:
                self.cur[key].set_label("sin datos")
                continue
            v = ent.current
            lo, hi = self.stats.get(key, [v, v])
            self.stats[key] = [min(lo, v), max(hi, v)]
            self.cur[key].set_label(f"{v:.0f}°C")
            self.graphs[key].push(v)
            self.minmax[key].set_label(f"mín {self.stats[key][0]:.0f} · máx {self.stats[key][1]:.0f} °C")

        if self.gpu:
            busy = _num(f"{self.gpu}/gpu_busy_percent")
            vu, vt = _num(f"{self.gpu}/mem_info_vram_used"), _num(f"{self.gpu}/mem_info_vram_total", 1.0, 1.0)
            gu, gt = _num(f"{self.gpu}/mem_info_gtt_used"), _num(f"{self.gpu}/mem_info_gtt_total", 1.0, 1.0)
            self.ggraph.push(busy)
            self.g_use.set(busy / 100, f"{busy:3.0f}%")
            self.g_vram.set(vu / vt, f"{fmt_bytes(vu)}/{fmt_bytes(vt, 0)}")
            self.g_gtt.set(gu / gt, f"{fmt_bytes(gu)}/{fmt_bytes(gt, 0)}")
            parts = []
            if self.hw:
                parts.append(f"{_num(f'{self.hw}/power1_input', 1e6):.1f} W")
                parts.append(f"{_num(f'{self.hw}/freq1_input', 1e6):.0f} MHz")
                parts.append(f"{_num(f'{self.hw}/in0_input', 1000):.2f} V")
            self.g_meta.set_label(" · ".join(parts) or "sin lecturas de potencia")
