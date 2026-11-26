//! CPU flyout: total + per-core usage and frequency, activity counters, top
//! processes by CPU (port of scripts/flyout/panel_cpu.py). The psutil calls
//! are replaced by direct reads of /proc/stat, /proc/cpuinfo and cpufreq,
//! using the same formulas psutil uses.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gtk::prelude::*;

use crate::base::{Ctx, Panel, Spec};
use crate::data::{Procs, cpu_count, cpu_model, fmt_bytes_short, fmt_uptime, load_avg, read};
use crate::widgets::{Col, Graph, GraphOpts, MeterRow, Ramp, TBox, Table, label};

pub const SPEC: Spec = Spec {
    name: "cpu",
    width: Some(720),
    refresh_ms: 1000,
    first_tick_ms: 250, // CPU% needs two samples
    ..Spec::DEFAULT
};

/// psutil scputimes on Linux: user nice system idle iowait irq softirq steal guest guest_nice.
pub type CpuTimes = [u64; 10];

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ProcStat {
    /// Per-CPU times (the aggregate "cpu" line is skipped).
    pub cpus: Vec<CpuTimes>,
    pub ctxt: u64,
    /// Total interrupts (first number of the "intr" line).
    pub intr: u64,
    pub btime: u64,
}

pub fn parse_proc_stat(text: &str) -> ProcStat {
    let mut st = ProcStat::default();
    for line in text.lines() {
        let mut it = line.split_ascii_whitespace();
        let Some(key) = it.next() else { continue };
        let first = |it: &mut std::str::SplitAsciiWhitespace| it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        if key.starts_with("cpu") && key.len() > 3 {
            let mut t = [0u64; 10];
            for (slot, v) in t.iter_mut().zip(it) {
                *slot = v.parse().unwrap_or(0);
            }
            st.cpus.push(t);
        } else if key == "ctxt" {
            st.ctxt = first(&mut it);
        } else if key == "intr" {
            st.intr = first(&mut it);
        } else if key == "btime" {
            st.btime = first(&mut it);
        }
    }
    st
}

/// psutil.cpu_percent for one CPU between two samples, rounded to 0.1.
pub fn busy_percent(prev: &CpuTimes, cur: &CpuTimes) -> f64 {
    let d: Vec<f64> = prev.iter().zip(cur).map(|(a, b)| b.saturating_sub(*a) as f64).collect();
    // guest times are already accounted in user/nice
    let total = d.iter().sum::<f64>() - d[8] - d[9];
    let busy = total - d[3] - d[4];
    if total <= 0.0 {
        return 0.0;
    }
    (busy / total * 100.0 * 10.0).round_ties_even() / 10.0
}

/// cpufreq directories in CPU order, as psutil.cpu_freq finds them.
fn freq_paths() -> Vec<String> {
    let list = |dir: &str, prefix: &str, suffix: &str| -> Vec<(u32, String)> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let n: u32 = name.strip_prefix(prefix)?.parse().ok()?;
                let path = format!("{dir}/{name}{suffix}");
                std::path::Path::new(&path).exists().then_some((n, path))
            })
            .collect()
    };
    let mut paths = list("/sys/devices/system/cpu/cpufreq", "policy", "");
    if paths.is_empty() {
        paths = list("/sys/devices/system/cpu", "cpu", "/cpufreq");
    }
    paths.sort();
    paths.into_iter().map(|(_, p)| p).collect()
}

/// Current MHz per CPU: /proc/cpuinfo when it lists one value per cpufreq
/// policy, else scaling_cur_freq (psutil.cpu_freq(percpu=True) semantics).
fn cpu_freqs_mhz(paths: &[String]) -> Vec<f64> {
    let info: Vec<f64> = read("/proc/cpuinfo", "")
        .lines()
        .filter(|l| l.to_ascii_lowercase().starts_with("cpu mhz"))
        .filter_map(|l| l.split_once(':').and_then(|(_, v)| v.trim().parse().ok()))
        .collect();
    if !paths.is_empty() && info.len() == paths.len() {
        return info;
    }
    paths
        .iter()
        .map(|p| {
            let khz = read(&format!("{p}/scaling_cur_freq"), "");
            let khz = if khz.is_empty() { read(&format!("{p}/cpuinfo_cur_freq"), "0") } else { khz };
            khz.parse::<f64>().unwrap_or(0.0) / 1000.0
        })
        .collect()
}

struct CpuPanel {
    ncpu: usize,
    procs: Procs,
    prev: ProcStat,
    prev_t: Instant,
    freq_paths: Vec<String>,
    total: gtk::Label,
    l_freq: gtk::Label,
    l_load: gtk::Label,
    l_act: gtk::Label,
    graph: Graph,
    cores: Vec<MeterRow>,
    table: Table,
}

pub fn build(ctx: &Ctx) -> Rc<RefCell<dyn Panel>> {
    let ncpu = cpu_count();
    let procs = Procs::new();
    let prev = parse_proc_stat(&read("/proc/stat", ""));
    let prev_t = Instant::now();

    let top = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 26);
    let total = label("0%", &["big"], 0.0);
    let meta = gtk::Box::new(gtk::Orientation::Vertical, 1);
    let [l_freq, l_load, l_act] = [(); 3].map(|_| label("", &["dim", "small"], 0.0));
    for l in [&l_freq, &l_load, &l_act] {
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
    let per_col = ncpu.div_ceil(2).max(1);
    let cores: Vec<MeterRow> = (0..ncpu)
        .map(|i| {
            let row = MeterRow::new(&format!("C{i}"), 3, 10, Ramp::Heat, "cell");
            grid.attach(&row.root, (i / per_col) as i32, (i % per_col) as i32, 1, 1);
            row
        })
        .collect();
    top.append(&head);
    top.append(&graph.area);
    top.append(&grid);

    let model = cpu_model().replace("AMD ", "").replace(" Processor", "");
    let cpu_box = TBox::new("cpu", &top, &model);
    let table = Table::new(
        &[
            Col("PID", 7, 1.0, false),
            Col("Programa", 17, 0.0, true),
            Col("Usuario", 10, 0.0, false),
            Col("Hilos", 5, 1.0, false),
            Col("MEM", 6, 1.0, false),
            Col("CPU%", 6, 1.0, false),
        ],
        10,
    );
    ctx.inner.append(&cpu_box.root);
    ctx.inner.append(&TBox::new("procesos", &table.root, "ordenados por CPU").root);

    Rc::new(RefCell::new(CpuPanel {
        ncpu,
        procs,
        prev,
        prev_t,
        freq_paths: freq_paths(),
        total,
        l_freq,
        l_load,
        l_act,
        graph,
        cores,
        table,
    }))
}

impl Panel for CpuPanel {
    fn tick(&mut self) {
        let now = Instant::now();
        let st = parse_proc_stat(&read("/proc/stat", ""));
        let per: Vec<f64> = self.prev.cpus.iter().zip(&st.cpus).map(|(a, b)| busy_percent(a, b)).collect();
        let total = if per.is_empty() { 0.0 } else { per.iter().sum::<f64>() / per.len() as f64 };
        let freq = cpu_freqs_mhz(&self.freq_paths);
        self.total.set_label(&format!("{total:.0}%"));
        self.graph.push(&[total]);
        for (i, row) in self.cores.iter().enumerate() {
            let ghz = match freq.get(i) {
                Some(mhz) => format!("{:.1}G", mhz / 1000.0),
                None => "  - ".to_string(),
            };
            let p = per.get(i).copied().unwrap_or(0.0);
            row.set(p / 100.0, &format!("{p:3.0}% {ghz}"));
        }

        let dt = now.duration_since(self.prev_t).as_secs_f64().max(1e-3);
        let ctx = st.ctxt.saturating_sub(self.prev.ctxt) as f64 / dt;
        let irq = st.intr.saturating_sub(self.prev.intr) as f64 / dt;
        let avg = if freq.is_empty() { 0.0 } else { freq.iter().sum::<f64>() / freq.len() as f64 / 1000.0 };
        let (l1, l5, l15) = load_avg();
        let unix_now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        self.l_freq.set_label(&format!("frecuencia media {avg:.2} GHz · {} hilos", self.ncpu));
        self.l_load.set_label(&format!(
            "load {l1:.2} {l5:.2} {l15:.2} · up {}",
            fmt_uptime(unix_now - st.btime as f64)
        ));
        self.l_act.set_label(&format!("{:.1}k ctx/s · {:.1}k irq/s", ctx / 1000.0, irq / 1000.0));
        self.prev = st;
        self.prev_t = now;

        let rows: Vec<(Vec<String>, u8)> = self
            .procs
            .top(10, |r| r.cpu)
            .into_iter()
            .map(|r| {
                let level = if r.cpu >= 50.0 { 2 } else if r.cpu >= 15.0 { 1 } else { 0 };
                (
                    vec![
                        r.pid.to_string(),
                        r.name,
                        r.user,
                        r.threads.to_string(),
                        fmt_bytes_short(r.rss as f64),
                        format!("{:.1}", r.cpu),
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

    const STAT: &str = "cpu  100 0 50 1000 10 0 5 0 0 0\n\
        cpu0 60 0 30 500 5 0 3 0 0 0\n\
        cpu1 40 0 20 500 5 0 2 0 7 1\n\
        intr 123456 1 2 3\n\
        ctxt 98765\n\
        btime 1700000000\n\
        processes 42\n";

    #[test]
    fn parses_proc_stat() {
        let st = parse_proc_stat(STAT);
        assert_eq!(st.cpus.len(), 2);
        assert_eq!(st.cpus[1], [40, 0, 20, 500, 5, 0, 2, 0, 7, 1]);
        assert_eq!((st.intr, st.ctxt, st.btime), (123456, 98765, 1700000000));
    }

    #[test]
    fn busy_percent_matches_psutil() {
        // deltas: user 30 sys 10 idle 50 iowait 10 guest 5 (in user) -> total 100, busy 40
        let a = [100, 0, 50, 1000, 10, 0, 0, 0, 20, 0];
        let b = [130, 0, 60, 1050, 20, 0, 0, 0, 25, 0];
        assert_eq!(busy_percent(&a, &b), 40.0);
        assert_eq!(busy_percent(&a, &a), 0.0);
        // decreasing counters are clamped to zero, like psutil
        let c = [90, 0, 60, 1050, 20, 0, 0, 0, 20, 0];
        assert_eq!(busy_percent(&a, &c), 14.3); // 10 / 70
    }
}
