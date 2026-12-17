//! Design tokens and the glass levels.
//!
//! Protea draws its panels as frosted glass when the hardware can afford
//! it. There are four looks, from most to least expensive:
//!
//! | Level     | Blur | Panel opacity | Used when                               |
//! |-----------|------|---------------|-----------------------------------------|
//! | GlassPro  | 32px | 0.55          | Full tier with a GPU                    |
//! | Glass     | 20px | 0.65          | Recommended tier with a GPU             |
//! | GlassLite | 0px  | 0.80          | No blur: tinted see-through panels only |
//! | Solid     | 0px  | 1.00          | Minimum tier, no GPU, or "reduce        |
//! |           |      |               | transparency" switched on               |
//!
//! Text must stay readable over any wallpaper, so [`contrast_report`]
//! checks every text colour against the panel colour blended over both a
//! pure-black and a pure-white wallpaper (after the level's backdrop
//! dimming, see [`GlassLevel::backdrop_brightness`]) and reports the worse
//! of the two.

use crate::HardwareTier;
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GlassLevel {
    Solid,
    GlassLite,
    Glass,
    GlassPro,
}

impl GlassLevel {
    pub const ALL: [GlassLevel; 4] = [
        GlassLevel::Solid,
        GlassLevel::GlassLite,
        GlassLevel::Glass,
        GlassLevel::GlassPro,
    ];

    pub fn id(self) -> &'static str {
        match self {
            GlassLevel::Solid => "solid",
            GlassLevel::GlassLite => "glass-lite",
            GlassLevel::Glass => "glass",
            GlassLevel::GlassPro => "glass-pro",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        GlassLevel::ALL.into_iter().find(|level| level.id() == id)
    }

    /// Background blur radius in logical pixels.
    pub fn blur_px(self) -> u8 {
        match self {
            GlassLevel::Solid | GlassLevel::GlassLite => 0,
            GlassLevel::Glass => 20,
            GlassLevel::GlassPro => 32,
        }
    }

    /// Panel opacity, 0-100.
    pub fn panel_opacity(self) -> u8 {
        match self {
            GlassLevel::Solid => 100,
            GlassLevel::GlassLite => 80,
            GlassLevel::Glass => 65,
            GlassLevel::GlassPro => 55,
        }
    }

    /// Brightness (0-100) the compositor applies to the blurred wallpaper
    /// behind a panel. The blurred levels let more wallpaper through, so
    /// they dim it to keep text readable over a bright picture; the dimming
    /// happens in the same shader pass as the blur, at no extra cost.
    pub fn backdrop_brightness(self) -> u8 {
        match self {
            GlassLevel::Solid | GlassLevel::GlassLite => 100,
            GlassLevel::Glass | GlassLevel::GlassPro => 50,
        }
    }
}

/// What the level choice depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayFacts {
    pub tier: HardwareTier,
    /// A GPU with working OpenGL ES 2 / Vulkan (not llvmpipe).
    pub gpu_accelerated: bool,
    /// Accessibility switch.
    pub reduce_transparency: bool,
    /// The current mode asked for power saving (Office) or battery is low.
    pub power_saving: bool,
}

/// The richest level the PC can afford, capped by an optional user choice.
pub fn choose_level(facts: DisplayFacts, user_choice: Option<GlassLevel>) -> GlassLevel {
    if facts.reduce_transparency {
        return GlassLevel::Solid;
    }
    let best = match (facts.tier, facts.gpu_accelerated) {
        (HardwareTier::Minimum, _) | (_, false) => GlassLevel::Solid,
        (HardwareTier::Recommended, true) => GlassLevel::Glass,
        (HardwareTier::Full, true) => GlassLevel::GlassPro,
    };
    let best = if facts.power_saving {
        best.min(GlassLevel::GlassLite)
    } else {
        best
    };
    match user_choice {
        Some(choice) => choice.min(best),
        None => best,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn parse(hex: &str) -> Option<Self> {
        let hex = hex.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(Rgb(byte(0)?, byte(2)?, byte(4)?))
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// WCAG 2 relative luminance.
    pub fn luminance(self) -> f64 {
        let channel = |c: u8| {
            let c = c as f64 / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.0) + 0.7152 * channel(self.1) + 0.0722 * channel(self.2)
    }

    /// `self` drawn at `opacity` (0-100) over `under`.
    pub fn over(self, under: Rgb, opacity: u8) -> Rgb {
        let a = opacity.min(100) as u32;
        let mix =
            |top: u8, bottom: u8| ((top as u32 * a + bottom as u32 * (100 - a) + 50) / 100) as u8;
        Rgb(
            mix(self.0, under.0),
            mix(self.1, under.1),
            mix(self.2, under.2),
        )
    }
}

/// WCAG 2 contrast ratio, 1.0-21.0.
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (a.luminance(), b.luminance());
    let (light, dark) = if la > lb { (la, lb) } else { (lb, la) };
    (light + 0.05) / (dark + 0.05)
}

/// WCAG AA for normal text.
pub const MIN_TEXT_CONTRAST: f64 = 4.5;

/// The colour tokens the shell's CSS is generated from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub panel: Rgb,
    pub text: Rgb,
    pub text_muted: Rgb,
    pub accent_text: Rgb,
    pub corner_radius: u8,
}

impl Tokens {
    pub fn dark() -> Self {
        Tokens {
            panel: Rgb(0x14, 0x16, 0x1c),
            text: Rgb(0xf4, 0xf5, 0xf7),
            text_muted: Rgb(0xc2, 0xc6, 0xcf),
            accent_text: Rgb(0xff, 0xb4, 0xa2),
            corner_radius: 14,
        }
    }

    /// Reads `key = "#rrggbb"` / `corner_radius = 14` lines over the
    /// defaults. Unknown keys and bad values are errors and change nothing.
    pub fn with_file(&self, text: &str) -> Result<Tokens, String> {
        let mut tokens = self.clone();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("line {}: expected key = value", number + 1))?;
            let (key, value) = (key.trim(), value.trim().trim_matches('"'));
            let colour =
                || Rgb::parse(value).ok_or_else(|| format!("line {}: bad colour", number + 1));
            match key {
                "panel" => tokens.panel = colour()?,
                "text" => tokens.text = colour()?,
                "text_muted" => tokens.text_muted = colour()?,
                "accent_text" => tokens.accent_text = colour()?,
                "corner_radius" => {
                    tokens.corner_radius = value
                        .parse::<u8>()
                        .ok()
                        .filter(|r| *r <= 32)
                        .ok_or_else(|| format!("line {}: radius must be 0-32", number + 1))?
                }
                other => return Err(format!("line {}: unknown key {other:?}", number + 1)),
            }
        }
        Ok(tokens)
    }

    /// GTK CSS for one level.
    pub fn css(&self, level: GlassLevel) -> String {
        let opacity = level.panel_opacity() as f64 / 100.0;
        let Rgb(r, g, b) = self.panel;
        format!(
            ".protea-panel {{ background-color: rgba({r}, {g}, {b}, {opacity:.2}); \
             color: {}; border-radius: {}px; }}\n\
             .protea-muted {{ color: {}; }}\n\
             .protea-accent-text {{ color: {}; }}\n",
            self.text.to_hex(),
            self.corner_radius,
            self.text_muted.to_hex(),
            self.accent_text.to_hex(),
        )
    }

    /// The worst-case contrast of each text colour on the panel, over a
    /// black and a white wallpaper, at one glass level.
    pub fn worst_contrasts(&self, level: GlassLevel) -> [(&'static str, f64); 3] {
        let opacity = level.panel_opacity();
        let brightest = (255 * level.backdrop_brightness() as u32 / 100) as u8;
        let backgrounds = [
            self.panel.over(Rgb(0, 0, 0), opacity),
            self.panel
                .over(Rgb(brightest, brightest, brightest), opacity),
        ];
        let worst = |text: Rgb| {
            backgrounds
                .iter()
                .map(|bg| contrast_ratio(text, *bg))
                .fold(f64::INFINITY, f64::min)
        };
        [
            ("text", worst(self.text)),
            ("text_muted", worst(self.text_muted)),
            ("accent_text", worst(self.accent_text)),
        ]
    }
}

/// A plain-text contrast report for every level; returns the report and
/// whether everything passed WCAG AA.
pub fn contrast_report(tokens: &Tokens) -> (String, bool) {
    let mut report = String::from("level       token        worst ratio  result\n");
    let mut all_pass = true;
    for level in GlassLevel::ALL {
        for (name, ratio) in tokens.worst_contrasts(level) {
            let pass = ratio >= MIN_TEXT_CONTRAST;
            all_pass &= pass;
            let _ = writeln!(
                report,
                "{:<11} {:<12} {:>6.2}:1     {}",
                level.id(),
                name,
                ratio,
                if pass { "pass" } else { "FAIL" }
            );
        }
    }
    (report, all_pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(tier: HardwareTier, gpu: bool) -> DisplayFacts {
        DisplayFacts {
            tier,
            gpu_accelerated: gpu,
            reduce_transparency: false,
            power_saving: false,
        }
    }

    #[test]
    fn level_follows_hardware_and_switches() {
        assert_eq!(
            choose_level(facts(HardwareTier::Minimum, true), None),
            GlassLevel::Solid
        );
        assert_eq!(
            choose_level(facts(HardwareTier::Full, false), None),
            GlassLevel::Solid
        );
        assert_eq!(
            choose_level(facts(HardwareTier::Recommended, true), None),
            GlassLevel::Glass
        );
        assert_eq!(
            choose_level(facts(HardwareTier::Full, true), None),
            GlassLevel::GlassPro
        );
        // A user can pick less, never more than the PC can afford.
        assert_eq!(
            choose_level(facts(HardwareTier::Full, true), Some(GlassLevel::GlassLite)),
            GlassLevel::GlassLite
        );
        assert_eq!(
            choose_level(
                facts(HardwareTier::Recommended, true),
                Some(GlassLevel::GlassPro)
            ),
            GlassLevel::Glass
        );
        let mut f = facts(HardwareTier::Full, true);
        f.power_saving = true;
        assert_eq!(choose_level(f, None), GlassLevel::GlassLite);
        f.reduce_transparency = true;
        assert_eq!(
            choose_level(f, Some(GlassLevel::GlassPro)),
            GlassLevel::Solid
        );
    }

    #[test]
    fn contrast_maths_matches_wcag() {
        let black = Rgb(0, 0, 0);
        let white = Rgb(255, 255, 255);
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(white, white) - 1.0).abs() < 0.001);
        // #767676 on white is the classic 4.54:1.
        assert!((contrast_ratio(Rgb(0x76, 0x76, 0x76), white) - 4.54).abs() < 0.01);
        assert_eq!(Rgb(200, 0, 0).over(white, 50), Rgb(228, 128, 128));
    }

    #[test]
    fn default_tokens_pass_aa_at_every_level() {
        let (report, pass) = contrast_report(&Tokens::dark());
        assert!(pass, "{report}");
        assert_eq!(report.lines().count(), 1 + 4 * 3);
    }

    #[test]
    fn a_pale_panel_fails_the_report() {
        let mut tokens = Tokens::dark();
        tokens.panel = Rgb(0x90, 0x90, 0x90);
        let (report, pass) = contrast_report(&tokens);
        assert!(!pass);
        assert!(report.contains("FAIL"));
    }

    #[test]
    fn token_file_overrides_and_rejects() {
        let base = Tokens::dark();
        let t = base
            .with_file("# comment\npanel = \"#000000\"\ncorner_radius = 8\n")
            .unwrap();
        assert_eq!(t.panel, Rgb(0, 0, 0));
        assert_eq!(t.corner_radius, 8);
        assert!(base.with_file("panel = red").is_err());
        assert!(base.with_file("corner_radius = 99").is_err());
        assert!(base.with_file("shadow = \"#000000\"").is_err());
        assert_eq!(
            GlassLevel::from_id("glass-lite"),
            Some(GlassLevel::GlassLite)
        );
    }

    #[test]
    fn css_carries_opacity() {
        let css = Tokens::dark().css(GlassLevel::Glass);
        assert!(css.contains("rgba(20, 22, 28, 0.65)"));
        assert!(Tokens::dark().css(GlassLevel::Solid).contains("1.00)"));
    }
}
