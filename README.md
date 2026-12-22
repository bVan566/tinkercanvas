# TinkerCanvas

*Your desktop. Your canvas.* Developed by bVan!

TinkerCanvas puts small, glassy widgets on your Windows 11 desktop: CPU, memory, storage, GPU, network, weather, a clock, the Recycle Bin and your wallpaper. They sit below your windows, follow your accent colour and Windows' transparency and animation settings, and rearrange themselves as you resize them. It is free and open source under the MIT License.

<img src="docs/screenshots/widgets.png" alt="The CPU, RAM and storage widgets on a Windows 11 desktop" width="276">

## Install

1. Download `tinkercanvas-<version>-setup.exe` from [Releases](https://github.com/bVan566/tinkercanvas/releases), when one is published.
2. Run it. The app is not signed, so Windows may show a warning first. It installs for you only, in `%LOCALAPPDATA%\Programs\TinkerCanvas`, and adds TinkerCanvas to the Start menu.
3. Type *TinkerCanvas* in Start to launch it. Right-click it there to pin it to Start or the taskbar.

It needs Windows 11, 64-bit, and no administrator rights. It makes no network connections unless you set up weather (see [Weather](#weather)): the Weather widget asks for it while it is on, and the Stealth Mode bar asks for it by itself, even with the widget off, until Weather is taken off the bar. Settings live in `%APPDATA%\TinkerCanvas`, apart from the program, so updating (run the newer setup) and uninstalling (Settings > Apps > Installed apps) never touch them. Uninstalling does give back the wallpaper and screen saver you had before, if TinkerCanvas set them. To start it when you sign in, tick **Start with Windows** in its tray menu, or in the installer.

The zip in each release is the portable version: extract it and run `tinkercanvas.exe`. With a `config.toml` beside the program (an empty one will do), it keeps its settings in that folder; without one, in `%APPDATA%\TinkerCanvas`.

## Use

Everything is on the tray icon (three small bars; it may be in the overflow area). Click it for the menu:

| Command | Effect |
|---|---|
| Settings… | Opens TinkerCanvas Settings: every setting, with a description of each. Launching TinkerCanvas again while it runs opens it too. |
| Show / Hide all widgets | Hiding also stops monitoring. Widgets are shown again at the next start. |
| Widgets | Tick a widget to add it, untick to remove it. A new widget finds a free spot; a removed one keeps its place for next time. |
| Stealth Mode | Ticked: a slim status bar instead of widgets. See [Stealth Mode](#stealth-mode). |
| Edit layout / Finish editing layout | Widgets come to the front and can be dragged. Drag the middle to move, an edge or corner to resize. Changes save when you release the mouse. |
| Reload configuration | Applies edits to `config.toml`. |
| Pause / Resume | Stops monitoring and dims the widgets. |
| Start with Windows | Ticked: starts at sign-in. Also shown, and can be turned off, in Windows Settings > Apps > Startup. |
| About | Version, credits and links. |
| Exit TinkerCanvas | Closes the widgets and the tray icon. |

Only one copy runs at a time.

### Settings and setup

**TinkerCanvas Settings** has a page for each area, so nothing needs editing by hand: **General** (start with Windows, layout, text size, run setup again), **Widgets** (turn each on or off; clock format), **Appearance** (accent colour, adaptive colour, opacity, blur, animations, corners), **Monitoring** (update speed, which GPU and network adapter), **Weather**, **Stealth Mode** and **About**; Wallpaper Studio has its own settings. Changes apply at once. Open it from the tray menu or from **Settings…** in any widget's right-click menu.

The first time TinkerCanvas starts, and once after an update, a short setup walks through the same choices: widgets, weather, look, and start with Windows. Every step can be skipped, and **Run setup again** on the General page brings it back.

**Adaptive colour** (Settings > Appearance, off at first) takes the accent, the second line of charts and the widget borders from your desktop wallpaper, and follows it when it changes, slideshows included. It looks for the highlight, the colour that stands out against the one filling the picture. The wallpaper of the primary monitor is read on this PC only, once per change. Warnings stay amber, text stays white, and your own accent is kept and returns when you turn it off; it is also used while the wallpaper is black and white or cannot be read.

Outside layout editing, widgets are locked, stay below application windows and never take focus. CPU and RAM go from a single strip to a figure with a bar, then to a ring as they grow. Storage goes from one line per drive to full rows in one or more columns.

Right-click a widget for its own options, **Settings…**, **Edit layout** and **Remove**. CPU, memory and storage are on at first; add the others from **Widgets** in the tray menu.

- **GPU** shows utilization and graphics memory (VRAM, or shared memory for integrated graphics), and when larger the GPU's name, a short history and its temperature. On a PC with more than one GPU it measures the one with the most memory and names it; choose another under *Graphics adapter*. A reading the driver does not provide says "not reported" rather than 0.
- **Network** shows download and upload speeds, and when larger a short history. It follows the adapter Windows uses for the internet; click the adapter name, or use *Adapter* in its menu, to pin one. When an adapter disconnects or changes it shows that, and starts its history again, instead of showing a false spike. *Show speeds in* switches between bits and bytes.
- **Weather** shows the temperature and conditions, and when larger today's high and low, the chance of precipitation and the next two days. See [Weather](#weather).
- **Clock** shows the time, and the day and date beneath it; when larger, the full date and the time zone. Hours follow your Windows region unless you choose 12- or 24-hour in its menu or in Settings > Widgets, and *Show seconds* adds seconds. It wakes only once a minute (once a second with seconds).
- **Recycle Bin** is a small tile for a corner: an outlined bin when empty, a solid one with paper in it when not, and the number of items. Click it to open the Recycle Bin; *Empty Recycle Bin…* in its menu asks first, with Cancel as the default. Made wider, it also shows the size.

### Stealth Mode

Stealth Mode puts the widgets away and leaves your desktop empty. Rest the pointer against the top of the primary monitor and one slim bar slides in; move away and it leaves again. Turn the mode on from the tray menu or **Settings > Stealth Mode**, where you also choose what is on the bar and in which order; right-click the bar for the same choices. Your widgets return exactly where they were when you switch back to Canvas Mode.

While the bar is away it takes no room and reads nothing. A quick visit to the edge, such as a click on a browser tab, does not bring it in, and it stays away from fullscreen apps. Turn off **Hide the bar** to keep it in view; then, or along the bottom, it has a strip of the screen to itself and maximized windows sit beside it. The Windows taskbar and desktop are left as they are. Adapters, units, hours, the weather's place and the colours are shared with the widgets. With a WeatherAPI key and a place set, the bar asks for the weather even if the Weather widget is off; take Weather off the bar to stop that. While it is out, readings come every 2 seconds at most, and GPU readings about every 5.

The time is in the middle of the bar, with everything else spread evenly to both sides: CPU, memory, GPU and drives, each with a ring that fills up, and the network before it; after it what is playing, with buttons to control it, a volume slider, the weather and buttons for TinkerCanvas's other windows, Canvas Mode and Settings. Click the date or time for a **calendar** and the weather for the **forecast**: today and the next days, as many as your WeatherAPI plan gives, up to five in all. Escape, or a click anywhere else, closes them.

### Wallpaper Studio

Collections of your own pictures, fitted to your screen and changed as often as you like. Open it from the tray menu (**Wallpaper Studio…**), the Wallpaper module or the bar. Make a collection, then add pictures or whole folders; a folder is followed, so pictures you put in it later join by themselves. Any size or shape is fine: each picture is fitted to each screen without being stretched, by cropping a little where that is enough and otherwise by showing the whole picture with something fitting around it (a blurred copy, its own colours or a reflection). Click a picture to compare the original with how it will look, choose another fit or place it by hand, mark it a favourite or set it at once. Press play for a slideshow, shuffled or in order, every minute to every day; it keeps going with every window closed, waits while a game or fullscreen app is open, and goes on where it was after a restart. A collection can have a season, and plays by itself then.

Your pictures are never changed, moved or copied: the Studio keeps references, and the wallpapers it makes are kept in `data\wallpapers\cache` (500 MB at most unless you change it). Windows itself shows the wallpaper, so between changes nothing runs. With adaptive colour on, TinkerCanvas's colours follow each new picture. **Put it back** in the Studio's settings returns to the wallpaper or slideshow Windows had before. The **Wallpaper** module, off at first, shows the picture with buttons to go back, forward, play, pause, shuffle and mark favourites; right-click it for the collection, the interval and what it shows. In Stealth Mode the bar shows the picture's name; click it for the same controls. 

**Screen saver**: turn on **Use as the screen saver** in the Studio's settings, and your pictures fill the screen while you are away, instead of Windows' own screen saver. Choose the collection, how often the picture changes and how long to wait. Windows starts it like any other screen saver, so it still asks for your sign-in afterwards if it did before; turning it off puts back the one you had. **Start the screen saver** in the tray menu shows it at once. **Turn off the screen**, in the tray menu, on Stealth Mode's bar and in the wallpaper panel, makes the screen dark until you press a key or move the mouse. While plugged in, the PC goes on working meanwhile.

Design, limits and what is left for later are in [docs/wallpaper-studio.md](docs/wallpaper-studio.md).

### Weather

Forecasts come from [WeatherAPI.com](https://www.weatherapi.com/), which needs your own API key; a free account is enough. In **Settings > Weather** (or the setup's Weather step, or by clicking the Weather widget): sign up, paste your key and choose **Test and save**, then search for your town, city or postcode. Nothing is requested from WeatherAPI until a key passes the test. Units are automatic from your Windows region unless you choose Celsius or Fahrenheit.

The widget refreshes every 30 minutes while it can be seen, and on *Refresh now*. If a refresh fails it keeps showing the last forecast with the time it arrived, says why, and tries again within 5 minutes. Each request sends WeatherAPI the key and the chosen place, and nothing else. Your key is kept in Windows Credential Manager for your Windows account only, never in `config.toml` or the log; **Remove** in Settings deletes it. WeatherAPI.com's terms don't allow sharing a key, so TinkerCanvas never comes with one.

## Configure

`config.toml` is in `%APPDATA%\TinkerCanvas`, or beside a portable copy (`--config <file>` keeps it elsewhere). It is created on first run if missing. `tinkercanvas.log` is written beside it and lists any setting that was rejected.

```toml
[desktop]
mode = "canvas"          # or "stealth"

[stealth.bar]
# edge = "bottom"        # otherwise the top
# modules = ["cpu", "memory", "gpu", "storage", "network", "clock", "media", "sound", "weather", "wallpaper", "tools"]
# monitor = "..."        # as a widget's; otherwise the primary one
# autohide = false       # keep the bar in view; at the bottom it always is

[appearance]
accent = "#6cb6ff"
adaptive_color = false   # take colours from the wallpaper instead of accent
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

[widgets.gpu]
enabled = false
# adapter = "NVIDIA GeForce RTX 4070"   # by name; otherwise the one with the most memory

[widgets.network]
enabled = false
# adapter = "Wi-Fi"      # by name; otherwise the one Windows uses for the internet
# units = "bytes"        # or "bits" (the default)

[widgets.weather]
enabled = false
# location = "Oslo, Norway"
# latitude = 59.9127
# longitude = 10.7461
# units = "fahrenheit"   # or "celsius"
# refresh_minutes = 30   # 10 to 360

[widgets.wallpaper]
enabled = false
# minutes = 30            # between two wallpapers, from 1
# fit = "auto"            # or "fill", "smart", "original", "colour", "blur", "mirror"
# auto_crop = 0.3         # the most that "auto" may cut off; otherwise it shows the whole picture
# auto_backdrop = "blur"  # around it then; or "colour", "mirror", "black"
# pause_fullscreen = false  # change the wallpaper behind fullscreen apps too
# each_screen = true      # a different picture on each screen
# seasons = false         # ignore the collections' seasons
# cache_mb = 500          # space for prepared pictures
# saver_collection = "c1" # the screen saver's pictures; otherwise the collection on the desktop
# saver_seconds = 20      # between two pictures of the screen saver
# hide = ["shuffle"]      # leave out of the module: picture, collection, steps, play, shuffle, favourite, studio
```

Settings writes all of these for you.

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

The program is `target\release\tinkercanvas.exe`. Run it from there and it uses the same settings as an installed copy, in `%APPDATA%\TinkerCanvas`; give it `--config <file>`, or copy it to a folder with a `config.toml`, to keep a separate one. Exit an installed copy first: one runs at a time. A build with `--features dev` runs beside it instead, as TinkerCanvas Dev with settings of its own.

`tools\package.ps1` (PowerShell 7) builds the downloads into `dist\public`: the portable zip, with `THIRD-PARTY-NOTICES.txt` for every linked component, and, if [Inno Setup 6](https://jrsoftware.org/isinfo.php) is installed, `tinkercanvas-<version>-setup.exe` from `installer\tinkercanvas.iss`. It stops if the program contains your Windows username. It uploads nothing.

## Structure

| Path | What it is |
|---|---|
| `src/main.rs` | TinkerCanvas's identity: its name, widgets, configuration template, log and lock |
| `src/widgets/`, `ui/` | The widgets |
| `src/settings.rs`, `ui/settings.slint` | TinkerCanvas Settings and the first-run setup |
| `src/stealth/`, `ui/bar.slint`, `ui/panels.slint` | Stealth Mode's status bar, and the calendar it opens |
| `src/wallpaper/`, `ui/studio.slint`, `ui/wallpaper.slint` | Wallpaper Studio, its module and its panel ([design](docs/wallpaper-studio.md)) |
| `src/picture.rs`, `src/files.rs` | Pictures through Windows' own decoders, and saving files safely |
| `engine/` | The shared engine, `tinkercanvas-engine` (see [engine/README.md](engine/README.md)) |
| `tools/measure.ps1` | Measure what a running copy costs |
| `tools/package.ps1`, `installer/` | Build the downloads: portable zip and installer |

To add a widget: add a view in `ui/`, implement `engine::widgets::Widget` in `src/widgets/`, and add a `Spec` to `CATALOG`.

## The engine

`engine/` holds everything that is not about a particular widget: the host and its activity policy, widget windows, glass, the renderer surface, the tray, configuration and layout, monitoring and logging. TinkerCanvas uses it directly. [The Wayfarer's Folio](https://github.com/bVan566/wayfarers-folio) uses it from a release tag of this repository (`engine-v<version>`), so the engine can improve without both apps releasing together.

## Issues

Report problems and ideas in [Issues](https://github.com/bVan566/tinkercanvas/issues). Say what you did, what you expected and what happened, and attach `tinkercanvas.log` if it seems relevant. The log holds no personal data, but check it before you post.

## Licence and credits

TinkerCanvas and its engine are under the [MIT License](LICENSE). Third-party components keep their own licences, listed in `THIRD-PARTY-NOTICES.txt` in the download.

[![Made with Slint](release/made-with-slint.svg)](https://slint.dev)

TinkerCanvas is built with [Slint](https://slint.dev), used under the Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0. That licence requires the badge above on every page that offers the download.

Weather data is [powered by WeatherAPI.com](https://www.weatherapi.com/).

