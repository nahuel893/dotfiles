#!/usr/bin/env python3
"""calendar-popup.py — floating month calendar for the waybar clock.

A Windows 11 style flyout: rounded translucent card, big date header, month
grid with a vertical slide between months. Colors come from the matugen
palette in ~/.config/waybar/colors.css, so every theme switch is picked up the
next time the panel opens.

Usage: calendar-popup.py [toggle]
  Running it while the panel is open closes it. Esc, a click outside the card
  or the clock click again also close it.

Keys: Left/Up/PgUp = previous month, Right/Down/PgDn = next month,
      t/Home = today, Esc/q = close. Mouse wheel changes month too.
"""
import calendar
import datetime as dt
import glob
import os
import re
import signal
import sys

# gtk4-layer-shell has to be loaded before libwayland-client, which for a
# Python process means LD_PRELOAD. Re-exec once with it set.
_lib = next(iter(glob.glob("/usr/lib*/libgtk4-layer-shell.so")), None)
if _lib is None:
    sys.exit("calendar-popup: libgtk4-layer-shell.so not found (install gtk4-layer-shell)")
if _lib not in os.environ.get("LD_PRELOAD", ""):
    os.environ["LD_PRELOAD"] = ":".join(p for p in (_lib, os.environ.get("LD_PRELOAD", "")) if p)
    os.execv(sys.executable, [sys.executable] + sys.argv)

PIDFILE = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "calendar-popup.pid")


def running_pid():
    """PID of an already-open panel, or None."""
    try:
        pid = int(open(PIDFILE).read().strip())
        if "calendar-popup" in open(f"/proc/{pid}/cmdline").read():
            return pid
    except (OSError, ValueError):
        pass
    return None


# Toggle: a second invocation closes the open panel instead of opening another.
_other = running_pid()
if _other and _other != os.getpid():
    os.kill(_other, signal.SIGTERM)
    sys.exit(0)

import gi  # noqa: E402

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Gtk4LayerShell", "1.0")
from gi.repository import Gdk, Gio, GLib, Gtk  # noqa: E402
from gi.repository import Gtk4LayerShell as LayerShell  # noqa: E402

MONTHS = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio",
          "agosto", "septiembre", "octubre", "noviembre", "diciembre"]
WEEKDAYS = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"]
WEEKDAYS_SHORT = ["Lu", "Ma", "Mi", "Ju", "Vi", "Sá", "Do"]

# Geometry: waybar is `margin-top 6` + `height 34`, `margin-right 10`.
BAR_BOTTOM = 40
BAR_RIGHT = 10
GAP = 8                  # space between the bar and the card
SLIDE_MS = 220

# Used only if colors.css is missing or incomplete.
FALLBACK = {
    "surface_container": "#2b2b2b", "surface_bright": "#3a3a3a", "on_surface": "#e6e6e6",
    "on_surface_variant": "#b0b0b0", "primary": "#88c0d0", "on_primary": "#1b1b1b",
    "outline_variant": "#555555",
}


def load_palette():
    pal = dict(FALLBACK)
    path = os.path.expanduser("~/.config/waybar/colors.css")
    try:
        text = open(path).read()
    except OSError:
        return pal
    for name, val in re.findall(r"@define-color\s+(\w+)\s+(#[0-9a-fA-F]{6})\s*;", text):
        pal[name] = val
    return pal


def rgba(hex_color, alpha):
    h = hex_color.lstrip("#")
    r, g, b = (int(h[i:i + 2], 16) for i in (0, 2, 4))
    return f"rgba({r},{g},{b},{alpha})"


def build_css(p):
    return f"""
window.scrim {{ background-color: rgba(0,0,0,0.01); }}
window.panel {{ background-color: transparent; }}
.card {{
    background-color: {rgba(p['surface_container'], 0.97)};
    border: 1px solid {rgba(p['outline_variant'], 0.55)};
    border-radius: 14px;
    box-shadow: 0 6px 16px {rgba('#000000', 0.40)};
    color: {p['on_surface']};
    font-family: "IosevkaTerm Nerd Font", "JetBrainsMono Nerd Font", sans-serif;
}}
.full-date {{ font-size: 26px; font-weight: 700; }}
.month-title {{ font-size: 17px; font-weight: 700; }}
.sep {{ background-color: {rgba(p['outline_variant'], 0.45)}; min-height: 1px; }}
.weekday {{ font-size: 13px; font-weight: 700; color: {p['on_surface_variant']}; }}
button.nav, button.today-btn {{
    background: transparent; border: none; box-shadow: none; border-radius: 8px;
    color: {p['on_surface']}; padding: 6px 12px; min-height: 0; font-size: 15px;
}}
button.nav:hover, button.today-btn:hover {{ background-color: {rgba(p['on_surface'], 0.10)}; }}
button.today-btn {{ font-weight: 700; color: {p['primary']}; }}
button.day {{
    background: transparent; border: 2px solid transparent; box-shadow: none;
    border-radius: 999px; min-width: 60px; min-height: 60px; padding: 0;
    color: {p['on_surface']}; font-size: 17px;
}}
button.day:hover {{ background-color: {rgba(p['on_surface'], 0.10)}; }}
button.day.other {{ color: {rgba(p['on_surface_variant'], 0.50)}; }}
button.day.selected {{ border-color: {p['primary']}; }}
button.day.today {{
    background-color: {p['primary']}; color: {p['on_primary']}; font-weight: 700;
}}
button.day.today:hover {{ background-color: {rgba(p['primary'], 0.85)}; }}
"""


class Calendar(Gtk.Application):
    def __init__(self):
        super().__init__(application_id="dotfiles.calendar-popup",
                         flags=Gio.ApplicationFlags.NON_UNIQUE)
        self.today = dt.date.today()
        self.selected = self.today
        self.view = (self.today.year, self.today.month)
        self.cells = {}
        self._last_scroll = 0

    # ── lifecycle ──
    def do_activate(self):
        with open(PIDFILE, "w") as f:
            f.write(str(os.getpid()))
        GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, self._quit)

        provider = Gtk.CssProvider()
        provider.load_from_string(build_css(load_palette()))
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

        self.scrim = self._make_scrim()
        self.panel = self._make_panel()
        self.scrim.present()
        GLib.timeout_add(40, self._present_panel)   # panel must map after the scrim to sit on top

    def _present_panel(self):
        self.panel.present()
        return False

    def _quit(self, *_):
        try:
            os.remove(PIDFILE)
        except OSError:
            pass
        self.quit()
        return False

    # ── windows ──
    def _make_scrim(self):
        """Full-screen invisible layer: any click outside the card closes the panel."""
        win = Gtk.Window(application=self)
        win.add_css_class("scrim")
        LayerShell.init_for_window(win)
        LayerShell.set_namespace(win, "calendar-popup-scrim")
        LayerShell.set_layer(win, LayerShell.Layer.OVERLAY)
        for edge in (LayerShell.Edge.TOP, LayerShell.Edge.BOTTOM,
                     LayerShell.Edge.LEFT, LayerShell.Edge.RIGHT):
            LayerShell.set_anchor(win, edge, True)
        LayerShell.set_exclusive_zone(win, -1)
        LayerShell.set_keyboard_mode(win, LayerShell.KeyboardMode.NONE)
        win.set_child(Gtk.Box())
        click = Gtk.GestureClick()
        click.connect("pressed", lambda *_: self._quit())
        win.add_controller(click)
        return win

    def _make_panel(self):
        win = Gtk.Window(application=self)
        win.add_css_class("panel")
        LayerShell.init_for_window(win)
        LayerShell.set_namespace(win, "calendar-popup")
        LayerShell.set_layer(win, LayerShell.Layer.OVERLAY)
        LayerShell.set_anchor(win, LayerShell.Edge.TOP, True)
        LayerShell.set_anchor(win, LayerShell.Edge.RIGHT, True)
        LayerShell.set_margin(win, LayerShell.Edge.TOP, BAR_BOTTOM)
        LayerShell.set_exclusive_zone(win, -1)
        LayerShell.set_keyboard_mode(win, LayerShell.KeyboardMode.EXCLUSIVE)

        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        card.add_css_class("card")
        # Transparent room around the card so its shadow is not clipped.
        card.set_margin_top(GAP)
        card.set_margin_bottom(22)
        card.set_margin_start(22)
        card.set_margin_end(BAR_RIGHT)
        inner = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        inner.set_margin_top(22)
        inner.set_margin_bottom(22)
        inner.set_margin_start(28)
        inner.set_margin_end(28)
        card.append(inner)

        self.full_date = Gtk.Label(xalign=0)
        self.full_date.add_css_class("full-date")
        inner.append(self.full_date)
        sep = Gtk.Box()
        sep.add_css_class("sep")
        inner.append(sep)

        row = Gtk.Box(spacing=4)
        self.month_title = Gtk.Label(xalign=0, hexpand=True)
        self.month_title.add_css_class("month-title")
        row.append(self.month_title)
        for label, css, cb in (("Hoy", "today-btn", lambda *_: self.go_today()),
                               ("", "nav", lambda *_: self.shift(-1)),
                               ("", "nav", lambda *_: self.shift(+1))):
            b = Gtk.Button(label=label)
            b.add_css_class(css)
            b.set_focusable(False)
            b.connect("clicked", cb)
            row.append(b)
        inner.append(row)

        heads = Gtk.Grid(column_homogeneous=True, column_spacing=10)
        for i, name in enumerate(WEEKDAYS_SHORT):
            lbl = Gtk.Label(label=name)
            lbl.add_css_class("weekday")
            heads.attach(lbl, i, 0, 1, 1)
        inner.append(heads)

        self.stack = Gtk.Stack(hhomogeneous=True, vhomogeneous=True,
                               transition_duration=SLIDE_MS)
        self.stack.set_overflow(Gtk.Overflow.HIDDEN)
        inner.append(self.stack)

        self._page = 0
        self._show_month(*self.view, direction=0)
        self._refresh_header()

        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key)
        win.add_controller(keys)
        scroll = Gtk.EventControllerScroll.new(Gtk.EventControllerScrollFlags.VERTICAL)
        scroll.connect("scroll", self._on_scroll)
        card.add_controller(scroll)

        win.set_child(card)
        return win

    # ── month grid ──
    def _build_grid(self, year, month):
        grid = Gtk.Grid(column_homogeneous=True, row_homogeneous=True,
                        column_spacing=10, row_spacing=6)
        weeks = calendar.Calendar(firstweekday=0).monthdatescalendar(year, month)
        while len(weeks) < 6:                       # constant height: no jumping between months
            last = weeks[-1][-1]
            weeks.append([last + dt.timedelta(days=i + 1) for i in range(7)])
        self.cells = {}
        for r, week in enumerate(weeks):
            for c, day in enumerate(week):
                btn = Gtk.Button(label=str(day.day))
                btn.add_css_class("day")
                btn.set_focusable(False)
                if day.month != month:
                    btn.add_css_class("other")
                if day == self.today:
                    btn.add_css_class("today")
                if day == self.selected:
                    btn.add_css_class("selected")
                btn.connect("clicked", self._on_day, day)
                grid.attach(btn, c, r, 1, 1)
                self.cells[day] = btn
        return grid

    def _show_month(self, year, month, direction):
        self.view = (year, month)
        self._page += 1
        grid = self._build_grid(year, month)
        name = f"m{self._page}"
        self.stack.add_named(grid, name)
        self.stack.set_transition_type(
            Gtk.StackTransitionType.NONE if direction == 0 else
            Gtk.StackTransitionType.SLIDE_UP if direction > 0 else
            Gtk.StackTransitionType.SLIDE_DOWN)
        self.stack.set_visible_child_name(name)
        GLib.timeout_add(SLIDE_MS + 60, self._prune, name)
        self.month_title.set_label(f"{MONTHS[month - 1].capitalize()} {year}")

    def _prune(self, keep):
        child = self.stack.get_first_child()
        while child:
            nxt = child.get_next_sibling()
            if self.stack.get_page(child).get_name() != keep:
                self.stack.remove(child)
            child = nxt
        return False

    def _refresh_header(self):
        d = self.selected
        self.full_date.set_label(f"{WEEKDAYS[d.weekday()]}, {d.day} de {MONTHS[d.month - 1]}")

    # ── actions ──
    def shift(self, step):
        y, m = self.view
        m += step
        if m < 1:
            y, m = y - 1, 12
        elif m > 12:
            y, m = y + 1, 1
        self._show_month(y, m, step)

    def go_today(self):
        self.today = dt.date.today()
        self.selected = self.today
        y, m = self.view
        step = 0 if (y, m) == (self.today.year, self.today.month) else \
            (1 if (self.today.year, self.today.month) > (y, m) else -1)
        self._show_month(self.today.year, self.today.month, step)
        self._refresh_header()

    def _on_day(self, _btn, day):
        old = self.cells.get(self.selected)
        self.selected = day
        self._refresh_header()
        if (day.year, day.month) != self.view:
            self._show_month(day.year, day.month, 1 if (day.year, day.month) > self.view else -1)
            return
        if old:
            old.remove_css_class("selected")
        self.cells[day].add_css_class("selected")

    def _on_key(self, _ctrl, keyval, _code, _state):
        key = Gdk.keyval_name(keyval)
        if key in ("Escape", "q"):
            self._quit()
        elif key in ("Left", "Up", "Page_Up"):
            self.shift(-1)
        elif key in ("Right", "Down", "Page_Down"):
            self.shift(+1)
        elif key in ("t", "Home"):
            self.go_today()
        else:
            return False
        return True

    def _on_scroll(self, _ctrl, _dx, dy):
        now = GLib.get_monotonic_time() // 1000
        if now - self._last_scroll < 160 or dy == 0:      # tame touchpad bursts
            return True
        self._last_scroll = now
        self.shift(+1 if dy > 0 else -1)
        return True


if __name__ == "__main__":
    sys.exit(Calendar().run([sys.argv[0]]))
