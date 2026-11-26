//! Formatting helpers and /proc-based process sampling shared by the panels
//! (port of scripts/flyout/data.py).

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

/// `fmt_bytes(n, digits)`: "512 B", "1.5 KiB", ... up to TiB.
pub fn fmt_bytes(n: f64, digits: usize) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut n = n;
    for (i, unit) in UNITS.iter().enumerate() {
        if n.abs() < 1024.0 || i == UNITS.len() - 1 {
            return if i == 0 { format!("{n:.0} {unit}") } else { format!("{n:.digits$} {unit}") };
        }
        n /= 1024.0;
    }
    unreachable!()
}

/// `fmt_bytes_short(n)`: "512B", "1.5K", "150M" (one decimal only below 100).
pub fn fmt_bytes_short(n: f64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut n = n;
    for (i, unit) in UNITS.iter().enumerate() {
        if n.abs() < 1024.0 || i == UNITS.len() - 1 {
            return if n >= 100.0 || i == 0 { format!("{n:.0}{unit}") } else { format!("{n:.1}{unit}") };
        }
        n /= 1024.0;
    }
    unreachable!()
}

/// bytes/s -> "x Kbps" / "x Mbps" (bits, as network speeds are quoted).
pub fn fmt_bits(bytes_per_s: f64) -> String {
    let bps = bytes_per_s * 8.0;
    for (unit, div) in [("Gbps", 1e9), ("Mbps", 1e6), ("Kbps", 1e3)] {
        if bps >= div {
            return format!("{:.1} {unit}", bps / div);
        }
    }
    format!("{bps:.0} bps")
}

/// Seconds -> "3h 12m" or "2d 3h 12m".
pub fn fmt_uptime(seconds: f64) -> String {
    let s = seconds as i64;
    let (d, s) = (s.div_euclid(86400), s.rem_euclid(86400));
    let (h, s) = (s / 3600, s % 3600);
    let m = s / 60;
    if d != 0 { format!("{d}d {h}h {m}m") } else { format!("{h}h {m}m") }
}

/// File contents, trimmed; `default` when it cannot be read.
pub fn read(path: &str, default: &str) -> String {
    match fs::read_to_string(path) {
        Ok(s) => s.trim().to_string(),
        Err(_) => default.to_string(),
    }
}

/// The fields the panels use from one `/proc/<pid>/stat` line.
#[derive(Debug, Clone, PartialEq)]
pub struct Stat {
    pub name: String,
    /// utime + stime, in clock ticks.
    pub ticks: u64,
    pub threads: u64,
    pub rss_pages: u64,
}

/// Parse `/proc/<pid>/stat`. The name sits between the first '(' and the
/// LAST ')', since it may itself contain spaces and parentheses.
pub fn parse_stat(raw: &[u8]) -> Option<Stat> {
    let l = raw.iter().position(|&c| c == b'(')?;
    let r = raw.iter().rposition(|&c| c == b')')?;
    if r < l {
        return None;
    }
    let name = String::from_utf8_lossy(&raw[l + 1..r]).into_owned();
    let rest = raw.get(r + 2..)?;
    let mut fields = rest.split(|c| c.is_ascii_whitespace()).filter(|f| !f.is_empty());
    let num = |f: Option<&[u8]>| -> Option<u64> { std::str::from_utf8(f?).ok()?.parse().ok() };
    // indices relative to the field after ')': utime 11, stime 12, threads 17, rss 21
    let utime = num(fields.nth(11))?;
    let stime = num(fields.next())?;
    let threads = num(fields.nth(4))?;
    let rss_pages = num(fields.nth(3))?;
    Some(Stat { name, ticks: utime + stime, threads, rss_pages })
}

/// One process row. `user` stays empty until the row is decorated.
#[derive(Debug, Clone)]
pub struct ProcRow {
    pub pid: i32,
    pub name: String,
    pub cpu: f64,
    pub threads: u64,
    pub rss: u64,
    pub user: String,
}

/// Process sampler reading /proc directly: one /proc/<pid>/stat read per
/// process. User and full name are only resolved for the rows actually shown.
/// CPU% is relative to the previous call.
pub struct Procs {
    ncpu: f64,
    clk: f64,
    page: u64,
    uid: u32,
    prev: HashMap<i32, u64>,
    prev_t: Instant,
    prev_io: HashMap<i32, u64>,
    prev_io_t: Instant,
    users: HashMap<Option<u32>, String>,
}

impl Default for Procs {
    fn default() -> Self {
        Self::new()
    }
}

impl Procs {
    pub fn new() -> Self {
        let mut p = Procs {
            ncpu: cpu_count() as f64,
            clk: sysconf(libc::_SC_CLK_TCK, 100) as f64,
            page: sysconf(libc::_SC_PAGESIZE, 4096) as u64,
            // SAFETY: getuid never fails.
            uid: unsafe { libc::getuid() },
            prev: HashMap::new(),
            prev_t: Instant::now(),
            prev_io: HashMap::new(),
            prev_io_t: Instant::now(),
            users: HashMap::new(),
        };
        p.snapshot(); // prime cpu deltas
        p
    }

    fn pids() -> impl Iterator<Item = i32> {
        fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()))
    }

    /// Every process (no user lookup), in /proc order.
    pub fn snapshot(&mut self) -> Vec<ProcRow> {
        let now = Instant::now();
        let dt = now.duration_since(self.prev_t).as_secs_f64().max(1e-3);
        let mut rows = Vec::with_capacity(512);
        let mut ticks = HashMap::with_capacity(self.prev.len().max(512));
        let mut path = String::with_capacity(24);
        let mut buf = Vec::with_capacity(512);
        for pid in Self::pids() {
            use std::fmt::Write as _;
            use std::io::Read as _;
            path.clear();
            let _ = write!(path, "/proc/{pid}/stat");
            buf.clear();
            match fs::File::open(&path).and_then(|mut f| f.read_to_end(&mut buf)) {
                Ok(_) => {}
                Err(_) => continue,
            }
            let Some(st) = parse_stat(&buf) else { continue };
            ticks.insert(pid, st.ticks);
            let cpu = match self.prev.get(&pid) {
                Some(&prev) => {
                    (st.ticks as f64 - prev as f64) / self.clk / dt / self.ncpu * 100.0
                }
                None => 0.0,
            };
            rows.push(ProcRow {
                pid,
                name: st.name,
                cpu: cpu.max(0.0),
                threads: st.threads,
                rss: st.rss_pages * self.page,
                user: String::new(),
            });
        }
        self.prev = ticks;
        self.prev_t = now;
        rows
    }

    /// The `n` largest rows by `key`, decorated with user and full name.
    /// Ties keep /proc order, like Python's stable `sorted(reverse=True)`.
    pub fn top(&mut self, n: usize, key: impl Fn(&ProcRow) -> f64) -> Vec<ProcRow> {
        let mut rows = self.snapshot();
        rows.sort_by(|a, b| key(b).partial_cmp(&key(a)).unwrap_or(std::cmp::Ordering::Equal));
        rows.truncate(n);
        for r in rows.iter_mut() {
            self.decorate(r);
        }
        rows
    }

    pub fn decorate(&mut self, r: &mut ProcRow) {
        let uid = fs::metadata(format!("/proc/{}", r.pid)).ok().map(|m| m.uid());
        let user = self
            .users
            .entry(uid)
            .or_insert_with(|| uid.and_then(user_name).map(|n| n.chars().take(10).collect()).unwrap_or_else(|| "?".into()));
        r.user = user.clone();
        if r.name.chars().count() >= 15 {
            // comm is cut at 15 chars: use argv[0]
            let cmd = read(&format!("/proc/{}/cmdline", r.pid), "");
            let arg0 = cmd.split('\0').next().unwrap_or("");
            let base = arg0.rsplit('/').next().unwrap_or("");
            if base.starts_with(r.name.as_str()) {
                r.name = base.to_string();
            }
        }
    }

    /// Busiest processes by disk I/O, as (row, bytes/s). Only our own
    /// processes: /proc/<pid>/io of other users is not readable without root.
    pub fn io_top(&mut self, n: usize) -> Vec<(ProcRow, f64)> {
        let now = Instant::now();
        let dt = now.duration_since(self.prev_io_t).as_secs_f64().max(1e-3);
        let mut cur = HashMap::new();
        let mut out: Vec<(i32, f64)> = Vec::new();
        for pid in Self::pids() {
            match fs::metadata(format!("/proc/{pid}")) {
                Ok(m) if m.uid() == self.uid => {}
                _ => continue,
            }
            let Ok(text) = fs::read_to_string(format!("/proc/{pid}/io")) else { continue };
            let mut total = 0u64;
            let mut ok = true;
            for line in text.lines() {
                let Some((k, v)) = line.split_once(": ") else {
                    ok = false;
                    break;
                };
                if k == "read_bytes" || k == "write_bytes" {
                    match v.trim().parse::<u64>() {
                        Ok(x) => total += x,
                        Err(_) => ok = false,
                    }
                }
            }
            if !ok {
                continue;
            }
            cur.insert(pid, total);
            if let Some(&prev) = self.prev_io.get(&pid) {
                out.push((pid, total.saturating_sub(prev) as f64 / dt));
            }
        }
        self.prev_io = cur;
        self.prev_io_t = now;
        out.retain(|x| x.1 > 0.0);
        out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        out.truncate(n);
        out.into_iter()
            .map(|(pid, rate)| {
                let mut r = ProcRow {
                    pid,
                    name: read(&format!("/proc/{pid}/comm"), "?"),
                    cpu: 0.0,
                    threads: 0,
                    rss: 0,
                    user: String::new(),
                };
                self.decorate(&mut r);
                (r, rate)
            })
            .collect()
    }
}

fn sysconf(name: libc::c_int, default: i64) -> i64 {
    // SAFETY: sysconf has no memory-safety preconditions.
    let v = unsafe { libc::sysconf(name) };
    if v > 0 { v as i64 } else { default }
}

/// Online logical CPUs (what psutil.cpu_count() / os.cpu_count() report).
pub fn cpu_count() -> usize {
    sysconf(libc::_SC_NPROCESSORS_ONLN, 1) as usize
}

fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; 1024];
    // SAFETY: zeroed passwd is a valid out-parameter for getpwuid_r.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: all pointers are valid for the duration of the call.
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() || pwd.pw_name.is_null() {
        return None;
    }
    // SAFETY: pw_name points into `buf` and is NUL-terminated.
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) };
    Some(name.to_string_lossy().into_owned())
}

pub fn cpu_model() -> String {
    for line in read("/proc/cpuinfo", "").lines() {
        if line.starts_with("model name")
            && let Some((_, v)) = line.split_once(':')
        {
            return v.trim().to_string();
        }
    }
    "CPU".into()
}

pub fn load_avg() -> (f64, f64, f64) {
    let s = read("/proc/loadavg", "");
    let mut it = s.split_whitespace().map(|x| x.parse::<f64>().unwrap_or(0.0));
    (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0), it.next().unwrap_or(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_bytes_matches_python() {
        let cases: &[(f64, &str, &str)] = &[
            (0.0, "0 B", "0 B"),
            (2.5, "2 B", "2 B"),
            (3.5, "4 B", "4 B"),
            (1023.0, "1023 B", "1023 B"),
            (1024.0, "1.0 KiB", "1.00 KiB"),
            (1536.0, "1.5 KiB", "1.50 KiB"),
            (5505024.0, "5.2 MiB", "5.25 MiB"),
            (1127428915.2, "1.1 GiB", "1.05 GiB"),
            (3298534883328.0, "3.0 TiB", "3.00 TiB"),
            (5497558138880000.0, "5000.0 TiB", "5000.00 TiB"),
            (-2048.0, "-2.0 KiB", "-2.00 KiB"),
        ];
        for &(n, one, two) in cases {
            assert_eq!(fmt_bytes(n, 1), one, "fmt_bytes({n}, 1)");
            assert_eq!(fmt_bytes(n, 2), two, "fmt_bytes({n}, 2)");
        }
    }

    #[test]
    fn fmt_bytes_short_matches_python() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0B"),
            (512.0, "512B"),
            (1023.0, "1023B"),
            (1024.0, "1.0K"),
            (1500.0, "1.5K"),
            (102400.0, "100K"),
            (104815656.96, "100.0M"),
            (157286400.0, "150M"),
            (2684354560.0, "2.5G"),
            (2199023255552.0, "2.0T"),
        ];
        for &(n, want) in cases {
            assert_eq!(fmt_bytes_short(n), want, "fmt_bytes_short({n})");
        }
    }

    #[test]
    fn fmt_bits_matches_python() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0 bps"),
            (10.0, "80 bps"),
            (124.9, "999 bps"),
            (125.0, "1.0 Kbps"),
            (1250.0, "10.0 Kbps"),
            (125000.0, "1.0 Mbps"),
            (1.5e6, "12.0 Mbps"),
            (125e6, "1.0 Gbps"),
            (2e9, "16.0 Gbps"),
        ];
        for &(n, want) in cases {
            assert_eq!(fmt_bits(n), want, "fmt_bits({n})");
        }
    }

    #[test]
    fn fmt_uptime_matches_python() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0h 0m"),
            (59.0, "0h 0m"),
            (3600.0, "1h 0m"),
            (3661.9, "1h 1m"),
            (86399.0, "23h 59m"),
            (86400.0, "1d 0h 0m"),
            (90061.0, "1d 1h 1m"),
            (1000000.0, "11d 13h 46m"),
        ];
        for &(n, want) in cases {
            assert_eq!(fmt_uptime(n), want, "fmt_uptime({n})");
        }
    }

    // Field layout after ") ": state ppid pgrp session tty tpgid flags minflt
    // cminflt majflt cmajflt utime(11) stime(12) cutime cstime priority nice
    // num_threads(17) itrealvalue starttime vsize rss(21) ...
    fn stat_line(name: &str) -> Vec<u8> {
        format!(
            "4242 ({name}) S 1 4242 4242 0 -1 4194560 100 0 0 0 \
             250 75 0 0 20 0 9 0 123456 98765432 4321 18446744073709551615 0 0 0 0 0 0 0 0 0\n"
        )
        .into_bytes()
    }

    #[test]
    fn parse_stat_plain_name() {
        let st = parse_stat(&stat_line("firefox")).unwrap();
        assert_eq!(
            st,
            Stat { name: "firefox".into(), ticks: 325, threads: 9, rss_pages: 4321 }
        );
    }

    #[test]
    fn parse_stat_name_with_spaces_and_parens() {
        let st = parse_stat(&stat_line("Web Content) (x")).unwrap();
        assert_eq!(st.name, "Web Content) (x");
        assert_eq!((st.ticks, st.threads, st.rss_pages), (325, 9, 4321));
    }

    #[test]
    fn parse_stat_rejects_garbage() {
        assert_eq!(parse_stat(b""), None);
        assert_eq!(parse_stat(b"12 (x) S 1 2"), None);
    }
}
