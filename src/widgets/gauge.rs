//! CPU and memory: one utilization figure each, sharing one responsive view.

use super::ui::{self, GaugeWidget};
use engine::monitor::{Reading, Topic};
use engine::theme_glue;
use engine::widgets::Widget;
use slint::{ComponentHandle, PlatformError};

struct Gauge {
    view: GaugeWidget,
    topic: Topic,
}

pub fn cpu() -> Result<Box<dyn Widget>, PlatformError> {
    let view = GaugeWidget::new()?;
    view.set_metric("CPU".into());
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    view.set_detail(format!("{threads} threads").into());
    Ok(Box::new(Gauge { view, topic: Topic::Cpu }))
}

pub fn memory() -> Result<Box<dyn Widget>, PlatformError> {
    let view = GaugeWidget::new()?;
    view.set_metric("RAM".into());
    Ok(Box::new(Gauge { view, topic: Topic::Memory }))
}

impl Gauge {
    fn set(&self, fraction: f32) {
        // Whole percentages: a change too small to read causes no redraw.
        self.view.set_value((fraction * 100.0).round() / 100.0);
        self.view.set_ready(true);
    }
}

impl Widget for Gauge {
    fn topic(&self) -> Option<Topic> {
        Some(self.topic)
    }
    fn update(&self, reading: &Reading) {
        match *reading {
            Reading::Cpu(load) => self.set(load),
            Reading::Memory { used, total } => {
                let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
                self.view.set_detail(format!("{:.1} of {:.1} GB", gb(used), gb(total)).into());
                self.set(used as f32 / total as f32);
            }
            Reading::Storage(_) => {}
        }
    }
    theme_glue!(view, ui::Theme);
}
