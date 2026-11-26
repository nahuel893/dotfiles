"""Disk flyout: per-volume usage, read/write throughput graph, per-disk activity, top I/O processes."""
import os
import re
import time

import psutil
from gi.repository import Gtk

from .base import Flyout
from .data import Procs, fmt_bytes, fmt_bytes_short, read
from .widgets import Graph, MeterRow, Table, TBox, label

SKIP_FS = {"tmpfs", "devtmpfs", "squashfs", "overlay", "proc", "sysfs", "efivarfs", "ramfs"}
PHYSICAL = re.compile(r"^(sd[a-z]+|nvme\d+n\d+|vd[a-z]+|mmcblk\d+)$")


def volumes():
    """One entry per block device (btrfs subvolumes share a device): shortest mountpoint wins."""
    best = {}
    for p in psutil.disk_partitions(all=False):
        if p.fstype in SKIP_FS or not p.device.startswith("/dev/") or "/loop" in p.device:
            continue
        if p.device not in best or len(p.mountpoint) < len(best[p.device].mountpoint):
            best[p.device] = p
    return sorted(best.values(), key=lambda p: p.mountpoint)


def disk_model(dev):
    return read(f"/sys/block/{dev}/device/model", dev)[:28]


class DiskPanel(Flyout):
    name = "disk"
    width = 720
    refresh_ms = 1000

    def build(self, inner):
        self.procs = Procs()
        self.prev_io, self.prev_t = psutil.disk_io_counters(perdisk=True), time.monotonic()

        vbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=7)
        self.vols = volumes()
        self.vrows = []
        for p in self.vols:
            row = MeterRow(p.mountpoint[:16], name_w=16, val_w=19)
            sub = label(f"{p.device.replace('/dev/', '')} · {p.fstype}", ("dim", "small"))
            sub.set_margin_start(2)
            vbox.append(row)
            vbox.append(sub)
            self.vrows.append((row, sub))
        inner.append(TBox("discos", vbox, f"{len(self.vols)} volúmenes"))

        io = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        head = Gtk.Box(spacing=30)
        self.l_read, self.l_write = label("", ("mid", "up")), label("", ("mid", "down"))
        head.append(self.l_read)
        head.append(self.l_write)
        self.graph = Graph(samples=168, rows=6, mirror=True, min_scale=1 << 20,
                           fmt=lambda v: fmt_bytes_short(v) + "/s",
                           colors=("secondary", "primary"), colors2=("tertiary", "error"))
        self.disks = [d for d in self.prev_io if PHYSICAL.match(d)]
        self.dtable = Table([("Disco", 9, 0), ("Modelo", 22, 0, True), ("Lectura", 11, 1),
                             ("Escritura", 11, 1), ("Activo", 7, 1)], max(len(self.disks), 1))
        for w in (head, self.graph, self.dtable):
            io.append(w)
        inner.append(TBox("i/o", io, "lectura ▲ / escritura ▼"))

        self.ptable = Table([("PID", 7, 1), ("Programa", 17, 0, True), ("Usuario", 10, 0),
                             ("I/O por segundo", 16, 1)], 6)
        inner.append(TBox("procesos", self.ptable, "por I/O · solo tus procesos"))

    def tick(self):
        for (row, sub), p in zip(self.vrows, self.vols):
            try:
                u = psutil.disk_usage(p.mountpoint)
            except OSError:
                continue
            row.set(u.percent / 100, f"{fmt_bytes(u.used)}/{fmt_bytes(u.total, 0)} {u.percent:3.0f}%")
            sub.set_label(f"{p.device.replace('/dev/', '')} · {p.fstype} · libre {fmt_bytes(u.free)}")

        now = time.monotonic()
        cur, dt = psutil.disk_io_counters(perdisk=True), max(now - self.prev_t, 1e-3)
        rd = wr = 0.0
        rows = []
        for d in self.disks:
            a, b = self.prev_io.get(d), cur.get(d)
            if not (a and b):
                continue
            r, w = (b.read_bytes - a.read_bytes) / dt, (b.write_bytes - a.write_bytes) / dt
            busy = min(100.0, (b.busy_time - a.busy_time) / (dt * 10)) if hasattr(b, "busy_time") else 0.0
            rd, wr = rd + r, wr + w
            rows.append(([d, disk_model(d), fmt_bytes_short(r) + "/s", fmt_bytes_short(w) + "/s",
                          f"{busy:.0f}%"], 2 if busy >= 80 else 1 if busy >= 40 else 0))
        self.prev_io, self.prev_t = cur, now
        self.l_read.set_label(f"▲ {fmt_bytes_short(rd)}/s lectura")
        self.l_write.set_label(f"▼ {fmt_bytes_short(wr)}/s escritura")
        self.graph.push(rd, wr)
        self.dtable.update(rows, heat_col=4)

        io = self.procs.io_top(6)
        self.ptable.update([([str(r["pid"]), r["name"], r["user"], fmt_bytes_short(rate) + "/s"],
                             2 if rate >= 50 << 20 else 1 if rate >= 5 << 20 else 0)
                            for r, rate in io], heat_col=3)
