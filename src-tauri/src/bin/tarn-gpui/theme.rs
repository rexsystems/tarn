//! Design tokens: the CSS custom properties of `src/app.css` (`:root`,
//! `[data-theme='light']`, `[data-theme='oled']`) and the accent painter of
//! `src/lib/contrast.ts`, so every colour matches the webview app.

use gpui::{hsla, rgb, rgba, Hsla, Rgba};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Dark,
    Light,
    Oled,
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub mode: Mode,
    pub bg: Hsla,
    pub bg_side: Hsla,
    pub bg_elev: Hsla,
    pub bg_player: Hsla,
    pub bg_hover: Hsla,
    pub bg_active: Hsla,
    pub line: Hsla,
    pub line_2: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub text_3: Hsla,
    pub accent: Hsla,
    pub accent_rgb: [u8; 3],
    pub accent_fg: Hsla,
    pub accent_fg_rgb: [u8; 3],
    pub accent_dim: Hsla,
    pub danger: Hsla,
    /// `--shadow` alpha (0 12px 40px rgba(0,0,0,a)).
    pub shadow_a: f32,
    /// Glass strength 0..=100 (0 = opaque surfaces).
    pub glass: u8,
    pub floating: bool,
}

pub fn hex(c: u32) -> Hsla {
    rgb(c).into()
}

pub fn rgba8(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a }.into()
}

pub fn white_a(a: f32) -> Hsla {
    hsla(0., 0., 1., a)
}

pub fn black_a(a: f32) -> Hsla {
    hsla(0., 0., 0., a)
}

/// `color-mix(in srgb, a p%, b)`.
pub fn mix(a: Hsla, b: Hsla, p: f32) -> Hsla {
    let a: Rgba = a.into();
    let b: Rgba = b.into();
    let q = 1. - p;
    // Premultiplied mix like CSS color-mix with alpha.
    let aa = a.a * p + b.a * q;
    if aa <= 0. {
        return hsla(0., 0., 0., 0.);
    }
    let ch = |x: f32, y: f32| (x * a.a * p + y * b.a * q) / aa;
    Rgba { r: ch(a.r, b.r), g: ch(a.g, b.g), b: ch(a.b, b.b), a: aa }.into()
}

pub fn with_alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

pub const DEFAULT_ACCENT: [u8; 3] = [224, 164, 90];

fn lum(r: f32, g: f32, b: f32) -> f32 {
    let lin = |c: f32| {
        let s = c / 255.;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

fn ratio(l1: f32, l2: f32) -> f32 {
    (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
}

fn shade(rgb: [f32; 3], to: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| (rgb[i] + (to[i] - rgb[i]) * t).round())
}

/// `paintAccent` from contrast.ts: (accent, foreground).
pub fn paint_accent(c: [u8; 3]) -> ([u8; 3], [u8; 3]) {
    let dark = [20., 19., 18.];
    let light = [245., 243., 240.];
    let mut rgb = c.map(|x| x as f32);
    let mut l = lum(rgb[0], rgb[1], rgb[2]);
    if l > 0.85 {
        rgb = shade(rgb, dark, 0.28);
        l = lum(rgb[0], rgb[1], rgb[2]);
    } else if l < 0.08 {
        rgb = shade(rgb, light, 0.28);
        l = lum(rgb[0], rgb[1], rgb[2]);
    }
    let fg = if ratio(l, 0.) >= ratio(l, 1.) { dark } else { light };
    let fgl = lum(fg[0], fg[1], fg[2]);
    let mut guard = 0;
    while ratio(l, fgl) < 4.5 && guard < 16 {
        guard += 1;
        let to = if fgl > l { dark } else { light };
        rgb = shade(rgb, to, 0.12);
        l = lum(rgb[0], rgb[1], rgb[2]);
    }
    (rgb.map(|x| x as u8), fg.map(|x| x as u8))
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

impl Theme {
    pub fn new(mode: Mode, accent: Option<[u8; 3]>, glass: u8, floating: bool) -> Self {
        let mut t = match mode {
            Mode::Dark | Mode::Oled => Theme {
                mode,
                bg: hex(0x0c0b0a),
                bg_side: hex(0x11110f),
                bg_elev: hex(0x181715),
                bg_player: hex(0x141312),
                bg_hover: white_a(0.05),
                bg_active: white_a(0.08),
                line: white_a(0.07),
                line_2: white_a(0.12),
                text: hex(0xf5f3f0),
                text_2: hex(0xc9c6c0),
                text_3: hex(0x9a9791),
                accent: hex(0xe0a45a),
                accent_rgb: DEFAULT_ACCENT,
                accent_fg: hex(0x1a1208),
                accent_fg_rgb: [0x1a, 0x12, 0x08],
                accent_dim: rgba8(224, 164, 90, 0.18),
                danger: hex(0xe07a6e),
                shadow_a: 0.45,
                glass,
                floating,
            },
            Mode::Light => Theme {
                mode,
                bg: hex(0xf7f5f2),
                bg_side: hex(0xefece7),
                bg_elev: hex(0xffffff),
                bg_player: hex(0xf1eee9),
                bg_hover: black_a(0.05),
                bg_active: black_a(0.08),
                line: black_a(0.08),
                line_2: black_a(0.14),
                text: hex(0x171512),
                text_2: hex(0x46423c),
                text_3: hex(0x6f6a62),
                accent: hex(0xe0a45a),
                accent_rgb: DEFAULT_ACCENT,
                accent_fg: hex(0x1a1208),
                accent_fg_rgb: [0x1a, 0x12, 0x08],
                accent_dim: rgba8(224, 164, 90, 0.18),
                danger: hex(0xe07a6e),
                shadow_a: 0.16,
                glass,
                floating,
            },
        };
        if mode == Mode::Oled {
            t.bg = hex(0x000000);
            t.bg_side = hex(0x000000);
            t.bg_elev = hex(0x0e0e0e);
            t.bg_player = hex(0x000000);
            t.line = white_a(0.08);
        }
        if let Some(c) = accent {
            let (a, fg) = paint_accent(c);
            t.accent_rgb = a;
            t.accent = rgba8(a[0], a[1], a[2], 1.);
            t.accent_dim = rgba8(a[0], a[1], a[2], 0.18);
            t.accent_fg = rgba8(fg[0], fg[1], fg[2], 1.);
            t.accent_fg_rgb = fg;
        }
        t
    }

    pub fn is_light(&self) -> bool {
        self.mode == Mode::Light
    }

    /// `rgba(var(--accent-rgb), a)`.
    pub fn accent_a(&self, a: f32) -> Hsla {
        let [r, g, b] = self.accent_rgb;
        rgba8(r, g, b, a)
    }

    /// theme.ts `paintGlass`: `--glass-mix` as 0..1 (share of the surface kept).
    pub fn glass_mix(&self) -> f32 {
        (90. - self.glass as f32 / 100. * 52.).max(32.).round() / 100.
    }

    /// `--glass-mix-main`.
    pub fn glass_mix_main(&self) -> f32 {
        ((self.glass_mix() * 100.) - 14.).max(24.) / 100.
    }

    /// `linear-gradient(--glass-wash) over color-mix(base m%, transparent)`;
    /// the surface itself when glass is off.
    pub fn glass_surface(&self, base: Hsla, main: bool) -> Hsla {
        if self.glass == 0 {
            return base;
        }
        let m = if main { self.glass_mix_main() } else { self.glass_mix() };
        let b: Rgba = base.into();
        let [ar, ag, ab] = self.accent_rgb;
        let wa = 0.04;
        let ba = b.a * m;
        let a = wa + ba * (1. - wa);
        let ch = |w: f32, x: f32| (w * wa + x * ba * (1. - wa)) / a;
        Rgba { r: ch(ar as f32 / 255., b.r), g: ch(ag as f32 / 255., b.g), b: ch(ab as f32 / 255., b.b), a }.into()
    }

    /// `--glass-edge`: color-mix(accent 18%, --line).
    pub fn glass_edge(&self) -> Hsla {
        mix(self.accent, self.line, 0.18)
    }

    /// The fullscreen player keeps the dark tokens even in light mode.
    pub fn np(&self) -> Theme {
        if self.mode != Mode::Light {
            let mut t = self.clone();
            if self.mode == Mode::Oled {
                t.bg = hex(0x000000);
            }
            return t;
        }
        let mut d = Theme::new(Mode::Dark, None, self.glass, self.floating);
        d.accent = self.accent;
        d.accent_rgb = self.accent_rgb;
        d.accent_fg = self.accent_fg;
        d.accent_fg_rgb = self.accent_fg_rgb;
        d.accent_dim = self.accent_dim;
        d
    }

    /// Scrollbar thumb (`scrollbar-color`).
    pub fn scroll_thumb(&self) -> Hsla {
        if self.is_light() {
            black_a(0.22)
        } else {
            white_a(0.18)
        }
    }

    pub fn shadow_color(&self) -> Hsla {
        black_a(self.shadow_a)
    }
}

impl gpui::Global for Theme {}

#[allow(dead_code)]
pub fn rgba_u32(c: u32) -> Hsla {
    rgba(c).into()
}

/// `color-mix(in srgb, c k%, transparent)`: scales the alpha.
pub fn fade(c: Hsla, k: f32) -> Hsla {
    Hsla { a: c.a * k, ..c }
}
