//! What an application tells the engine about itself. Each application has
//! its own entry point and passes its [`App`] to [`crate::launch`].

use crate::config::ConfigStore;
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
    template: "[appearance]\n[monitoring]\n",
    log_file: "engine.log",
    lock: "Local\\TinkerCanvasEngineStandIn",
    host_class: "TinkerCanvasEngineStandIn",
    emblem: None,
    module: None,
};
