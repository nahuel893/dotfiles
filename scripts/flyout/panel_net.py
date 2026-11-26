"""Network flyout: down/up throughput graph (kbps/Mbps), volumes and per-interface table."""
import socket
import time

import psutil
from gi.repository import Gtk

from .base import Flyout
from .data import fmt_bits, fmt_bytes, read
from .widgets import Graph, Table, TBox, label


def default_iface():
    for line in read("/proc/net/route").splitlines()[1:]:
        f = line.split()
        if len(f) > 2 and f[1] == "00000000":
            return f[0]
    return None


def ipv4(nic, addrs):
    for a in addrs.get(nic, []):
        if a.family == socket.AF_INET:
            return a.address
    return "-"


class NetPanel(Flyout):
    name = "network"
    width = 720
    refresh_ms = 1000

    def build(self, inner):
        self.prev, self.prev_t = psutil.net_io_counters(pernic=True), time.monotonic()
        self.base = {k: (v.bytes_recv, v.bytes_sent) for k, v in self.prev.items()}
        self.peak = [0.0, 0.0]
        self._pick_ifaces()
        self.sel = 0

        top = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        head = Gtk.Box(spacing=36)
        self.l_down, self.l_up = label("▼ 0 bps", ("big", "down")), label("▲ 0 bps", ("big", "up"))
        head.append(self.l_down)
        head.append(self.l_up)
        self.l_meta = label("", ("dim", "small"))
        self.l_vol = label("", ("dim", "small"))
        self.l_pkt = label("", ("dim", "small"))
        self.graph = Graph(samples=168, rows=7, mirror=True, min_scale=12500,
                           fmt=fmt_bits, colors=("primary", "secondary"),
                           colors2=("tertiary", "error"))
        for w in (head, self.graph, self.l_meta, self.l_vol, self.l_pkt):
            top.append(w)
        self.box = TBox("red", top, self.ifaces[self.sel])
        self.table = Table([("Interfaz", 14, 0), ("IPv4", 16, 0, True), ("Vel.", 8, 1),
                            ("▼ ahora", 11, 1), ("▲ ahora", 11, 1), ("▼ total", 10, 1),
                            ("▲ total", 10, 1)], 6)
        inner.append(self.box)
        inner.append(TBox("interfaces", self.table, "Tab cambia la interfaz del gráfico"))

    def _pick_ifaces(self):
        stats = psutil.net_if_stats()
        names = [n for n, s in stats.items() if n != "lo" and s.isup]
        first = default_iface()
        self.ifaces = sorted(names, key=lambda n: (n != first, n)) or ["lo"]

    def on_key(self, key):
        if key in ("Tab", "ISO_Left_Tab"):
            self.sel = (self.sel + 1) % len(self.ifaces)
            self.box.set_sub(self.ifaces[self.sel])
            self.graph.push(0, 0)
            self.peak = [0.0, 0.0]
            return True
        return False

    def tick(self):
        now = time.monotonic()
        cur, dt = psutil.net_io_counters(pernic=True), max(now - self.prev_t, 1e-3)
        addrs, stats = psutil.net_if_addrs(), psutil.net_if_stats()
        rates, rows = {}, []
        for n in self.ifaces:
            a, b = self.prev.get(n), cur.get(n)
            if a and b:
                rates[n] = ((b.bytes_recv - a.bytes_recv) / dt, (b.bytes_sent - a.bytes_sent) / dt)
        for n in self.ifaces[:6]:
            c, r = cur.get(n), rates.get(n, (0, 0))
            if not c:
                continue
            mark = "▸ " if n == self.ifaces[self.sel] else "  "
            speed = stats[n].speed if n in stats and stats[n].speed > 0 else 0
            rows.append(([mark + n, ipv4(n, addrs), f"{speed} Mb" if speed else "-",
                          fmt_bits(r[0]), fmt_bits(r[1]),
                          fmt_bytes(c.bytes_recv, 1), fmt_bytes(c.bytes_sent, 1)], 0))
        self.table.update(rows)

        n = self.ifaces[self.sel]
        d, u = rates.get(n, (0.0, 0.0))
        self.peak = [max(self.peak[0], d), max(self.peak[1], u)]
        self.prev, self.prev_t = cur, now
        self.l_down.set_label(f"▼ {fmt_bits(d)}")
        self.l_up.set_label(f"▲ {fmt_bits(u)}")
        self.graph.push(d, u)
        c, st = cur.get(n), stats.get(n)
        b0 = self.base.get(n, (0, 0))
        if c:
            self.l_meta.set_label(f"{n} · {ipv4(n, addrs)} · MTU {st.mtu if st else '-'} · "
                                  f"pico ▼ {fmt_bits(self.peak[0])} ▲ {fmt_bits(self.peak[1])}")
            self.l_vol.set_label(f"desde el arranque ▼ {fmt_bytes(c.bytes_recv)} ▲ {fmt_bytes(c.bytes_sent)} · "
                                 f"esta sesión ▼ {fmt_bytes(c.bytes_recv - b0[0])} ▲ {fmt_bytes(c.bytes_sent - b0[1])}")
            self.l_pkt.set_label(f"paquetes ▼ {c.packets_recv:,} ▲ {c.packets_sent:,} · "
                                 f"errores {c.errin + c.errout} · descartados {c.dropin + c.dropout}")
