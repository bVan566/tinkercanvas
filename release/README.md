# TinkerCanvas

*Your desktop. Your canvas.* Developed by bVan!

Small, glassy widgets for your Windows 11 desktop: CPU, memory and storage. Free and open source under the MIT License (see `LICENSE`). Source code: https://github.com/bVan566/tinkercanvas

## Install

Needs Windows 11, 64-bit. No administrator rights. It makes no network connections.

Run `tinkercanvas-<version>-setup.exe`. The app is not signed, so Windows may show a warning first (**More info**, then **Run anyway**). It installs for you only, in `%LOCALAPPDATA%\Programs\TinkerCanvas`, and adds TinkerCanvas to the Start menu. Type *TinkerCanvas* in Start to launch it; right-click it there to pin it.

- **Update:** run the newer setup. It exits TinkerCanvas, replaces the program and keeps your settings.
- **Uninstall:** Settings > Apps > Installed apps > TinkerCanvas > Uninstall. Your settings stay in `%APPDATA%\TinkerCanvas`; delete that folder too to remove them.
- **Without installing:** extract the zip anywhere you can write to and run `tinkercanvas.exe`. Put an empty `config.toml` beside it first to keep settings in that folder (portable); otherwise they go to `%APPDATA%\TinkerCanvas` like an installed copy's.

## Use

Click the tray icon (three small bars, possibly in the overflow area) for the menu: show or hide the widgets, **Edit layout** to drag and resize them, reload the configuration, pause, **Start with Windows**, or **Exit TinkerCanvas**. Launching TinkerCanvas while it runs shows its widgets; only one copy runs at a time. Settings are in `config.toml` in `%APPDATA%\TinkerCanvas` (or beside a portable copy); see the source page for the options.

Problems and ideas: https://github.com/bVan566/tinkercanvas/issues

## Licence and credits

[![Made with Slint](made-with-slint.svg)](https://slint.dev)

Built with Slint, used under its royalty-free desktop licence. Every third-party component and its licence is listed in `THIRD-PARTY-NOTICES.txt`.
