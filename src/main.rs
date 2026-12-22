//! TinkerCanvas: lightweight desktop widgets for Windows 11.
//! Your desktop. Your canvas.
#![windows_subsystem = "windows"]

mod credentials;
mod files;
mod month;
mod picture;
mod settings;
mod stealth;
mod wallpaper;
mod widgets;

use engine::app::App;

/// A build with the `dev` feature runs beside an installed copy.
const DEV: bool = cfg!(feature = "dev");

static TINKERCANVAS: App = App {
    name: if DEV { "TinkerCanvas Dev" } else { "TinkerCanvas" },
    folder: if DEV { "TinkerCanvas Dev" } else { "TinkerCanvas" },
    widgets: widgets::CATALOG,
    stealth: stealth::SURFACES,
    popups: stealth::POPUPS,
    template: include_str!("../assets/config.toml"),
    log_file: "tinkercanvas.log",
    lock: if DEV { "Local\\TinkerCanvasDev" } else { "Local\\TinkerCanvas" },
    host_class: if DEV { "TinkerCanvasDevHost" } else { "TinkerCanvasHost" },
    emblem: None,
    module: Some(&settings::SettingsModule),
};

fn main() {
    engine::introduce(&TINKERCANVAS);
    // Run by the uninstaller, after TinkerCanvas was closed.
    if std::env::args_os().nth(1).is_some_and(|a| a == "--uninstall") {
        return wallpaper::leave();
    }
    if !wallpaper::saver::answer() {
        engine::launch(&TINKERCANVAS);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn template_matches_defaults() {
        let problems = engine::config::template_problems(super::TINKERCANVAS.template);
        assert!(problems.is_empty(), "{problems:?}");
    }
}
