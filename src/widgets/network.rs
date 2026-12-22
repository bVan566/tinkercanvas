//! Download and upload speed of one network adapter: the one Windows sends
//! internet traffic through, unless another is pinned from the right-click
//! menu or the adapter name in the expanded view. A disconnect or a switch of
//! adapter starts a fresh history rather than showing a burst of traffic.

use super::{History, ui};
use engine::monitor::{NetAdapter, NetworkSample, Reading, Topic};
use engine::theme_glue;
use engine::widgets::{MenuItem, Options, Setting, Widget, store};
use slint::{ComponentHandle, PlatformError};
use std::cell::RefCell;
use std::rc::Rc;

const ID: &str = "network";
const AUTOMATIC: u32 = 1;
const BITS: u32 = 2;
const BYTES: u32 = 3;
const FIRST_ADAPTER: u32 = 10;
/// The chart's smallest full scale, so idle traffic stays near the bottom:
/// 1 Mb/s.
const SMALLEST_SCALE: f32 = 125_000.0;

struct State {
    pinned: Option<String>,
    bits: bool,
    /// (name, connected) of every adapter, for the menu.
    adapters: Vec<(String, bool)>,
    active: Option<String>,
    showing: Option<u64>,
    received: History,
    sent: History,
}

struct Network {
    view: ui::NetworkWidget,
    state: Rc<RefCell<State>>,
}

pub fn create() -> Result<Box<dyn Widget>, PlatformError> {
    let view = ui::NetworkWidget::new()?;
    let state = Rc::new(RefCell::new(State {
        pinned: None,
        bits: true,
        adapters: Vec::new(),
        active: None,
        showing: None,
        received: History::default(),
        sent: History::default(),
    }));
    // The adapter name in the expanded view steps through the choices.
    let s = Rc::downgrade(&state);
    view.on_next_adapter(move || {
        let Some(s) = s.upgrade() else { return };
        let s = s.borrow();
        let names: Vec<&String> = s.adapters.iter().map(|(n, _)| n).collect();
        let at = s.pinned.as_ref().and_then(|p| names.iter().position(|n| *n == p));
        let next = match at {
            None => names.first().map(|n| (*n).clone()),
            Some(i) => names.get(i + 1).map(|n| (*n).clone()),
        };
        store(ID, vec![("adapter", next.map_or(Setting::Remove, Setting::Text))]);
    });
    Ok(Box::new(Network { view, state }))
}

/// Network speeds as Task Manager writes them: decimal units, bits by default.
pub(crate) fn speed(bytes_per_second: f64, bits: bool) -> String {
    let (mut v, units) = if bits {
        (bytes_per_second * 8.0 / 1000.0, ["Kb/s", "Mb/s", "Gb/s"])
    } else {
        (bytes_per_second / 1000.0, ["KB/s", "MB/s", "GB/s"])
    };
    let mut unit = 0;
    while v >= 1000.0 && unit < units.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    let digits = if v >= 100.0 { 0 } else { 1 };
    format!("{v:.digits$} {}", units[unit])
}

impl Network {
    fn show(&self, sample: &NetworkSample) {
        let mut s = self.state.borrow_mut();
        s.adapters = sample.adapters.iter().map(|a| (a.name.clone(), a.connected)).collect();
        let active = sample.active.and_then(|l| sample.adapters.iter().find(|a| a.luid == l));
        s.active = active.map(|a| a.name.clone());
        let chosen: Option<&NetAdapter> = match &s.pinned {
            Some(name) => sample.adapters.iter().find(|a| a.name == *name),
            None => active,
        };
        let v = &self.view;
        v.set_ready(true);
        v.set_pinned(s.pinned.is_some());
        let label = chosen.map(|a| a.name.clone()).or_else(|| s.pinned.clone());
        v.set_adapter(label.unwrap_or_else(|| "No connection".into()).into());
        v.set_description(chosen.map(|a| a.description.clone()).unwrap_or_default().into());

        let status = match chosen {
            None if s.pinned.is_some() => Some("Not present"),
            None => Some("Offline"),
            Some(a) if !a.connected => Some("Disconnected"),
            Some(_) => None,
        };
        let luid = chosen.filter(|a| a.connected).map(|a| a.luid);
        if luid != s.showing {
            // Another adapter, or this one again after a disconnect.
            s.showing = luid;
            s.received.clear();
            s.sent.clear();
        }
        v.set_status(status.unwrap_or("").into());
        let rates = chosen.and_then(|a| Some((a.received?, a.sent?)));
        match rates.filter(|_| status.is_none()) {
            Some((down, up)) => {
                s.received.push(down as f32);
                s.sent.push(up as f32);
                v.set_down(speed(down, s.bits).into());
                v.set_up(speed(up, s.bits).into());
            }
            // No fair figure yet, as in the first second after connecting.
            None => {
                v.set_down("–".into());
                v.set_up("–".into());
            }
        }
        let peak = s.received.peak().max(s.sent.peak());
        let scale = peak.max(SMALLEST_SCALE) * 1.1;
        let (down_line, down_area) = s.received.paths(scale);
        let (up_line, _) = s.sent.paths(scale);
        v.set_down_line(down_line.into());
        v.set_down_area(down_area.into());
        v.set_up_line(up_line.into());
        v.set_peak(if peak > 0.0 { format!("Peak {}", speed(peak as f64, s.bits)) } else { String::new() }.into());
    }
}

impl Widget for Network {
    fn topic(&self) -> Option<Topic> {
        Some(Topic::Network)
    }

    fn configure(&self, options: &Options) {
        let mut s = self.state.borrow_mut();
        let pinned = options.text("adapter").map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned);
        if pinned != s.pinned {
            s.pinned = pinned;
            s.showing = None;
            s.received.clear();
            s.sent.clear();
        }
        let bits = !matches!(options.text("units"), Some("bytes"));
        s.bits = bits;
    }

    fn update(&self, reading: &Reading) {
        if let Reading::Network(sample) = reading {
            self.show(sample);
        }
    }

    fn menu(&self) -> Vec<MenuItem> {
        let s = self.state.borrow();
        let automatic = match &s.active {
            Some(a) => format!("Automatic ({a})"),
            None => "Automatic".to_owned(),
        };
        let mut adapters = vec![MenuItem::check(AUTOMATIC, automatic, s.pinned.is_none())];
        for (i, (name, connected)) in s.adapters.iter().enumerate() {
            let label = if *connected { name.clone() } else { format!("{name} (disconnected)") };
            adapters.push(MenuItem::check(FIRST_ADAPTER + i as u32, label, s.pinned.as_ref() == Some(name)));
        }
        if let Some(p) = s.pinned.as_ref().filter(|p| !s.adapters.iter().any(|(n, _)| n == *p)) {
            adapters.push(MenuItem::note(format!("{p} (not present)")));
        }
        vec![
            MenuItem::submenu("Adapter", adapters),
            MenuItem::submenu(
                "Show speeds in",
                vec![
                    MenuItem::check(BITS, "Bits per second (Mb/s)", s.bits),
                    MenuItem::check(BYTES, "Bytes per second (MB/s)", !s.bits),
                ],
            ),
        ]
    }

    fn choose(&self, id: u32) {
        let change = match id {
            AUTOMATIC => ("adapter", Setting::Remove),
            BITS => ("units", Setting::Remove),
            BYTES => ("units", Setting::Text("bytes".into())),
            n => match self.state.borrow().adapters.get((n - FIRST_ADAPTER) as usize) {
                Some((name, _)) => ("adapter", Setting::Text(name.clone())),
                None => return,
            },
        };
        store(ID, vec![change]);
    }

    theme_glue!(view, ui::Theme);
}

#[cfg(test)]
mod tests {
    use super::speed;

    #[test]
    fn speeds_read_like_task_manager() {
        assert_eq!(speed(0.0, true), "0.0 Kb/s");
        assert_eq!(speed(1_250_000.0, true), "10.0 Mb/s");
        assert_eq!(speed(31_250_000.0, true), "250 Mb/s");
        assert_eq!(speed(1_500_000.0, false), "1.5 MB/s");
        assert_eq!(speed(150_000_000.0, true), "1.2 Gb/s");
    }
}
