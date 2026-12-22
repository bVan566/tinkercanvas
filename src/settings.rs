//! TinkerCanvas Settings: one window for every setting, opened from the tray,
//! from any widget's right-click menu, or by a second launch; and the setup
//! that walks through it on first run and once after an update.
//!
//! Every change is written to `config.toml` and applied at once, through the
//! same reload the tray's "Reload configuration" does. The WeatherAPI key goes
//! to Windows Credential Manager instead.

use crate::stealth;
use crate::wallpaper;
use crate::widgets::ui::{self, ModuleRow, Prefs, SettingsWindow, WidgetRow};
use crate::widgets::weather::{Units, forecast};
use crate::widgets::{CATALOG, weather::forecast::Place};
use engine::app::{Module, Services};
use engine::config::{ConfigStore, Mode};
use engine::log;
use engine::native::app_window::{AppWindow, Options};
use engine::native::appbar::Edge;
use engine::native::{power, renderer, tray};
use engine::theme::Theme;
use engine::widgets::Setting;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

/// The pages, in the order the window lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // some are only reached from the window itself
pub enum Page {
    General = 0,
    Widgets = 1,
    Appearance = 2,
    Monitoring = 3,
    Weather = 4,
    Stealth = 5,
    About = 6,
}

/// Wallpaper Studio's place among [`Module::windows`].
pub const STUDIO: usize = 0;
/// Starting the screen saver now, among [`Module::windows`].
const SAVER: usize = 1;
pub const SAVER_LABEL: &str = "Start the screen saver";
pub const SCREEN_OFF_LABEL: &str = "Turn off the screen";

const SCALES: [f32; 5] = [0.9, 1.0, 1.15, 1.3, 1.5];
const CORNERS: [f32; 4] = [0.0, 6.0, 12.0, 20.0];
const INTERVALS: [f32; 4] = [500.0, 1000.0, 2000.0, 5000.0];
const STORAGE_INTERVALS: [f32; 3] = [30.0, 60.0, 300.0];
const REFRESH_MINUTES: [f32; 4] = [15.0, 30.0, 60.0, 120.0];
const ACCENTS: [(u8, u8, u8); 9] = [
    (0x6c, 0xb6, 0xff),
    (0x60, 0xcd, 0xff),
    (0x4c, 0xc2, 0xa6),
    (0x7c, 0xd6, 0x7c),
    (0xff, 0xc8, 0x57),
    (0xff, 0x8a, 0x65),
    (0xff, 0x6b, 0x8b),
    (0xb3, 0x88, 0xff),
    (0xc0, 0xc6, 0xd0),
];

/// What each widget is, for the Widgets page.
fn about(id: &str) -> &'static str {
    match id {
        "cpu" => "Processor use, as a figure, bar or ring.",
        "memory" => "Memory (RAM) in use.",
        "storage" => "Free space on each drive.",
        "gpu" => "Graphics use and memory, and temperature where the driver reports it.",
        "network" => "Download and upload speeds, with a short history.",
        "clock" => "The time and date, in your Windows region's format.",
        "recycle" => "Whether the Recycle Bin is empty or full. Click it to open the bin; right-click to empty it.",
        "wallpaper" => {
            "The wallpaper shown now, with the slideshow's controls. Pictures are added in Wallpaper Studio."
        }
        "weather" => "Temperature, conditions and a short forecast. Needs your own free WeatherAPI.com key.",
        _ => "",
    }
}

/// Queued to the host's message loop for [`Module::message`].
const CLOSE: usize = 1;
const FINISHED: usize = 2;
/// The wallpaper service or its window has news, or the window was asked to close.
const WALLPAPER_WORK: usize = 6;
const STUDIO_WORK: usize = 7;
const STUDIO_CLOSED: usize = 8;

/// Work done off the UI thread.
enum Job {
    /// The key, and whether WeatherAPI took it.
    Key(String, Result<(), String>),
    Found(Result<Vec<Place>, String>),
}

/// Decided before the host starts, from the configuration as it was.
static SETUP_DUE: AtomicBool = AtomicBool::new(false);
static UPGRADED: AtomicBool = AtomicBool::new(false);
static POST: std::sync::OnceLock<fn(usize)> = std::sync::OnceLock::new();

thread_local! {
    static SETTINGS: RefCell<Option<Rc<Settings>>> = const { RefCell::new(None) };
}

fn settings() -> Option<Rc<Settings>> {
    SETTINGS.with_borrow(Clone::clone)
}

struct Window {
    view: SettingsWindow,
    native: Rc<AppWindow>,
}

struct Settings {
    config: Rc<RefCell<ConfigStore>>,
    theme: RefCell<Theme>,
    window: RefCell<Option<Window>>,
    jobs: (Sender<Job>, Receiver<Job>),
    busy: Cell<bool>,
    results: RefCell<Vec<Place>>,
    gpus: RefCell<Vec<String>>,
    adapters: RefCell<Vec<String>>,
}

/// Opens Settings at a page, as from a widget. Does nothing before the host
/// has started the module.
pub fn show(page: Page) {
    if let Some(s) = settings() {
        s.open(Some(page));
    }
}

impl Settings {
    fn open(&self, page: Option<Page>) {
        let wizard = page.is_none() && SETUP_DUE.load(Ordering::Relaxed);
        if self.window.borrow().is_none()
            && let Err(e) = self.create()
        {
            log!("settings window could not open: {e}");
            return;
        }
        let window = self.window.borrow();
        let Some(w) = window.as_ref() else { return };
        let p = w.view.global::<Prefs>();
        if let Some(page) = page {
            p.set_wizard(false);
            p.set_page(page as i32);
        } else if wizard {
            p.set_wizard(true);
            p.set_step(0);
        }
        drop(window);
        self.fill();
        if let Some(w) = self.window.borrow().as_ref() {
            w.native.draw();
            w.native.bring_forward();
        }
    }

    fn create(&self) -> Result<(), Box<dyn std::error::Error>> {
        let theme = self.theme.borrow().clone();
        let (view, adapter) = renderer::with_adapter(SettingsWindow::new)?;
        engine::push_theme!(view.global::<ui::Theme>(), &theme);
        connect(&view.global::<Prefs>());
        fn closed() {
            post(CLOSE);
        }
        let options = Options {
            title: "TinkerCanvas Settings",
            size: (860.0, 620.0),
            min_size: (700.0, 480.0),
            interface_scale: theme.interface_scale,
            caption: (0x0f, 0x12, 0x16),
            on_close: closed,
        };
        let native = AppWindow::new(adapter, &options)?;
        view.show()?;
        self.window.replace(Some(Window { view, native }));
        Ok(())
    }

    /// Shows the settings as they are now.
    fn fill(&self) {
        let window = self.window.borrow();
        let Some(w) = window.as_ref() else { return };
        let p = w.view.global::<Prefs>();
        let config = self.config.borrow();
        let c = &config.current;
        p.set_version(env!("CARGO_PKG_VERSION").into());
        p.set_upgraded(UPGRADED.load(Ordering::Relaxed));
        p.set_startup(engine::starts_with_windows());
        p.set_scale(nearest(&SCALES, c.appearance.interface_scale));
        p.set_stealth(c.mode == Mode::Stealth);
        let bar = config.widget_options(stealth::BAR);
        p.set_bar_edge(i32::from(Edge::from_setting(bar.text("edge")) == Edge::Bottom));
        p.set_autohide(stealth::hides(&bar));
        let shown = stealth::shown(&bar);
        let row = |(i, m): (usize, &&stealth::Module)| ModuleRow {
            id: m.id.into(),
            name: m.name.into(),
            about: m.about.into(),
            on: i < shown.len(),
            first: i == 0,
            last: i + 1 == shown.len(),
        };
        p.set_modules(model(stealth::listed(&shown).iter().enumerate().map(row).collect()));

        let rows: Vec<WidgetRow> = CATALOG
            .iter()
            .map(|spec| WidgetRow {
                name: spec.name.into(),
                about: about(spec.id).into(),
                on: config.widget(spec.id, spec.default_enabled, &mut Vec::new()).enabled,
            })
            .collect();
        p.set_weather_on(CATALOG.iter().zip(&rows).any(|(s, r)| s.id == "weather" && r.on));
        p.set_widgets(model(rows));

        let accents: Vec<slint::Color> = ACCENTS.iter().map(|&(r, g, b)| slint::Color::from_rgb_u8(r, g, b)).collect();
        p.set_accents(model(accents));
        p.set_accent(ACCENTS.iter().position(|a| *a == c.appearance.accent).map_or(-1, |i| i as i32));
        let (r, g, b) = c.appearance.accent;
        p.set_accent_hex(format!("#{r:02x}{g:02x}{b:02x}").into());
        p.set_adaptive(c.appearance.adaptive_color);
        p.set_opacity(c.appearance.surface_opacity);
        p.set_corners(nearest(&CORNERS, c.appearance.corner_radius));
        p.set_glass(c.appearance.glass);
        p.set_animations(c.appearance.animations);

        p.set_interval(nearest(&INTERVALS, c.monitoring.interval_ms as f32));
        p.set_storage_interval(nearest(&STORAGE_INTERVALS, c.monitoring.storage_interval_s as f32));
        let (names, chosen) = choices(engine::monitor::gpu_names(), config.widget_options("gpu").text("adapter"));
        p.set_gpus(model(names.iter().map(SharedString::from).collect()));
        p.set_gpu(chosen);
        self.gpus.replace(names);
        let network = config.widget_options("network");
        let (names, chosen) = choices(engine::monitor::network_names(), network.text("adapter"));
        p.set_adapters(model(names.iter().map(SharedString::from).collect()));
        p.set_adapter(chosen);
        self.adapters.replace(names);
        p.set_net_units(i32::from(network.text("units") == Some("bytes")));
        let clock = config.widget_options("clock");
        p.set_clock_hours(match crate::widgets::clock::Hours::from_setting(clock.text("hours")) {
            crate::widgets::clock::Hours::Automatic => 0,
            crate::widgets::clock::Hours::Twelve => 1,
            crate::widgets::clock::Hours::TwentyFour => 2,
        });
        p.set_clock_seconds(clock.flag("seconds").unwrap_or(false));

        let weather = config.widget_options("weather");
        p.set_has_key(crate::credentials::weather_key().is_some());
        p.set_location(weather.text("location").unwrap_or_default().into());
        p.set_units(match Units::from_setting(weather.text("units")) {
            Units::Automatic => 0,
            Units::Celsius => 1,
            Units::Fahrenheit => 2,
        });
        p.set_refresh(nearest(&REFRESH_MINUTES, weather.number("refresh_minutes").unwrap_or(30.0) as f32));
        p.set_busy(self.busy.get());
    }

    /// Runs `f` with the window's settings, if it is open.
    fn with_prefs(&self, f: impl FnOnce(&Prefs)) {
        if let Some(w) = self.window.borrow().as_ref() {
            f(&w.view.global::<Prefs>());
        }
    }

    /// Writes changes to a section such as `[appearance]` and applies them.
    fn change(&self, section: &str, changes: &[(&str, Setting)]) {
        {
            let mut config = self.config.borrow_mut();
            for (key, setting) in changes {
                config.set(section, key, setting);
            }
            if let Err(e) = config.save() {
                log!("settings not saved: {e}");
            }
        }
        engine::command(tray::RELOAD);
    }

    /// Writes changes to a widget's own settings and applies them.
    fn change_widget(&self, id: &str, changes: &[(&str, Setting)]) {
        {
            let mut config = self.config.borrow_mut();
            for (key, setting) in changes {
                config.set_widget_setting(id, key, setting);
            }
            if let Err(e) = config.save() {
                log!("settings of {id} not saved: {e}");
            }
        }
        engine::command(tray::RELOAD);
    }

    /// Changes which modules the status bar shows, or their order.
    fn change_modules(&self, f: impl FnOnce(Vec<&'static str>) -> Vec<&'static str>) {
        let shown = f(stealth::shown(&self.config.borrow().widget_options(stealth::BAR)));
        self.change_widget(stealth::BAR, &[("modules", stealth::modules_setting(&shown))]);
    }

    fn toggle_widget(&self, i: usize) {
        let Some(spec) = CATALOG.get(i) else { return };
        engine::command(tray::WIDGET_FIRST + i as u16);
        // Shown at once; the host turns it on or off after this event.
        self.with_prefs(|p| {
            let rows = p.get_widgets();
            if let Some(mut row) = rows.row_data(i) {
                row.on = !row.on;
                if spec.id == "weather" {
                    p.set_weather_on(row.on);
                }
                rows.set_row_data(i, row);
            }
        });
    }

    fn weather_on(&self) -> bool {
        let config = self.config.borrow();
        let spec = CATALOG.iter().find(|s| s.id == "weather");
        spec.is_some_and(|s| config.widget(s.id, s.default_enabled, &mut Vec::new()).enabled)
    }

    fn set_weather_on(&self, on: bool) {
        if on != self.weather_on()
            && let Some(i) = CATALOG.iter().position(|s| s.id == "weather")
        {
            self.toggle_widget(i);
        }
    }

    fn test_key(&self, key: &str) {
        let key = key.trim().to_owned();
        if key.is_empty() || self.busy.get() {
            return;
        }
        self.busy.set(true);
        self.with_prefs(|p| {
            p.set_busy(true);
            p.set_key_status("Asking WeatherAPI.com…".into());
            p.set_key_good(false);
        });
        let tx = self.jobs.0.clone();
        std::thread::spawn(move || {
            let result = forecast::check_key(&key);
            let _ = tx.send(Job::Key(key, result));
            post(FINISHED);
        });
    }

    fn search(&self, text: &str) {
        let Some(key) = crate::credentials::weather_key() else { return };
        let text = text.trim().to_owned();
        if text.is_empty() || self.busy.get() {
            return;
        }
        // Latitude and longitude need no search.
        if let Some((latitude, longitude)) = forecast::coordinates(&text) {
            let _ = self.jobs.0.send(Job::Found(Ok(vec![Place { name: text, latitude, longitude }])));
            self.finished();
            return;
        }
        self.busy.set(true);
        self.results.borrow_mut().clear();
        self.with_prefs(|p| {
            p.set_busy(true);
            p.set_results(ModelRc::default());
            p.set_search_status("Searching…".into());
        });
        let tx = self.jobs.0.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Job::Found(forecast::search(&key, &text)));
            post(FINISHED);
        });
    }

    fn finished(&self) {
        while let Ok(job) = self.jobs.1.try_recv() {
            self.busy.set(false);
            self.with_prefs(|p| p.set_busy(false));
            match job {
                Job::Key(key, Ok(())) => match crate::credentials::set_weather_key(&key) {
                    Ok(()) => {
                        self.with_prefs(|p| {
                            p.set_has_key(true);
                            p.set_key_good(true);
                            p.set_key_status(
                                if p.get_location().is_empty() {
                                    "The key works and is saved. Now search for your location below."
                                } else {
                                    "The key works and is saved."
                                }
                                .into(),
                            );
                        });
                        // A key that works turns the weather on.
                        self.set_weather_on(true);
                        engine::command(tray::RELOAD);
                    }
                    Err(e) => self.with_prefs(|p| p.set_key_status(capitalise(&e).into())),
                },
                Job::Key(_, Err(e)) => self.with_prefs(|p| {
                    p.set_key_good(false);
                    p.set_key_status(format!("{}. Nothing was saved.", capitalise(&e)).into());
                }),
                Job::Found(Ok(places)) => {
                    self.with_prefs(|p| {
                        let names: Vec<SharedString> = places.iter().map(|pl| pl.name.as_str().into()).collect();
                        p.set_results(model(names));
                        p.set_search_status(
                            if places.len() == 1 { "Choose it to use it:" } else { "Choose yours:" }.into(),
                        );
                    });
                    self.results.replace(places);
                }
                Job::Found(Err(e)) => self.with_prefs(|p| p.set_search_status(capitalise(&e).into())),
            }
        }
        if let Some(w) = self.window.borrow().as_ref() {
            w.native.draw();
        }
    }

    fn pick(&self, i: usize) {
        let Some(place) = self.results.borrow().get(i).cloned() else { return };
        self.change_widget(
            "weather",
            &[
                ("location", Setting::Text(place.name.clone())),
                ("latitude", Setting::Number(place.latitude)),
                ("longitude", Setting::Number(place.longitude)),
            ],
        );
        self.results.borrow_mut().clear();
        self.with_prefs(|p| {
            p.set_location(place.name.as_str().into());
            p.set_results(ModelRc::default());
            p.set_search_status(SharedString::default());
        });
        self.set_weather_on(true);
    }

    /// Setup was finished or skipped: it is not offered again.
    fn end_setup(&self) {
        SETUP_DUE.store(false, Ordering::Relaxed);
        UPGRADED.store(false, Ordering::Relaxed);
        {
            let mut config = self.config.borrow_mut();
            config.set("setup", "completed", &Setting::Text(env!("CARGO_PKG_VERSION").into()));
            if let Err(e) = config.save() {
                log!("setup not recorded: {e}");
            }
        }
        // Closed after this event: the window is still handling the click.
        post(CLOSE);
    }
}

fn connect(p: &Prefs) {
    fn on(f: impl FnOnce(&Settings)) {
        if let Some(s) = settings() {
            f(&s);
        }
    }
    p.on_go(|i| {
        on(|s| {
            s.with_prefs(|p| p.set_page(i));
            if i == Page::Monitoring as i32 || i == Page::Weather as i32 {
                s.fill(); // adapters may have come and gone
            }
        })
    });
    p.on_set_startup(|want| {
        if want != engine::starts_with_windows() {
            engine::command(tray::TOGGLE_STARTUP);
        }
        on(|s| s.with_prefs(|p| p.set_startup(want)));
    });
    p.on_set_scale(|i| {
        on(|s| s.change("appearance", &[("interface_scale", Setting::Number(pick(&SCALES, i) as f64))]));
        on(|s| s.with_prefs(|p| p.set_scale(i)));
    });
    p.on_toggle_widget(|i| on(|s| s.toggle_widget(i as usize)));
    p.on_set_stealth(|want| {
        on(|s| {
            if (s.config.borrow().current.mode == Mode::Stealth) != want {
                engine::command(tray::TOGGLE_MODE);
            }
        })
    });
    p.on_set_bar_edge(|i| on(|s| s.change_widget(stealth::BAR, &[("edge", stealth::edge_setting(i == 1))])));
    p.on_set_autohide(|want| on(|s| s.change_widget(stealth::BAR, &[("autohide", stealth::autohide_setting(want))])));
    p.on_toggle_module(|id| on(|s| s.change_modules(|m| stealth::toggled(m, &id))));
    p.on_move_module(|id, later| on(|s| s.change_modules(|m| stealth::moved(m, &id, later))));
    p.on_arrange(|| engine::command(tray::START_EDIT));
    p.on_show_all(|| engine::command(tray::SHOW_ALL));
    p.on_run_setup(|| {
        on(|s| {
            s.with_prefs(|p| {
                p.set_step(0);
                p.set_wizard(true);
            })
        })
    });
    p.on_open_folder(|| engine::native::dialog::reveal(&engine::config_path()));
    p.on_set_accent(|i| {
        if let Some(&(r, g, b)) = ACCENTS.get(i as usize) {
            on(|s| s.change("appearance", &[("accent", Setting::Text(format!("#{r:02x}{g:02x}{b:02x}")))]));
            on(|s| s.with_prefs(|p| p.set_accent(i)));
        }
    });
    p.on_set_accent_hex(|hex| {
        let hex = hex.trim().to_ascii_lowercase();
        let hex = if hex.starts_with('#') { hex } else { format!("#{hex}") };
        let valid = hex.len() == 7 && u32::from_str_radix(&hex[1..], 16).is_ok();
        if valid {
            on(|s| s.change("appearance", &[("accent", Setting::Text(hex))]));
        }
    });
    p.on_set_adaptive(|v| {
        on(|s| s.change("appearance", &[("adaptive_color", Setting::Flag(v))]));
        on(|s| s.with_prefs(|p| p.set_adaptive(v)));
    });
    p.on_set_opacity(|v| {
        let v = (v * 20.0).round() / 20.0; // steps of 5%
        on(|s| s.change("appearance", &[("surface_opacity", Setting::Number(v as f64))]));
        on(|s| s.with_prefs(|p| p.set_opacity(v)));
    });
    p.on_set_corners(|i| {
        on(|s| s.change("appearance", &[("corner_radius", Setting::Number(pick(&CORNERS, i) as f64))]));
        on(|s| s.with_prefs(|p| p.set_corners(i)));
    });
    p.on_set_glass(|v| {
        on(|s| s.change("appearance", &[("glass", Setting::Flag(v))]));
        on(|s| s.with_prefs(|p| p.set_glass(v)));
    });
    p.on_set_animations(|v| {
        on(|s| s.change("appearance", &[("animations", Setting::Flag(v))]));
        on(|s| s.with_prefs(|p| p.set_animations(v)));
    });
    p.on_set_interval(|i| {
        on(|s| s.change("monitoring", &[("interval_ms", Setting::Number(pick(&INTERVALS, i) as f64))]));
        on(|s| s.with_prefs(|p| p.set_interval(i)));
    });
    p.on_set_storage_interval(|i| {
        let secs = pick(&STORAGE_INTERVALS, i) as f64;
        on(|s| s.change("monitoring", &[("storage_interval_s", Setting::Number(secs))]));
        on(|s| s.with_prefs(|p| p.set_storage_interval(i)));
    });
    p.on_set_gpu(|i| {
        on(|s| {
            let name = (i > 0).then(|| s.gpus.borrow().get(i as usize).cloned()).flatten();
            s.change_widget("gpu", &[("adapter", name.map_or(Setting::Remove, |n| Setting::Text(strip_absent(&n))))]);
            s.with_prefs(|p| p.set_gpu(i));
        })
    });
    p.on_set_adapter(|i| {
        on(|s| {
            let name = (i > 0).then(|| s.adapters.borrow().get(i as usize).cloned()).flatten();
            let setting = name.map_or(Setting::Remove, |n| Setting::Text(strip_absent(&n)));
            s.change_widget("network", &[("adapter", setting)]);
            s.with_prefs(|p| p.set_adapter(i));
        })
    });
    p.on_set_net_units(|i| {
        let setting = if i == 1 { Setting::Text("bytes".into()) } else { Setting::Remove };
        on(|s| s.change_widget("network", &[("units", setting)]));
        on(|s| s.with_prefs(|p| p.set_net_units(i)));
    });
    p.on_set_clock_hours(|i| {
        let setting = match i {
            1 => Setting::Text("12".into()),
            2 => Setting::Text("24".into()),
            _ => Setting::Remove,
        };
        on(|s| s.change_widget("clock", &[("hours", setting)]));
        on(|s| s.with_prefs(|p| p.set_clock_hours(i)));
    });
    p.on_set_clock_seconds(|v| {
        on(|s| s.change_widget("clock", &[("seconds", if v { Setting::Flag(true) } else { Setting::Remove })]));
        on(|s| s.with_prefs(|p| p.set_clock_seconds(v)));
    });
    p.on_test_key(|key| on(|s| s.test_key(&key)));
    p.on_remove_key(|| {
        crate::credentials::remove_weather_key();
        engine::command(tray::RELOAD);
        on(|s| {
            s.with_prefs(|p| {
                p.set_has_key(false);
                p.set_key_good(false);
                p.set_key_status("The key was removed from this PC. The Weather widget asks for one again.".into());
            })
        });
    });
    p.on_search(|text| on(|s| s.search(&text)));
    p.on_pick(|i| on(|s| s.pick(i as usize)));
    p.on_set_units(|i| {
        let setting = match i {
            1 => Setting::Text("celsius".into()),
            2 => Setting::Text("fahrenheit".into()),
            _ => Setting::Remove,
        };
        on(|s| s.change_widget("weather", &[("units", setting)]));
        on(|s| s.with_prefs(|p| p.set_units(i)));
    });
    p.on_set_refresh(|i| {
        let minutes = pick(&REFRESH_MINUTES, i) as f64;
        on(|s| s.change_widget("weather", &[("refresh_minutes", Setting::Number(minutes))]));
        on(|s| s.with_prefs(|p| p.set_refresh(i)));
    });
    p.on_set_weather_on(|v| on(|s| s.set_weather_on(v)));
    p.on_link(|url| open_link(&url));
    p.on_next(|| on(|s| s.with_prefs(|p| p.set_step((p.get_step() + 1).min(4)))));
    p.on_back(|| on(|s| s.with_prefs(|p| p.set_step((p.get_step() - 1).max(0)))));
    p.on_skip(|| on(|s| s.end_setup()));
    p.on_finish(|| on(|s| s.end_setup()));
}

fn post(value: usize) {
    if let Some(post) = POST.get() {
        post(value);
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(items)))
}

/// The index of the choice nearest to a value.
fn nearest(choices: &[f32], v: f32) -> i32 {
    let mut best = 0;
    for (i, c) in choices.iter().enumerate() {
        if (c - v).abs() < (choices[best] - v).abs() {
            best = i;
        }
    }
    best as i32
}

fn pick(choices: &[f32], i: i32) -> f32 {
    choices[(i.max(0) as usize).min(choices.len() - 1)]
}

const ABSENT: &str = " (not connected)";

/// "Automatic", then each name; a chosen name that is not present is kept, marked.
fn choices(mut names: Vec<String>, chosen: Option<&str>) -> (Vec<String>, i32) {
    names.insert(0, "Automatic".into());
    let index = match chosen.map(str::trim).filter(|c| !c.is_empty()) {
        None => 0,
        Some(c) => match names.iter().position(|n| n.eq_ignore_ascii_case(c)) {
            Some(i) => i,
            None => {
                names.push(format!("{c}{ABSENT}"));
                names.len() - 1
            }
        },
    };
    (names, index as i32)
}

fn strip_absent(name: &str) -> String {
    name.strip_suffix(ABSENT).unwrap_or(name).to_owned()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Opens a web page in the user's browser.
fn open_link(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, w};
    if url.starts_with("https://") {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    }
}

/// Settings, and the windows beside it, as the engine's host sees them.
pub struct SettingsModule;

impl Module for SettingsModule {
    fn data_folder(&self) -> &'static str {
        "data"
    }

    fn prepare(&self, config: &Path) {
        let existed = config.exists();
        let completed = existed && {
            let (store, _) = ConfigStore::open(config.to_path_buf());
            store.text("setup", "completed").is_some()
        };
        SETUP_DUE.store(!completed, Ordering::Relaxed);
        UPGRADED.store(existed && !completed, Ordering::Relaxed);
    }

    fn start(&self, services: Services) {
        let _ = POST.set(services.post);
        wallpaper::start(&services, || post(WALLPAPER_WORK));
        wallpaper::window::start(&services, || post(STUDIO_CLOSED), || post(STUDIO_WORK));
        if settings().is_none() {
            SETTINGS.set(Some(Rc::new(Settings {
                config: services.config,
                theme: RefCell::new(services.theme),
                window: RefCell::new(None),
                jobs: channel(),
                busy: Cell::new(false),
                results: RefCell::new(Vec::new()),
                gpus: RefCell::new(Vec::new()),
                adapters: RefCell::new(Vec::new()),
            })));
        }
    }

    fn stop(&self) {
        wallpaper::window::stop();
        wallpaper::stop();
        if let Some(s) = SETTINGS.take() {
            s.window.take();
        }
    }

    fn draw(&self) -> bool {
        let window = settings().and_then(|s| s.window.borrow().as_ref().map(|w| w.native.clone()));
        let animating = window.is_some_and(|w| w.draw());
        wallpaper::window::draw() || animating
    }

    fn windows(&self) -> &'static [&'static str] {
        &[wallpaper::window::MENU_LABEL, SAVER_LABEL, SCREEN_OFF_LABEL]
    }

    fn open_window(&self, index: usize) {
        match index {
            STUDIO => wallpaper::window::open(),
            SAVER => wallpaper::saver::show_now(),
            _ => power::screen_off(),
        }
    }

    fn refresh(&self, theme: &Theme, reloaded: bool) {
        wallpaper::refresh();
        wallpaper::window::refresh(theme);
        let Some(s) = settings() else { return };
        s.theme.replace(theme.clone());
        if let Some(w) = s.window.borrow().as_ref() {
            engine::push_theme!(w.view.global::<ui::Theme>(), theme);
            w.native.set_interface_scale(theme.interface_scale);
        }
        if reloaded {
            s.fill();
        }
    }

    fn message(&self, value: usize) {
        let Some(s) = settings() else { return };
        match value {
            CLOSE => drop(s.window.take()),
            FINISHED => s.finished(),
            WALLPAPER_WORK => wallpaper::news(),
            STUDIO_WORK => wallpaper::window::news(),
            STUDIO_CLOSED => wallpaper::window::close(),
            _ => {}
        }
    }

    fn open(&self) {
        if let Some(s) = settings() {
            s.open(None);
        }
    }

    fn about(&self) {
        show(Page::About);
    }

    fn menu_label(&self) -> Option<&'static str> {
        Some("Settings…")
    }

    fn open_at_launch(&self) -> bool {
        SETUP_DUE.load(Ordering::Relaxed)
    }

    fn widget_menu_label(&self) -> Option<&'static str> {
        Some("Settings…")
    }

    fn open_for(&self, widget: &'static str) {
        if widget == wallpaper::ID {
            return wallpaper::window::open();
        }
        show(match widget {
            "weather" => Page::Weather,
            stealth::BAR => Page::Stealth,
            "clock" | "recycle" => Page::Widgets,
            "gpu" | "network" | "cpu" | "memory" | "storage" => Page::Monitoring,
            _ => Page::General,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_keep_a_missing_pick() {
        assert_eq!(nearest(&SCALES, 1.0), 1);
        assert_eq!(nearest(&INTERVALS, 1200.0), 1);
        assert_eq!(pick(&CORNERS, 9), 20.0);
        let (names, i) = choices(vec!["Wi-Fi".into()], None);
        assert_eq!((names.len(), i), (2, 0));
        let (names, i) = choices(vec!["Wi-Fi".into()], Some("wi-fi"));
        assert_eq!((names[i as usize].as_str()), "Wi-Fi");
        let (names, i) = choices(vec!["Wi-Fi".into()], Some("Ethernet"));
        assert_eq!(names[i as usize], "Ethernet (not connected)");
        assert_eq!(strip_absent(&names[i as usize]), "Ethernet");
    }
}
