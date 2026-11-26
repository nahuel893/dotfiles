"""RAM flyout: usage breakdown, swap, history graph, top processes by memory."""
import time

import psutil
from gi.repository import Gtk

from .base import Flyout
from .data import Procs, fmt_bytes, fmt_bytes_short, read
from .widgets import Graph, MeterRow, Table, TBox, label

COOL = ("primary", "secondary")


def _meminfo_kb(key):
    for line in read("/proc/meminfo").splitlines():
        if line.startswith(key + ":"):
            return int(line.split()[1]) * 1024
    return 0


class MemPanel(Flyout):
    name = "memory"
    width = 720
    refresh_ms = 1000

    def build(self, inner):
        self.procs = Procs()
        self.prev_swap, self.prev_t = psutil.swap_memory(), time.monotonic()

        top = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        head = Gtk.Box(spacing=26)
        self.total = label("0%", "big")
        meta = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
        self.l_used, self.l_swap, self.l_det = (label("", ("dim", "small")) for _ in range(3))
        for lbl in (self.l_used, self.l_swap, self.l_det):
            meta.append(lbl)
        head.append(self.total)
        head.append(meta)
        self.graph = Graph(samples=168, rows=8, fixed_max=100, fmt=lambda v: f"{v:.0f}%")

        grid = Gtk.Grid(column_spacing=24, row_spacing=4, column_homogeneous=True)
        specs = [("used", "Usada", None), ("avail", "Disponible", COOL), ("cached", "Caché", COOL),
                 ("buffers", "Buffers", COOL), ("free", "Libre", COOL), ("swap", "Swap", None)]
        self.rows = {}
        for i, (key, name, colors) in enumerate(specs):
            row = MeterRow(name, name_w=10, val_w=16, colors=colors)
            grid.attach(row, i // 3, i % 3, 1, 1)
            self.rows[key] = row
        for w in (head, self.graph, grid):
            top.append(w)

        self.table = Table([("PID", 7, 1), ("Programa", 17, 0, True), ("Usuario", 10, 0),
                            ("Hilos", 5, 1), ("MEM", 7, 1), ("%MEM", 6, 1)], 10)
        inner.append(TBox("mem", top, "RAM + swap"))
        inner.append(TBox("procesos", self.table, "ordenados por memoria"))

    def tick(self):
        vm, sw = psutil.virtual_memory(), psutil.swap_memory()
        now = time.monotonic()
        dt = max(now - self.prev_t, 1e-3)
        sin, sout = (sw.sin - self.prev_swap.sin) / dt, (sw.sout - self.prev_swap.sout) / dt
        self.prev_swap, self.prev_t = sw, now

        used = vm.total - vm.available
        self.total.set_label(f"{vm.percent:.0f}%")
        self.graph.push(vm.percent)
        self.l_used.set_label(f"{fmt_bytes(used)} en uso de {fmt_bytes(vm.total)}")
        self.l_swap.set_label(f"swap {fmt_bytes(sw.used)} / {fmt_bytes(sw.total)} · "
                              f"in {fmt_bytes_short(sin)}/s · out {fmt_bytes_short(sout)}/s")
        self.l_det.set_label(f"activa {fmt_bytes_short(vm.active)} · inactiva {fmt_bytes_short(vm.inactive)} · "
                             f"shared {fmt_bytes_short(vm.shared)} · slab {fmt_bytes_short(vm.slab)} · "
                             f"dirty {fmt_bytes_short(_meminfo_kb('Dirty'))}")
        t = vm.total
        for key, val in (("used", used), ("avail", vm.available), ("cached", vm.cached),
                         ("buffers", vm.buffers), ("free", vm.free)):
            self.rows[key].set(val / t, f"{fmt_bytes(val)} {val / t * 100:3.0f}%")
        self.rows["swap"].set(sw.percent / 100, f"{fmt_bytes(sw.used)} {sw.percent:3.0f}%")

        procs = self.procs.top("rss", 10)
        self.table.update([([str(r["pid"]), r["name"], r["user"], str(r["threads"]),
                             fmt_bytes_short(r["rss"]), f"{r['rss'] / t * 100:.1f}"],
                            2 if r["rss"] / t >= 0.15 else 1 if r["rss"] / t >= 0.05 else 0)
                           for r in procs], heat_col=5)
