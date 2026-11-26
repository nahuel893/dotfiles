"""CPU flyout: total + per-core usage and frequency, activity counters, top processes by CPU."""
import math
import time

import psutil
from gi.repository import Gtk

from .base import Flyout
from .data import Procs, cpu_model, fmt_bytes_short, fmt_uptime, load_avg
from .widgets import Graph, MeterRow, Table, TBox, label


class CpuPanel(Flyout):
    name = "cpu"
    width = 720
    refresh_ms = 1000
    first_tick_ms = 250        # CPU% needs two samples

    def build(self, inner):
        self.ncpu = psutil.cpu_count() or 1
        self.procs = Procs()
        self.prev_stats, self.prev_t = psutil.cpu_stats(), time.monotonic()
        psutil.cpu_percent(percpu=True)        # prime

        top = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        head = Gtk.Box(spacing=26)
        self.total = label("0%", "big")
        meta = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
        self.l_freq, self.l_load, self.l_act = (label("", ("dim", "small")) for _ in range(3))
        for lbl in (self.l_freq, self.l_load, self.l_act):
            meta.append(lbl)
        head.append(self.total)
        head.append(meta)
        self.graph = Graph(samples=168, rows=8, fixed_max=100, fmt=lambda v: f"{v:.0f}%")
        grid = Gtk.Grid(column_spacing=24, row_spacing=4, column_homogeneous=True)
        self.cores = []
        per_col = math.ceil(self.ncpu / 2)
        for i in range(self.ncpu):
            row = MeterRow(f"C{i}", name_w=3, val_w=10)
            grid.attach(row, i // per_col, i % per_col, 1, 1)
            self.cores.append(row)
        for w in (head, self.graph, grid):
            top.append(w)

        self.box = TBox("cpu", top, cpu_model().replace("AMD ", "").replace(" Processor", ""))
        self.table = Table([("PID", 7, 1), ("Programa", 17, 0, True), ("Usuario", 10, 0),
                            ("Hilos", 5, 1), ("MEM", 6, 1), ("CPU%", 6, 1)], 10)
        inner.append(self.box)
        inner.append(TBox("procesos", self.table, "ordenados por CPU"))

    def tick(self):
        per = psutil.cpu_percent(percpu=True)
        total = sum(per) / len(per)
        freq = psutil.cpu_freq(percpu=True) or []
        self.total.set_label(f"{total:.0f}%")
        self.graph.push(total)
        for i, row in enumerate(self.cores):
            ghz = f"{freq[i].current / 1000:.1f}G" if i < len(freq) else "  - "
            row.set(per[i] / 100, f"{per[i]:3.0f}% {ghz}")

        now = time.monotonic()
        st, dt = psutil.cpu_stats(), max(now - self.prev_t, 1e-3)
        ctx = (st.ctx_switches - self.prev_stats.ctx_switches) / dt
        irq = (st.interrupts - self.prev_stats.interrupts) / dt
        self.prev_stats, self.prev_t = st, now
        avg = sum(f.current for f in freq) / len(freq) / 1000 if freq else 0
        l1, l5, l15 = load_avg()
        self.l_freq.set_label(f"frecuencia media {avg:.2f} GHz · {self.ncpu} hilos")
        self.l_load.set_label(f"load {l1:.2f} {l5:.2f} {l15:.2f} · up {fmt_uptime(time.time() - psutil.boot_time())}")
        self.l_act.set_label(f"{ctx / 1000:.1f}k ctx/s · {irq / 1000:.1f}k irq/s")

        rows = self.procs.top("cpu", 10)
        self.table.update([([str(r["pid"]), r["name"], r["user"], str(r["threads"]),
                             fmt_bytes_short(r["rss"]), f"{r['cpu']:.1f}"],
                            2 if r["cpu"] >= 50 else 1 if r["cpu"] >= 15 else 0)
                           for r in rows], heat_col=5)
