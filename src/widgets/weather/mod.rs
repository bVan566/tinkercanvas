//! Current weather and a short forecast for one place, from WeatherAPI.com.
//!
//! WeatherAPI needs the user's own API key, entered and tested in Settings and
//! kept in Windows Credential Manager. The place, the units and how often to
//! refresh are also chosen in Settings and saved under `[widgets.weather]`.
//! Forecasts are fetched off the UI thread, only while the widget can be seen.
//! If a refresh fails, the last forecast stays, marked with the time it was
//! fetched, and is asked for again a little later.
//!
//! [`Service`] has the forecast; the widget and Stealth Mode's bar show it.

pub mod forecast;
mod http;
pub mod panel;

use super::ui;
use engine::widgets::{MenuItem, Options, Setting, Widget, defer, store, wake};
use forecast::{Place, Report};
use slint::{ComponentHandle, ModelRc, PlatformError, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_IMEASURE, TIME_NOSECONDS,
};
use windows::core::{PCWSTR, w};

const ID: &str = "weather";
const SETTINGS: u32 = 1;
const CELSIUS: u32 = 2;
const FAHRENHEIT: u32 = 3;
const REFRESH: u32 = 4;
const AUTOMATIC: u32 = 5;
/// After a failed refresh, try again this soon (or at the usual time, if sooner).
const RETRY: Duration = Duration::from_secs(5 * 60);
/// A forecast older than this is marked as out of date even without a failure.
const STALE_AFTER: Duration = Duration::from_secs(3 * 60 * 60);

enum Outcome {
    /// The forecast for the place at these coordinates.
    Forecast((f64, f64), Result<Report, String>),
    Found(Result<Place, String>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Units {
    /// Fahrenheit where Windows' region uses US measurements, Celsius elsewhere.
    #[default]
    Automatic,
    Celsius,
    Fahrenheit,
}

impl Units {
    pub fn from_setting(text: Option<&str>) -> Self {
        match text {
            Some("fahrenheit" | "f" | "imperial") => Units::Fahrenheit,
            Some("celsius" | "c" | "metric") => Units::Celsius,
            _ => Units::Automatic,
        }
    }

    pub fn fahrenheit(self) -> bool {
        match self {
            Units::Fahrenheit => true,
            Units::Celsius => false,
            Units::Automatic => region_uses_fahrenheit(),
        }
    }
}

#[derive(Default)]
struct State {
    /// The user's WeatherAPI key, from Credential Manager.
    key: Option<String>,
    place: Option<Place>,
    /// A name to look up, found in the configuration without coordinates.
    look_up: Option<String>,
    units: Units,
    every: Duration,
    report: Option<Report>,
    /// When the shown forecast arrived, and that time as the user writes times.
    fetched: Option<(Instant, String)>,
    problem: Option<String>,
    /// Why a place named by hand was not found; the shown forecast is still good.
    notice: Option<String>,
    due: Option<Instant>,
    job: Option<Receiver<Outcome>>,
}

/// The weather for the chosen place. There is one however many views show it,
/// for as long as any does.
pub struct Service {
    state: RefCell<State>,
    /// Goes up with every change to the state.
    revision: Cell<u32>,
}

thread_local! {
    static SERVICE: RefCell<Weak<Service>> = const { RefCell::new(Weak::new()) };
}

pub fn service() -> Rc<Service> {
    SERVICE.with_borrow_mut(|s| {
        s.upgrade().unwrap_or_else(|| {
            let state = RefCell::new(State { every: Duration::from_secs(30 * 60), ..Default::default() });
            let new = Rc::new(Service { state, revision: Cell::new(0) });
            *s = Rc::downgrade(&new);
            new
        })
    })
}

/// The weather in a few words.
pub enum Brief {
    /// There is no key, or no place.
    NotSetUp,
    Waiting,
    Now {
        temperature: String,
        condition: String,
        stale: bool,
    },
}

struct Inner {
    view: ui::WeatherWidget,
    service: Rc<Service>,
    /// The revision shown, and whether as out of date.
    shown: Cell<Option<(u32, bool)>>,
}

struct Weather(Rc<Inner>);

pub fn create() -> Result<Box<dyn Widget>, PlatformError> {
    let view = ui::WeatherWidget::new()?;
    let inner = Rc::new(Inner { view, service: service(), shown: Cell::default() });
    // A window must not open inside the click that asked for it.
    inner.view.on_set_location(|| defer(|| crate::settings::show(crate::settings::Page::Weather)));
    inner.render();
    Ok(Box::new(Weather(inner)))
}

impl Service {
    fn touch(&self) {
        self.revision.set(self.revision.get().wrapping_add(1));
    }

    /// Collects a forecast that has arrived, and asks for the next when it is due.
    pub fn poll(&self) {
        let outcome = {
            let mut s = self.state.borrow_mut();
            match s.job.as_ref().map(Receiver::try_recv) {
                Some(Ok(o)) => {
                    s.job = None;
                    Some(o)
                }
                Some(Err(TryRecvError::Empty)) => return,
                Some(Err(TryRecvError::Disconnected)) => {
                    s.job = None;
                    None
                }
                None => None,
            }
        };
        if let Some(o) = outcome {
            self.receive(o);
        }
        self.start_job();
    }

    fn receive(&self, outcome: Outcome) {
        self.touch();
        let mut s = self.state.borrow_mut();
        let now = Instant::now();
        match outcome {
            Outcome::Forecast(at, result) => {
                if s.place.as_ref().map(|p| (p.latitude, p.longitude)) != Some(at) {
                    return; // for a place no longer chosen
                }
                match result {
                    Ok(report) => {
                        s.report = Some(report);
                        s.fetched = Some((now, clock_time()));
                        s.problem = None;
                        s.due = Some(now + s.every);
                    }
                    Err(e) => {
                        engine::log!("weather not updated: {e}");
                        s.problem = Some(e);
                        s.due = Some(now + RETRY.min(s.every));
                    }
                }
            }
            Outcome::Found(Ok(place)) => {
                s.notice = None;
                drop(s);
                store(
                    ID,
                    vec![
                        ("location", Setting::Text(place.name)),
                        ("latitude", Setting::Number(place.latitude)),
                        ("longitude", Setting::Number(place.longitude)),
                    ],
                );
            }
            // With no forecast yet, a failed lookup is the problem; otherwise only a notice.
            Outcome::Found(Err(e)) if s.report.is_none() => s.problem = Some(e),
            Outcome::Found(Err(e)) => s.notice = Some(e),
        }
    }

    fn start_job(&self) {
        let mut s = self.state.borrow_mut();
        if s.job.is_some() {
            return;
        }
        let Some(key) = s.key.clone() else {
            return; // nothing can be asked for without a key
        };
        let (tx, rx) = channel();
        if let Some(name) = s.look_up.take() {
            std::thread::spawn(move || {
                let _ = tx.send(Outcome::Found(forecast::find(&key, &name)));
                wake();
            });
        } else if let Some(p) = s.place.as_ref().filter(|_| s.due.is_none_or(|t| Instant::now() >= t)) {
            let at = (p.latitude, p.longitude);
            std::thread::spawn(move || {
                let _ = tx.send(Outcome::Forecast(at, forecast::fetch(&key, at.0, at.1)));
                wake();
            });
        } else {
            return;
        }
        s.job = Some(rx);
        self.touch();
    }

    /// Asks for a new forecast now rather than when it is due.
    fn refresh(&self) {
        self.state.borrow_mut().due = None;
        self.poll();
    }

    /// What to say when the forecast is missing or old. Empty when all is well.
    fn status(&self) -> String {
        let s = self.state.borrow();
        match (&s.problem, s.job.is_some(), &s.report) {
            _ if s.notice.is_some() => capitalise(s.notice.as_deref().unwrap_or_default()),
            (Some(p), _, Some(_)) => format!("Couldn't refresh: {p}"),
            (Some(p), _, None) => capitalise(p),
            (None, true, None) => "Getting the forecast…".into(),
            _ => String::new(),
        }
    }

    /// When the forecast arrived, in words.
    fn updated(&self) -> String {
        self.state.borrow().fetched.as_ref().map(|(_, t)| format!("Updated {t}")).unwrap_or_default()
    }

    /// What it is now, with whether that is out of date: nothing is drawn again
    /// until this differs.
    fn version(&self) -> (u32, bool) {
        (self.revision.get(), self.stale())
    }

    fn degrees(&self, celsius: f64) -> String {
        let v = if self.state.borrow().units.fahrenheit() { celsius * 1.8 + 32.0 } else { celsius };
        format!("{}°", v.round() as i64)
    }

    fn stale(&self) -> bool {
        let s = self.state.borrow();
        s.problem.is_some() || s.fetched.as_ref().is_some_and(|(at, _)| at.elapsed() >= STALE_AFTER)
    }

    pub fn brief(&self) -> Brief {
        let s = self.state.borrow();
        match &s.report {
            Some(r) => Brief::Now {
                temperature: self.degrees(r.temperature),
                condition: r.condition.clone(),
                stale: self.stale(),
            },
            None if s.key.is_none() || (s.place.is_none() && s.look_up.is_none() && s.job.is_none()) => Brief::NotSetUp,
            None => Brief::Waiting,
        }
    }

    /// Takes the settings under `[widgets.weather]`.
    pub fn configure(&self, options: &Options) {
        self.touch();
        let mut s = self.state.borrow_mut();
        s.units = Units::from_setting(options.text("units"));
        let minutes = options.number("refresh_minutes").unwrap_or(30.0).clamp(10.0, 360.0);
        s.every = Duration::from_secs_f64(minutes * 60.0);
        let key = crate::credentials::weather_key();
        if key != s.key {
            // A new key may fix what the old one could not: ask again now.
            s.problem = None;
            s.due = None;
            s.job = None;
        }
        s.key = key;
        let name = options.text("location").map(str::trim).filter(|n| !n.is_empty());
        let coordinates = match (options.number("latitude"), options.number("longitude")) {
            (Some(lat), Some(lon)) if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) => {
                Some((lat, lon))
            }
            _ => None,
        };
        let place = coordinates.map(|(latitude, longitude)| Place {
            name: name.map_or_else(|| format!("{latitude:.2}, {longitude:.2}"), str::to_owned),
            latitude,
            longitude,
        });
        let moved =
            place.as_ref().map(|p| (p.latitude, p.longitude)) != s.place.as_ref().map(|p| (p.latitude, p.longitude));
        if moved {
            s.report = None;
            s.fetched = None;
            s.problem = None;
            s.notice = None;
            s.due = None;
            s.job = None;
        }
        // A place written by hand without coordinates is looked up once.
        if place.is_none() && s.look_up.is_none() {
            s.look_up = name.map(str::to_owned);
        }
        s.place = place;
    }
}

impl Inner {
    fn poll(&self) {
        self.service.poll();
        self.render();
    }

    fn render(&self) {
        let now = self.service.version();
        if self.shown.replace(Some(now)) == Some(now) {
            return;
        }
        let v = &self.view;
        let s = self.service.state.borrow();
        v.set_needs_key(s.key.is_none());
        v.set_has_location(s.place.is_some() || s.look_up.is_some() || s.job.is_some());
        v.set_location(s.place.as_ref().map(|p| p.name.clone()).unwrap_or_default().into());
        v.set_stale(now.1 && s.report.is_some());
        v.set_updated(self.service.updated().into());
        v.set_status(self.service.status().into());
        let Some(r) = s.report.clone() else {
            v.set_ready(false);
            v.set_days(ModelRc::default());
            return;
        };
        drop(s);
        v.set_ready(true);
        let degrees = |celsius| self.service.degrees(celsius);
        v.set_temperature(degrees(r.temperature).into());
        v.set_condition(r.condition.as_str().into());
        if let Some(today) = r.days.first() {
            v.set_high_low(format!("H {}  L {}", degrees(today.high), degrees(today.low)).into());
            v.set_precipitation(
                today.precipitation.map(|p| format!("{p}% chance of precipitation")).unwrap_or_default().into(),
            );
        }
        let days: Vec<ui::WeatherDay> = r
            .days
            .iter()
            .skip(1)
            .take(2) // what the widget has room for
            .map(|d| ui::WeatherDay {
                name: weekday(d.date).into(),
                condition: d.condition.as_str().into(),
                high: degrees(d.high).into(),
                low: degrees(d.low).into(),
                precipitation: d.precipitation.filter(|p| *p >= 10).map(|p| format!("{p}%")).unwrap_or_default().into(),
            })
            .collect();
        v.set_days(ModelRc::from(Rc::new(VecModel::from(days))));
    }
}

impl Widget for Weather {
    fn configure(&self, options: &Options) {
        self.0.service.configure(options);
        self.0.render();
    }

    fn poll(&self) {
        self.0.poll();
    }

    fn menu(&self) -> Vec<MenuItem> {
        let s = self.0.service.state.borrow();
        let mut items = Vec::new();
        if s.key.is_some() && s.place.is_some() {
            items.push(MenuItem::item(REFRESH, "Refresh now"));
        }
        items.push(MenuItem::submenu(
            "Units",
            vec![
                MenuItem::check(AUTOMATIC, "Automatic (from your Windows region)", s.units == Units::Automatic),
                MenuItem::check(CELSIUS, "Celsius (°C)", s.units == Units::Celsius),
                MenuItem::check(FAHRENHEIT, "Fahrenheit (°F)", s.units == Units::Fahrenheit),
            ],
        ));
        items.push(MenuItem::item(SETTINGS, "Location and WeatherAPI key…"));
        if let Some((_, t)) = &s.fetched {
            items.push(MenuItem::note(format!("Updated {t}")));
        }
        items.push(MenuItem::note("Powered by WeatherAPI.com"));
        items
    }

    fn choose(&self, id: u32) {
        let i = &self.0;
        match id {
            SETTINGS => crate::settings::show(crate::settings::Page::Weather),
            AUTOMATIC => store(ID, vec![("units", Setting::Remove)]),
            CELSIUS => store(ID, vec![("units", Setting::Text("celsius".into()))]),
            FAHRENHEIT => store(ID, vec![("units", Setting::Text("fahrenheit".into()))]),
            REFRESH => {
                i.service.refresh();
                i.render();
            }
            _ => {}
        }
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

/// Whether Windows' region settings use US measurements.
fn region_uses_fahrenheit() -> bool {
    let mut buffer = [0u16; 4];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IMEASURE, Some(&mut buffer)) };
    n > 0 && buffer[0] == u16::from(b'1')
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The current time as the user writes times, without seconds.
fn clock_time() -> String {
    let mut buffer = [0u16; 64];
    let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut buffer)) };
    String::from_utf16_lossy(&buffer[..(n.max(1) - 1) as usize])
}

/// The short weekday name of a date, in the user's language.
fn weekday((year, month, day): (u16, u16, u16)) -> String {
    let date = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, ..Default::default() };
    let mut buffer = [0u16; 32];
    let n = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            ENUM_DATE_FORMATS_FLAGS(0),
            Some(&date),
            w!("ddd"),
            Some(&mut buffer),
            PCWSTR::null(),
        )
    };
    String::from_utf16_lossy(&buffer[..(n.max(1) - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_times_come_from_windows() {
        assert!(!clock_time().is_empty());
        assert!(!weekday((2026, 12, 16)).is_empty());
        assert_eq!(capitalise("no internet connection"), "No internet connection");
    }
}
