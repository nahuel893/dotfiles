"""flyout.widgets — btop-style building blocks: titled boxes, braille dot graphs,
segmented meters and a process table. Everything follows the matugen palette."""
import collections
import math

from . import base as _base  # noqa: F401  (guarantees the LD_PRELOAD re-exec ran before gi)
import cairo
from gi.repository import Gtk, Pango

_P = {}
TAU = 2 * math.pi


def set_palette(p):
    _P.clear()
    _P.update(p)


def _rgb(name_or_hex):
    h = _P.get(name_or_hex, name_or_hex).lstrip("#")
    return tuple(int(h[i:i + 2], 16) / 255 for i in (0, 2, 4))


def _lerp(a, b, t):
    return tuple(a[i] + (b[i] - a[i]) * t for i in range(3))


def ramp(colors, t):
    """Color at t in 0..1. colors=None -> heat (primary -> tertiary -> error);
    colors=('a','b') -> palette gradient a -> b."""
    t = min(max(t, 0.0), 1.0)
    if colors is None:
        lo, mid, hi = _rgb("primary"), _rgb("tertiary"), _rgb("error")
        return _lerp(lo, mid, t * 2) if t < 0.5 else _lerp(mid, hi, (t - 0.5) * 2)
    return _lerp(_rgb(colors[0]), _rgb(colors[1]), t)


def nice(v, floor=1.0):
    v = max(v, floor)
    mag = 10 ** math.floor(math.log10(v))
    for m in (1, 2, 5, 10):
        if v <= m * mag:
            return m * mag
    return v


class Graph(Gtk.DrawingArea):
    """btop-like braille dot graph (one dot column per sample, newest on the right).
    mirror=True draws a second series growing downward from a middle baseline."""
    DX = DY = 4.0
    RADIUS = 1.4
    MID_GAP = 6.0

    def __init__(self, samples=150, rows=7, mirror=False, fixed_max=None, min_scale=1.0,
                 fmt=None, colors=None, colors2=None):
        super().__init__()
        self.samples, self.rows, self.mirror = samples, rows, mirror
        self.fixed_max, self.min_scale, self.fmt = fixed_max, min_scale, fmt
        self.colors, self.colors2 = colors, colors2
        self.series = [collections.deque([0.0] * samples, maxlen=samples)
                       for _ in range(2 if mirror else 1)]
        half = rows * self.DY
        self.set_content_width(int(samples * self.DX))
        self.set_content_height(int(half * 2 + self.MID_GAP) if mirror else int(half))
        self.set_draw_func(self._draw)

    def push(self, *values):
        for s, v in zip(self.series, values):
            s.append(float(v))
        self.queue_draw()

    def _draw(self, _area, cr, w, h):
        peak = max(max(s) for s in self.series)
        scale = self.fixed_max or nice(peak, self.min_scale)
        dim = _rgb("on_surface")
        half = self.rows * self.DY
        for si, series in enumerate(self.series):
            modes = self.colors if si == 0 else self.colors2
            for i, v in enumerate(series):
                filled = 0 if v <= 0 else max(1, round(min(v / scale, 1.0) * self.rows))
                x = i * self.DX + self.DX / 2
                for j in range(self.rows):
                    if self.mirror:
                        y = half - (j + 0.5) * self.DY if si == 0 \
                            else half + self.MID_GAP + (j + 0.5) * self.DY
                    else:
                        y = h - (j + 0.5) * self.DY
                    if j < filled:
                        cr.set_source_rgba(*ramp(modes, j / max(1, self.rows - 1)), 1.0)
                    else:
                        cr.set_source_rgba(*dim, 0.07)
                    cr.arc(x, y, self.RADIUS, 0, TAU)
                    cr.fill()
        if self.fmt:
            cr.set_source_rgba(*dim, 0.55)
            cr.select_font_face("IosevkaTerm Nerd Font", cairo.FONT_SLANT_NORMAL,
                                cairo.FONT_WEIGHT_NORMAL)
            cr.set_font_size(11)
            cr.move_to(3, 11)
            cr.show_text(self.fmt(scale))


class Meter(Gtk.DrawingArea):
    """Segmented horizontal bar (btop style). set(0..1)."""
    SEG, GAP, H = 5.0, 2.0, 10.0

    def __init__(self, colors=None):
        super().__init__()
        self.value, self.colors = 0.0, colors
        self.set_hexpand(True)
        self.set_content_height(14)
        self.set_content_width(40)
        self.set_draw_func(self._draw)

    def set(self, v):
        self.value = min(max(float(v), 0.0), 1.0)
        self.queue_draw()

    def _draw(self, _area, cr, w, h):
        pitch = self.SEG + self.GAP
        n = max(2, int(w // pitch))
        filled = round(self.value * n)
        dim = _rgb("on_surface")
        y = (h - self.H) / 2
        for i in range(n):
            if i < filled:
                cr.set_source_rgba(*ramp(self.colors, i / (n - 1)), 1.0)
            else:
                cr.set_source_rgba(*dim, 0.08)
            cr.rectangle(i * pitch, y, self.SEG, self.H)
            cr.fill()


class MeterRow(Gtk.Box):
    """name | segmented meter | value text"""

    def __init__(self, name, name_w=4, val_w=8, colors=None, css="cell"):
        super().__init__(spacing=8)
        self.name = Gtk.Label(label=name, xalign=0, width_chars=name_w)
        self.name.add_css_class("dim")
        self.name.add_css_class(css)
        self.meter = Meter(colors)
        self.val = Gtk.Label(xalign=1, width_chars=val_w)
        self.val.add_css_class(css)
        for w in (self.name, self.meter, self.val):
            self.append(w)

    def set(self, frac, text):
        self.meter.set(frac)
        self.val.set_label(text)


class Table(Gtk.Grid):
    """Fixed-size table updated in place.
    cols: [(title, width_chars, xalign)] or [(title, width_chars, xalign, expand)];
    the column flagged `expand` takes the spare width."""

    def __init__(self, cols, rows):
        super().__init__(column_spacing=14, row_spacing=3)
        self.cells = []
        cols = [tuple(c) + (False,) * (4 - len(c)) for c in cols]
        for c, (title, wc, xa, expand) in enumerate(cols):
            head = Gtk.Label(label=title, xalign=xa, width_chars=wc)
            head.add_css_class("hdr")
            head.set_hexpand(expand)
            self.attach(head, c, 0, 1, 1)
        for r in range(rows):
            row = []
            for c, (_t, wc, xa, expand) in enumerate(cols):
                lbl = Gtk.Label(xalign=xa, width_chars=wc, max_width_chars=wc if not expand else 60)
                lbl.set_ellipsize(Pango.EllipsizeMode.END)
                lbl.add_css_class("cell")
                lbl.set_hexpand(expand)
                self.attach(lbl, c, r + 1, 1, 1)
                row.append(lbl)
            self.cells.append(row)

    def update(self, rows, heat_col=None):
        """rows: [(texts, level)] with level 0/1/2 coloring `heat_col`."""
        for r, row in enumerate(self.cells):
            texts, level = rows[r] if r < len(rows) else (["" for _ in row], 0)
            for c, lbl in enumerate(row):
                lbl.set_label(texts[c])
                for cls in ("hot1", "hot2"):
                    lbl.remove_css_class(cls)
            if heat_col is not None and level:
                row[heat_col].add_css_class(f"hot{level}")


class TBox(Gtk.Overlay):
    """btop box: rounded frame with the title cut into the top border."""

    def __init__(self, title, child, sub=""):
        super().__init__()
        frame = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        frame.add_css_class("bbox")
        frame.set_margin_top(9)
        child.set_hexpand(True)
        frame.append(child)
        self.set_child(frame)
        self._title = Gtk.Label(label=title, halign=Gtk.Align.START, valign=Gtk.Align.START)
        self._title.add_css_class("bbox-title")
        self._title.set_margin_start(16)
        self._sub = Gtk.Label(label=sub, halign=Gtk.Align.END, valign=Gtk.Align.START)
        self._sub.add_css_class("bbox-sub")
        self._sub.set_margin_end(16)
        for lbl in (self._title, self._sub):
            lbl.set_can_target(False)
            self.add_overlay(lbl)

    def set_title(self, t):
        self._title.set_label(t)

    def set_sub(self, t):
        self._sub.set_label(t)


def label(text="", css=(), xalign=0.0, **kw):
    lbl = Gtk.Label(label=text, xalign=xalign, **kw)
    for c in ([css] if isinstance(css, str) else css):
        lbl.add_css_class(c)
    return lbl
