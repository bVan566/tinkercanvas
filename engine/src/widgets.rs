//! What a widget is to the host: the readings it listens to, and how it
//! takes the shared look. Applications describe theirs with a [`Spec`].

use crate::monitor::{Reading, Topic};
use crate::theme::Theme;
use slint::PlatformError;

pub trait Widget {
    /// The readings this widget shows, if it monitors anything.
    fn topic(&self) -> Option<Topic> {
        None
    }
    fn update(&self, _reading: &Reading) {}
    fn apply_theme(&self, theme: &Theme);
    fn set_state(&self, editing: bool, paused: bool);
    fn show(&self) -> Result<(), PlatformError>;
}

pub struct Spec {
    /// Key in the configuration file.
    pub id: &'static str,
    pub default_size: (f32, f32),
    pub min_size: (f32, f32),
    pub create: fn() -> Result<Box<dyn Widget>, PlatformError>,
}

/// Pushes shared appearance into a Slint `Theme` global (from
/// `ui/theme.slint`). Each application compiles its own Slint code, so this
/// is a macro over whichever generated `Theme` type it is given.
#[macro_export]
macro_rules! push_theme {
    ($global:expr, $theme:expr) => {{
        let (g, t) = (&$global, &$theme);
        g.set_accent($crate::slint::Color::from_rgb_u8(t.accent.0, t.accent.1, t.accent.2));
        g.set_surface_opacity(t.surface_opacity);
        g.set_radius(t.corner_radius);
        g.set_interface_scale(t.interface_scale);
        g.set_animate(t.animate);
        g.set_font(t.font.into());
    }};
}

/// The [`Widget`] methods every widget shares, for a struct whose `$field` is
/// its Slint component and whose application's generated `Theme` is `$theme`.
#[macro_export]
macro_rules! theme_glue {
    ($field:ident, $theme:ty) => {
        fn apply_theme(&self, t: &$crate::theme::Theme) {
            $crate::push_theme!(self.$field.global::<$theme>(), t);
        }
        fn set_state(&self, editing: bool, paused: bool) {
            let g = self.$field.global::<$theme>();
            g.set_editing(editing);
            g.set_paused(paused);
        }
        fn show(&self) -> Result<(), $crate::slint::PlatformError> {
            self.$field.show()
        }
    };
}
