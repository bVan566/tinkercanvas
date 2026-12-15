# TinkerCanvas

*Your desktop. Your canvas.* Developed by bVan!

TinkerCanvas puts small, glassy widgets on your Windows 11 desktop: CPU, memory and storage. They sit below your windows, follow your accent colour and Windows' transparency and animation settings, and rearrange themselves as you resize them. It is free and open source under the MIT License.

<img src="docs/screenshots/widgets.png" alt="The CPU, RAM and storage widgets on a Windows 11 desktop" width="276">

## Install

1. Download the latest zip from [Releases](https://github.com/bVan566/tinkercanvas/releases), when one is published.
2. Extract it to a folder you can write to, such as `Documents\TinkerCanvas`. Not `Program Files`.
3. Run `tinkercanvas.exe`. The app is not signed, so Windows may show a warning first.

It needs Windows 11, 64-bit, and no administrator rights. It does not start with Windows, and it makes no network connections. To uninstall, exit it from its tray icon and delete the folder.

## Use

Everything is on the tray icon (three small bars; it may be in the overflow area). Click it for the menu:

| Command | Effect |
|---|---|
| Show / Hide all widgets | Hiding also stops monitoring. Widgets are shown again at the next start. |
| Edit layout / Finish editing layout | Widgets come to the front and can be dragged. Drag the middle to move, an edge or corner to resize. Changes save when you release the mouse. |
| Reload configuration | Applies edits to `config.toml`. |
| Pause / Resume | Stops monitoring and dims the widgets. |
| Exit | |

Outside layout editing, widgets are locked, stay below application windows and never take focus. CPU and RAM go from a single strip to a figure with a bar, then to a ring as they grow. Storage goes from one line per drive to full rows in one or more columns.

## Configure

`config.toml` is created beside the program on first run (`--config <file>` keeps it elsewhere). `tinkercanvas.log` is written beside it and lists any setting that was rejected.

```toml
[appearance]
accent = "#6cb6ff"
surface_opacity = 0.45   # 0 to 1
corner_radius = 12       # 0 to 48
interface_scale = 1.0    # 0.5 to 3; text, controls and spacing
glass = true
animations = true

[monitoring]
interval_ms = 1000       # 250 to 60000
storage_interval_s = 30  # 5 to 3600

[widgets.cpu]            # also memory and storage
enabled = true
```

- Positions and sizes are written under each widget when you move it, in 1/96 inch from the top-left of the monitor's work area. Remove `x` and `y` to return a widget to its default place.
- An invalid value falls back to its default. If the whole file cannot be parsed, the current settings stay in use and the broken file is kept as `config.invalid.toml`.
- With Windows "Transparency effects" off, widgets are solid. With `glass = false`, they are translucent without blur.

## Build from source

Requires the Rust stable toolchain for MSVC (`x86_64-pc-windows-msvc`) and the Windows SDK that comes with the Visual Studio Build Tools. Nothing else.

```powershell
git clone https://github.com/bVan566/tinkercanvas
cd tinkercanvas
cargo build --release
cargo test --workspace
```

The program is `target\release\tinkercanvas.exe`. Copy it to a folder of its own before running, since it keeps `config.toml` and its log beside itself.

`tools\package.ps1` (PowerShell 7) builds the download zip into `dist\public`, with `THIRD-PARTY-NOTICES.txt` for every linked component. It stops if the program contains your Windows username. It uploads nothing.

## Structure

| Path | What it is |
|---|---|
| `src/main.rs` | TinkerCanvas's identity: its name, widgets, configuration template, log and lock |
| `src/widgets/`, `ui/` | The CPU, memory and storage widgets |
| `engine/` | The shared engine, `tinkercanvas-engine` (see [engine/README.md](engine/README.md)) |
| `tools/package.ps1` | Builds the download |

To add a widget: add a view in `ui/`, implement `engine::widgets::Widget` in `src/widgets/`, and add a `Spec` to `CATALOG`.

## The engine

`engine/` holds everything that is not about a particular widget: the host and its activity policy, widget windows, glass, the renderer surface, the tray, configuration and layout, monitoring and logging. TinkerCanvas uses it directly. [The Wayfarer's Folio](https://github.com/bVan566/wayfarers-folio) uses it from a release tag of this repository (`engine-v<version>`), so the engine can improve without both apps releasing together.

## Issues

Report problems and ideas in [Issues](https://github.com/bVan566/tinkercanvas/issues). Say what you did, what you expected and what happened, and attach `tinkercanvas.log` if it seems relevant. The log holds no personal data, but check it before you post.

## Licence and credits

TinkerCanvas and its engine are under the [MIT License](LICENSE). Third-party components keep their own licences, listed in `THIRD-PARTY-NOTICES.txt` in the download.

[![Made with Slint](release/made-with-slint.svg)](https://slint.dev)

TinkerCanvas is built with [Slint](https://slint.dev), used under the Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0. That licence requires the badge above on every page that offers the download.
