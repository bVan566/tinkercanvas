# Wallpaper Studio: design, limits and what is left for later

Wallpaper Studio turns pictures of any size and shape into wallpapers that fit each screen, keeps them in collections and changes them in turn. It is part of TinkerCanvas, not a program of its own, and works the same in Canvas Mode and Stealth Mode.

## How it is built

| Part | Where | What it does |
|---|---|---|
| The service | `src/wallpaper/mod.rs` | One object on the UI thread for as long as TinkerCanvas runs: the slideshow, its timer, and asking threads to prepare and show pictures. Windows, the module and the bar only show it. |
| Library | `src/wallpaper/library.rs` | Collections, folders and pictures by reference, in `data\wallpapers\library.json`. |
| Playlist | `src/wallpaper/playlist.rs` | In order or shuffled, back and forth, kept in `data\wallpapers\playback.json`. Pure, apart from its file. |
| Fitting | `src/wallpaper/fit.rs` | Where the picture goes and what fills the space beside it. Pure arithmetic and pixels, with tests. |
| Pictures | `src/wallpaper/source.rs` | Reading through Windows' own codecs (WIC) and writing JPEG. |
| Cache | `src/wallpaper/cache.rs` | Prepared wallpapers and small copies, and keeping their folder within its limit. |
| Folders | `src/wallpaper/watch.rs` | One thread that sleeps until Windows reports a change in a folder. |
| The desktop | `engine/src/native/screens.rs` | `IDesktopWallpaper`: the screens, setting a picture on each, and remembering and restoring what Windows showed. |
| Window | `src/wallpaper/window.rs`, `ui/studio.slint` | Wallpaper Studio itself. |
| Screen saver | `src/wallpaper/saver.rs`, `engine/src/native/curtain.rs`, `engine/src/native/screensaver.rs` | Being Windows' screen saver, the pictures over every screen, and taking the place of the one Windows has. |
| Screen off | `engine/src/native/power.rs` | Turning the screen off without stopping the PC. |
| Module and panel | `src/wallpaper/face.rs`, `ui/wallpaper.slint` | The desktop module and the panel that opens from Stealth Mode's bar. |

Settings are in `[widgets.wallpaper]` of `config.toml`, which the desktop module shares; the Studio's Settings page writes them. Everything else is under `data\wallpapers`: `library.json`, `playback.json` and `cache\`.

### What happens when the wallpaper changes

1. The timer (a single-shot `slint::Timer`, which also runs while every window is hidden) or a click decides the next picture.
2. A thread opens the picture, decides how to fit it for each screen, and makes the wallpaper unless it is in the cache already. Only one thread does this at a time; an older request that is overtaken stops.
3. Windows is given the finished file, one per screen, set to *Fill*. Since the file is exactly the screen's size, Windows shows it pixel for pixel. Windows itself displays the wallpaper: nothing of TinkerCanvas draws it, and nothing runs between two changes.
4. Afterwards, at background priority, the next picture is prepared if the processors are not busy and Windows' energy saver is off, and the cache is trimmed.

The engine already follows whatever wallpaper Windows shows for **adaptive colour**, so the colours change with each picture without a second colour service.

### Fitting

A picture is never stretched out of shape. Each way of fitting is the picture at one size and place, with something beside it:

| Fit | What it does |
|---|---|
| Automatic | Crops with Smart crop if that loses no more than 30% (adjustable), otherwise shows the whole picture with Blur (adjustable) around it. |
| Fill | Fills the screen, cutting the same off both sides. |
| Smart crop | Fills the screen and keeps the part that stands out: a reduced copy is weighed by how much each place differs from the picture's average colour and by its detail, and the crop with most of that, slightly favouring the middle, is kept. |
| Original | The whole picture, black beside it. |
| Colours | The colours along each edge, softened, carried outwards and blending into the side's average, with a little grain against banding. |
| Blur | A blurred, enlarged and darkened copy of the picture's middle behind it, with a soft shade at its edges. |
| Mirror | The picture's edges continued in reflection, sharp near the picture and blurring away from it. |
| By hand | Zoom (40% to 400%), position and what is around it, by dragging and the wheel or by sliders. |

*Edge extension* (smearing the outermost row of pixels) was evaluated and left out: on real pictures it gives streaks that read as a fault. Mirror and Colours do the same job without them.

Pictures are scaled with Windows' high-quality cubic filter, from only the part that is seen. Where the whole picture is reduced, WIC may decode a JPEG at a lower resolution to begin with. Camera orientation (all eight EXIF values) is honoured. Transparent parts are shown over black.

### The cache

A prepared file's name is a hash of everything it depends on: the picture's path, size and time of change, the screen's size, the fit, and the algorithm's version. When any of these changes it is simply another file; nothing has to be invalidated by hand. When the folder is larger than its limit (500 MB unless changed: 200 MB to 2 GB), the files used least recently go first, never those on the screen. **Clear** in the Studio's settings deletes all but those. The cache is always safe to delete.

### Original files

Pictures are referred to by path and only ever opened for reading. Taking a picture out of a collection, removing a folder or a collection, or clearing the cache never touches them. The tests check this, and so did a run of the program over the test pictures (their SHA-256 sums were the same afterwards).

### What Windows showed before

The first time the Studio sets a wallpaper, it keeps what Windows showed: a picture, a colour, or a slideshow with its folders, shuffle and interval, and how pictures were fitted. **Put it back**, in the Studio's settings, stops the slideshow and restores all of it. Until you choose or play something, the Studio never changes the desktop. A wallpaper set in Windows' own Personalization while the Studio's slideshow is paused stays; while it plays, the next change replaces it.

### The screen saver

TinkerCanvas does not watch for idleness itself. With *Use as the screen saver* on, `TinkerCanvas.scr`, a second name for (or a copy of) the program, is put beside `config.toml` and registered with Windows. Windows starts it when nobody is there, holds it back while a program asks for the screen to stay on, and locks the PC afterwards if it is set to. That setting is never changed. What was registered before is kept in `data\wallpapers\screensaver.json` and put back when the switch is turned off. After an update the `.scr` is renewed when TinkerCanvas starts.

The screen saver is a process of its own that only reads the library. It prepares one picture ahead with the same fitting code, shows them shuffled, and fades from one to the next with GDI. It does not fade with Windows' animation effects off. Pictures that are only in the cloud are skipped rather than downloaded. *Start the screen saver* starts it directly, so no sign-in follows. Uninstalling runs `tinkercanvas.exe --uninstall` first, which gives Windows its own screen saver back if this one is in use, removes the `.scr`, and puts back the wallpaper from before the Studio if one of its pictures is shown.

### Turning the screen off

`SC_MONITORPOWER`, the usual way, stopped the development PC (Modern Standby) for as long as the screen was dark, also with a power request. Instead, Windows' own time until the screen turns off is set to one second in the active power plan until the screen is dark, and then put back; it is also kept in `screen-time.json` meanwhile, and put back at the next start should the program be ended in between. While plugged in, a power request keeps the PC working until the screen is lit. On battery it may sleep as usual. Windows may lock the PC, depending on *Settings > Accounts > Sign-in options*. If a film or another program keeps the screen on, nothing happens and the log says so.

## Behaviour worth knowing

- **Missing, moved or damaged pictures** are skipped: the next picture is tried (up to 25 in a row), and the reason is shown in the Studio, the module and the panel. A damaged picture is marked in the library and left out of the slideshow until its file changes. A folder that cannot be reached (a USB drive that is out) keeps its pictures listed until it can be read again.
- **Folders** on built-in drives are followed as they change; new pictures join the slideshow at a random place in a shuffled round. Folders on removable or network drives are not kept open (that would stop a USB drive from being removed safely); they are looked through again when TinkerCanvas starts and when the Studio opens.
- **Files that are only in the cloud** (OneDrive's online-only files) are listed but not read for small copies or measurements, which would download them. They are read when they are actually shown.
- **Games and fullscreen apps**: before an automatic change Windows is asked whether something fills the screen (`SHQueryUserNotificationState`). If so, or if the PC is locked, the change waits and looks again every 30 seconds. The fullscreen part can be turned off.
- **Shuffle** is a bag: every picture is shown once before any comes back, and those shown lately go to the end of the new round, so nothing repeats soon.
- **Seasons**: a collection can have months (December to February, say). With *Follow the seasons* on, it plays by itself in those months. Choosing another collection during its season is respected until the season is over.
- **Screens**: each screen gets a wallpaper made for its own size. With *A different picture on each screen*, each also gets its own picture. A change of resolution or of screens prepares the wallpaper again without a restart.
- **The slideshow keeps time across restarts**: when it is due is saved, and a change that became due while TinkerCanvas was closed happens shortly after it starts.

## Measured

On the development PC (Intel Iris Xe, one 1920 × 1080 screen), release build:

| | |
|---|---|
| Making a wallpaper from a 3840 × 2400 JPEG | 60–230 ms, depending on the fit (Blur is the slowest) |
| One change, as the process's CPU time, including preparing the next | 140–220 ms |
| Memory while a picture is prepared | about 45 MB at most, given back afterwards |
| Idle, slideshow waiting, Studio closed | 4.6 MB private memory; 31–94 ms of CPU time over 30 s (0.1–0.3% of one core); nothing drawn, so no GPU use |
| A prepared 1920 × 1080 wallpaper | 200–550 KB |

## Limits and differences from the brief

- **AI upscaling and generative extension** are left for later, as the brief says. Small pictures are enlarged with a good cubic filter and stay soft.
- **Smart crop** looks for what stands out; it does not recognise faces or objects. A small face in a busy picture may be cropped. By hand is always there.
- **Colour management**: pictures in wide-gamut colour spaces (Display P3, Adobe RGB) are shown with their numbers read as sRGB, so they can look a little dull. The ICC profile is not converted.
- **HEIC and AVIF** are not offered. Windows reads them only with extensions from the Store, which many PCs lack; supporting them reliably is left for later. JPEG, PNG, WebP, BMP and TIFF are supported. WebP needs the codec that comes with Windows 11.
- **Animated pictures** (GIF, animated WebP) are not wallpapers here: there are no continuously drawn wallpaper surfaces by design.
- **Several screens** were only tested with one screen connected. The code chooses and fits per screen and is covered by unit tests, but has not run on real multi-monitor hardware.
- **Pause for fullscreen apps** relies on Windows' own notion of "busy"; it was not tested with a game running.
- **Thumbnails** are kept in the cache as small JPEGs. Explorer's thumbnail cache is not used, because it would show nothing for pictures Explorer has not seen yet and can't be limited by this program.
- **The Studio has no drag and drop** from Explorer; use *Add pictures…* or *Add a folder…*. Slint's software renderer, which TinkerCanvas uses, does not receive dropped files yet.
- **Vantel** was used as inspiration for the idea and layout only. None of its GPLv3 source is in TinkerCanvas.
- **Explorer and the taskbar** are left alone, as the brief asks.

## Tests

`cargo test --workspace` covers: that no fit stretches any picture on any screen; Automatic's choices; Smart crop keeping a subject in portraits and panoramas; every backdrop; that only the seen part of a picture is read; all eight orientations; reading, writing and refusing damaged files; the cache's naming, reuse, invalidation and trimming; collections, folders, hidden pictures and a damaged library file; shuffle (every picture once a round, no repeats within five), going back, per-screen steps, pictures that leave and arrive, and the slideshow surviving a restart; folder watching; seasons over the new year; and that what Windows showed before is kept in full. Restoring it was tested by hand: after **Put it back**, Windows' slideshow had the same folder, shuffle, interval and fit as before.

`cargo test --release samples -- --ignored --nocapture` with `TC_FROM` and `TC_TO` set to folders writes every fit of every picture in one folder to another, for looking at.
