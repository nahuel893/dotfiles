//! btop-style building blocks: titled boxes, braille dot graphs, segmented
//! meters and a process table (port of scripts/flyout/widgets.py).
//!
//! Every widget is a small struct holding its GTK root (`.root` or `.area`)
//! plus the handles it updates; append the root to a container.
//!
//! - `TBox::new(title, &child, sub)` -> `.root: gtk::Overlay`; `set_title`, `set_sub`.
//! - `Graph::new(GraphOpts { .. })` -> `.area: gtk::DrawingArea`; `push(&[v])` (`&[a, b]` if mirror).
//! - `Meter::new(Ramp)` -> `.area`; `set(0..1)`.
//! - `MeterRow::new(name, name_w, val_w, Ramp, css)` -> `.root: gtk::Box`; `set(frac, text)`.
//! - `Table::new(&[Col], rows)` -> `.root: gtk::Grid`; `update(&[(texts, level)], heat_col)`.
//! - `label(text, &[css], xalign)` -> `gtk::Label`.
//!
//! Colors come from the palette installed by `base::run` (see `palette()`).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::rc::Rc;
use std::sync::OnceLock;

use gtk::cairo;
use gtk::pango;
use gtk::prelude::*;

pub use crate::palette::{Palette, Ramp, Rgb, nice, ramp};

static PALETTE: OnceLock<Palette> = OnceLock::new();

/// Install the palette once, before any widget draws.
pub fn set_palette(p: Palette) {
    let _ = PALETTE.set(p);
}

/// The installed palette (the fallback one if `set_palette` never ran).
pub fn palette() -> &'static Palette {
    PALETTE.get_or_init(Palette::fallback)
}

pub fn label(text: &str, css: &[&str], xalign: f32) -> gtk::Label {
    let lbl = gtk::Label::new(Some(text));
    lbl.set_xalign(xalign);
    for c in css {
        lbl.add_css_class(c);
    }
    lbl
}

// ── Graph ────────────────────────────────────────────────────────────────

pub const DX: f64 = 4.0;
pub const DY: f64 = 4.0;
pub const RADIUS: f64 = 1.4;
pub const MID_GAP: f64 = 6.0;

pub struct GraphOpts {
    pub samples: usize,
    pub rows: usize,
    /// Second series growing downward from a middle baseline.
    pub mirror: bool,
    pub fixed_max: Option<f64>,
    pub min_scale: f64,
    /// Scale label drawn in the top-left corner.
    pub fmt: Option<Box<dyn Fn(f64) -> String>>,
    pub colors: Ramp,
    pub colors2: Ramp,
}

impl Default for GraphOpts {
    fn default() -> Self {
        GraphOpts {
            samples: 150,
            rows: 7,
            mirror: false,
            fixed_max: None,
            min_scale: 1.0,
            fmt: None,
            colors: Ramp::Heat,
            colors2: Ramp::Heat,
        }
    }
}

struct GraphState {
    opts: GraphOpts,
    series: Vec<VecDeque<f64>>,
    /// Per-row dot colors for each series (rows are fixed, so computed once).
    row_colors: Vec<Vec<Rgb>>,
}

/// btop-like braille dot graph: one dot column per sample, newest on the right.
pub struct Graph {
    pub area: gtk::DrawingArea,
    state: Rc<RefCell<GraphState>>,
}

impl Graph {
    pub fn new(opts: GraphOpts) -> Self {
        let n = if opts.mirror { 2 } else { 1 };
        let series = (0..n).map(|_| VecDeque::from(vec![0.0; opts.samples])).collect();
        let p = palette();
        let row_colors = [opts.colors, opts.colors2][..n]
            .iter()
            .map(|&mode| {
                (0..opts.rows)
                    .map(|j| ramp(p, mode, j as f64 / (opts.rows.saturating_sub(1)).max(1) as f64))
                    .collect()
            })
            .collect();
        let half = opts.rows as f64 * DY;
        let area = gtk::DrawingArea::new();
        area.set_content_width((opts.samples as f64 * DX) as i32);
        area.set_content_height(if opts.mirror { (half * 2.0 + MID_GAP) as i32 } else { half as i32 });
        let state = Rc::new(RefCell::new(GraphState { opts, series, row_colors }));
        let st = state.clone();
        area.set_draw_func(move |_, cr, _w, h| draw_graph(&st.borrow(), cr, h as f64));
        Graph { area, state }
    }

    /// Append one sample per series (two values when mirrored).
    pub fn push(&self, values: &[f64]) {
        {
            let mut st = self.state.borrow_mut();
            for (s, &v) in st.series.iter_mut().zip(values) {
                s.pop_front();
                s.push_back(v);
            }
        }
        self.area.queue_draw();
    }
}

fn filled_dots(v: f64, scale: f64, rows: usize) -> usize {
    if v <= 0.0 {
        0
    } else {
        // Python round(): half to even
        let x = (v / scale).min(1.0) * rows as f64;
        (x.round_ties_even() as usize).max(1)
    }
}

fn dot_y(st: &GraphState, si: usize, j: usize, h: f64) -> f64 {
    let half = st.opts.rows as f64 * DY;
    let j = j as f64 + 0.5;
    if st.opts.mirror {
        if si == 0 { half - j * DY } else { half + MID_GAP + j * DY }
    } else {
        h - j * DY
    }
}

fn graph_scale(st: &GraphState) -> f64 {
    let peak = st.series.iter().flatten().copied().fold(f64::MIN, f64::max);
    st.opts.fixed_max.unwrap_or_else(|| nice(peak, st.opts.min_scale))
}

/// Batched drawing: one path per row color plus one for all dim dots, instead
/// of one arc+fill per dot. Dots never share a pixel, so the result is
/// pixel-identical (see the `batched_graph_is_pixel_identical` test).
fn draw_graph(st: &GraphState, cr: &cairo::Context, h: f64) {
    let scale = graph_scale(st);
    let rows = st.opts.rows;
    let dim = palette().rgb("on_surface");
    let mut filled: Vec<usize> = Vec::with_capacity(st.opts.samples);
    for (si, series) in st.series.iter().enumerate() {
        filled.clear();
        filled.extend(series.iter().map(|&v| filled_dots(v, scale, rows)));
        for j in 0..rows {
            let y = dot_y(st, si, j, h);
            let mut any = false;
            for (i, &f) in filled.iter().enumerate() {
                if j < f {
                    cr.new_sub_path();
                    cr.arc(i as f64 * DX + DX / 2.0, y, RADIUS, 0.0, TAU);
                    any = true;
                }
            }
            if any {
                let (r, g, b) = st.row_colors[si][j];
                cr.set_source_rgba(r, g, b, 1.0);
                let _ = cr.fill();
            }
        }
        for j in 0..rows {
            let y = dot_y(st, si, j, h);
            for (i, &f) in filled.iter().enumerate() {
                if j >= f {
                    cr.new_sub_path();
                    cr.arc(i as f64 * DX + DX / 2.0, y, RADIUS, 0.0, TAU);
                }
            }
        }
        cr.set_source_rgba(dim.0, dim.1, dim.2, 0.07);
        let _ = cr.fill();
    }
    if let Some(fmt) = &st.opts.fmt {
        cr.set_source_rgba(dim.0, dim.1, dim.2, 0.55);
        cr.select_font_face("IosevkaTerm Nerd Font", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(11.0);
        cr.move_to(3.0, 11.0);
        let _ = cr.show_text(&fmt(scale));
    }
}

// ── Meter ────────────────────────────────────────────────────────────────

const SEG: f64 = 5.0;
const SEG_GAP: f64 = 2.0;
const SEG_H: f64 = 10.0;

/// Segmented horizontal bar (btop style).
pub struct Meter {
    pub area: gtk::DrawingArea,
    value: Rc<Cell<f64>>,
}

impl Meter {
    pub fn new(colors: Ramp) -> Self {
        let area = gtk::DrawingArea::new();
        area.set_hexpand(true);
        area.set_content_height(14);
        area.set_content_width(40);
        let value = Rc::new(Cell::new(0.0));
        let v = value.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let pitch = SEG + SEG_GAP;
            let n = ((w as f64 / pitch).floor() as usize).max(2);
            let filled = (v.get() * n as f64).round_ties_even() as usize;
            let p = palette();
            let y = (h as f64 - SEG_H) / 2.0;
            for i in 0..filled.min(n) {
                let (r, g, b) = ramp(p, colors, i as f64 / (n - 1) as f64);
                cr.set_source_rgba(r, g, b, 1.0);
                cr.rectangle(i as f64 * pitch, y, SEG, SEG_H);
                let _ = cr.fill();
            }
            if filled < n {
                for i in filled..n {
                    cr.rectangle(i as f64 * pitch, y, SEG, SEG_H);
                }
                let (r, g, b) = p.rgb("on_surface");
                cr.set_source_rgba(r, g, b, 0.08);
                let _ = cr.fill();
            }
        });
        Meter { area, value }
    }

    pub fn set(&self, v: f64) {
        let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        if v != self.value.get() {
            self.value.set(v);
            self.area.queue_draw();
        }
    }
}

/// name | segmented meter | value text
pub struct MeterRow {
    pub root: gtk::Box,
    #[allow(dead_code)] // widget API, kept for parity with the Python MeterRow
    pub name: gtk::Label,
    pub meter: Meter,
    pub val: gtk::Label,
}

impl MeterRow {
    pub fn new(name: &str, name_w: i32, val_w: i32, colors: Ramp, css: &str) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let name_l = label(name, &["dim", css], 0.0);
        name_l.set_width_chars(name_w);
        let meter = Meter::new(colors);
        let val = label("", &[css], 1.0);
        val.set_width_chars(val_w);
        root.append(&name_l);
        root.append(&meter.area);
        root.append(&val);
        MeterRow { root, name: name_l, meter, val }
    }

    pub fn set(&self, frac: f64, text: &str) {
        self.meter.set(frac);
        self.val.set_label(text);
    }
}

// ── Table ────────────────────────────────────────────────────────────────

/// Column: title, width in chars, xalign, and whether it takes the spare width.
#[derive(Clone, Copy)]
pub struct Col(pub &'static str, pub i32, pub f32, pub bool);

/// Fixed-size table updated in place.
pub struct Table {
    pub root: gtk::Grid,
    cells: Vec<Vec<gtk::Label>>,
    /// Current heat class of each row: (column, level).
    heat: RefCell<Vec<Option<(usize, u8)>>>,
}

impl Table {
    pub fn new(cols: &[Col], rows: usize) -> Self {
        let root = gtk::Grid::new();
        root.set_column_spacing(14);
        root.set_row_spacing(3);
        for (c, &Col(title, wc, xa, expand)) in cols.iter().enumerate() {
            let head = label(title, &["hdr"], xa);
            head.set_width_chars(wc);
            head.set_hexpand(expand);
            root.attach(&head, c as i32, 0, 1, 1);
        }
        let cells = (0..rows)
            .map(|r| {
                cols.iter()
                    .enumerate()
                    .map(|(c, &Col(_, wc, xa, expand))| {
                        let lbl = label("", &["cell"], xa);
                        lbl.set_width_chars(wc);
                        lbl.set_max_width_chars(if expand { 60 } else { wc });
                        lbl.set_ellipsize(pango::EllipsizeMode::End);
                        lbl.set_hexpand(expand);
                        root.attach(&lbl, c as i32, r as i32 + 1, 1, 1);
                        lbl
                    })
                    .collect()
            })
            .collect();
        Table { root, cells, heat: RefCell::new(vec![None; rows]) }
    }

    /// rows: (texts, level) with level 0/1/2 coloring `heat_col` (hot1/hot2).
    /// Missing rows are blanked.
    pub fn update<S: AsRef<str>>(&self, rows: &[(Vec<S>, u8)], heat_col: Option<usize>) {
        let mut heat = self.heat.borrow_mut();
        for (r, row) in self.cells.iter().enumerate() {
            let data = rows.get(r);
            for (c, lbl) in row.iter().enumerate() {
                let text = data.and_then(|(t, _)| t.get(c)).map(|s| s.as_ref()).unwrap_or("");
                lbl.set_label(text);
            }
            let want = match (heat_col, data) {
                (Some(col), Some(&(_, level))) if level > 0 && col < row.len() => Some((col, level.min(2))),
                _ => None,
            };
            if heat[r] != want {
                if let Some((col, level)) = heat[r] {
                    row[col].remove_css_class(HOT[level as usize]);
                }
                if let Some((col, level)) = want {
                    row[col].add_css_class(HOT[level as usize]);
                }
                heat[r] = want;
            }
        }
    }
}

const HOT: [&str; 3] = ["", "hot1", "hot2"];

// ── TBox ─────────────────────────────────────────────────────────────────

/// btop box: rounded frame with the title cut into the top border.
pub struct TBox {
    pub root: gtk::Overlay,
    #[allow(dead_code)] // read by set_title
    title: gtk::Label,
    sub: gtk::Label,
}

impl TBox {
    pub fn new(title: &str, child: &impl IsA<gtk::Widget>, sub: &str) -> Self {
        let root = gtk::Overlay::new();
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("bbox");
        frame.set_margin_top(9);
        child.set_hexpand(true);
        frame.append(child);
        root.set_child(Some(&frame));
        let t = gtk::Label::new(Some(title));
        t.set_halign(gtk::Align::Start);
        t.set_valign(gtk::Align::Start);
        t.add_css_class("bbox-title");
        t.set_margin_start(16);
        let s = gtk::Label::new(Some(sub));
        s.set_halign(gtk::Align::End);
        s.set_valign(gtk::Align::Start);
        s.add_css_class("bbox-sub");
        s.set_margin_end(16);
        for l in [&t, &s] {
            l.set_can_target(false);
            root.add_overlay(l);
        }
        TBox { root, title: t, sub: s }
    }

    #[allow(dead_code)] // widget API, kept for parity with the Python TBox
    pub fn set_title(&self, t: &str) {
        self.title.set_label(t);
    }

    pub fn set_sub(&self, t: &str) {
        self.sub.set_label(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn state(mirror: bool) -> GraphState {
        let opts = GraphOpts {
            samples: 168,
            rows: 8,
            mirror,
            fixed_max: Some(100.0),
            ..Default::default()
        };
        let n = if mirror { 2 } else { 1 };
        let p = palette();
        let series: Vec<VecDeque<f64>> = (0..n)
            .map(|k| (0..168).map(|i| ((i * 37 + k * 11) % 113) as f64).collect())
            .collect();
        let row_colors = (0..n)
            .map(|_| (0..8).map(|j| ramp(p, Ramp::Heat, j as f64 / 7.0)).collect())
            .collect();
        GraphState { opts, series, row_colors }
    }

    /// The Python algorithm: one arc + fill per dot.
    fn draw_naive(st: &GraphState, cr: &cairo::Context, h: f64) {
        let scale = graph_scale(st);
        let dim = palette().rgb("on_surface");
        for (si, series) in st.series.iter().enumerate() {
            for (i, &v) in series.iter().enumerate() {
                let f = filled_dots(v, scale, st.opts.rows);
                let x = i as f64 * DX + DX / 2.0;
                for j in 0..st.opts.rows {
                    if j < f {
                        let (r, g, b) = st.row_colors[si][j];
                        cr.set_source_rgba(r, g, b, 1.0);
                    } else {
                        cr.set_source_rgba(dim.0, dim.1, dim.2, 0.07);
                    }
                    cr.arc(x, dot_y(st, si, j, h), RADIUS, 0.0, TAU);
                    let _ = cr.fill();
                }
            }
        }
    }

    fn render(st: &GraphState, scale: f64, f: fn(&GraphState, &cairo::Context, f64)) -> Vec<u8> {
        let h = if st.opts.mirror { 70.0 } else { 32.0 };
        let mut surf = cairo::ImageSurface::create(
            cairo::Format::ARgb32,
            (672.0 * scale) as i32,
            (h * scale) as i32,
        )
        .unwrap();
        {
            let cr = cairo::Context::new(&surf).unwrap();
            cr.scale(scale, scale);
            f(st, &cr, h);
        }
        surf.flush();
        surf.data().unwrap().to_vec()
    }

    #[test]
    fn batched_graph_is_pixel_identical() {
        for mirror in [false, true] {
            for scale in [1.0, 1.25, 2.0] {
                let st = state(mirror);
                let a = render(&st, scale, draw_naive);
                let b = render(&st, scale, draw_graph);
                assert!(a == b, "mirror={mirror} scale={scale}: batched output differs");
            }
        }
    }

    #[test]
    fn filled_dots_rounding() {
        assert_eq!(filled_dots(0.0, 100.0, 8), 0);
        assert_eq!(filled_dots(0.1, 100.0, 8), 1); // at least one dot when > 0
        assert_eq!(filled_dots(6.25, 100.0, 8), 1); // 0.5 -> 0 (half even) -> max 1
        assert_eq!(filled_dots(18.75, 100.0, 8), 2); // 1.5 -> 2
        assert_eq!(filled_dots(31.25, 100.0, 8), 2); // 2.5 -> 2
        assert_eq!(filled_dots(500.0, 100.0, 8), 8);
    }

    /// cargo test --release -- --ignored --nocapture graph_draw_cost
    #[test]
    #[ignore]
    fn graph_draw_cost() {
        let st = state(false);
        let surf = cairo::ImageSurface::create(cairo::Format::ARgb32, 672, 32).unwrap();
        for (name, f) in [("naive", draw_naive as fn(&_, &_, _)), ("batched", draw_graph)] {
            let cr = cairo::Context::new(&surf).unwrap();
            let n = 300;
            let t = Instant::now();
            for _ in 0..n {
                f(&st, &cr, 32.0);
            }
            println!("{name}: {:.3} ms/draw (image surface)", t.elapsed().as_secs_f64() * 1e3 / n as f64);
            let t = Instant::now();
            for _ in 0..n {
                let rec = cairo::RecordingSurface::create(cairo::Content::ColorAlpha, None).unwrap();
                let cr = cairo::Context::new(&rec).unwrap();
                f(&st, &cr, 32.0);
                drop(cr);
                let img = cairo::ImageSurface::create(cairo::Format::ARgb32, 672, 32).unwrap();
                let cr2 = cairo::Context::new(&img).unwrap();
                cr2.set_source_surface(&rec, 0.0, 0.0).unwrap();
                cr2.paint().unwrap();
            }
            println!("{name}: {:.3} ms/draw (recording + replay, like GTK)", t.elapsed().as_secs_f64() * 1e3 / n as f64);
        }
    }
}
