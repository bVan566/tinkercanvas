//! TinkerCanvas's widgets: what each listens to and how a reading becomes the
//! values its Slint view displays. Adding a widget means adding a [`Spec`].

pub mod clock;
mod gauge;
mod gpu;
pub mod network;
mod recycle;
mod storage;
pub mod weather;

use engine::config::ConfigStore;
use engine::log;
use engine::native::tray;
use engine::widgets::{Setting, Spec};
use std::cell::RefCell;
use std::collections::VecDeque;

/// Slint code generated from `ui/`.
#[allow(clippy::all)]
pub mod ui {
    slint::include_modules!();
}

/// Every widget, in default stacking order. Widgets added after the first
/// release start off, so an update does not put them on anyone's desktop
/// unasked; the tray icon's Widgets menu turns them on.
pub const CATALOG: &[Spec] = &[
    Spec {
        id: "cpu",
        name: "CPU",
        default_enabled: true,
        default_size: (264.0, 128.0),
        min_size: (136.0, 40.0),
        create: gauge::cpu,
    },
    Spec {
        id: "memory",
        name: "Memory",
        default_enabled: true,
        default_size: (264.0, 128.0),
        min_size: (136.0, 40.0),
        create: gauge::memory,
    },
    Spec {
        id: "storage",
        name: "Storage",
        default_enabled: true,
        default_size: (264.0, 168.0),
        min_size: (176.0, 40.0),
        create: storage::create,
    },
    Spec {
        id: "gpu",
        name: "GPU",
        default_enabled: false,
        default_size: (264.0, 128.0),
        min_size: (136.0, 40.0),
        create: gpu::create,
    },
    Spec {
        id: "network",
        name: "Network",
        default_enabled: false,
        default_size: (264.0, 128.0),
        min_size: (160.0, 40.0),
        create: network::create,
    },
    Spec {
        id: "weather",
        name: "Weather",
        default_enabled: false,
        default_size: (264.0, 128.0),
        min_size: (160.0, 40.0),
        create: weather::create,
    },
    Spec {
        id: "clock",
        name: "Clock",
        default_enabled: false,
        default_size: (264.0, 128.0),
        min_size: (120.0, 40.0),
        create: clock::create,
    },
    Spec {
        id: "recycle",
        name: "Recycle Bin",
        default_enabled: false,
        default_size: (72.0, 80.0),
        min_size: (48.0, 48.0),
        create: recycle::create,
    },
    Spec {
        id: crate::wallpaper::ID,
        name: "Wallpaper",
        default_enabled: false,
        default_size: (264.0, 224.0),
        min_size: (160.0, 48.0),
        create: crate::wallpaper::face::module,
    },
];

/// Saves a widget's setting from outside the widget and applies it. The widget
/// stays on or off as it was, also where the configuration did not mention it yet.
pub fn change(config: &RefCell<ConfigStore>, id: &str, key: &str, setting: Setting) {
    {
        let mut config = config.borrow_mut();
        let on = config.widget(id, false, &mut Vec::new()).enabled;
        config.set_widget_setting(id, "enabled", &Setting::Flag(on));
        config.set_widget_setting(id, key, &setting);
        if let Err(e) = config.save() {
            log!("settings of {id} not saved: {e}");
        }
    }
    engine::command(tray::RELOAD);
}

/// Capacity in the units Windows uses: 1 GB = 2^30 bytes.
fn capacity(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    match gb {
        g if g >= 1024.0 => format!("{:.2} TB", g / 1024.0),
        g if g >= 10.0 => format!("{g:.0} GB"),
        g => format!("{g:.1} GB"),
    }
}

/// The last minute or so of a figure, for a sparkline.
#[derive(Default)]
struct History {
    values: VecDeque<f32>,
}

impl History {
    const LENGTH: usize = 60;

    fn push(&mut self, v: f32) {
        if self.values.len() == Self::LENGTH {
            self.values.pop_front();
        }
        self.values.push_back(v);
    }

    fn clear(&mut self) {
        self.values.clear();
    }

    fn peak(&self) -> f32 {
        self.values.iter().copied().fold(0.0, f32::max)
    }

    /// SVG path commands in a 100 × 100 box for the line and the area under
    /// it, newest on the right, scaled so that `max` reaches the top.
    fn paths(&self, max: f32) -> (String, String) {
        let n = self.values.len();
        if n < 2 || max <= 0.0 {
            return (String::new(), String::new());
        }
        let step = 100.0 / (Self::LENGTH - 1) as f32;
        let x = |i: usize| 100.0 - (n - 1 - i) as f32 * step;
        let y = |v: f32| 98.0 - (v / max).clamp(0.0, 1.0) * 94.0;
        let mut line = String::with_capacity(n * 12);
        for (i, v) in self.values.iter().enumerate() {
            let verb = if i == 0 { 'M' } else { 'L' };
            line.push_str(&format!("{verb} {:.1} {:.1} ", x(i), y(*v)));
        }
        let area = format!("{line}L 100 100 L {:.1} 100 Z", x(0));
        (line.trim_end().to_owned(), area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacities_read_naturally() {
        assert_eq!(capacity(5 << 30), "5.0 GB");
        assert_eq!(capacity(238 << 30), "238 GB");
        assert_eq!(capacity(1536 << 30), "1.50 TB");
    }

    #[test]
    fn histories_draw_newest_on_the_right() {
        let mut h = History::default();
        assert_eq!(h.paths(1.0), (String::new(), String::new()));
        h.push(0.0);
        h.push(1.0);
        let (line, area) = h.paths(1.0);
        assert_eq!(line, "M 98.3 98.0 L 100.0 4.0");
        assert!(area.starts_with(&line) && area.ends_with("L 100 100 L 98.3 100 Z"));
        for i in 0..100 {
            h.push(i as f32);
        }
        assert_eq!(h.values.len(), History::LENGTH);
        assert_eq!(h.peak(), 99.0);
    }

    #[test]
    fn catalog_ids_are_unique() {
        for (i, a) in CATALOG.iter().enumerate() {
            assert!(CATALOG[i + 1..].iter().all(|b| b.id != a.id), "{}", a.id);
        }
    }
}
