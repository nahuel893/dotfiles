//! Temperature flyout: CPU / GPU / NVMe temperatures with history and AMD GPU
//! stats from sysfs (port of scripts/flyout/panel_temp.py). psutil's
//! sensors_temperatures is replaced by the same hwmon walk; the sensor list,
//! labels and limits are read once at open, the values every tick.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;

use crate::base::{Ctx, Panel, Spec};
use crate::data::{fmt_bytes, read};
use crate::widgets::{Col, Graph, GraphOpts, MeterRow, Ramp, TBox, Table, label};

pub const SPEC: Spec = Spec { name: "temperature", width: Some(720), refresh_ms: 1000, ..Spec::DEFAULT };

/// Samples in each small graph.
const MINI: usize = 52;
const TABLE_ROWS: usize = 8;
/// (key, title, chip, sensor label) of the three headline temperatures.
const GROUPS: [(&str, &str, &str, &str); 3] =
    [("cpu", "CPU", "k10temp", "Tctl"), ("gpu", "GPU", "amdgpu", "edge"), ("nvme", "NVMe", "nvme", "Composite")];

/// One temperature sensor reading (psutil's shwtemp).
#[derive(Debug, Clone, PartialEq)]
pub struct Temp {
    pub label: String,
    pub current: f64,
    pub high: Option<f64>,
    pub critical: Option<f64>,
}

/// `temp*_*` file paths -> sorted, unique sensor bases ("…/temp1"), as psutil
/// does with `x.split('_')[0]`.
pub fn sensor_bases(paths: Vec<String>) -> Vec<String> {
    let mut bases: Vec<String> =
        paths.into_iter().map(|p| p.split('_').next().unwrap_or_default().to_string()).collect();
    bases.sort();
    bases.dedup();
    bases
}

/// A limit worth showing: some sensors report 0 or 0xFFFE (≈65262 °C).
pub fn sane_limit(v: Option<f64>) -> Option<f64> {
    v.filter(|&x| x != 0.0 && x < 150.0)
}

/// 2 within 5 °C of critical, 1 within 10 °C of high, else 0.
pub fn heat_level(t: &Temp) -> u8 {
    match (sane_limit(t.critical), sane_limit(t.high)) {
        (Some(cr), _) if t.current >= cr - 5.0 => 2,
        (_, Some(hi)) if t.current >= hi - 10.0 => 1,
        _ => 0,
    }
}

/// (chip, sensor) pairs -> chips in order of first appearance.
pub fn group_by_chip(pairs: Vec<(String, Temp)>) -> Vec<(String, Vec<Temp>)> {
    let mut out: Vec<(String, Vec<Temp>)> = Vec::new();
    for (chip, t) in pairs {
        match out.iter_mut().find(|(c, _)| *c == chip) {
            Some((_, v)) => v.push(t),
            None => out.push((chip, vec![t])),
        }
    }
    out
}

/// POSIX shell word splitting (Python's shlex.split); None on an unclosed quote
/// or a trailing backslash.
pub fn shlex_split(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => {
                if in_token {
                    out.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            '\'' => {
                in_token = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        ch => cur.push(ch),
                    }
                }
            }
            '"' => {
                in_token = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => {
                            let n = chars.next()?;
                            if n != '"' && n != '\\' {
                                cur.push('\\');
                            }
                            cur.push(n);
                        }
                        ch => cur.push(ch),
                    }
                }
            }
            '\\' => {
                in_token = true;
                cur.push(chars.next()?);
            }
            ch => {
                in_token = true;
                cur.push(ch);
            }
        }
    }
    if in_token {
        out.push(cur);
    }
    Some(out)
}

/// Python's `re.sub(r"\s*\[.*\]", "", s)` on one line.
fn strip_brackets(s: &str) -> String {
    match (s.find('['), s.rfind(']')) {
        (Some(i), Some(j)) if j > i => {
            let start = s[..i].trim_end().len();
            format!("{}{}", &s[..start], &s[j + 1..])
        }
        _ => s.to_string(),
    }
}

/// Codename from `lspci -s <slot> -mm` (e.g. "AMD Renoir"), or "".
pub fn lspci_name(out: &str) -> String {
    match shlex_split(out) {
        Some(parts) if parts.len() > 3 => format!("AMD {}", strip_brackets(&parts[3])),
        _ => String::new(),
    }
}

/// Codename of the GPU at `card` (a /sys/class/drm/cardN/device path), or ""
/// when lspci is unavailable.
fn gpu_name(card: &str) -> String {
    let Ok(real) = std::fs::canonicalize(card) else { return String::new() };
    let Some(slot) = real.file_name().and_then(|s| s.to_str()) else { return String::new() };
    match std::process::Command::new("lspci").args(["-s", slot, "-mm"]).output() {
        Ok(out) => lspci_name(&String::from_utf8_lossy(&out.stdout)),
        Err(_) => String::new(),
    }
}

fn list_dir(dir: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

/// First AMD card with a gpu_busy_percent: (device dir, its hwmon dir).
fn gpu_paths() -> Option<(String, Option<String>)> {
    let mut cards: Vec<String> = list_dir("/sys/class/drm")
        .into_iter()
        .filter(|n| n.len() == 5 && n.starts_with("card") && n.as_bytes()[4].is_ascii_digit())
        .collect();
    cards.sort();
    cards.into_iter().find_map(|c| {
        let card = format!("/sys/class/drm/{c}/device");
        if read(&format!("{card}/vendor"), "") != "0x1002" || read(&format!("{card}/gpu_busy_percent"), "").is_empty() {
            return None;
        }
        let hw = list_dir(&format!("{card}/hwmon"))
            .into_iter()
            .find(|n| n.starts_with("hwmon"))
            .map(|n| format!("{card}/hwmon/{n}"));
        Some((card, hw))
    })
}

/// `float(read(path)) / scale`, or `default` when unreadable.
fn num(path: &str, scale: f64, default: f64) -> f64 {
    read(path, "").parse::<f64>().map(|v| v / scale).unwrap_or(default)
}

/// millidegrees file -> °C
fn milli(path: &str) -> Option<f64> {
    read(path, "").parse::<f64>().ok().map(|v| v / 1000.0)
}

/// A sensor found at open: everything but the current value.
struct Sensor {
    chip: String,
    label: String,
    input: String,
    high: Option<f64>,
    critical: Option<f64>,
}

/// psutil.sensors_temperatures' discovery: hwmon `temp*` files, or the
/// thermal zones when there is no hwmon sensor at all.
fn find_sensors() -> Vec<Sensor> {
    let mut paths = Vec::new();
    for hw in list_dir("/sys/class/hwmon").into_iter().filter(|n| n.starts_with("hwmon")) {
        for dir in [format!("/sys/class/hwmon/{hw}"), format!("/sys/class/hwmon/{hw}/device")] {
            for f in list_dir(&dir) {
                if f.strip_prefix("temp").is_some_and(|rest| rest.contains('_')) {
                    paths.push(format!("{dir}/{f}"));
                }
            }
        }
    }
    let bases = sensor_bases(paths);
    if !bases.is_empty() {
        return bases
            .into_iter()
            .filter_map(|base| {
                let dir = &base[..base.rfind('/')?];
                let chip = std::fs::read_to_string(format!("{dir}/name")).ok()?.trim().to_string();
                Some(Sensor {
                    chip,
                    label: read(&format!("{base}_label"), ""),
                    high: milli(&format!("{base}_max")),
                    critical: milli(&format!("{base}_crit")),
                    input: format!("{base}_input"),
                })
            })
            .collect();
    }
    let mut zones: Vec<String> = list_dir("/sys/class/thermal")
        .into_iter()
        .filter(|n| n.starts_with("thermal_zone"))
        .map(|n| format!("/sys/class/thermal/{n}"))
        .collect();
    zones.sort();
    zones
        .into_iter()
        .filter_map(|zone| {
            let chip = std::fs::read_to_string(format!("{zone}/type")).ok()?.trim().to_string();
            let (mut high, mut critical) = (None, None);
            for trip in list_dir(&zone).into_iter().filter(|n| n.starts_with("trip_point")) {
                let Some(stem) = trip.rsplit_once('_').map(|(a, _)| a) else { continue };
                if !trip.ends_with("_type") {
                    continue;
                }
                match read(&format!("{zone}/{trip}"), "").as_str() {
                    "critical" => critical = milli(&format!("{zone}/{stem}_temp")),
                    "high" => high = milli(&format!("{zone}/{stem}_temp")),
                    _ => {}
                }
            }
            Some(Sensor { chip, label: String::new(), input: format!("{zone}/temp"), high, critical })
        })
        .collect()
}

/// Current readings grouped by chip (sensors that fail to read are skipped).
fn read_temps(sensors: &[Sensor]) -> Vec<(String, Vec<Temp>)> {
    let pairs = sensors
        .iter()
        .filter_map(|s| {
            let current = milli(&s.input)?;
            let t = Temp { label: s.label.clone(), current, high: s.high, critical: s.critical };
            Some((s.chip.clone(), t))
        })
        .collect();
    group_by_chip(pairs)
}

struct Gpu {
    card: String,
    hw: Option<String>,
    graph: Graph,
    usage: MeterRow,
    vram: MeterRow,
    gtt: MeterRow,
    meta: gtk::Label,
}

struct TempPanel {
    sensors: Vec<Sensor>,
    /// Per group: (min, max) seen since open.
    stats: [Option<(f64, f64)>; 3],
    cur: Vec<gtk::Label>,
    minmax: Vec<gtk::Label>,
    graphs: Vec<Graph>,
    gpu: Gpu,
    table: Table,
}

pub fn build(ctx: &Ctx) -> Rc<RefCell<dyn Panel>> {
    let gpu = gpu_paths();
    let grid = gtk::Grid::new();
    grid.set_column_spacing(22);
    grid.set_row_spacing(4);
    grid.set_column_homogeneous(true);
    let (mut cur, mut minmax, mut graphs) = (Vec::new(), Vec::new(), Vec::new());
    for (i, &(_key, title, _chip, _lbl)) in GROUPS.iter().enumerate() {
        let c = label("", &["mid"], 0.0);
        let mm = label("", &["dim", "small"], 0.0);
        let g = Graph::new(GraphOpts {
            samples: MINI,
            rows: 7,
            fixed_max: Some(100.0),
            fmt: Some(Box::new(|v| format!("{v:.0}°C"))),
            ..Default::default()
        });
        let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        col.append(&label(title, &["hdr"], 0.0));
        col.append(&c);
        col.append(&g.area);
        col.append(&mm);
        grid.attach(&col, i as i32, 0, 1, 1);
        cur.push(c);
        minmax.push(mm);
        graphs.push(g);
    }
    ctx.inner.append(&TBox::new("temperaturas", &grid, "°C").root);

    let gbox = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let ggraph = Graph::new(GraphOpts {
        samples: 168,
        rows: 6,
        fixed_max: Some(100.0),
        fmt: Some(Box::new(|v| format!("{v:.0}%"))),
        ..Default::default()
    });
    let usage = MeterRow::new("Uso", 6, 18, Ramp::Heat, "cell");
    let vram = MeterRow::new("VRAM", 6, 18, Ramp::Grad("primary", "secondary"), "cell");
    let gtt = MeterRow::new("GTT", 6, 18, Ramp::Grad("primary", "secondary"), "cell");
    let meta = label("", &["dim", "small"], 0.0);
    gbox.append(&ggraph.area);
    for w in [&usage.root, &vram.root, &gtt.root] {
        gbox.append(w);
    }
    gbox.append(&meta);
    let sub = match &gpu {
        Some((card, _)) => format!("AMD {}", read(&format!("{card}/device"), "")),
        None => "no detectada".to_string(),
    };
    let gpu_box = TBox::new("gpu", &gbox, &sub);
    ctx.inner.append(&gpu_box.root);
    if let Some((card, _)) = &gpu {
        name_gpu_later(card.clone(), gpu_box);
    }

    let table = Table::new(
        &[
            Col("Chip", 10, 0.0, false),
            Col("Sensor", 14, 0.0, true),
            Col("Actual", 9, 1.0, false),
            Col("Alta", 8, 1.0, false),
            Col("Crítica", 8, 1.0, false),
        ],
        TABLE_ROWS,
    );
    ctx.inner.append(&TBox::new("sensores", &table.root, "todos los hwmon").root);

    let (card, hw) = gpu.unzip();
    Rc::new(RefCell::new(TempPanel {
        sensors: find_sensors(),
        stats: [None; 3],
        cur,
        minmax,
        graphs,
        gpu: Gpu { card: card.unwrap_or_default(), hw: hw.flatten(), graph: ggraph, usage, vram, gtt, meta },
        table,
    }))
}

/// lspci costs ~30 ms: name the GPU once the card is on screen (150 ms, as in
/// Python), and run it off the main thread so the panel never stalls.
fn name_gpu_later(card: String, gpu_box: TBox) {
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(gpu_name(&card));
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        glib::timeout_add_local(Duration::from_millis(10), move || match rx.try_recv() {
            Ok(name) => {
                if !name.is_empty() {
                    gpu_box.set_sub(&name);
                }
                glib::ControlFlow::Break
            }
            Err(TryRecvError::Empty) if Instant::now() < deadline => glib::ControlFlow::Continue,
            Err(_) => glib::ControlFlow::Break,
        });
    });
}

impl Panel for TempPanel {
    fn tick(&mut self) {
        let temps = read_temps(&self.sensors);
        let rows: Vec<(Vec<String>, u8)> = temps
            .iter()
            .flat_map(|(chip, entries)| entries.iter().map(move |e| (chip, e)))
            .take(TABLE_ROWS)
            .map(|(chip, e)| {
                let limit = |v: Option<f64>| sane_limit(v).map_or("-".to_string(), |v| format!("{v:.0}°C"));
                let name = if e.label.is_empty() { "temp" } else { e.label.as_str() };
                let texts =
                    vec![chip.clone(), name.to_string(), format!("{:.0}°C", e.current), limit(e.high), limit(e.critical)];
                (texts, heat_level(e))
            })
            .collect();
        self.table.update(&rows, Some(2));

        for (i, &(_key, _title, chip, lbl)) in GROUPS.iter().enumerate() {
            let ent = temps.iter().find(|(c, _)| c == chip).and_then(|(_, es)| es.iter().find(|e| e.label == lbl));
            let Some(ent) = ent else {
                self.cur[i].set_label("sin datos");
                continue;
            };
            let v = ent.current;
            let (lo, hi) = self.stats[i].unwrap_or((v, v));
            let (lo, hi) = (lo.min(v), hi.max(v));
            self.stats[i] = Some((lo, hi));
            self.cur[i].set_label(&format!("{v:.0}°C"));
            self.graphs[i].push(&[v]);
            self.minmax[i].set_label(&format!("mín {lo:.0} · máx {hi:.0} °C"));
        }

        let g = &self.gpu;
        if g.card.is_empty() {
            return;
        }
        let card = &g.card;
        let busy = num(&format!("{card}/gpu_busy_percent"), 1.0, 0.0);
        let (vu, vt) = (num(&format!("{card}/mem_info_vram_used"), 1.0, 0.0), num(&format!("{card}/mem_info_vram_total"), 1.0, 1.0));
        let (gu, gt) = (num(&format!("{card}/mem_info_gtt_used"), 1.0, 0.0), num(&format!("{card}/mem_info_gtt_total"), 1.0, 1.0));
        g.graph.push(&[busy]);
        g.usage.set(busy / 100.0, &format!("{busy:3.0}%"));
        g.vram.set(vu / vt, &format!("{}/{}", fmt_bytes(vu, 1), fmt_bytes(vt, 0)));
        g.gtt.set(gu / gt, &format!("{}/{}", fmt_bytes(gu, 1), fmt_bytes(gt, 0)));
        let meta = match &g.hw {
            Some(hw) => format!(
                "{:.1} W · {:.0} MHz · {:.2} V",
                num(&format!("{hw}/power1_input"), 1e6, 0.0),
                num(&format!("{hw}/freq1_input"), 1e6, 0.0),
                num(&format!("{hw}/in0_input"), 1000.0, 0.0)
            ),
            None => "sin lecturas de potencia".to_string(),
        };
        g.meta.set_label(&meta);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `lspci -s 0000:30:00.0 -mm` on the user's machine.
    const LSPCI: &str = "30:00.0 \"VGA compatible controller\" \"Advanced Micro Devices, Inc. [AMD/ATI]\" \
        \"Renoir [Radeon Vega Series / Radeon Vega Mobile Series]\" -rc9 -p00 \
        \"Advanced Micro Devices, Inc. [AMD/ATI]\" \"Renoir [Radeon Vega Series / Radeon Vega Mobile Series]\"\n";

    fn t(current: f64, high: Option<f64>, critical: Option<f64>) -> Temp {
        Temp { label: String::new(), current, high, critical }
    }

    #[test]
    fn lspci_mm_yields_codename() {
        assert_eq!(lspci_name(LSPCI), "AMD Renoir");
        assert_eq!(lspci_name(""), "");
        assert_eq!(lspci_name("30:00.0 \"VGA\" \"AMD\""), "");
        assert_eq!(lspci_name("a \"b\" \"c\" \"Navi 21 [RX 6800]\""), "AMD Navi 21");
        assert_eq!(lspci_name("a \"b\" \"c\" \"Plain\""), "AMD Plain");
        assert_eq!(lspci_name("a \"unclosed"), "");
    }

    #[test]
    fn shlex_splits_quotes_and_escapes() {
        assert_eq!(shlex_split("a \"b c\" 'd e' f\\ g").unwrap(), ["a", "b c", "d e", "f g"]);
        assert_eq!(shlex_split("  x\"y\"z  ").unwrap(), ["xyz"]);
        assert_eq!(shlex_split("\"\"").unwrap(), [""]);
        assert!(shlex_split("\"open").is_none());
    }

    #[test]
    fn sensor_bases_sort_like_psutil() {
        let paths = [
            "/sys/class/hwmon/hwmon2/temp1_input",
            "/sys/class/hwmon/hwmon10/temp1_input",
            "/sys/class/hwmon/hwmon0/temp2_label",
            "/sys/class/hwmon/hwmon0/temp1_input",
            "/sys/class/hwmon/hwmon0/temp1_crit",
        ];
        assert_eq!(
            sensor_bases(paths.iter().map(|s| s.to_string()).collect()),
            [
                "/sys/class/hwmon/hwmon0/temp1",
                "/sys/class/hwmon/hwmon0/temp2",
                "/sys/class/hwmon/hwmon10/temp1",
                "/sys/class/hwmon/hwmon2/temp1",
            ]
        );
    }

    #[test]
    fn limits_at_or_above_150_are_ignored() {
        assert_eq!(sane_limit(Some(89.85)), Some(89.85));
        assert_eq!(sane_limit(Some(65261.85)), None);
        assert_eq!(sane_limit(Some(150.0)), None);
        assert_eq!(sane_limit(Some(149.9)), Some(149.9));
        assert_eq!(sane_limit(Some(0.0)), None);
        assert_eq!(sane_limit(None), None);
    }

    #[test]
    fn heat_levels() {
        assert_eq!(heat_level(&t(40.85, Some(89.85), Some(94.85))), 0);
        assert_eq!(heat_level(&t(79.85, Some(89.85), Some(94.85))), 1);
        assert_eq!(heat_level(&t(89.85, Some(89.85), Some(94.85))), 2);
        // bogus limits never color the row
        assert_eq!(heat_level(&t(40.85, Some(65261.85), Some(65261.85))), 0);
        assert_eq!(heat_level(&t(99.0, None, None)), 0);
        // a bogus critical falls through to a sane high
        assert_eq!(heat_level(&t(85.0, Some(90.0), Some(65261.85))), 1);
    }

    #[test]
    fn chips_keep_first_appearance_order() {
        let pairs = vec![
            ("nvme".to_string(), t(40.0, None, None)),
            ("amdgpu".to_string(), t(57.0, None, None)),
            ("nvme".to_string(), t(39.0, None, None)),
        ];
        let g = group_by_chip(pairs);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].0, "nvme");
        assert_eq!(g[0].1.iter().map(|e| e.current).collect::<Vec<_>>(), [40.0, 39.0]);
        assert_eq!(g[1].0, "amdgpu");
    }
}
