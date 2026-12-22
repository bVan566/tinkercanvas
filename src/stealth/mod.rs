//! Stealth Mode: a slim status bar along a screen edge instead of widgets, out
//! of sight until it is wanted. It shows the same readings, from the same services and with the same choices
//! (adapters, units, hours) as the widgets do; only its layout is its own, in
//! `[stealth.bar]`. Sound, media and the way to other windows are on it too.

mod media;
mod panels;
mod sound;

pub use panels::POPUPS;

use crate::wallpaper;
use crate::widgets::clock::{self, Hours};
use crate::widgets::network::speed;
use crate::widgets::ui::{self, BarItem, BarState, BarTool, BarWindow};
use crate::widgets::weather;
use engine::app::app;
use engine::log;
use engine::monitor::{DriveInfo, GpuInfo, NetworkSample, Reading, Topic};
use engine::native::appbar::Edge;
use engine::native::tray;
use engine::widgets::{MenuItem, Options, Setting, Spec, Widget, defer, store, toggle_popup};
use media::{Button, Media};
use slint::{ComponentHandle, Model, ModelRc, PlatformError, Timer, TimerMode, VecModel};
use sound::Sound;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

pub const BAR: &str = "stealth.bar";

pub const SURFACES: &[Spec] = &[Spec {
    id: BAR,
    name: "Status bar",
    default_enabled: true,
    default_size: (0.0, 44.0),
    min_size: (0.0, 44.0),
    create,
}];

/// Something the bar can show.
pub struct Module {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
}

/// Every module, in the order the bar has them until they are moved.
pub const MODULES: &[Module] = &[
    Module { id: "cpu", name: "CPU", about: "Processor use." },
    Module { id: "memory", name: "Memory", about: "Memory (RAM) in use." },
    Module { id: "gpu", name: "GPU", about: "Graphics use." },
    Module { id: "storage", name: "Storage", about: "How full each drive is." },
    Module {
        id: "network",
        name: "Network",
        about: "Download and upload speeds. Click for Windows' network settings.",
    },
    Module {
        id: "clock",
        name: "Date and time",
        about: "Sits in the middle, unless it is first or last. Click for a calendar.",
    },
    Module {
        id: "media",
        name: "Media",
        about: "What is playing, with buttons to control it. Only there while something is.",
    },
    Module { id: "sound", name: "Volume", about: "Drag the slider or turn the wheel; click the speaker to mute." },
    Module { id: "weather", name: "Weather", about: "Temperature and conditions now. Click for the next days." },
    Module {
        id: "wallpaper",
        name: "Wallpaper",
        about: "The wallpaper shown now. Click to change it. Only there once Wallpaper Studio has pictures.",
    },
    Module {
        id: "tools",
        name: "Buttons",
        about: "TinkerCanvas's other windows, the screen off, Canvas Mode and Settings.",
    },
];

/// More drives than this would crowd the bar.
const MOST_DRIVES: usize = 4;

const TOP: u32 = 1;
const BOTTOM: u32 = 2;
const HIDE: u32 = 3;
const MODULE_FIRST: u32 = 10;

fn known(id: &str) -> Option<&'static str> {
    MODULES.iter().map(|m| m.id).find(|m| *m == id)
}

/// Whether the bar hides, which it only does at the top.
pub fn hides(options: &Options) -> bool {
    options.flag("autohide").unwrap_or(true)
}

pub fn autohide_setting(on: bool) -> Setting {
    if on { Setting::Remove } else { Setting::Flag(false) }
}

/// The modules shown, in order. Names that mean nothing, and repeats, are left out.
pub fn shown(options: &Options) -> Vec<&'static str> {
    match options.list("modules") {
        None => MODULES.iter().map(|m| m.id).collect(),
        Some(list) => tidy(&list),
    }
}

fn tidy(list: &[String]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for id in list.iter().filter_map(|m| known(m.trim())) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Every module for a list of them: those shown, in order, then the rest.
pub fn listed(shown: &[&'static str]) -> Vec<&'static Module> {
    let on = shown.iter().filter_map(|id| MODULES.iter().find(|m| m.id == *id));
    on.chain(MODULES.iter().filter(|m| !shown.contains(&m.id))).collect()
}

pub fn toggled(mut shown: Vec<&'static str>, id: &str) -> Vec<&'static str> {
    if shown.contains(&id) {
        shown.retain(|m| *m != id);
    } else {
        shown.extend(known(id));
    }
    shown
}

/// Moves a module one place towards the start or the end.
pub fn moved(mut shown: Vec<&'static str>, id: &str, later: bool) -> Vec<&'static str> {
    if let Some(i) = shown.iter().position(|m| *m == id) {
        let to = if later { i + 1 } else { i.wrapping_sub(1) };
        if to < shown.len() {
            shown.swap(i, to);
        }
    }
    shown
}

pub fn modules_setting(shown: &[&str]) -> Setting {
    Setting::List(shown.iter().map(|m| (*m).to_owned()).collect())
}

pub fn edge_setting(bottom: bool) -> Setting {
    Setting::Text(if bottom { "bottom" } else { "top" }.into())
}

/// The data choices the widgets have made.
#[derive(Default)]
struct Choices {
    gpu: Option<String>,
    network: Option<String>,
    bytes: bool,
    hours: Hours,
}

struct Inner {
    view: BarWindow,
    /// What is before the middle of the bar, in it and after it.
    items: [Rc<VecModel<BarItem>>; 3],
    shown: RefCell<Vec<&'static str>>,
    edge: Cell<Edge>,
    choices: RefCell<Choices>,
    /// The latest figures of each module.
    figures: RefCell<BTreeMap<&'static str, Vec<BarItem>>>,
    /// Only while the bar shows the weather, so nothing is asked for otherwise.
    weather: RefCell<Option<Rc<weather::Service>>>,
    minute: Timer,
    /// These follow Windows only while the bar shows them.
    sound: RefCell<Option<Sound>>,
    media: RefCell<Option<Media>>,
    hides: Cell<bool>,
}

struct Bar(Rc<Inner>);

fn create() -> Result<Box<dyn Widget>, PlatformError> {
    let view = BarWindow::new()?;
    let items = [(); 3].map(|()| Rc::new(VecModel::default()));
    view.set_before(ModelRc::from(items[0].clone()));
    view.set_middle(ModelRc::from(items[1].clone()));
    view.set_after(ModelRc::from(items[2].clone()));
    let inner = Rc::new(Inner {
        view,
        items,
        shown: RefCell::default(),
        edge: Cell::default(),
        choices: RefCell::default(),
        figures: RefCell::default(),
        weather: RefCell::default(),
        minute: Timer::default(),
        sound: RefCell::default(),
        media: RefCell::default(),
        hides: Cell::default(),
    });
    let state = inner.view.global::<BarState>();
    state.on_clicked(|module, at| match module.as_str() {
        // Until there is a place and a key, there is only something to set up.
        "weather" if matches!(weather::service().brief(), weather::Brief::NotSetUp) => {
            defer(|| crate::settings::show(crate::settings::Page::Weather))
        }
        "weather" => toggle_popup(panels::FORECAST, at),
        "network" => defer(network_settings),
        "clock" => toggle_popup(panels::CALENDAR, at),
        "wallpaper" => toggle_popup(panels::WALLPAPER, at),
        _ => {}
    });
    let weak = Rc::downgrade(&inner);
    state.on_set_level(move |level| {
        let Some(inner) = weak.upgrade() else { return };
        if let Some(s) = &*inner.sound.borrow() {
            s.set_level(level);
            // Turning it up is asking to hear something.
            if inner.view.global::<BarState>().get_muted() && level > 0.0 {
                s.set_muted(false);
            }
        }
    });
    let weak = Rc::downgrade(&inner);
    state.on_mute(move || {
        let Some(inner) = weak.upgrade() else { return };
        if let Some(s) = &*inner.sound.borrow() {
            s.set_muted(!inner.view.global::<BarState>().get_muted());
        }
    });
    let weak = Rc::downgrade(&inner);
    state.on_media_pressed(move |b| {
        let Some(inner) = weak.upgrade() else { return };
        if let Some(m) = &*inner.media.borrow() {
            m.press(match b {
                0 => Button::Previous,
                1 => Button::Toggle,
                _ => Button::Next,
            });
        }
    });

    // The screen saver has its button in the wallpaper's panel.
    let windows = app().module.map(|m| m.windows()).unwrap_or_default().iter().enumerate();
    let windows: Vec<(usize, &str)> =
        windows.map(|(i, n)| (i, *n)).filter(|(_, n)| *n != crate::settings::SAVER_LABEL).collect();
    let tool = |name: &str, icon: &str| BarTool { name: name.into(), icon: icon.into() };
    let icon = |n: &str| match n {
        wallpaper::window::MENU_LABEL => "\u{e8b9}",
        crate::settings::SCREEN_OFF_LABEL => "\u{e708}",
        _ => "\u{e8a7}",
    };
    let mut tools: Vec<_> = windows.iter().map(|(_, n)| tool(n.trim_end_matches('…'), icon(n))).collect();
    tools.extend([tool("Canvas Mode", "\u{e80a}"), tool("Settings", "\u{e713}")]);
    state.set_tools(ModelRc::new(VecModel::from(tools)));
    state.on_tool_pressed(move |i| match (i as usize).checked_sub(windows.len()) {
        None => engine::command(tray::WINDOW_FIRST + windows[i as usize].0 as u16),
        Some(0) => engine::command(tray::TOGGLE_MODE),
        Some(_) => defer(|| crate::settings::show(crate::settings::Page::Stealth)),
    });
    Ok(Box::new(Bar(inner)))
}

fn network_settings() {
    let page = w!("ms-settings:network-status");
    let result = unsafe { ShellExecuteW(None, w!("open"), page, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if result.0 as isize <= 32 {
        log!("network settings could not be opened");
    }
}

/// Starts following something the bar shows, or stops when it no longer does.
fn follow<T>(slot: &RefCell<Option<T>>, shown: bool, start: impl FnOnce() -> Option<T>) {
    if !shown {
        slot.take();
    } else if slot.borrow().is_none() {
        slot.replace(start());
    }
}

/// A module that is more than figures; `ui/bar.slint` knows the kinds.
fn strip(kind: i32) -> Vec<BarItem> {
    vec![BarItem { kind, ..Default::default() }]
}

/// What comes before the middle of the bar, in it and after it. Only the time
/// goes in the middle, and only when it has something on both sides.
fn sides<'a>(shown: &'a [&'static str]) -> [&'a [&'static str]; 3] {
    match shown.iter().position(|m| *m == "clock") {
        Some(i) if i > 0 && i + 1 < shown.len() => [&shown[..i], &shown[i..=i], &shown[i + 1..]],
        _ => [shown, &[], &[]],
    }
}

fn figure(label: &str, value: String, room: i32) -> BarItem {
    BarItem { label: label.into(), value: value.into(), room, ..Default::default() }
}

/// File names can be any length; the bar's room is not.
fn shortened(name: &str) -> String {
    const MOST: usize = 16;
    if name.chars().count() <= MOST {
        return name.to_owned();
    }
    let cut: String = name.chars().take(MOST - 1).collect();
    format!("{}…", cut.trim_end())
}

fn percent(label: &str, fraction: f32) -> BarItem {
    let value = format!("{:.0}%", fraction * 100.0);
    BarItem { metered: true, fraction, ..figure(label, value, 4) }
}

/// A ring still to be filled.
fn unknown(label: &str) -> BarItem {
    BarItem { metered: true, ..figure(label, "–".into(), 4) }
}

fn gpu(adapters: &[GpuInfo], pinned: Option<&str>) -> BarItem {
    let adapter = match pinned {
        Some(name) => adapters.iter().find(|a| a.name == name),
        None => adapters.first(),
    };
    adapter.and_then(|a| a.load).map_or_else(|| unknown("GPU"), |load| percent("GPU", load))
}

fn drives(all: &[DriveInfo]) -> Vec<BarItem> {
    let one = |d: &DriveInfo| percent(&format!("{}:", d.letter), d.used as f32 / d.total.max(1) as f32);
    all.iter().take(MOST_DRIVES).map(one).collect()
}

fn network(sample: &NetworkSample, pinned: Option<&str>, bytes: bool) -> Vec<BarItem> {
    let adapter = match pinned {
        Some(name) => sample.adapters.iter().find(|a| a.name == name),
        None => sample.active.and_then(|l| sample.adapters.iter().find(|a| a.luid == l)),
    };
    let Some(a) = adapter.filter(|a| a.connected) else {
        return vec![BarItem { clickable: true, ..figure("Network", "Offline".into(), 0) }];
    };
    let rate = |r: Option<f64>| r.map_or("–".into(), |r| speed(r, !bytes));
    vec![BarItem { kind: 4, clickable: true, ..figure(&rate(a.sent), rate(a.received), 10) }]
}

impl Inner {
    /// Takes a module's new figures. What reads the same is not drawn again.
    fn set(&self, module: &'static str, figures: Vec<BarItem>) {
        if self.figures.borrow().get(module) != Some(&figures) {
            self.figures.borrow_mut().insert(module, figures);
            self.lay_out();
        }
    }

    fn lay_out(&self) {
        let figures = self.figures.borrow();
        let shown = self.shown.borrow();
        for (modules, model) in sides(&shown).into_iter().zip(&self.items) {
            let of = |m: &&'static str| {
                let name = *m;
                let its = figures.get(name).into_iter().flatten();
                its.map(move |f| BarItem { module: name.into(), ..f.clone() })
            };
            let items: Vec<BarItem> = modules.iter().flat_map(of).collect();
            if items.len() != model.row_count() {
                // The slider may be another one now.
                self.view.global::<BarState>().set_level_held(false);
                model.set_vec(items);
                continue;
            }
            for (i, item) in items.into_iter().enumerate() {
                if model.row_data(i).as_ref() != Some(&item) {
                    model.set_row_data(i, item);
                }
            }
        }
    }

    fn show_time(&self) {
        let (date, time) = clock::brief(self.choices.borrow().hours);
        self.set("clock", vec![BarItem { kind: 5, clickable: true, ..figure(&date, time, 0) }]);
    }

    fn show_sound(&self) {
        let Some(s) = self.sound.borrow().as_ref().and_then(|s| s.state()) else { return };
        let v = self.view.global::<BarState>();
        v.set_sound_ready(s.device.is_some());
        v.set_muted(s.muted);
        if !v.get_level_held() {
            v.set_level(s.level);
        }
    }

    fn show_media(&self) {
        let state = self.media.borrow().as_ref().and_then(|m| m.state());
        if let Some(m) = &state {
            let v = self.view.global::<BarState>();
            v.set_media_title(if m.title.is_empty() { "Unknown title" } else { &m.title }.into());
            v.set_media_artist(m.artist.as_str().into());
            v.set_playing(m.playing);
            v.set_can_toggle(m.can_toggle);
            v.set_can_go_back(m.can_go_back);
            v.set_can_skip(m.can_skip);
        }
        self.set("media", if state.is_some() { strip(2) } else { Vec::new() });
    }

    fn show_wallpaper(&self) {
        let Some(g) = wallpaper::studio().map(|s| s.glance()) else { return };
        let item = match &g.path {
            _ if g.empty => None,
            Some(_) => Some(figure("Wallpaper", shortened(&g.title), 0)),
            None => Some(BarItem { quiet: true, ..figure("Wallpaper", "Choose one".into(), 0) }),
        };
        self.set("wallpaper", item.map(|i| BarItem { clickable: true, ..i }).into_iter().collect());
    }

    fn show_weather(&self) {
        let Some(w) = self.weather.borrow().clone() else { return };
        let item = match w.brief() {
            weather::Brief::NotSetUp => BarItem { quiet: true, ..figure("Weather", "Set up".into(), 0) },
            weather::Brief::Waiting => BarItem { quiet: true, ..figure("Weather", "–".into(), 0) },
            weather::Brief::Now { temperature, condition, stale } => {
                BarItem { quiet: stale, ..figure(&condition, temperature, 0) }
            }
        };
        self.set("weather", vec![BarItem { clickable: true, ..item }]);
    }
}

/// Shows the time and wakes again just after the next minute begins.
fn keep_time(inner: &Rc<Inner>) {
    inner.show_time();
    let weak: Weak<Inner> = Rc::downgrade(inner);
    inner.minute.start(TimerMode::SingleShot, clock::until_next(false), move || {
        if let Some(inner) = weak.upgrade() {
            keep_time(&inner);
        }
    });
}

impl Widget for Bar {
    fn topics(&self) -> Vec<Topic> {
        let topic = |m: &&str| match *m {
            "cpu" => Some(Topic::Cpu),
            "memory" => Some(Topic::Memory),
            "gpu" => Some(Topic::Gpu),
            "storage" => Some(Topic::Storage),
            "network" => Some(Topic::Network),
            _ => None,
        };
        self.0.shown.borrow().iter().filter_map(topic).collect()
    }

    fn update(&self, reading: &Reading) {
        let i = &self.0;
        let (module, figures) = {
            let c = i.choices.borrow();
            match reading {
                Reading::Cpu(load) => ("cpu", vec![percent("CPU", *load)]),
                Reading::Memory { used, total } => {
                    ("memory", vec![percent("RAM", *used as f32 / (*total).max(1) as f32)])
                }
                Reading::Gpu(adapters) => ("gpu", vec![gpu(adapters, c.gpu.as_deref())]),
                Reading::Storage(all) => ("storage", drives(all)),
                Reading::Network(sample) => ("network", network(sample, c.network.as_deref(), c.bytes)),
            }
        };
        i.set(module, figures);
    }

    fn configure(&self, options: &Options) {
        let i = &self.0;
        let pinned = |o: &Options| o.text("adapter").map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let net = options.of_widget("network");
        let modules = shown(options);
        i.choices.replace(Choices {
            gpu: pinned(&options.of_widget("gpu")),
            network: pinned(&net),
            bytes: net.text("units") == Some("bytes"),
            hours: Hours::from_setting(options.of_widget("clock").text("hours")),
        });
        let edge = Edge::from_setting(options.text("edge"));
        i.edge.set(edge);
        i.view.set_at_bottom(edge == Edge::Bottom);
        i.hides.set(hides(options));
        follow(&i.sound, modules.contains(&"sound"), Sound::start);
        follow(&i.media, modules.contains(&"media"), Media::start);
        if modules.contains(&"weather") {
            let service = i.weather.take().unwrap_or_else(weather::service);
            service.configure(&options.of_widget("weather"));
            i.weather.replace(Some(service));
        } else {
            i.weather.take();
        }
        {
            // A dash where a figure is still to come, so that nothing jumps in.
            let mut figures = i.figures.borrow_mut();
            for (id, label) in [("cpu", "CPU"), ("memory", "RAM"), ("gpu", "GPU")] {
                figures.entry(id).or_insert_with(|| vec![unknown(label)]);
            }
            figures.entry("sound").or_insert_with(|| strip(1));
            figures.entry("tools").or_insert_with(|| strip(3));
        }
        i.shown.replace(modules);
        i.lay_out();
        i.show_weather();
        i.show_wallpaper();
        i.show_media();
        keep_time(i);
    }

    /// Also called at once when the sound or what is playing changes.
    fn poll(&self) {
        let i = &self.0;
        i.show_sound();
        i.show_media();
        i.show_wallpaper();
        let weather = i.weather.borrow().clone();
        if let Some(w) = weather {
            w.poll();
            i.show_weather();
        }
        i.show_time(); // at once after sleep or a change of time zone
    }

    fn menu(&self) -> Vec<MenuItem> {
        let shown = self.0.shown.borrow();
        let modules = MODULES.iter().zip(MODULE_FIRST..);
        let edge = self.0.edge.get();
        let mut menu = vec![
            MenuItem::submenu(
                "Show",
                modules.map(|(m, id)| MenuItem::check(id, m.name, shown.contains(&m.id))).collect(),
            ),
            MenuItem::submenu(
                "Position",
                vec![
                    MenuItem::check(TOP, "Top of the screen", edge == Edge::Top),
                    MenuItem::check(BOTTOM, "Bottom, above the taskbar", edge == Edge::Bottom),
                ],
            ),
        ];
        if edge == Edge::Top {
            menu.push(MenuItem::check(HIDE, "Hide until the pointer is at the top", self.0.hides.get()));
        }
        menu
    }

    fn choose(&self, id: u32) {
        let change = match id {
            HIDE => ("autohide", autohide_setting(!self.0.hides.get())),
            TOP | BOTTOM => ("edge", edge_setting(id == BOTTOM)),
            n => {
                let Some(m) = n.checked_sub(MODULE_FIRST).and_then(|n| MODULES.get(n as usize)) else { return };
                ("modules", modules_setting(&toggled(self.0.shown.borrow().clone(), m.id)))
            }
        };
        store(BAR, vec![change]);
    }

    fn apply_theme(&self, t: &engine::theme::Theme) {
        engine::push_theme!(self.0.view.global::<ui::Theme>(), t);
    }

    fn set_state(&self, editing: bool, paused: bool) {
        let g = self.0.view.global::<ui::Theme>();
        g.set_editing(editing);
        g.set_paused(paused);
    }

    fn show(&self) -> Result<(), PlatformError> {
        self.0.view.show()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::monitor::NetAdapter;

    #[test]
    fn modules_keep_their_order() {
        let all = shown(&Options::default());
        assert_eq!(all.len(), MODULES.len());
        let list = |l: &[&str]| tidy(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(list(&["clock", "nonsense", "cpu", "clock"]), ["clock", "cpu"]);
        assert_eq!(moved(list(&["clock", "cpu"]), "cpu", false), ["cpu", "clock"]);
        assert_eq!(moved(list(&["clock", "cpu"]), "clock", false), ["clock", "cpu"]);
        assert_eq!(moved(list(&["clock", "cpu"]), "cpu", true), ["clock", "cpu"]);
        assert_eq!(toggled(list(&["clock", "cpu"]), "clock"), ["cpu"]);
        assert_eq!(toggled(list(&["cpu"]), "gpu"), ["cpu", "gpu"]);
        let rows = listed(&["clock"]);
        assert_eq!((rows[0].id, rows[1].id, rows.len()), ("clock", "cpu", MODULES.len()));
    }

    #[test]
    fn the_time_is_in_the_middle() {
        let parts = |l: &[&'static str]| sides(l).map(|s| s.len());
        assert_eq!(parts(&["cpu", "gpu", "clock", "sound"]), [2, 1, 1]);
        assert_eq!(parts(&["cpu", "clock"]), [2, 0, 0]);
        assert_eq!(parts(&["clock", "cpu"]), [2, 0, 0]);
        assert_eq!(parts(&["cpu", "gpu"]), [2, 0, 0]);
        let all = shown(&Options::default());
        assert!(sides(&all).iter().all(|s| !s.is_empty()));
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(shortened("misty forest"), "misty forest");
        assert_eq!(shortened("a very long name of a file"), "a very long nam…");
    }

    #[test]
    fn figures_are_honest() {
        let cpu = percent("CPU", 0.954);
        assert_eq!((cpu.value.as_str(), cpu.metered), ("95%", true));
        assert_eq!(gpu(&[], None).value, "–");
        let a = |name: &str, luid, connected| NetAdapter {
            luid,
            name: name.into(),
            description: String::new(),
            connected,
            received: Some(1_250_000.0),
            sent: None,
        };
        let s = NetworkSample { adapters: vec![a("Wi-Fi", 1, true), a("Ethernet", 2, false)], active: Some(1) };
        let items = network(&s, None, false);
        assert_eq!((items[0].value.as_str(), items[0].label.as_str()), ("10.0 Mb/s", "–"));
        assert_eq!(network(&s, Some("Ethernet"), false)[0].value, "Offline");
        assert_eq!(network(&s, Some("Wi-Fi"), true)[0].value, "1.2 MB/s");
    }
}
