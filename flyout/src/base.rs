//! Shared plumbing for the flyouts (port of scripts/flyout/base.py): a
//! full-screen invisible layer-shell "scrim" that closes the panel on any
//! outside click, the card under the bar, the palette CSS, single-instance
//! toggling through a pid file, keys and the refresh timer.
//!
//! # Panel contract (for new modules under `src/panels/`)
//!
//! A panel module exports a `SPEC: Spec` and a `build` function, and is listed
//! in `panels::lookup`:
//!
//! ```ignore
//! pub const SPEC: Spec = Spec { name: "memory", width: Some(720), refresh_ms: 1000, ..Spec::DEFAULT };
//!
//! pub fn build(ctx: &Ctx) -> Rc<RefCell<dyn Panel>> {
//!     // create widgets, append them to ctx.inner, keep handles in the struct
//!     Rc::new(RefCell::new(MemPanel { .. }))
//! }
//!
//! impl Panel for MemPanel {
//!     fn tick(&mut self) { /* read /proc, update widgets */ }
//!     fn on_key(&mut self, key: &str) -> bool { false } // GDK key name, e.g. "Left"
//! }
//! ```
//!
//! - `build` runs once, before the panel window is presented. Prime samplers
//!   there; the first `tick` runs `first_tick_ms` after startup, then every
//!   `refresh_ms` (0 = never).
//! - Escape and `q` always quit; other keys go to `on_key` (true = handled).
//! - A panel whose callbacks need `self` (buttons, scroll) builds its own
//!   `Rc<RefCell<..>>`, hands `Rc::downgrade` clones to the closures, and
//!   returns the same Rc. `ctx.card` takes extra controllers; `ctx.quit`
//!   closes the flyout.
//! - Extra CSS goes in `Spec::extra_css`; the base classes are in `base_css`.
//! - Widgets read the palette through `widgets::palette()`; it is installed
//!   before `build` runs.
//! - `tick` must not panic: a sensor hiccup must not kill the panel. Use
//!   defaults for unreadable files.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::palette::{Palette, rgba};
use crate::widgets;

// Geometry: waybar is `margin-top 6` + `height 34`, `margin-right 10`.
pub const BAR_BOTTOM: i32 = 40;
pub const BAR_RIGHT: i32 = 10;
/// Space between the bar and the card.
pub const GAP: i32 = 8;

/// Static description of a panel.
#[derive(Clone, Copy)]
pub struct Spec {
    pub name: &'static str,
    /// Fixed content width in px.
    pub width: Option<i32>,
    pub pad_v: i32,
    pub pad_h: i32,
    /// > 0: call `tick` every `refresh_ms` while open.
    pub refresh_ms: u32,
    /// First data right after the card maps; panels needing two samples wait longer.
    pub first_tick_ms: u32,
    pub extra_css: fn(&Palette) -> String,
}

fn no_css(_: &Palette) -> String {
    String::new()
}

impl Spec {
    pub const DEFAULT: Spec = Spec {
        name: "flyout",
        width: None,
        pad_v: 22,
        pad_h: 28,
        refresh_ms: 0,
        first_tick_ms: 60,
        extra_css: no_css,
    };
}

pub trait Panel {
    fn tick(&mut self) {}
    fn on_key(&mut self, _key: &str) -> bool {
        false
    }
}

/// Closes the flyout: removes the pid file and stops the main loop.
#[derive(Clone)]
pub struct Quit(Rc<dyn Fn()>);

impl Quit {
    pub fn quit(&self) {
        (self.0)()
    }
}

pub struct Ctx {
    /// Vertical box (spacing 14) inside the card padding: append content here.
    pub inner: gtk::Box,
    /// The card itself, e.g. for extra event controllers.
    pub card: gtk::Box,
    /// Closes the flyout (part of the panel contract; no panel needs it yet).
    #[allow(dead_code)]
    pub quit: Quit,
}

pub type Builder = fn(&Ctx) -> Rc<RefCell<dyn Panel>>;

pub fn base_css(p: &Palette) -> String {
    let card = rgba(p.hex("surface_container"), 0.97);
    let outline = rgba(p.hex("outline_variant"), 0.55);
    let shadow = rgba("#000000", 0.40);
    let frame = rgba(p.hex("primary"), 0.60);
    let (fg, fg_var) = (p.hex("on_surface"), p.hex("on_surface_variant"));
    let (primary, secondary, tertiary, error) =
        (p.hex("primary"), p.hex("secondary"), p.hex("tertiary"), p.hex("error"));
    format!(
        r#"
window.scrim {{ background-color: rgba(0,0,0,0.01); }}
window.panel {{ background-color: transparent; }}
.card {{
    background-color: {card};
    border: 1px solid {outline};
    border-radius: 14px;
    box-shadow: 0 6px 16px {shadow};
    color: {fg};
    font-family: "IosevkaTerm Nerd Font", "JetBrainsMono Nerd Font", monospace;
}}
.bbox {{
    border: 1px solid {frame};
    border-radius: 8px; padding: 16px 14px 10px 14px;
}}
.bbox-title {{
    background-color: {card}; color: {primary};
    font-weight: 700; font-size: 13px; padding: 0 7px;
}}
.bbox-sub {{
    background-color: {card}; color: {fg_var};
    font-size: 12px; padding: 0 7px;
}}
.dim {{ color: {fg_var}; }}
.big {{ font-size: 34px; font-weight: 700; }}
.mid {{ font-size: 20px; font-weight: 700; }}
.hdr {{ color: {primary}; font-weight: 700; font-size: 12px; }}
.cell {{ font-size: 13px; }}
.small {{ font-size: 12px; }}
.hot1 {{ color: {tertiary}; }}
.hot2 {{ color: {error}; font-weight: 700; }}
.up {{ color: {secondary}; }}
.down {{ color: {primary}; }}
"#
    )
}

// ── single instance ─────────────────────────────────────────────────────

fn runtime_dir() -> String {
    std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())
}

/// Python entry points still recognized, so an open Python flyout is closed too.
const PY_ENTRYPOINTS: [&str; 2] = ["sys-panel", "calendar-popup"];

/// Is this /proc/<pid>/cmdline one of ours (this binary or a Python flyout)?
pub fn is_flyout_cmdline(cmd: &str) -> bool {
    let arg0 = cmd.split('\0').next().unwrap_or("");
    let base = arg0.rsplit('/').next().unwrap_or("");
    base == "flyout" || (cmd.contains("python") && PY_ENTRYPOINTS.iter().any(|e| cmd.contains(e)))
}

/// (name, pid) of the flyouts currently open; stale pid files are cleaned.
fn flyout_pids() -> Vec<(String, i32)> {
    let mut found = Vec::new();
    let Ok(dir) = std::fs::read_dir(runtime_dir()) else { return found };
    for entry in dir.flatten() {
        let fname = entry.file_name();
        let Some(fname) = fname.to_str() else { continue };
        let Some(name) = fname.strip_prefix("flyout-").and_then(|s| s.strip_suffix(".pid")) else {
            continue;
        };
        let pid = std::fs::read_to_string(entry.path()).ok().and_then(|s| s.trim().parse::<i32>().ok());
        let cmd = pid
            .and_then(|pid| std::fs::read(format!("/proc/{pid}/cmdline")).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        match pid {
            Some(pid) if is_flyout_cmdline(&cmd) => found.push((name.to_string(), pid)),
            _ if cmd.is_empty() => {
                let _ = std::fs::remove_file(entry.path());
            }
            _ => {}
        }
    }
    found
}

/// Single flyout at a time. Same name already open -> close it and exit (toggle).
pub fn acquire(name: &str) {
    let me = std::process::id() as i32;
    for (other, pid) in flyout_pids() {
        if pid == me {
            continue;
        }
        // SAFETY: kill has no memory-safety preconditions.
        unsafe { libc::kill(pid, libc::SIGTERM) };
        if other == name {
            std::process::exit(0);
        }
    }
}

// ── profiling ───────────────────────────────────────────────────────────

/// FLYOUT_PROFILE=1 prints `flyout-profile <what> <ms>` to stderr, in ms since
/// FLYOUT_T0 (CLOCK_REALTIME ns, set by a launcher for precise numbers) or else
/// since the process start time in /proc/self/stat (10 ms resolution).
pub mod profile {
    use std::sync::OnceLock;

    static T0_NS: OnceLock<Option<i128>> = OnceLock::new();

    fn clock_ns(clock: libc::clockid_t) -> i128 {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: ts is a valid out-parameter.
        unsafe { libc::clock_gettime(clock, &mut ts) };
        ts.tv_sec as i128 * 1_000_000_000 + ts.tv_nsec as i128
    }

    /// Process start as a CLOCK_REALTIME timestamp, in ns.
    fn start_ns() -> Option<i128> {
        if let Some(t0) = std::env::var("FLYOUT_T0").ok().and_then(|v| v.trim().parse::<i128>().ok()) {
            return Some(t0);
        }
        let raw = std::fs::read("/proc/self/stat").ok()?;
        let r = raw.iter().rposition(|&c| c == b')')?;
        let rest = std::str::from_utf8(&raw[r + 2..]).ok()?;
        let start_ticks: i128 = rest.split_whitespace().nth(19)?.parse().ok()?;
        // SAFETY: sysconf has no memory-safety preconditions.
        let clk = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as i128;
        let since_boot = clock_ns(libc::CLOCK_BOOTTIME);
        let now = clock_ns(libc::CLOCK_REALTIME);
        Some(now - (since_boot - start_ticks * 1_000_000_000 / clk))
    }

    pub fn enabled() -> bool {
        T0_NS.get().is_some_and(|t| t.is_some())
    }

    /// Call first thing in main.
    pub fn init() {
        let on = std::env::var("FLYOUT_PROFILE").is_ok_and(|v| !v.is_empty() && v != "0");
        let _ = T0_NS.set(if on { start_ns() } else { None });
    }

    pub fn mark(what: &str) {
        if let Some(Some(t0)) = T0_NS.get() {
            let ms = (clock_ns(libc::CLOCK_REALTIME) - t0) as f64 / 1e6;
            eprintln!("flyout-profile {what} {ms:.1}");
        }
    }
}

// ── lifecycle ───────────────────────────────────────────────────────────

/// Run one flyout until it is closed. Returns the process exit code.
pub fn run(spec: Spec, build: Builder) -> i32 {
    acquire(spec.name);

    // Desktop portals are not used here and probing them costs ~190 ms per launch.
    let dbg = std::env::var("GDK_DEBUG").unwrap_or_default();
    if !dbg.contains("no-portals") {
        let v = if dbg.is_empty() { "no-portals".to_string() } else { format!("{dbg},no-portals") };
        // SAFETY: still single-threaded; GTK has not started.
        unsafe { std::env::set_var("GDK_DEBUG", v) };
    }

    // Plain windows + a GLib main loop: a gtk::Application would register on
    // D-Bus on every launch for nothing, since single-instance is the pid file.
    if let Err(e) = gtk::init() {
        eprintln!("flyout: cannot initialize GTK: {e}");
        return 1;
    }
    profile::mark("gtk-init");

    let main_loop = glib::MainLoop::new(None, false);
    let pidfile = format!("{}/flyout-{}.pid", runtime_dir(), spec.name);
    let _ = std::fs::write(&pidfile, std::process::id().to_string());
    let quit = {
        let main_loop = main_loop.clone();
        let pidfile = pidfile.clone();
        Quit(Rc::new(move || {
            let _ = std::fs::remove_file(&pidfile);
            main_loop.quit();
        }))
    };
    on_sigterm(quit.clone());

    let palette = Palette::load();
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&(base_css(&palette) + &(spec.extra_css)(&palette)));
    widgets::set_palette(palette);
    let Some(display) = gdk::Display::default() else {
        eprintln!("flyout: no display");
        return 1;
    };
    #[allow(deprecated)]
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    profile::mark("css");

    let scrim = make_scrim(&spec, &quit);
    profile::mark("scrim-made");
    let (panel_win, panel) = make_panel(&spec, &quit, build);
    profile::mark("built");
    // The panel must map after the scrim to sit on top: chain on the scrim's
    // map instead of a fixed delay.
    {
        let panel_win = panel_win.clone();
        scrim.connect_map(move |_| {
            let panel_win = panel_win.clone();
            glib::idle_add_local_once(move || panel_win.present());
        });
    }
    if profile::enabled() {
        profile_frames(&scrim, "scrim");
        profile_frames(&panel_win, "panel");
    }
    // The first-tick timer starts before present(), which can block for the
    // renderer's initialization: samplers primed in `build` get their window
    // measured from the priming, and the data lands as early as possible.
    if spec.refresh_ms > 0 {
        let panel = panel.clone();
        let refresh = spec.refresh_ms;
        glib::timeout_add_local_once(Duration::from_millis(spec.first_tick_ms as u64), move || {
            safe_tick(&panel, "first-tick");
            glib::timeout_add_local(Duration::from_millis(refresh as u64), move || {
                safe_tick(&panel, "tick");
                glib::ControlFlow::Continue
            });
        });
    }
    scrim.present();

    main_loop.run();
    0
}

/// Profile marks for a window's map and the phases of its first frame.
fn profile_frames(win: &gtk::Window, prefix: &'static str) {
    win.connect_map(move |w| {
        profile::mark(&format!("{prefix}-map"));
        let Some(clock) = w.frame_clock() else { return };
        let phases = [("update", "update"), ("layout", "layout"), ("paint", "paint"), ("after-paint", "first-frame")];
        for (signal, what) in phases {
            let what = format!("{prefix}-{what}");
            let id: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
            let id2 = id.clone();
            *id.borrow_mut() = Some(clock.connect_local(signal, false, move |args| {
                profile::mark(&what);
                if let (Some(h), Ok(c)) = (id2.borrow_mut().take(), args[0].get::<gdk::FrameClock>()) {
                    c.disconnect(h);
                }
                None
            }));
        }
    });
}

// glib-rs 0.22 no longer wraps g_unix_signal_add; libglib-2.0 still exports it.
unsafe extern "C" {
    fn g_unix_signal_add(
        signum: libc::c_int,
        handler: unsafe extern "C" fn(*mut libc::c_void) -> libc::c_int,
        user_data: *mut libc::c_void,
    ) -> libc::c_uint;
}

/// Quit on SIGTERM, dispatched from the GLib main loop (not a raw handler).
fn on_sigterm(quit: Quit) {
    unsafe extern "C" fn handler(data: *mut libc::c_void) -> libc::c_int {
        // SAFETY: `data` is the leaked Box<Quit> below; GLib calls this on the
        // main thread that owns it.
        let quit = unsafe { &*(data as *const Quit) };
        quit.quit();
        1 // G_SOURCE_CONTINUE: the box stays alive for the whole process
    }
    let data = Box::into_raw(Box::new(quit)) as *mut libc::c_void;
    // SAFETY: handler matches GSourceFunc and `data` lives forever.
    unsafe { g_unix_signal_add(libc::SIGTERM, handler, data) };
}

fn safe_tick(panel: &Rc<RefCell<dyn Panel>>, what: &str) {
    let t = std::time::Instant::now();
    if let Ok(mut p) = panel.try_borrow_mut() {
        p.tick();
    }
    if profile::enabled() {
        profile::mark(what);
        eprintln!("flyout-profile {what}-cost {:.2}", t.elapsed().as_secs_f64() * 1e3);
    }
}

/// Full-screen invisible layer: any click outside the card closes the panel.
fn make_scrim(spec: &Spec, quit: &Quit) -> gtk::Window {
    let win = gtk::Window::new();
    win.add_css_class("scrim");
    win.init_layer_shell();
    win.set_namespace(Some(&format!("flyout-{}-scrim", spec.name)));
    win.set_layer(Layer::Overlay);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        win.set_anchor(edge, true);
    }
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    let click = gtk::GestureClick::new();
    let quit = quit.clone();
    click.connect_pressed(move |_, _, _, _| quit.quit());
    win.add_controller(click);
    win
}

fn make_panel(spec: &Spec, quit: &Quit, build: Builder) -> (gtk::Window, Rc<RefCell<dyn Panel>>) {
    let win = gtk::Window::new();
    win.add_css_class("panel");
    win.init_layer_shell();
    win.set_namespace(Some(&format!("flyout-{}", spec.name)));
    win.set_layer(Layer::Overlay);
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Right, true);
    win.set_margin(Edge::Top, BAR_BOTTOM);
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::Exclusive);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("card");
    // Transparent room around the card so its shadow is not clipped.
    card.set_margin_top(GAP);
    card.set_margin_bottom(22);
    card.set_margin_start(22);
    card.set_margin_end(BAR_RIGHT);
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 14);
    inner.set_margin_top(spec.pad_v);
    inner.set_margin_bottom(spec.pad_v);
    inner.set_margin_start(spec.pad_h);
    inner.set_margin_end(spec.pad_h);
    if let Some(w) = spec.width {
        inner.set_size_request(w, -1);
    }
    card.append(&inner);
    let ctx = Ctx { inner, card: card.clone(), quit: quit.clone() };
    let panel = build(&ctx);
    profile::mark("panel-build");

    let keys = gtk::EventControllerKey::new();
    {
        let panel = panel.clone();
        let quit = quit.clone();
        keys.connect_key_pressed(move |_, keyval, _, _| {
            let name = keyval.name();
            let key = name.as_deref().unwrap_or("");
            if key == "Escape" || key == "q" {
                quit.quit();
                return glib::Propagation::Stop;
            }
            let handled = panel.try_borrow_mut().map(|mut p| p.on_key(key)).unwrap_or(false);
            if handled { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
    }
    win.add_controller(keys);
    win.set_child(Some(&card));
    (win, panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_flyout_processes() {
        assert!(is_flyout_cmdline("/home/u/.local/bin/flyout\0cpu\0"));
        assert!(is_flyout_cmdline("flyout\0calendar\0"));
        assert!(is_flyout_cmdline("python3\0/home/u/dotfiles/scripts/sys-panel.py\0cpu\0"));
        assert!(!is_flyout_cmdline("vim\0flyout.rs\0"));
        assert!(!is_flyout_cmdline("/usr/bin/flyouts\0"));
        assert!(!is_flyout_cmdline(""));
    }

    #[test]
    fn base_css_uses_palette() {
        let css = base_css(&Palette::fallback());
        assert!(css.contains("background-color: rgba(43,43,43,0.97);"));
        assert!(css.contains("border: 1px solid rgba(85,85,85,0.55);"));
        assert!(css.contains("box-shadow: 0 6px 16px rgba(0,0,0,0.4);"));
        assert!(css.contains(".hot2 { color: #bf616a; font-weight: 700; }"));
    }
}
