//! Colors: KeyboardPOP's own, or those of the theme of Omarchy or AshlarOS

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

/// Red, green, blue and how solid it is, each from 0 to 1
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f64; 4]);

impl Color {
    pub const BLACK: Color = Color([0.0, 0.0, 0.0, 1.0]);
    pub const WHITE: Color = Color([1.0, 1.0, 1.0, 1.0]);
    pub const NONE: Color = Color([0.0; 4]);

    pub const fn new(rgb: u32) -> Self {
        Self([(rgb >> 16 & 255) as f64 / 255.0, (rgb >> 8 & 255) as f64 / 255.0, (rgb & 255) as f64 / 255.0, 1.0])
    }

    /// From "#rrggbb", or "#rrggbbaa" with how solid it is
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#').filter(|digits| [6, 8].contains(&digits.len()))?;
        let color = Self::new(u32::from_str_radix(digits.get(..6)?, 16).ok()?);
        let alpha = if digits.len() == 8 { u8::from_str_radix(digits.get(6..)?, 16).ok()? } else { 255 };
        Some(color.alpha(f64::from(alpha) / 255.0))
    }

    pub fn alpha(self, alpha: f64) -> Self {
        let [r, g, b, _] = self.0;
        Self([r, g, b, alpha])
    }

    pub fn mix(self, other: Color, part: f64) -> Self {
        Self(std::array::from_fn(|i| self.0[i] + (other.0[i] - self.0[i]) * part))
    }

    fn range(self) -> (f64, f64) {
        let [r, g, b, _] = self.0;
        (r.min(g).min(b), r.max(g).max(b))
    }

    pub fn lightness(self) -> f64 {
        (self.range().0 + self.range().1) / 2.0
    }

    /// Brighter by this factor; what would be more than full brightness makes it paler instead.
    pub fn lighter(self, factor: f64) -> Self {
        let (least, most) = self.range();
        if most == 0.0 {
            return self;
        }
        let (value, saturation) = (most * factor, (most - least) / most);
        let (value, saturation) = if value > 1.0 { (1.0, (saturation - (value - 1.0)).max(0.0)) } else { (value, saturation) };
        let [r, g, b, a] = self.0;
        // 0 for the strongest of the three, 1 for the weakest
        let weakness = |c: f64| if most > least { (most - c) / (most - least) } else { 0.0 };
        let [r, g, b] = [r, g, b].map(|c| value * (1.0 - saturation * weakness(c)));
        Self([r, g, b, a])
    }

    pub fn darker(self, factor: f64) -> Self {
        let [r, g, b, a] = self.0;
        Self([r / factor, g / factor, b / factor, a])
    }

    /// Black or white, whichever reads better on it (WCAG relative luminance)
    pub fn text_on(self) -> Self {
        let linear = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let [r, g, b, _] = self.0;
        if 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b) > 0.179 { Self::BLACK } else { Self::WHITE }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub background: Color,
    pub strip: Color,
    pub key_top: Color,
    pub key_bottom: Color,
    pub action_top: Color,
    pub action_bottom: Color,
    pub pressed_top: Color,
    pub pressed_bottom: Color,
    pub key_edge: Color,
    pub label: Color,
    pub hint: Color,
    pub divider: Color,
    pub error: Color,
    pub accent: Color,
    pub accent_text: Color,
    /// The light on the upper edge of a key, like on glass
    pub gloss: Color,
}

const ACCENT: Color = Color::new(0xffd60a);

/// KeyboardPOP's own look, after the dark keyboard of iOS
fn classic(accent: Color) -> Palette {
    Palette {
        background: Color::new(0x151517),
        strip: Color::new(0x1d1d20),
        key_top: Color::new(0x3a3a40),
        key_bottom: Color::new(0x2e2e33),
        action_top: Color::new(0x27272b),
        action_bottom: Color::new(0x202024),
        pressed_top: Color::new(0x55555c),
        pressed_bottom: Color::new(0x47474e),
        key_edge: Color::new(0x08080a),
        label: Color::new(0xf2f2f4),
        hint: Color::new(0x8e8e93),
        divider: Color::new(0x38383d),
        error: Color::new(0xff6961),
        accent,
        accent_text: accent.text_on(),
        gloss: Color::NONE,
    }
}

type Named = HashMap<String, Color>;

/// `name = "#rrggbb"` lines
fn named_colors(text: &str) -> Named {
    let line = |line: &str| {
        let (name, value) = line.split_once('=')?;
        let name = name.trim();
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') {
            return None;
        }
        let color = Color::parse(value.trim_start().strip_prefix(['"', '\''])?.split_once(['"', '\''])?.0)?;
        Some((name.to_string(), color))
    };
    text.lines().filter_map(line).collect()
}

fn palette(omarchy: bool, colors: &Named) -> Palette {
    let accent = colors.get("accent").copied().unwrap_or(ACCENT);
    let (true, Some(&bg), Some(&fg)) = (omarchy, colors.get("background"), colors.get("foreground")) else { return classic(accent) };
    let pick = |name: &str, otherwise: Color| colors.get(name).copied().unwrap_or(otherwise);
    let light = bg.lightness() > 0.5;
    // Older themes only name background and foreground; the rest comes from these. The keyboard's base sits a step
    // darker than the theme's background, and the keys stand off it: raised a step lighter on a dark theme,
    // near-white cards on a light one.
    let base = pick("dark_background", if light { bg.mix(fg, 0.1) } else { bg.mix(Color::BLACK, 0.2) });
    let darker = pick("darker_background", if light { bg.mix(fg, 0.2) } else { bg.mix(Color::BLACK, 0.4) });
    let face = if light { bg.mix(Color::WHITE, 0.7) } else { pick("lighter_background", bg.mix(fg, 0.12)) };
    // A theme that is made for the keyboard, too, names these itself.
    Palette {
        background: pick("keyboard", base),
        strip: pick("strip", bg),
        key_top: pick("key_top", face),
        key_bottom: pick("key_bottom", face.mix(base, 0.25)),
        action_top: pick("action_top", face.mix(base, 0.55)),
        action_bottom: pick("action_bottom", face.mix(base, 0.7)),
        pressed_top: pick("pressed_top", face.mix(fg, 0.28)),
        pressed_bottom: pick("pressed_bottom", face.mix(fg, 0.18)),
        key_edge: pick("key_edge", if light { darker.mix(fg, 0.15) } else { darker.darker(1.4) }),
        label: pick("bright_foreground", fg),
        hint: pick("dark_foreground", fg.mix(bg, 0.45)),
        divider: bg.mix(fg, 0.2),
        error: pick("red", Color::new(0xff6961)),
        accent,
        accent_text: accent.text_on(),
        gloss: pick("gloss", Color::NONE),
    }
}

/// The theme, which is looked at again whenever the keyboard shows, and every second while it does
pub struct Theme {
    /// The first one that is there counts.
    files: Vec<PathBuf>,
    colors: Named,
    omarchy: bool,
    pub palette: Palette,
    /// How round corners are: as round as Hyprland's, otherwise sharp like Omarchy's
    pub radius: f64,
}

impl Theme {
    pub fn new(files: Vec<PathBuf>, style: &str) -> Self {
        let mut theme = Self { files, colors: Named::new(), omarchy: true, palette: classic(ACCENT), radius: 0.0 };
        theme.set_style(style);
        theme.look();
        theme
    }

    pub fn style(&self) -> &'static str {
        if self.omarchy { "omarchy" } else { "classic" }
    }

    pub fn set_style(&mut self, style: &str) {
        self.omarchy = style != "classic";
        self.palette = palette(self.omarchy, &self.colors);
    }

    /// Reads the theme's colors again.
    pub fn look(&mut self) {
        let colors = named_colors(&self.files.iter().find_map(|file| fs::read_to_string(file).ok()).unwrap_or_default());
        if colors != self.colors {
            self.colors = colors;
            self.palette = palette(self.omarchy, &self.colors);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_its_own_look() {
        let theme = Theme::new(vec!["/nowhere/colors.toml".into()], "omarchy");
        assert_eq!((theme.palette, theme.radius, theme.style()), (classic(ACCENT), 0.0, "omarchy"));
        assert_eq!(theme.palette.accent_text, Color::BLACK);
        // An accent alone does not make a theme.
        assert_eq!(palette(true, &named_colors("accent = \"#0000ff\"")).key_top, Color::new(0x3a3a40));
        assert_eq!(palette(true, &named_colors("accent = \"#0000ff\"")).accent_text, Color::WHITE);
    }

    #[test]
    fn follows_the_colors_of_omarchy() {
        let text = "accent = \"#7aa2f7\"\n background= '#1a1b26' # night\nforeground = \"#a9b1d6\"\nlighter_background = \"#24283b\"\nBad = \"#ffffff\"\nred = \"#12\"\n";
        let colors = named_colors(text);
        assert_eq!(colors.len(), 4);
        let dark = palette(true, &colors);
        assert_eq!((dark.strip, dark.key_top, dark.accent), (Color::new(0x1a1b26), Color::new(0x24283b), Color::new(0x7aa2f7)));
        assert_eq!(dark.error, Color::new(0xff6961));
        assert!(dark.background.lightness() < dark.strip.lightness() && dark.key_edge.lightness() < dark.background.lightness());
        assert_eq!(palette(false, &colors).strip, Color::new(0x1d1d20));
        let light = palette(true, &named_colors("background = \"#eff1f5\"\nforeground = \"#4c4f69\""));
        assert!(light.key_top.lightness() > light.strip.lightness() && light.background.lightness() < light.strip.lightness());
        assert_eq!(light.label, Color::new(0x4c4f69));
    }

    #[test]
    fn a_theme_can_name_the_colors_of_the_keys() {
        let colors = named_colors("background = \"#101010\"\nforeground = \"#eeeeee\"\nkeyboard = \"#20202080\"\nkey_top = \"#334455\"\ngloss = \"#ffffff2\"");
        let palette = palette(true, &colors);
        assert_eq!(palette.background, Color::new(0x202020).alpha(128.0 / 255.0));
        assert_eq!((palette.key_top, palette.gloss), (Color::new(0x334455), Color::NONE));
    }

    #[test]
    fn makes_colors_lighter_and_darker() {
        let near = |a: Color, b: u32| a.0.iter().zip(Color::new(b).0).all(|(a, b)| (a - b).abs() < 0.006);
        // As QColor does it
        assert!(near(Color::new(0x7aa2f7).lighter(1.12), 0x94b6ff), "{:?}", Color::new(0x7aa2f7).lighter(1.12).0.map(|c| c * 255.0));
        assert!(near(Color::new(0x7aa2f7).darker(1.25), 0x6282c6));
        assert_eq!(Color::BLACK.lighter(1.12), Color::BLACK);
    }
}
