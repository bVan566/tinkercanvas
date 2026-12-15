//! Fixed drives and their capacity.

use super::{capacity, ui};
use engine::monitor::{DriveInfo, Reading, Topic};
use engine::theme_glue;
use engine::widgets::Widget;
use slint::{ComponentHandle, ModelRc, PlatformError, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

struct Storage {
    view: ui::StorageWidget,
    shown: RefCell<Vec<ui::Drive>>,
}

pub fn create() -> Result<Box<dyn Widget>, PlatformError> {
    Ok(Box::new(Storage { view: ui::StorageWidget::new()?, shown: RefCell::default() }))
}

fn present(d: &DriveInfo) -> ui::Drive {
    let label = if d.label.is_empty() { "Local Disk" } else { &d.label };
    ui::Drive {
        name: format!("{label} ({}:)", d.letter).into(),
        letter: format!("{}:", d.letter).into(),
        used: capacity(d.used).into(),
        free: capacity(d.free).into(),
        fraction: (d.used as f32 / d.total.max(1) as f32 * 1000.0).round() / 1000.0,
    }
}

impl Widget for Storage {
    fn topic(&self) -> Option<Topic> {
        Some(Topic::Storage)
    }
    fn update(&self, reading: &Reading) {
        let Reading::Storage(drives) = reading else { return };
        let next: Vec<_> = drives.iter().map(present).collect();
        if *self.shown.borrow() != next {
            self.view.set_drives(ModelRc::from(Rc::new(VecModel::from(next.clone()))));
            self.shown.replace(next);
        }
    }
    theme_glue!(view, ui::Theme);
}
