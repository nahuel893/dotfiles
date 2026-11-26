//! matugen palette from ~/.config/waybar/colors.css and the color math the
//! widgets share (ports of base.load_palette/rgba and widgets.ramp/nice).

use std::collections::HashMap;

/// Used only if colors.css is missing or incomplete.
pub const FALLBACK: &[(&str, &str)] = &[
    ("surface_container", "#2b2b2b"),
    ("surface_bright", "#3a3a3a"),
    ("on_surface", "#e6e6e6"),
    ("on_surface_variant", "#b0b0b0"),
    ("primary", "#88c0d0"),
    ("on_primary", "#1b1b1b"),
    ("secondary", "#a3be8c"),
    ("tertiary", "#ebcb8b"),
    ("error", "#bf616a"),
    ("outline_variant", "#555555"),
];

pub type Rgb = (f64, f64, f64);

#[derive(Debug, Clone)]
pub struct Palette {
    colors: HashMap<String, String>,
}

impl Palette {
    pub fn fallback() -> Self {
        Palette {
            colors: FALLBACK.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    /// Fallback overlaid with every `@define-color name #rrggbb;` in `text`.
    pub fn parse(text: &str) -> Self {
        let mut p = Self::fallback();
        // Same grammar as the Python regex:
        //   @define-color\s+(\w+)\s+(#[0-9a-fA-F]{6})\s*;
        const KEY: &str = "@define-color";
        let mut rest = text;
        while let Some(i) = rest.find(KEY) {
            rest = &rest[i + KEY.len()..];
            if let Some((name, hex)) = parse_define(rest) {
                p.colors.insert(name.to_string(), hex.to_string());
            }
        }
        p
    }

    /// ~/.config/waybar/colors.css, or the fallback when it cannot be read.
    pub fn load() -> Self {
        let home = std::env::var("HOME").unwrap_or_default();
        match std::fs::read_to_string(format!("{home}/.config/waybar/colors.css")) {
            Ok(text) => Self::parse(&text),
            Err(_) => Self::fallback(),
        }
    }

    /// "#rrggbb" for a palette name (panics never: unknown -> on_surface fallback).
    pub fn hex(&self, name: &str) -> &str {
        self.colors.get(name).map(String::as_str).unwrap_or("#e6e6e6")
    }

    /// A palette name or a literal "#rrggbb" as 0..1 floats.
    pub fn rgb(&self, name_or_hex: &str) -> Rgb {
        let h = self.colors.get(name_or_hex).map(String::as_str).unwrap_or(name_or_hex);
        let (r, g, b) = hex_bytes(h);
        (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)
    }
}

/// The part after "@define-color": `\s+(\w+)\s+(#hex6)\s*;`.
fn parse_define(s: &str) -> Option<(&str, &str)> {
    let skip_ws = |s: &str| s.len() - s.trim_start().len();
    let ws = skip_ws(s);
    if ws == 0 {
        return None;
    }
    let s = &s[ws..];
    let name_len = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
    if name_len == 0 {
        return None;
    }
    let (name, s) = s.split_at(name_len);
    let ws = skip_ws(s);
    if ws == 0 {
        return None;
    }
    let s = &s[ws..];
    let hex = s.get(..7)?;
    if !hex.starts_with('#') || !hex[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    s[7..].trim_start().starts_with(';').then_some((name, hex))
}

fn hex_bytes(h: &str) -> (u8, u8, u8) {
    let h = h.trim_start_matches('#');
    let byte = |i: usize| h.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).unwrap_or(0);
    (byte(0), byte(2), byte(4))
}

/// "#rrggbb", alpha -> "rgba(r,g,b,alpha)" for CSS.
pub fn rgba(hex: &str, alpha: f64) -> String {
    let (r, g, b) = hex_bytes(hex);
    format!("rgba({r},{g},{b},{alpha})")
}

/// Color mode of graphs and meters.
#[derive(Debug, Clone, Copy)]
pub enum Ramp {
    /// primary -> tertiary -> error.
    Heat,
    /// Palette gradient a -> b (names or "#rrggbb").
    Grad(&'static str, &'static str),
}

/// Color at t in 0..1 (clamped).
pub fn ramp(p: &Palette, mode: Ramp, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    match mode {
        Ramp::Heat => {
            let (lo, mid, hi) = (p.rgb("primary"), p.rgb("tertiary"), p.rgb("error"));
            if t < 0.5 { lerp(lo, mid, t * 2.0) } else { lerp(mid, hi, (t - 0.5) * 2.0) }
        }
        Ramp::Grad(a, b) => lerp(p.rgb(a), p.rgb(b), t),
    }
}

fn lerp(a: Rgb, b: Rgb, t: f64) -> Rgb {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

/// Round `v` (at least `floor`) up to 1, 2, 5 or 10 times a power of ten.
pub fn nice(v: f64, floor: f64) -> f64 {
    let v = v.max(floor);
    let mag = 10f64.powf(v.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if v <= m * mag {
            return m * mag;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rgb, b: Rgb) -> bool {
        (a.0 - b.0).abs() < 1e-12 && (a.1 - b.1).abs() < 1e-12 && (a.2 - b.2).abs() < 1e-12
    }

    #[test]
    fn parse_define_color_lines() {
        let text = "/* x */\n\
            @define-color primary #AABBCC;\n\
            @define-color  on_surface\t#112233 ;\n\
            @define-color bad #12345;\n\
            @define-color alpha #1122334455;\n\
            @define-color surface-container #010203;\n\
            @define-color error #ff0000;";
        let p = Palette::parse(text);
        assert_eq!(p.hex("primary"), "#AABBCC");
        assert_eq!(p.hex("on_surface"), "#112233");
        assert_eq!(p.hex("error"), "#ff0000");
        // rejected by the Python regex: short hex, 8+ digits, '-' in the name
        assert!(!p.colors.contains_key("bad"));
        assert!(!p.colors.contains_key("alpha"));
        assert_eq!(p.hex("surface_container"), "#2b2b2b");
        assert_eq!(p.hex("tertiary"), "#ebcb8b");
    }

    #[test]
    fn rgba_matches_python() {
        assert_eq!(rgba("#88c0d0", 0.97), "rgba(136,192,208,0.97)");
        assert_eq!(rgba("#000000", 0.4), "rgba(0,0,0,0.4)");
    }

    #[test]
    fn heat_ramp_matches_python() {
        let p = Palette::fallback();
        let cases: &[(f64, Rgb)] = &[
            (-0.5, (0.5333333333333333, 0.7529411764705882, 0.8156862745098039)),
            (0.0, (0.5333333333333333, 0.7529411764705882, 0.8156862745098039)),
            (0.25, (0.7274509803921568, 0.7745098039215685, 0.6803921568627451)),
            (0.5, (0.9215686274509803, 0.796078431372549, 0.5450980392156862)),
            (0.75, (0.8352941176470587, 0.588235294117647, 0.48039215686274506)),
            (1.0, (0.7490196078431373, 0.3803921568627451, 0.41568627450980394)),
            (2.0, (0.7490196078431373, 0.3803921568627451, 0.41568627450980394)),
        ];
        for &(t, want) in cases {
            let got = ramp(&p, Ramp::Heat, t);
            assert!(close(got, want), "heat {t}: {got:?} != {want:?}");
        }
    }

    #[test]
    fn grad_ramp_matches_python() {
        let p = Palette::fallback();
        let got = ramp(&p, Ramp::Grad("secondary", "error"), 0.3);
        assert!(close(got, (0.672156862745098, 0.635686274509804, 0.5090196078431373)), "{got:?}");
    }

    #[test]
    fn nice_matches_python() {
        let cases = [(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (3.0, 1.0, 5.0), (7.0, 1.0, 10.0),
            (12.0, 1.0, 20.0), (250.0, 1.0, 500.0), (999.0, 1.0, 1000.0), (1001.0, 1.0, 2000.0),
            (0.0, 1024.0, 2000.0)];
        for (v, f, want) in cases {
            assert_eq!(nice(v, f), want, "nice({v}, {f})");
        }
    }
}
