"""flyout.data — formatting helpers and process sampling shared by the panels."""
import os
import pwd
import time


def fmt_bytes(n, digits=1):
    n = float(n)
    for unit in ("B", "KiB", "MiB", "GiB", "TiB"):
        if abs(n) < 1024 or unit == "TiB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.{digits}f} {unit}"
        n /= 1024


def fmt_bytes_short(n):
    n = float(n)
    for unit in ("B", "K", "M", "G", "T"):
        if abs(n) < 1024 or unit == "T":
            return f"{n:.0f}{unit}" if n >= 100 or unit == "B" else f"{n:.1f}{unit}"
        n /= 1024


def fmt_bits(bytes_per_s):
    """bytes/s -> 'x Kbps' / 'x Mbps' (bits, as network speeds are quoted)."""
    bps = bytes_per_s * 8
    for unit, div in (("Gbps", 1e9), ("Mbps", 1e6), ("Kbps", 1e3)):
        if bps >= div:
            return f"{bps / div:.1f} {unit}"
    return f"{bps:.0f} bps"


def fmt_uptime(seconds):
    s = int(seconds)
    d, s = divmod(s, 86400)
    h, s = divmod(s, 3600)
    m = s // 60
    return f"{d}d {h}h {m}m" if d else f"{h}h {m}m"


def read(path, default=""):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return default


class Procs:
    """Process sampler reading /proc directly: one /proc/<pid>/stat read per process
    (~10x cheaper than psutil.process_iter). User and full name are only resolved
    for the rows actually shown. CPU% is relative to the previous call."""

    def __init__(self):
        self.ncpu = os.cpu_count() or 1
        self.clk = os.sysconf("SC_CLK_TCK")
        self.page = os.sysconf("SC_PAGE_SIZE")
        self.uid = os.getuid()
        self.prev, self.prev_t = {}, time.monotonic()
        self.prev_io, self.prev_io_t = {}, time.monotonic()
        self._users = {}
        self.snapshot()          # prime cpu deltas

    @staticmethod
    def _pids():
        return (int(d) for d in os.listdir("/proc") if d.isdigit())

    def snapshot(self):
        """[{pid, name, cpu, rss, threads}] for every process (no user lookup)."""
        now = time.monotonic()
        dt = max(now - self.prev_t, 1e-3)
        rows, ticks = [], {}
        for pid in self._pids():
            try:
                with open(f"/proc/{pid}/stat", "rb") as f:
                    raw = f.read()
            except OSError:
                continue
            r = raw.rfind(b")")
            fields = raw[r + 2:].split()
            t = int(fields[11]) + int(fields[12])           # utime + stime
            ticks[pid] = t
            prev = self.prev.get(pid)
            cpu = (t - prev) / self.clk / dt / self.ncpu * 100 if prev is not None else 0.0
            rows.append({"pid": pid, "name": raw[raw.find(b"(") + 1:r].decode(errors="replace"),
                         "cpu": max(cpu, 0.0), "threads": int(fields[17]),
                         "rss": int(fields[21]) * self.page})
        self.prev, self.prev_t = ticks, now
        return rows

    def top(self, key, n):
        rows = sorted(self.snapshot(), key=lambda r: r[key], reverse=True)[:n]
        for r in rows:
            self._decorate(r)
        return rows

    def _decorate(self, r):
        pid = r["pid"]
        try:
            uid = os.stat(f"/proc/{pid}").st_uid
        except OSError:
            uid = None
        if uid not in self._users:
            try:
                self._users[uid] = pwd.getpwuid(uid).pw_name[:10]
            except (KeyError, TypeError):
                self._users[uid] = "?"
        r["user"] = self._users[uid]
        if len(r["name"]) >= 15:                            # comm is cut at 15 chars: use argv[0]
            arg0 = read(f"/proc/{pid}/cmdline").split("\0", 1)[0]
            base = os.path.basename(arg0)
            if base.startswith(r["name"]):
                r["name"] = base
        return r

    def io_top(self, n):
        """[(row, bytes/s)] busiest processes by disk I/O. Only our own processes:
        /proc/<pid>/io of other users is not readable without root."""
        now = time.monotonic()
        dt = max(now - self.prev_io_t, 1e-3)
        cur, out = {}, []
        for pid in self._pids():
            try:
                if os.stat(f"/proc/{pid}").st_uid != self.uid:
                    continue
                with open(f"/proc/{pid}/io") as f:
                    vals = dict(line.split(": ") for line in f.read().splitlines())
            except (OSError, ValueError):
                continue
            total = int(vals.get("read_bytes", 0)) + int(vals.get("write_bytes", 0))
            cur[pid] = total
            if pid in self.prev_io:
                out.append((pid, max(total - self.prev_io[pid], 0) / dt))
        self.prev_io, self.prev_io_t = cur, now
        out = sorted((x for x in out if x[1] > 0), key=lambda x: x[1], reverse=True)[:n]
        return [(self._decorate({"pid": pid, "name": read(f"/proc/{pid}/comm", "?")}), rate)
                for pid, rate in out]


def cpu_model():
    for line in read("/proc/cpuinfo").splitlines():
        if line.startswith("model name"):
            return line.split(":", 1)[1].strip()
    return "CPU"


def load_avg():
    try:
        return os.getloadavg()
    except OSError:
        return (0.0, 0.0, 0.0)
