//! One graphics adapter: utilization of its busiest engine, its memory and,
//! where the driver reports it, its temperature. On a computer with more than
//! one adapter the widget always says which it measures, and the right-click
//! menu chooses another. A figure Windows does not give reads "n/a", never 0%.

use super::{History, capacity, ui};
use engine::monitor::{GpuInfo, Reading, Topic};
use engine::theme_glue;
use engine::widgets::{MenuItem, Options, Setting, Widget, store};
use slint::{ComponentHandle, PlatformError};
use std::cell::{Cell, RefCell};

const ID: &str = "gpu";
const AUTOMATIC: u32 = 1;
const FIRST_ADAPTER: u32 = 10;

struct Gpu {
    view: ui::GpuWidget,
    /// The adapter chosen in the menu, by name; otherwise the first, which
    /// has the most memory of its own.
    pinned: RefCell<Option<String>>,
    names: RefCell<Vec<String>>,
    showing: Cell<Option<u64>>,
    history: RefCell<History>,
}

pub fn create() -> Result<Box<dyn Widget>, PlatformError> {
    Ok(Box::new(Gpu {
        view: ui::GpuWidget::new()?,
        pinned: RefCell::default(),
        names: RefCell::default(),
        showing: Cell::default(),
        history: RefCell::default(),
    }))
}

/// "NVIDIA GeForce RTX 4070" as "RTX 4070", for narrow views.
fn short_name(name: &str) -> String {
    let drop = ["NVIDIA", "GeForce", "AMD", "Radeon", "Intel", "Graphics", "Microsoft"];
    let kept: Vec<&str> = name.split_whitespace().filter(|w| !drop.contains(w)).collect();
    if kept.is_empty() { name.to_owned() } else { kept.join(" ") }
}

fn memory_text(used: u64, total: u64) -> String {
    let gb = used as f64 / (1u64 << 30) as f64;
    format!("{gb:.1} of {}", capacity(total))
}

impl Gpu {
    fn show(&self, adapter: Option<&GpuInfo>, several: bool) {
        let v = &self.view;
        v.set_ready(true);
        v.set_several(several);
        let Some(a) = adapter else {
            let missing = self.pinned.borrow().clone();
            v.set_adapter(missing.clone().unwrap_or_default().into());
            v.set_full_name(missing.clone().unwrap_or_default().into());
            v.set_note(if missing.is_some() { "This GPU is not present" } else { "No GPU found" }.into());
            v.set_load_known(false);
            v.set_memory_known(false);
            v.set_memory("".into());
            v.set_temperature("".into());
            v.set_line("".into());
            v.set_area("".into());
            return;
        };
        if self.showing.replace(Some(a.luid)) != Some(a.luid) {
            self.history.borrow_mut().clear();
        }
        v.set_note("".into());
        v.set_adapter(short_name(&a.name).into());
        v.set_full_name(a.name.clone().into());
        match a.load {
            Some(load) => {
                v.set_load_known(true);
                // Whole percentages: a change too small to read causes no redraw.
                v.set_load((load * 100.0).round() / 100.0);
                self.history.borrow_mut().push(load);
            }
            None => v.set_load_known(false),
        }
        let (line, area) = self.history.borrow().paths(1.0);
        v.set_line(line.into());
        v.set_area(area.into());
        match a.memory {
            Some(m) => {
                v.set_memory_known(true);
                v.set_memory_label(if m.shared { "Shared memory" } else { "VRAM" }.into());
                v.set_memory(memory_text(m.used, m.total).into());
                v.set_memory_fraction((m.used as f32 / m.total.max(1) as f32 * 100.0).round() / 100.0);
            }
            None => {
                v.set_memory_known(false);
                v.set_memory_label("Memory".into());
                v.set_memory("n/a".into());
            }
        }
        v.set_temperature(a.temperature.map_or(String::new(), |t| format!("{t:.0} °C")).into());
    }
}

impl Widget for Gpu {
    fn topic(&self) -> Option<Topic> {
        Some(Topic::Gpu)
    }

    fn configure(&self, options: &Options) {
        let pinned = options.text("adapter").map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        if *self.pinned.borrow() != pinned {
            self.pinned.replace(pinned);
            self.showing.set(None);
        }
    }

    fn update(&self, reading: &Reading) {
        let Reading::Gpu(adapters) = reading else { return };
        self.names.replace(adapters.iter().map(|a| a.name.clone()).collect());
        let chosen = match &*self.pinned.borrow() {
            Some(name) => adapters.iter().find(|a| a.name == *name),
            None => adapters.first(),
        };
        self.show(chosen, adapters.len() > 1);
    }

    fn menu(&self) -> Vec<MenuItem> {
        let names = self.names.borrow();
        let pinned = self.pinned.borrow();
        if names.len() < 2 && pinned.is_none() {
            return names.first().map(|n| vec![MenuItem::note(n.clone())]).unwrap_or_default();
        }
        let first = names.first().cloned().unwrap_or_default();
        let mut items = vec![MenuItem::check(AUTOMATIC, format!("Automatic ({first})"), pinned.is_none())];
        for (i, n) in names.iter().enumerate() {
            items.push(MenuItem::check(FIRST_ADAPTER + i as u32, n.clone(), pinned.as_deref() == Some(n)));
        }
        vec![MenuItem::submenu("Graphics adapter", items)]
    }

    fn choose(&self, id: u32) {
        let setting = match id {
            AUTOMATIC => Setting::Remove,
            n => match self.names.borrow().get((n - FIRST_ADAPTER) as usize) {
                Some(name) => Setting::Text(name.clone()),
                None => return,
            },
        };
        store(ID, vec![("adapter", setting)]);
    }

    theme_glue!(view, ui::Theme);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_keep_the_model() {
        assert_eq!(short_name("NVIDIA GeForce RTX 4070"), "RTX 4070");
        assert_eq!(short_name("AMD Radeon RX 7800 XT"), "RX 7800 XT");
        assert_eq!(short_name("Intel Iris Xe Graphics"), "Iris Xe");
        assert_eq!(short_name("Intel Graphics"), "Intel Graphics");
        assert_eq!(memory_text(858_993_459, 6 << 30), "0.8 of 6.0 GB");
    }
}
