//! What a widget is to the host: the readings it listens to, its own
//! settings and menu, and how it takes the shared look. Applications describe
//! theirs with a [`Spec`].

use crate::monitor::{Reading, Topic};
use crate::theme::Theme;
use slint::PlatformError;

pub trait Widget {
    /// The readings this widget shows, if it monitors anything.
    fn topic(&self) -> Option<Topic> {
        None
    }
    /// All the readings it shows, for one that shows several.
    fn topics(&self) -> Vec<Topic> {
        self.topic().into_iter().collect()
    }
    fn update(&self, _reading: &Reading) {}
    /// The widget's own settings from `[widgets.<id>]`: after it is created,
    /// when the configuration is reloaded and after [`store`] saved a change.
    fn configure(&self, _options: &Options) {}
    /// Called with each sample while the widget can be seen, and soon after
    /// [`wake`]. For a widget that gathers its own data off the UI thread.
    fn poll(&self) {}
    /// Its own entries for the menu shown when it is right-clicked.
    fn menu(&self) -> Vec<MenuItem> {
        Vec::new()
    }
    /// One of its [`Widget::menu`] entries was chosen.
    fn choose(&self, _id: u32) {}
    fn apply_theme(&self, theme: &Theme);
    fn set_state(&self, editing: bool, paused: bool);
    fn show(&self) -> Result<(), PlatformError>;
}

pub struct Spec {
    /// Key in the configuration file.
    pub id: &'static str,
    /// Shown in menus.
    pub name: &'static str,
    /// Whether the widget is shown when the configuration does not say. A
    /// widget added in an update is usually off, so it does not appear unasked.
    pub default_enabled: bool,
    pub default_size: (f32, f32),
    pub min_size: (f32, f32),
    pub create: fn() -> Result<Box<dyn Widget>, PlatformError>,
}

/// An entry of a widget's right-click menu. Ids are the widget's own, from 1
/// up to [`MenuItem::MAX_ID`].
#[derive(Clone, Debug, PartialEq)]
pub enum MenuItem {
    Item { id: u32, label: String, checked: bool, enabled: bool },
    Submenu { label: String, items: Vec<MenuItem> },
    Separator,
}

impl MenuItem {
    pub const MAX_ID: u32 = 0x7fff;

    pub fn item(id: u32, label: impl Into<String>) -> Self {
        MenuItem::Item { id, label: label.into(), checked: false, enabled: true }
    }
    pub fn check(id: u32, label: impl Into<String>, checked: bool) -> Self {
        MenuItem::Item { id, label: label.into(), checked, enabled: true }
    }
    /// Greyed out, for information.
    pub fn note(label: impl Into<String>) -> Self {
        MenuItem::Item { id: 0, label: label.into(), checked: false, enabled: false }
    }
    pub fn submenu(label: impl Into<String>, items: Vec<MenuItem>) -> Self {
        MenuItem::Submenu { label: label.into(), items }
    }
}

/// A widget's settings: the keys of its `[widgets.<id>]` table. Values of the
/// wrong type read as absent.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub(crate) table: toml_edit::Table,
    /// Everything under `[widgets]`.
    pub(crate) widgets: toml_edit::Table,
}

impl Options {
    pub fn text(&self, key: &str) -> Option<&str> {
        self.table.get(key)?.as_str()
    }
    pub fn number(&self, key: &str) -> Option<f64> {
        let v = self.table.get(key)?;
        v.as_float().or_else(|| v.as_integer().map(|n| n as f64))
    }
    pub fn flag(&self, key: &str) -> Option<bool> {
        self.table.get(key)?.as_bool()
    }
    /// The texts in a list; anything else in it is left out.
    pub fn list(&self, key: &str) -> Option<Vec<String>> {
        Some(self.table.get(key)?.as_array()?.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
    }
    /// The settings of the widget `id`, for something that shows the same data.
    pub fn of_widget(&self, id: &str) -> Options {
        let table = self.widgets.get(id).and_then(|w| w.as_table_like());
        let table = table.map(|t| t.iter().map(|(k, v)| (k.to_owned(), v.clone())).collect()).unwrap_or_default();
        Options { table, widgets: Default::default() }
    }
}

/// A change to one of a widget's settings.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    Text(String),
    Number(f64),
    Flag(bool),
    List(Vec<String>),
    Remove,
}

/// Saves settings of the widget `id` to the configuration file, then calls
/// its [`Widget::configure`]. Applied once the current message has been
/// handled, so it is safe from a Slint callback.
pub fn store(id: &'static str, changes: Vec<(&'static str, Setting)>) {
    crate::host::store_settings(id, changes);
}

/// Opens one of [`crate::app::App::popups`] beside the docked strip, or closes
/// it if it is open. Its middle is at `at`, in the strip's own units, as near
/// as the screen allows. It also closes when it loses the keyboard focus.
pub fn toggle_popup(id: &'static str, at: f32) {
    defer(move || crate::host::toggle_popup(id, at));
}

/// Runs `f` on the UI thread once the current message has been handled: for
/// work that must not happen inside a Slint callback, such as opening a dialog.
pub fn defer(f: impl FnOnce() + 'static) {
    crate::host::defer(Box::new(f));
}

/// Asks the host to [`Widget::poll`] soon. Callable from any thread.
pub fn wake() {
    crate::host::wake();
}

/// Pushes shared appearance into a Slint `Theme` global (from
/// `ui/theme.slint`). Each application compiles its own Slint code, so this
/// is a macro over whichever generated `Theme` type it is given.
#[macro_export]
macro_rules! push_theme {
    ($global:expr, $theme:expr) => {{
        let (g, t) = (&$global, &$theme);
        g.set_surface_opacity(t.surface_opacity);
        g.set_radius(t.corner_radius);
        g.set_interface_scale(t.interface_scale);
        g.set_font(t.font.into());
        let rgba = |(r, g, b, a)| $crate::slint::Color::from_argb_u8(a, r, g, b);
        g.set_accent($crate::slint::Color::from_rgb_u8(t.accent.0, t.accent.1, t.accent.2));
        g.set_secondary(rgba(t.secondary));
        g.set_border(rgba(t.border));
        g.set_animate(t.animate);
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
