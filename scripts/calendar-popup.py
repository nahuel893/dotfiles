#!/usr/bin/env -S LD_PRELOAD=/usr/lib/libgtk4-layer-shell.so python3
"""calendar-popup.py — floating month calendar for the waybar clock.

A Windows 11 style flyout: rounded translucent card, big date header, month
grid with a vertical slide between months. Built on scripts/flyout/base.py,
colors come from the matugen palette in ~/.config/waybar/colors.css.

Usage: calendar-popup.py [toggle]
  Running it while the panel is open closes it. Esc, a click outside the card
  or the clock click again also close it.

Keys: Left/Up/PgUp = previous month, Right/Down/PgDn = next month,
      t/Home = today, Esc/q = close. Mouse wheel changes month too.
"""
import calendar
import datetime as dt
import os
import sys

sys.pycache_prefix = os.path.expanduser("~/.cache/dotfiles-flyout")   # bytecode cache outside the repo
sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from flyout.base import Flyout, rgba, run  # noqa: E402  (re-execs with LD_PRELOAD before gi)
from gi.repository import GLib, Gtk  # noqa: E402

MONTHS = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio",
          "agosto", "septiembre", "octubre", "noviembre", "diciembre"]
WEEKDAYS = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"]
WEEKDAYS_SHORT = ["Lu", "Ma", "Mi", "Ju", "Vi", "Sá", "Do"]
SLIDE_MS = 220


class Calendar(Flyout):
    name = "calendar"

    def __init__(self):
        super().__init__()
        self.today = dt.date.today()
        self.selected = self.today
        self.view = (self.today.year, self.today.month)
        self.cells = {}
        self._last_scroll = 0
        self._page = 0

    def extra_css(self, p):
        return f"""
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

    def build(self, inner):
        inner.set_spacing(10)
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
        for text, css, cb in (("Hoy", "today-btn", lambda *_: self.go_today()),
                              ("", "nav", lambda *_: self.shift(-1)),
                              ("", "nav", lambda *_: self.shift(+1))):
            b = Gtk.Button(label=text)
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

        self._show_month(*self.view, direction=0)
        self._refresh_header()

        scroll = Gtk.EventControllerScroll.new(Gtk.EventControllerScrollFlags.VERTICAL)
        scroll.connect("scroll", self._on_scroll)
        self.card.add_controller(scroll)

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

    def on_key(self, key):
        if key in ("Left", "Up", "Page_Up"):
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
    run(Calendar)
