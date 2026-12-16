//! TinkerCanvas: lightweight desktop widgets for Windows 11.
//! Your desktop. Your canvas.
#![windows_subsystem = "windows"]

mod widgets;

use engine::app::App;

static TINKERCANVAS: App = App {
    name: "TinkerCanvas",
    folder: "TinkerCanvas",
    widgets: widgets::CATALOG,
    template: include_str!("../assets/config.toml"),
    log_file: "tinkercanvas.log",
    lock: "Local\\TinkerCanvas",
    host_class: "TinkerCanvasHost",
    emblem: None,
    module: None,
};

fn main() {
    engine::launch(&TINKERCANVAS);
}

#[cfg(test)]
mod tests {
    #[test]
    fn template_matches_defaults() {
        let problems = engine::config::template_problems(super::TINKERCANVAS.template);
        assert!(problems.is_empty(), "{problems:?}");
    }
}
