"""flyout.base — shared plumbing for the waybar flyouts (calendar + system panels).

Import this module BEFORE anything that touches gi: gtk4-layer-shell has to be
loaded ahead of libwayland-client, which for Python means LD_PRELOAD, so the
process re-executes itself once with it set.
"""
import glob
import os
import re
import signal
import sys
import warnings

_lib = next(iter(glob.glob("/usr/lib*/libgtk4-layer-shell.so")), None)
if _lib is None:
    sys.exit("flyout: libgtk4-layer-shell.so not found (install gtk4-layer-shell)")
if _lib not in os.environ.get("LD_PRELOAD", ""):
    # Fallback only: the entry points already set LD_PRELOAD in their shebang,
    # which saves a whole interpreter start.
    os.environ["LD_PRELOAD"] = ":".join(p for p in (_lib, os.environ.get("LD_PRELOAD", "")) if p)
    os.execv(sys.executable, [sys.executable] + sys.argv)

# Desktop portals are not used here and probing them costs ~190 ms per launch.
if "no-portals" not in os.environ.get("GDK_DEBUG", ""):
    os.environ["GDK_DEBUG"] = ",".join(p for p in (os.environ.get("GDK_DEBUG", ""), "no-portals") if p)

import gi  # noqa: E402

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Gtk4LayerShell", "1.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402
from gi.repository import Gtk4LayerShell as LayerShell  # noqa: E402

warnings.filterwarnings("ignore", category=gi.PyGIDeprecationWarning)

# Geometry: waybar is `margin-top 6` + `height 34`, `margin-right 10`.
BAR_BOTTOM = 40
BAR_RIGHT = 10
GAP = 8                  # space between the bar and the card

RUNTIME = os.environ.get("XDG_RUNTIME_DIR", "/tmp")
ENTRYPOINTS = ("sys-panel", "calendar-popup")

# Used only if colors.css is missing or incomplete.
FALLBACK = {
    "surface_container": "#2b2b2b", "surface_bright": "#3a3a3a", "on_surface": "#e6e6e6",
    "on_surface_variant": "#b0b0b0", "primary": "#88c0d0", "on_primary": "#1b1b1b",
    "secondary": "#a3be8c", "tertiary": "#ebcb8b", "error": "#bf616a",
    "outline_variant": "#555555",
}


def load_palette():
    pal = dict(FALLBACK)
    try:
        text = open(os.path.expanduser("~/.config/waybar/colors.css")).read()
    except OSError:
        return pal
    for name, val in re.findall(r"@define-color\s+(\w+)\s+(#[0-9a-fA-F]{6})\s*;", text):
        pal[name] = val
    return pal


def rgba(hex_color, alpha):
    h = hex_color.lstrip("#")
    r, g, b = (int(h[i:i + 2], 16) for i in (0, 2, 4))
    return f"rgba({r},{g},{b},{alpha})"


def base_css(p):
    card = rgba(p["surface_container"], 0.97)
    return f"""
window.scrim {{ background-color: rgba(0,0,0,0.01); }}
window.panel {{ background-color: transparent; }}
.card {{
    background-color: {card};
    border: 1px solid {rgba(p['outline_variant'], 0.55)};
    border-radius: 14px;
    box-shadow: 0 6px 16px {rgba('#000000', 0.40)};
    color: {p['on_surface']};
    font-family: "IosevkaTerm Nerd Font", "JetBrainsMono Nerd Font", monospace;
}}
.bbox {{
    border: 1px solid {rgba(p['primary'], 0.60)};
    border-radius: 8px; padding: 16px 14px 10px 14px;
}}
.bbox-title {{
    background-color: {card}; color: {p['primary']};
    font-weight: 700; font-size: 13px; padding: 0 7px;
}}
.bbox-sub {{
    background-color: {card}; color: {p['on_surface_variant']};
    font-size: 12px; padding: 0 7px;
}}
.dim {{ color: {p['on_surface_variant']}; }}
.big {{ font-size: 34px; font-weight: 700; }}
.mid {{ font-size: 20px; font-weight: 700; }}
.hdr {{ color: {p['primary']}; font-weight: 700; font-size: 12px; }}
.cell {{ font-size: 13px; }}
.small {{ font-size: 12px; }}
.hot1 {{ color: {p['tertiary']}; }}
.hot2 {{ color: {p['error']}; font-weight: 700; }}
.up {{ color: {p['secondary']}; }}
.down {{ color: {p['primary']}; }}
"""


def _flyout_pids():
    """{name: pid} of the flyouts currently open; stale pid files are cleaned."""
    found = {}
    for path in glob.glob(f"{RUNTIME}/flyout-*.pid"):
        try:
            pid = int(open(path).read().strip())
            cmd = open(f"/proc/{pid}/cmdline").read()
        except (OSError, ValueError):
            cmd = ""
        if "python" in cmd and any(e in cmd for e in ENTRYPOINTS):
            found[os.path.basename(path)[len("flyout-"):-len(".pid")]] = pid
        elif not cmd:
            try:
                os.remove(path)
            except OSError:
                pass
    return found


def acquire(name):
    """Single flyout at a time. Same name already open -> close it and exit (toggle)."""
    for other, pid in _flyout_pids().items():
        if pid == os.getpid():
            continue
        try:
            os.kill(pid, signal.SIGTERM)
        except OSError:
            pass
        if other == name:
            sys.exit(0)


class Flyout:
    """Floating card under the bar. Subclasses fill `build`, and optionally `tick`/`on_key`.

    Plain windows + a GLib main loop: a Gtk.Application would register on D-Bus
    on every launch (~90 ms) for nothing, since single-instance is the pid file."""
    name = "flyout"
    width = None          # fixed content width in px, or None
    pad_v, pad_h = 22, 28
    refresh_ms = 0        # >0: call tick() every refresh_ms while open
    first_tick_ms = 60    # first data right after the card maps; panels needing two samples wait longer

    def __init__(self):
        self.loop = GLib.MainLoop()

    # ── hooks ──
    def build(self, inner):
        raise NotImplementedError

    def tick(self):
        pass

    def on_key(self, key):
        return False

    def extra_css(self, palette):
        return ""

    # ── lifecycle ──
    def run(self, _argv=None):
        Gtk.init()
        self.activate()
        self.loop.run()
        return 0

    def activate(self):
        self.pidfile = f"{RUNTIME}/flyout-{self.name}.pid"
        with open(self.pidfile, "w") as f:
            f.write(str(os.getpid()))
        GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signal.SIGTERM, self._quit)

        self.palette = load_palette()
        from . import widgets
        widgets.set_palette(self.palette)
        provider = Gtk.CssProvider()
        provider.load_from_string(base_css(self.palette) + self.extra_css(self.palette))
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

        self.scrim = self._make_scrim()
        self.panel = self._make_panel()
        # The panel must map after the scrim to sit on top: chain on the scrim's map
        # instead of a fixed delay.
        self.scrim.connect("map", lambda *_: GLib.idle_add(self._present_panel))
        self.scrim.present()
        if self.refresh_ms:
            GLib.timeout_add(self.first_tick_ms, self._first_tick)

    def _present_panel(self):
        self.panel.present()
        return False

    def _first_tick(self):
        self._safe_tick()
        GLib.timeout_add(self.refresh_ms, self._safe_tick)
        return False

    def _safe_tick(self):
        try:
            self.tick()
        except Exception as exc:      # a sensor hiccup must not kill the panel
            print(f"flyout {self.name}: tick failed: {exc!r}", file=sys.stderr)
        return True

    def _quit(self, *_):
        try:
            os.remove(self.pidfile)
        except OSError:
            pass
        self.loop.quit()
        return False

    # ── windows ──
    def _make_scrim(self):
        """Full-screen invisible layer: any click outside the card closes the panel."""
        win = Gtk.Window()
        win.add_css_class("scrim")
        LayerShell.init_for_window(win)
        LayerShell.set_namespace(win, f"flyout-{self.name}-scrim")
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
        win = Gtk.Window()
        win.add_css_class("panel")
        LayerShell.init_for_window(win)
        LayerShell.set_namespace(win, f"flyout-{self.name}")
        LayerShell.set_layer(win, LayerShell.Layer.OVERLAY)
        LayerShell.set_anchor(win, LayerShell.Edge.TOP, True)
        LayerShell.set_anchor(win, LayerShell.Edge.RIGHT, True)
        LayerShell.set_margin(win, LayerShell.Edge.TOP, BAR_BOTTOM)
        LayerShell.set_exclusive_zone(win, -1)
        LayerShell.set_keyboard_mode(win, LayerShell.KeyboardMode.EXCLUSIVE)

        self.card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.card.add_css_class("card")
        # Transparent room around the card so its shadow is not clipped.
        self.card.set_margin_top(GAP)
        self.card.set_margin_bottom(22)
        self.card.set_margin_start(22)
        self.card.set_margin_end(BAR_RIGHT)
        self.inner = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        self.inner.set_margin_top(self.pad_v)
        self.inner.set_margin_bottom(self.pad_v)
        self.inner.set_margin_start(self.pad_h)
        self.inner.set_margin_end(self.pad_h)
        if self.width:
            self.inner.set_size_request(self.width, -1)
        self.card.append(self.inner)
        self.build(self.inner)

        keys = Gtk.EventControllerKey()
        keys.connect("key-pressed", self._on_key)
        win.add_controller(keys)
        win.set_child(self.card)
        return win

    def _on_key(self, _ctrl, keyval, _code, _state):
        key = Gdk.keyval_name(keyval)
        if key in ("Escape", "q"):
            self._quit()
            return True
        return bool(self.on_key(key))


def run(cls):
    acquire(cls.name)
    sys.exit(cls().run())
