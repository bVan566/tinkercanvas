//! What an application tells the engine about itself. Each application has
//! its own entry point and passes its [`App`] to [`crate::launch`].

use crate::config::ConfigStore;
use crate::native::glass::Glass;
use crate::theme::Theme;
use crate::widgets::Spec;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

pub struct App {
    /// Shown in the tray tooltip, menus and window titles. Also names the
    /// "Start with Windows" entry.
    pub name: &'static str,
    /// Folder under `%APPDATA%` for the configuration, log and data of an
    /// installed copy. A portable copy keeps them beside the program instead.
    pub folder: &'static str,
    /// The widgets this application offers, in default stacking order.
    pub widgets: &'static [Spec],
    /// What Stealth Mode shows instead of the widgets: strips docked to a
    /// screen edge, as thick as their `default_size` is high. Their ids are
    /// `stealth.<name>`, which is also their section in the configuration.
    /// Without any, the application has no Stealth Mode.
    pub stealth: &'static [Spec],
    /// Panels opened beside those strips with [`crate::widgets::toggle_popup`],
    /// of their `default_size`. One exists only while it is open.
    pub popups: &'static [Spec],
    /// The commented `config.toml` written on first run; also the defaults.
    pub template: &'static str,
    pub log_file: &'static str,
    /// Session-wide single-instance lock.
    pub lock: &'static str,
    /// Class of the hidden host window; a second launch finds the first by it.
    pub host_class: &'static str,
    /// Premultiplied ARGB pixels of the tray and window icon at a size. Without
    /// one, the tray shows three bars in the accent colour.
    pub emblem: Option<fn(u32) -> Vec<u32>>,
    /// An application window and its work, if the application has one.
    pub module: Option<&'static (dyn Module + Sync)>,
}

/// What the host gives a module when it starts.
pub struct Services {
    /// The module's own folder beside the configuration file.
    pub data_dir: PathBuf,
    pub config: Rc<RefCell<ConfigStore>>,
    pub theme: Theme,
    /// For [`crate::native::app_window::AppWindow::set_glass`], where
    /// [`Theme::glass`] asks for it; none if this PC cannot blur.
    pub glass: Option<Rc<Glass>>,
    /// Queues a value for [`Module::message`]. Callable from any thread.
    pub post: fn(usize),
}

/// An application's own window and background work, driven by the host from
/// its single UI thread.
pub trait Module {
    /// Folder name for the module's data, beside the configuration file.
    fn data_folder(&self) -> &'static str;
    /// Runs once before the configuration is read, for moving data left by
    /// an earlier version.
    fn prepare(&self, _config: &Path) {}
    /// Starts the module if it is not running.
    fn start(&self, services: Services);
    /// Saves and closes.
    fn stop(&self);
    /// Called with the host's tick while the desktop is visible.
    fn tick(&self) {}
    /// Draws the module's window. Returns whether it wants another frame.
    fn draw(&self) -> bool {
        false
    }
    /// The computer came back from being locked or covered.
    fn resumed(&self) {}
    /// Appearance changed, or the configuration was reloaded.
    fn refresh(&self, _theme: &Theme, _reloaded: bool) {}
    /// A value queued with [`Services::post`].
    fn message(&self, _value: usize) {}
    /// Opens the window, from the tray or a second launch.
    fn open(&self);
    fn about(&self);
    /// The tray item that opens the window; "Open <name>" if `None`.
    fn menu_label(&self) -> Option<&'static str> {
        None
    }
    /// Whether an ordinary launch (not `--background`) opens the window.
    /// Asked after [`Module::prepare`].
    fn open_at_launch(&self) -> bool {
        true
    }
    /// Further windows and things to do, each with its own tray item with this
    /// label, below the one that opens the main window.
    fn windows(&self) -> &'static [&'static str] {
        &[]
    }
    /// Opens the window, or does the thing, with this index in [`Module::windows`].
    fn open_window(&self, _index: usize) {}
    /// An item for every widget's right-click menu that opens the window
    /// there, through [`Module::open_for`]; none if `None`.
    fn widget_menu_label(&self) -> Option<&'static str> {
        None
    }
    /// Opens the window at what concerns the widget with this id.
    fn open_for(&self, _widget: &'static str) {
        self.open();
    }
}

static APP: OnceLock<&'static App> = OnceLock::new();

pub fn app() -> &'static App {
    APP.get().copied().unwrap_or(&STANDIN)
}

pub(crate) fn set(app: &'static App) {
    let _ = APP.set(app);
}

/// Stands in where no application was launched, as in unit tests.
static STANDIN: App = App {
    name: "Engine",
    folder: "TinkerCanvas Engine",
    widgets: &[],
    stealth: &[],
    popups: &[],
    template: "[appearance]\n[monitoring]\n",
    log_file: "engine.log",
    lock: "Local\\TinkerCanvasEngineStandIn",
    host_class: "TinkerCanvasEngineStandIn",
    emblem: None,
    module: None,
};
