//! Resolves configured appearance against Windows preferences.

use crate::config::Appearance;
use crate::palette::Palette;

/// Red, green, blue, alpha.
pub type Rgba = (u8, u8, u8, u8);

/// The standard look's, as in `theme.slint`.
const SECONDARY: Rgba = (0xff, 0xff, 0xff, 0xa6);
const BORDER: Rgba = (0xff, 0xff, 0xff, 0x26);
const WALLPAPER_BORDER_ALPHA: u8 = 0x66;

/// What the widgets should actually look like right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub accent: (u8, u8, u8),
    /// A second series beside the accent, such as uploads.
    pub secondary: Rgba,
    pub border: Rgba,
    pub surface_opacity: f32,
    pub corner_radius: f32,
    pub interface_scale: f32,
    pub animate: bool,
    pub glass: bool,
    pub font: &'static str,
}

/// Surface opacity when Windows allows transparency but blur is unavailable:
/// wallpaper detail must not compete with the text.
const UNBLURRED_MIN_OPACITY: f32 = 0.82;

pub struct SystemLook {
    pub transparency: bool,
    pub animations: bool,
    pub blur_available: bool,
    pub font: &'static str,
}

impl Theme {
    pub fn resolve(a: &Appearance, sys: &SystemLook) -> Self {
        let glass = a.glass && sys.transparency && sys.blur_available;
        let surface_opacity = match (sys.transparency, glass) {
            (false, _) => 1.0,
            (true, true) => a.surface_opacity,
            (true, false) => a.surface_opacity.max(UNBLURRED_MIN_OPACITY),
        };
        Self {
            accent: a.accent,
            secondary: SECONDARY,
            border: BORDER,
            surface_opacity,
            corner_radius: a.corner_radius,
            interface_scale: a.interface_scale,
            animate: a.animations && sys.animations,
            glass,
            font: sys.font,
        }
    }

    /// Takes the wallpaper's colours, or with `None` returns to the configured ones.
    pub fn paint(&mut self, a: &Appearance, palette: Option<Palette>) {
        (self.accent, self.secondary, self.border) = match palette {
            Some(Palette { accent: (r, g, b), secondary: (r2, g2, b2) }) => {
                ((r, g, b), (r2, g2, b2, 0xff), (r, g, b, WALLPAPER_BORDER_ALPHA))
            }
            None => (a.accent, SECONDARY, BORDER),
        };
    }

    /// This theme with its colours part of the way from another's, at 0 to 1.
    pub fn blended(&self, from: &Theme, t: f32) -> Self {
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        let mix4 = |a: Rgba, b: Rgba| (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2), mix(a.3, b.3));
        let (a, b) = (from.accent, self.accent);
        Self {
            accent: (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2)),
            secondary: mix4(from.secondary, self.secondary),
            border: mix4(from.border, self.border),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_preferences_win() {
        let a = Appearance::default();
        let sys =
            |transparency, blur_available| SystemLook { transparency, animations: false, blur_available, font: "" };
        let t = Theme::resolve(&a, &sys(false, true));
        assert!(!t.glass && !t.animate && t.surface_opacity == 1.0);
        let t = Theme::resolve(&a, &sys(true, false));
        assert!(!t.glass && t.surface_opacity == UNBLURRED_MIN_OPACITY);
        assert!(Theme::resolve(&a, &sys(true, true)).glass);
    }

    #[test]
    fn painting_is_undone_exactly() {
        let a = Appearance { accent: (1, 2, 3), ..Default::default() };
        let sys = SystemLook { transparency: true, animations: true, blur_available: true, font: "" };
        let plain = Theme::resolve(&a, &sys);
        let mut t = plain.clone();
        t.paint(&a, Some(Palette { accent: (9, 9, 9), secondary: (8, 8, 8) }));
        assert_eq!((t.accent, t.secondary), ((9, 9, 9), (8, 8, 8, 255)));
        assert_eq!(t.blended(&plain, 0.0), plain);
        assert_eq!(t.blended(&plain, 1.0), t);
        assert_eq!(t.blended(&plain, 0.5).accent, (5, 6, 6));
        t.paint(&a, None);
        assert_eq!(t, plain);
    }
}
