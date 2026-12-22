# tinkercanvas-engine

The desktop engine shared by [TinkerCanvas](https://github.com/bVan566/tinkercanvas) and [The Wayfarer's Folio](https://github.com/bVan566/wayfarers-folio). MIT License.

It provides the host and its Active / Background / Suspended policy, widget windows below other windows, glass, the software renderer surface, application windows, the tray icon and menu (with a per-user "Start with Windows" entry), single-instance launch, configuration and layout persistence, monitoring (CPU, memory, drives, GPUs, network adapters) and logging.

Configuration is found in this order: `--config <file>`; `config.toml` beside the program (a portable copy); `%APPDATA%\<folder>\config.toml` (an installed copy). A module's data folder sits beside it. It uses documented Windows APIs only and needs no administrator rights.

## Using it

An application describes itself with an `App` and calls `launch`:

```rust
static APP: engine::app::App = engine::app::App {
    name: "My App",
    folder: "My App", // %APPDATA%\My App holds an installed copy's configuration and data
    widgets: &[/* engine::widgets::Spec for each widget */],
    stealth: &[], // or a Spec for each strip docked to a screen edge, shown instead of the widgets
    popups: &[], // panels those strips open with `widgets::toggle_popup`
    template: include_str!("../assets/config.toml"),
    log_file: "my-app.log",
    lock: "Local\\MyApp",
    host_class: "MyAppHost",
    emblem: None, // or Some(fn(size) -> RGBA pixels) for the tray and window icon
    module: None, // or Some(&MyModule): a window, opened from the tray, with its own data
                  // (menu_label, widget_menu_label, open_for and open_at_launch let it act as a
                  // settings window; windows and open_window add further windows
                  // to the tray menu; engine::command and engine::starts_with_windows drive the host)
};

fn main() {
    engine::launch(&APP);
}
```

- Widgets implement `engine::widgets::Widget`. A `Spec` gives each widget's id, display `name` (shown in the tray's Widgets menu and its right-click menu) and whether it is on by default (`default_enabled`). Optional methods: `configure` receives the widget's own `[widgets.<id>]` settings, `poll` runs on each sample for work done off the UI thread, and `menu` / `choose` add items to its right-click menu. `engine::widgets::store` saves settings, `defer` runs work after the current event, and `wake` asks for a poll from any thread.
- `engine::theme_glue!` and `engine::push_theme!` connect a Slint component to the shared appearance.
- An app's Slint code imports `@engine/theme.slint` and `@engine/parts.slint`. In `build.rs`, map the `engine` library path to `DEP_TINKERCANVAS_ENGINE_UI`, and embed the manifest at `DEP_TINKERCANVAS_ENGINE_MANIFEST` with `/MANIFEST:EMBED /MANIFESTINPUT:<path>`, as TinkerCanvas's `build.rs` does.
- `engine::config::template_problems` checks in a test that an app's configuration template matches the defaults.

## Versions

Releases are tagged `engine-v<version>` in this repository. Other applications depend on a tag:

```toml
engine = { package = "tinkercanvas-engine", git = "https://github.com/bVan566/tinkercanvas", tag = "engine-v0.1.0" }
```

A change that breaks an application raises the minor version while below 1.0.

0.4.0 added Stealth Mode: `App` has new `stealth` and `popups` fields (`&[]` for none), `[desktop] mode` chooses between it and the widgets, and `Widget::topics` lets a widget show several readings. A strip at the top slides away until the pointer rests there, unless its section has `autohide = false`. Views are now freed when their window closes.

0.3.0 changed `Spec` (new `name` and `default_enabled` fields) and `config::Config::widget`, which now takes the default for `enabled` from the caller.
