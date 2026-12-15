//! Resolves configured appearance against Windows preferences.

use crate::config::Appearance;

/// What the widgets should actually look like right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub accent: (u8, u8, u8),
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
            surface_opacity,
            corner_radius: a.corner_radius,
            interface_scale: a.interface_scale,
            animate: a.animations && sys.animations,
            glass,
            font: sys.font,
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
}
