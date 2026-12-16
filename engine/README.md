# tinkercanvas-engine

The desktop engine shared by [TinkerCanvas](https://github.com/bVan566/tinkercanvas) and [The Wayfarer's Folio](https://github.com/bVan566/wayfarers-folio). MIT License.

It provides the host and its Active / Background / Suspended policy, widget windows below other windows, glass, the software renderer surface, application windows, the tray icon and menu (with a per-user "Start with Windows" entry), single-instance launch, configuration and layout persistence, monitoring (CPU, memory, drives) and logging.

Configuration is found in this order: `--config <file>`; `config.toml` beside the program (a portable copy); `%APPDATA%\<folder>\config.toml` (an installed copy). A module's data folder sits beside it. It uses documented Windows APIs only and needs no administrator rights.

## Using it

An application describes itself with an `App` and calls `launch`:

```rust
static APP: engine::app::App = engine::app::App {
    name: "My App",
    folder: "My App", // %APPDATA%\My App holds an installed copy's configuration and data
    widgets: &[/* engine::widgets::Spec for each widget */],
    template: include_str!("../assets/config.toml"),
    log_file: "my-app.log",
    lock: "Local\\MyApp",
    host_class: "MyAppHost",
    emblem: None, // or Some(fn(size) -> RGBA pixels) for the tray and window icon
    module: None, // or Some(&MyModule): a window, opened from the tray, with its own data
};

fn main() {
    engine::launch(&APP);
}
```

- Widgets implement `engine::widgets::Widget`. `engine::theme_glue!` and `engine::push_theme!` connect a Slint component to the shared appearance.
- An app's Slint code imports `@engine/theme.slint` and `@engine/parts.slint`. In `build.rs`, map the `engine` library path to `DEP_TINKERCANVAS_ENGINE_UI`, and embed the manifest at `DEP_TINKERCANVAS_ENGINE_MANIFEST` with `/MANIFEST:EMBED /MANIFESTINPUT:<path>`, as TinkerCanvas's `build.rs` does.
- `engine::config::template_problems` checks in a test that an app's configuration template matches the defaults.

## Versions

Releases are tagged `engine-v<version>` in this repository. Other applications depend on a tag:

```toml
engine = { package = "tinkercanvas-engine", git = "https://github.com/bVan566/tinkercanvas", tag = "engine-v0.1.0" }
```

A change that breaks an application raises the minor version while below 1.0.
