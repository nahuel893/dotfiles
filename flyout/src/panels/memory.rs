//! RAM flyout: usage breakdown, swap, history graph, top processes by memory
//! (port of scripts/flyout/panel_mem.py). psutil.virtual_memory/swap_memory
//! are replaced by direct reads of /proc/meminfo and /proc/vmstat, using the
//! same formulas psutil uses.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gtk::prelude::*;

use crate::base::{Ctx, Panel, Spec};
use crate::data::{Procs, fmt_bytes, fmt_bytes_short, read};
use crate::widgets::{Col, Graph, GraphOpts, MeterRow, Ramp, TBox, Table, label};

pub const SPEC: Spec = Spec { name: "memory", width: Some(720), refresh_ms: 1000, ..Spec::DEFAULT };

/// The /proc/meminfo fields the panel shows, in bytes (psutil semantics).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MemInfo {
    pub total: u64,
    pub available: u64,
    pub free: u64,
    pub buffers: u64,
    /// Cached + SReclaimable, like psutil.
    pub cached: u64,
    pub shared: u64,
    pub active: u64,
    pub inactive: u64,
    pub slab: u64,
    pub dirty: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

/// psutil.usage_percent(.., round_=1); 0 when `total` is 0.
fn pct1(used: f64, total: f64) -> f64 {
    if total <= 0.0 {
        return 0.0;
    }
    (used / total * 100.0 * 10.0).round_ties_even() / 10.0
}

impl MemInfo {
    /// total - available (psutil `used`).
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }
    pub fn percent(&self) -> f64 {
        pct1(self.used() as f64, self.total as f64)
    }
    pub fn swap_used(&self) -> u64 {
        self.swap_total.saturating_sub(self.swap_free)
    }
    pub fn swap_percent(&self) -> f64 {
        pct1(self.swap_used() as f64, self.swap_total as f64)
    }
}

pub fn parse_meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    let (mut avail, mut cached, mut sreclaimable, mut shmem, mut memshared) = (None, 0, 0, None, 0);
    for line in text.lines() {
        let mut it = line.split_ascii_whitespace();
        let (Some(key), Some(val)) = (it.next(), it.next()) else { continue };
        let Ok(kb) = val.parse::<u64>() else { continue };
        let v = kb * 1024;
        match key {
            "MemTotal:" => m.total = v,
            "MemFree:" => m.free = v,
            "MemAvailable:" => avail = Some(v),
            "Buffers:" => m.buffers = v,
            "Cached:" => cached = v,
            "SReclaimable:" => sreclaimable = v,
            "Shmem:" => shmem = Some(v),
            "MemShared:" => memshared = v,
            "Active:" => m.active = v,
            "Inactive:" => m.inactive = v,
            "Slab:" => m.slab = v,
            "Dirty:" => m.dirty = v,
            "SwapTotal:" => m.swap_total = v,
            "SwapFree:" => m.swap_free = v,
            _ => {}
        }
    }
    m.cached = cached + sreclaimable;
    m.shared = shmem.unwrap_or(memshared);
    // psutil: MemAvailable, else (missing or 0) an estimate; above total -> free.
    // The estimate is psutil's own fallback, free + Cached (kernels < 3.14).
    let avail = match avail {
        Some(a) if a > 0 => a,
        _ => m.free + cached,
    };
    m.available = if avail > m.total { m.free } else { avail };
    m
}

/// Cumulative swap-in / swap-out in bytes from /proc/vmstat (pswpin/pswpout
/// count 4 KiB pages, as psutil assumes).
pub fn parse_vmstat_swap(text: &str) -> (u64, u64) {
    let (mut sin, mut sout) = (0, 0);
    for line in text.lines() {
        let mut it = line.split_ascii_whitespace();
        let (Some(key), Some(val)) = (it.next(), it.next()) else { continue };
        let v = val.parse::<u64>().unwrap_or(0) * 4 * 1024;
        match key {
            "pswpin" => sin = v,
            "pswpout" => sout = v,
            _ => {}
        }
    }
    (sin, sout)
}

/// Swap in/out rates in bytes/s between two vmstat samples.
pub fn swap_rates(prev: (u64, u64), cur: (u64, u64), dt: f64) -> (f64, f64) {
    let rate = |a: u64, b: u64| (b as f64 - a as f64) / dt;
    (rate(prev.0, cur.0), rate(prev.1, cur.1))
}

fn sample() -> (MemInfo, (u64, u64)) {
    (parse_meminfo(&read("/proc/meminfo", "")), parse_vmstat_swap(&read("/proc/vmstat", "")))
}

const COOL: Ramp = Ramp::Grad("primary", "secondary");

/// Meter rows, in grid order (column-major, 3 per column).
const ROWS: [(&str, Ramp); 6] = [
    ("Usada", Ramp::Heat),
    ("Disponible", COOL),
    ("Caché", COOL),
    ("Buffers", COOL),
    ("Libre", COOL),
    ("Swap", Ramp::Heat),
];

struct MemPanel {
    procs: Procs,
    prev_swap: (u64, u64),
    prev_t: Instant,
    total: gtk::Label,
    l_used: gtk::Label,
    l_swap: gtk::Label,
    l_det: gtk::Label,
    graph: Graph,
    rows: Vec<MeterRow>,
    table: Table,
}

pub fn build(ctx: &Ctx) -> Rc<RefCell<dyn Panel>> {
    let procs = Procs::new();
    let prev_swap = sample().1;
    let prev_t = Instant::now();

    let top = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 26);
    let total = label("0%", &["big"], 0.0);
    let meta = gtk::Box::new(gtk::Orientation::Vertical, 1);
    let [l_used, l_swap, l_det] = [(); 3].map(|_| label("", &["dim", "small"], 0.0));
    for l in [&l_used, &l_swap, &l_det] {
        meta.append(l);
    }
    head.append(&total);
    head.append(&meta);
    let graph = Graph::new(GraphOpts {
        samples: 168,
        rows: 8,
        fixed_max: Some(100.0),
        fmt: Some(Box::new(|v| format!("{v:.0}%"))),
        ..Default::default()
    });

    let grid = gtk::Grid::new();
    grid.set_column_spacing(24);
    grid.set_row_spacing(4);
    grid.set_column_homogeneous(true);
    let rows: Vec<MeterRow> = ROWS
        .iter()
        .enumerate()
        .map(|(i, &(name, colors))| {
            let row = MeterRow::new(name, 10, 16, colors, "cell");
            grid.attach(&row.root, (i / 3) as i32, (i % 3) as i32, 1, 1);
            row
        })
        .collect();
    top.append(&head);
    top.append(&graph.area);
    top.append(&grid);

    let table = Table::new(
        &[
            Col("PID", 7, 1.0, false),
            Col("Programa", 17, 0.0, true),
            Col("Usuario", 10, 0.0, false),
            Col("Hilos", 5, 1.0, false),
            Col("MEM", 7, 1.0, false),
            Col("%MEM", 6, 1.0, false),
        ],
        10,
    );
    ctx.inner.append(&TBox::new("mem", &top, "RAM + swap").root);
    ctx.inner.append(&TBox::new("procesos", &table.root, "ordenados por memoria").root);

    Rc::new(RefCell::new(MemPanel {
        procs,
        prev_swap,
        prev_t,
        total,
        l_used,
        l_swap,
        l_det,
        graph,
        rows,
        table,
    }))
}

impl Panel for MemPanel {
    fn tick(&mut self) {
        let (vm, swap) = sample();
        let now = Instant::now();
        let dt = now.duration_since(self.prev_t).as_secs_f64().max(1e-3);
        let (sin, sout) = swap_rates(self.prev_swap, swap, dt);
        self.prev_swap = swap;
        self.prev_t = now;

        let (used, pct) = (vm.used(), vm.percent());
        self.total.set_label(&format!("{pct:.0}%"));
        self.graph.push(&[pct]);
        self.l_used.set_label(&format!("{} en uso de {}", fmt_bytes(used as f64, 1), fmt_bytes(vm.total as f64, 1)));
        self.l_swap.set_label(&format!(
            "swap {} / {} · in {}/s · out {}/s",
            fmt_bytes(vm.swap_used() as f64, 1),
            fmt_bytes(vm.swap_total as f64, 1),
            fmt_bytes_short(sin),
            fmt_bytes_short(sout)
        ));
        let s = |v: u64| fmt_bytes_short(v as f64);
        self.l_det.set_label(&format!(
            "activa {} · inactiva {} · shared {} · slab {} · dirty {}",
            s(vm.active),
            s(vm.inactive),
            s(vm.shared),
            s(vm.slab),
            s(vm.dirty)
        ));
        let t = vm.total.max(1) as f64;
        for (row, val) in self.rows.iter().zip([used, vm.available, vm.cached, vm.buffers, vm.free]) {
            let frac = val as f64 / t;
            row.set(frac, &format!("{} {:3.0}%", fmt_bytes(val as f64, 1), frac * 100.0));
        }
        let sp = vm.swap_percent();
        self.rows[5].set(sp / 100.0, &format!("{} {sp:3.0}%", fmt_bytes(vm.swap_used() as f64, 1)));

        let rows: Vec<(Vec<String>, u8)> = self
            .procs
            .top(10, |r| r.rss as f64)
            .into_iter()
            .map(|r| {
                let frac = r.rss as f64 / t;
                let level = if frac >= 0.15 { 2 } else if frac >= 0.05 { 1 } else { 0 };
                (
                    vec![
                        r.pid.to_string(),
                        r.name,
                        r.user,
                        r.threads.to_string(),
                        fmt_bytes_short(r.rss as f64),
                        format!("{:.1}", frac * 100.0),
                    ],
                    level,
                )
            })
            .collect();
        self.table.update(&rows, Some(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values come from psutil 7.2.2 run with PROCFS_PATH on this fixture.
    const MEMINFO: &str = "MemTotal:       16000000 kB\n\
        MemFree:         2000000 kB\n\
        MemAvailable:    5000000 kB\n\
        Buffers:          500000 kB\n\
        Cached:          4000000 kB\n\
        SwapCached:        10000 kB\n\
        Active:          6000000 kB\n\
        Inactive:        3000000 kB\n\
        SwapTotal:       8000000 kB\n\
        SwapFree:        6000000 kB\n\
        Dirty:              1234 kB\n\
        Shmem:            300000 kB\n\
        Slab:             700000 kB\n\
        SReclaimable:     400000 kB\n";

    #[test]
    fn parses_meminfo_like_psutil() {
        let m = parse_meminfo(MEMINFO);
        assert_eq!(
            m,
            MemInfo {
                total: 16384000000,
                available: 5120000000,
                free: 2048000000,
                buffers: 512000000,
                cached: 4505600000,
                shared: 307200000,
                active: 6144000000,
                inactive: 3072000000,
                slab: 716800000,
                dirty: 1234 * 1024,
                swap_total: 8192000000,
                swap_free: 6144000000,
            }
        );
        assert_eq!(m.used(), 11264000000);
        assert_eq!(m.percent(), 68.8);
        assert_eq!(m.swap_used(), 2048000000);
        assert_eq!(m.swap_percent(), 25.0);
    }

    #[test]
    fn meminfo_available_fallbacks() {
        // missing MemAvailable -> free + Cached; available > total -> free
        let m = parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nCached: 200 kB\n");
        assert_eq!(m.available, 300 * 1024);
        let m = parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 2000 kB\n");
        assert_eq!(m.available, 100 * 1024);
        // empty input: zero totals, no division by zero
        let m = parse_meminfo("");
        assert_eq!((m.percent(), m.swap_percent()), (0.0, 0.0));
    }

    #[test]
    fn parses_vmstat_swap_in_4k_pages() {
        let v = "nr_free_pages 500000\npswpin 1500\npswpout 2500\npgfault 99\n";
        assert_eq!(parse_vmstat_swap(v), (6144000, 10240000));
        assert_eq!(parse_vmstat_swap("nr_free_pages 1\n"), (0, 0));
    }

    #[test]
    fn swap_rate_math() {
        assert_eq!(swap_rates((6144000, 10240000), (6152192, 10240000), 0.5), (16384.0, 0.0));
        assert_eq!(swap_rates((0, 0), (4096, 8192), 2.0), (2048.0, 4096.0));
    }
}
