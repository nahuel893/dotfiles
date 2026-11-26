//! Calendar flyout: a Windows 11 style month calendar for the waybar clock
//! (port of scripts/calendar-popup.py): big date header, month grid with a
//! vertical slide between months. Dates are a small hand-rolled proleptic
//! Gregorian calendar; weeks start on Monday.
//!
//! Keys: Left/Up/PgUp = previous month, Right/Down/PgDn = next month,
//! t/Home = today. The mouse wheel changes month too.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::glib;
use gtk::prelude::*;

use crate::base::{Ctx, Panel, Spec};
use crate::palette::{Palette, rgba};

pub const SPEC: Spec = Spec { name: "calendar", extra_css, ..Spec::DEFAULT };

pub const MONTHS: [&str; 12] = [
    "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre",
    "diciembre",
];
pub const WEEKDAYS: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
pub const WEEKDAYS_SHORT: [&str; 7] = ["Lu", "Ma", "Mi", "Ju", "Vi", "Sá", "Do"];
const SLIDE_MS: u32 = 220;
/// Nerd Font chevrons (nf-fa-chevron_up / chevron_down).
const PREV_ICON: &str = "\u{f077}";
const NEXT_ICON: &str = "\u{f078}";

fn extra_css(p: &Palette) -> String {
    let sep = rgba(p.hex("outline_variant"), 0.45);
    let hover = rgba(p.hex("on_surface"), 0.10);
    let other = rgba(p.hex("on_surface_variant"), 0.50);
    let today_hover = rgba(p.hex("primary"), 0.85);
    let (fg, fg_var) = (p.hex("on_surface"), p.hex("on_surface_variant"));
    let (primary, on_primary) = (p.hex("primary"), p.hex("on_primary"));
    format!(
        r#"
.full-date {{ font-size: 26px; font-weight: 700; }}
.month-title {{ font-size: 17px; font-weight: 700; }}
.sep {{ background-color: {sep}; min-height: 1px; }}
.weekday {{ font-size: 13px; font-weight: 700; color: {fg_var}; }}
button.nav, button.today-btn {{
    background: transparent; border: none; box-shadow: none; border-radius: 8px;
    color: {fg}; padding: 6px 12px; min-height: 0; font-size: 15px;
}}
button.nav:hover, button.today-btn:hover {{ background-color: {hover}; }}
button.today-btn {{ font-weight: 700; color: {primary}; }}
button.day {{
    background: transparent; border: 2px solid transparent; box-shadow: none;
    border-radius: 999px; min-width: 60px; min-height: 60px; padding: 0;
    color: {fg}; font-size: 17px;
}}
button.day:hover {{ background-color: {hover}; }}
button.day.other {{ color: {other}; }}
button.day.selected {{ border-color: {primary}; }}
button.day.today {{
    background-color: {primary}; color: {on_primary}; font-weight: 700;
}}
button.day.today:hover {{ background-color: {today_hover}; }}
"#
    )
}

// ── dates ───────────────────────────────────────────────────────────────

/// A calendar date; field order makes the derived ordering chronological.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

/// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
fn days_from_civil(d: Date) -> i64 {
    let y = d.year as i64 - i64::from(d.month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = d.month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d.day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> Date {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    Date { year, month, day }
}

impl Date {
    pub const fn new(year: i32, month: u32, day: u32) -> Self {
        Date { year, month, day }
    }

    /// Monday = 0 … Sunday = 6 (Python's date.weekday()).
    pub fn weekday(self) -> usize {
        // 1970-01-01 was a Thursday.
        (days_from_civil(self) + 3).rem_euclid(7) as usize
    }

    pub fn add_days(self, n: i64) -> Self {
        civil_from_days(days_from_civil(self) + n)
    }

    /// Today in local time.
    pub fn today() -> Self {
        // SAFETY: time/localtime_r only write to the provided out-parameters.
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&t, &mut tm);
            Date::new(tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32)
        }
    }

    fn ym(self) -> (i32, u32) {
        (self.year, self.month)
    }
}

/// The 6 Monday-first weeks shown for a month (always 42 days, so the grid
/// never changes height between months).
pub fn month_grid(year: i32, month: u32) -> [Date; 42] {
    let first = Date::new(year, month, 1);
    let start = first.add_days(-(first.weekday() as i64));
    std::array::from_fn(|i| start.add_days(i as i64))
}

/// (year, month) moved by `step` months.
pub fn shift_month(year: i32, month: u32, step: i32) -> (i32, u32) {
    let idx = year as i64 * 12 + (month as i64 - 1) + step as i64;
    (idx.div_euclid(12) as i32, idx.rem_euclid(12) as u32 + 1)
}

/// "lunes, 23 de noviembre"
pub fn full_date(d: Date) -> String {
    format!("{}, {} de {}", WEEKDAYS[d.weekday()], d.day, MONTHS[d.month as usize - 1])
}

/// "Noviembre 2026"
pub fn month_title(year: i32, month: u32) -> String {
    let name = MONTHS[month as usize - 1];
    let mut chars = name.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    format!("{first}{} {year}", chars.as_str())
}

// ── panel ───────────────────────────────────────────────────────────────

/// A header button's effect on the panel.
type Action = fn(&mut CalPanel);

struct CalPanel {
    me: Weak<RefCell<CalPanel>>,
    today: Date,
    selected: Date,
    view: (i32, u32),
    cells: HashMap<Date, gtk::Button>,
    last_scroll_ms: i64,
    page: u32,
    full_date: gtk::Label,
    month_title: gtk::Label,
    stack: gtk::Stack,
}

/// Run `f` on the panel if it is alive and not already borrowed.
fn with_panel(me: &Weak<RefCell<CalPanel>>, f: impl FnOnce(&mut CalPanel)) {
    if let Some(rc) = me.upgrade()
        && let Ok(mut p) = rc.try_borrow_mut()
    {
        f(&mut p);
    }
}

pub fn build(ctx: &Ctx) -> Rc<RefCell<dyn Panel>> {
    let inner = &ctx.inner;
    inner.set_spacing(10);
    let full_date = gtk::Label::new(None);
    full_date.set_xalign(0.0);
    full_date.add_css_class("full-date");
    inner.append(&full_date);
    let sep = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    sep.add_css_class("sep");
    inner.append(&sep);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let month_title = gtk::Label::new(None);
    month_title.set_xalign(0.0);
    month_title.set_hexpand(true);
    month_title.add_css_class("month-title");
    row.append(&month_title);
    inner.append(&row);

    let heads = gtk::Grid::new();
    heads.set_column_homogeneous(true);
    heads.set_column_spacing(10);
    for (i, name) in WEEKDAYS_SHORT.iter().enumerate() {
        let lbl = gtk::Label::new(Some(name));
        lbl.add_css_class("weekday");
        heads.attach(&lbl, i as i32, 0, 1, 1);
    }
    inner.append(&heads);

    let stack = gtk::Stack::new();
    stack.set_hhomogeneous(true);
    stack.set_vhomogeneous(true);
    stack.set_transition_duration(SLIDE_MS);
    stack.set_overflow(gtk::Overflow::Hidden);
    inner.append(&stack);

    let today = Date::today();
    let panel = Rc::new_cyclic(|me| {
        RefCell::new(CalPanel {
            me: me.clone(),
            today,
            selected: today,
            view: today.ym(),
            cells: HashMap::new(),
            last_scroll_ms: 0,
            page: 0,
            full_date,
            month_title,
            stack,
        })
    });

    let me = Rc::downgrade(&panel);
    let buttons: [(&str, &str, Action); 3] = [
        ("Hoy", "today-btn", |p| p.go_today()),
        (PREV_ICON, "nav", |p| p.shift(-1)),
        (NEXT_ICON, "nav", |p| p.shift(1)),
    ];
    for (text, css, action) in buttons {
        let b = gtk::Button::with_label(text);
        b.add_css_class(css);
        b.set_focusable(false);
        let me = me.clone();
        b.connect_clicked(move |_| with_panel(&me, action));
        row.append(&b);
    }

    {
        let mut p = panel.borrow_mut();
        let (y, m) = p.view;
        p.show_month(y, m, 0);
        p.refresh_header();
    }

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll(move |_, _dx, dy| {
        with_panel(&me, |p| p.on_scroll(dy));
        glib::Propagation::Stop
    });
    ctx.card.add_controller(scroll);
    panel
}

impl CalPanel {
    fn build_grid(&mut self, year: i32, month: u32) -> gtk::Grid {
        let grid = gtk::Grid::new();
        grid.set_column_homogeneous(true);
        grid.set_row_homogeneous(true);
        grid.set_column_spacing(10);
        grid.set_row_spacing(6);
        self.cells.clear();
        for (i, day) in month_grid(year, month).into_iter().enumerate() {
            let btn = gtk::Button::with_label(&day.day.to_string());
            btn.add_css_class("day");
            btn.set_focusable(false);
            if day.month != month {
                btn.add_css_class("other");
            }
            if day == self.today {
                btn.add_css_class("today");
            }
            if day == self.selected {
                btn.add_css_class("selected");
            }
            let me = self.me.clone();
            btn.connect_clicked(move |_| with_panel(&me, |p| p.on_day(day)));
            grid.attach(&btn, (i % 7) as i32, (i / 7) as i32, 1, 1);
            self.cells.insert(day, btn);
        }
        grid
    }

    fn show_month(&mut self, year: i32, month: u32, direction: i32) {
        self.view = (year, month);
        self.page += 1;
        let grid = self.build_grid(year, month);
        let name = format!("m{}", self.page);
        self.stack.add_named(&grid, Some(&name));
        self.stack.set_transition_type(match direction {
            0 => gtk::StackTransitionType::None,
            d if d > 0 => gtk::StackTransitionType::SlideUp,
            _ => gtk::StackTransitionType::SlideDown,
        });
        self.stack.set_visible_child_name(&name);
        let stack = self.stack.clone();
        glib::timeout_add_local_once(Duration::from_millis((SLIDE_MS + 60) as u64), move || prune(&stack, &name));
        self.month_title.set_label(&month_title(year, month));
    }

    fn refresh_header(&self) {
        self.full_date.set_label(&full_date(self.selected));
    }

    fn shift(&mut self, step: i32) {
        let (y, m) = shift_month(self.view.0, self.view.1, step);
        self.show_month(y, m, step);
    }

    fn go_today(&mut self) {
        self.today = Date::today();
        self.selected = self.today;
        let target = self.today.ym();
        let step = match target.cmp(&self.view) {
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
            std::cmp::Ordering::Less => -1,
        };
        self.show_month(target.0, target.1, step);
        self.refresh_header();
    }

    fn on_day(&mut self, day: Date) {
        let old = self.cells.get(&self.selected).cloned();
        self.selected = day;
        self.refresh_header();
        if day.ym() != self.view {
            let step = if day.ym() > self.view { 1 } else { -1 };
            self.show_month(day.year, day.month, step);
            return;
        }
        if let Some(old) = old {
            old.remove_css_class("selected");
        }
        if let Some(cell) = self.cells.get(&day) {
            cell.add_css_class("selected");
        }
    }

    fn on_scroll(&mut self, dy: f64) {
        let now = glib::monotonic_time() / 1000;
        if now - self.last_scroll_ms < 160 || dy == 0.0 {
            return; // tame touchpad bursts
        }
        self.last_scroll_ms = now;
        self.shift(if dy > 0.0 { 1 } else { -1 });
    }
}

/// Drop every month page but `keep` once the slide has finished.
fn prune(stack: &gtk::Stack, keep: &str) {
    let mut child = stack.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        if stack.page(&c).name().as_deref() != Some(keep) {
            stack.remove(&c);
        }
    }
}

impl Panel for CalPanel {
    fn on_key(&mut self, key: &str) -> bool {
        match key {
            "Left" | "Up" | "Page_Up" => self.shift(-1),
            "Right" | "Down" | "Page_Down" => self.shift(1),
            "t" | "Home" => self.go_today(),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_match_python() {
        assert_eq!(Date::new(2026, 11, 23).weekday(), 0); // Monday
        assert_eq!(Date::new(2024, 2, 1).weekday(), 3); // Thursday
        assert_eq!(Date::new(1970, 1, 1).weekday(), 3);
        assert_eq!(Date::new(2000, 1, 1).weekday(), 5); // Saturday
        assert_eq!(Date::new(1969, 12, 31).weekday(), 2);
    }

    /// Days of `month` shown in its own grid.
    fn days_in_month(year: i32, month: u32) -> usize {
        month_grid(year, month).iter().filter(|d| d.month == month).count()
    }

    #[test]
    fn leap_years() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(Date::new(2100, 2, 28).add_days(1), Date::new(2100, 3, 1));
    }

    #[test]
    fn add_days_crosses_months_and_years() {
        assert_eq!(Date::new(2024, 2, 28).add_days(1), Date::new(2024, 2, 29));
        assert_eq!(Date::new(2023, 2, 28).add_days(1), Date::new(2023, 3, 1));
        assert_eq!(Date::new(2025, 12, 31).add_days(1), Date::new(2026, 1, 1));
        assert_eq!(Date::new(2026, 1, 1).add_days(-1), Date::new(2025, 12, 31));
    }

    #[test]
    fn grid_starts_on_the_monday_before_the_first() {
        // Feb 2024 starts on a Thursday: the grid opens on Mon 29 Jan.
        let g = month_grid(2024, 2);
        assert_eq!(g[0], Date::new(2024, 1, 29));
        assert_eq!(g[3], Date::new(2024, 2, 1));
        assert_eq!(g[41], Date::new(2024, 3, 10));
        // A month starting on Monday has no leading days (Feb 2021, 4 real weeks,
        // padded with two following weeks like the Python).
        let g = month_grid(2021, 2);
        assert_eq!(g[0], Date::new(2021, 2, 1));
        assert_eq!(g[41], Date::new(2021, 3, 14));
        // Sunday start: six leading days (Nov 2026 starts on Sunday).
        let g = month_grid(2026, 11);
        assert_eq!(g[6], Date::new(2026, 11, 1));
        assert_eq!(g[0], Date::new(2026, 10, 26));
        assert!(g.iter().all(|d| d.weekday() < 7));
        assert!(g.windows(2).all(|w| w[1] == w[0].add_days(1)));
    }

    #[test]
    fn month_navigation_wraps_years() {
        assert_eq!(shift_month(2025, 12, 1), (2026, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_month(2026, 6, 1), (2026, 7));
        assert_eq!(shift_month(2026, 6, -1), (2026, 5));
    }

    #[test]
    fn spanish_labels() {
        assert_eq!(full_date(Date::new(2026, 11, 23)), "lunes, 23 de noviembre");
        assert_eq!(full_date(Date::new(2026, 8, 5)), "miércoles, 5 de agosto");
        assert_eq!(month_title(2026, 11), "Noviembre 2026");
        assert_eq!(month_title(2027, 1), "Enero 2027");
    }
}
