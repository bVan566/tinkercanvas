//! The forecast that opens from the weather on Stealth Mode's status bar.

use super::forecast::{Day, Sky};
use super::{Service, service, weekday};
use crate::widgets::ui::{self, ForecastDay, ForecastWindow};
use engine::widgets::{Widget, defer};
use slint::{ComponentHandle, ModelRc, PlatformError, VecModel};
use std::cell::Cell;
use std::rc::Rc;

struct Panel {
    view: ForecastWindow,
    service: Rc<Service>,
    shown: Cell<Option<(u32, bool)>>,
}

pub fn create() -> Result<Box<dyn Widget>, PlatformError> {
    let view = ForecastWindow::new()?;
    let service = service();
    let its = service.clone();
    view.on_refresh(move || {
        its.refresh();
        engine::widgets::wake();
    });
    view.on_open_settings(|| defer(|| crate::settings::show(crate::settings::Page::Weather)));
    let panel = Panel { view, service, shown: Cell::default() };
    panel.render();
    Ok(Box::new(panel))
}

impl Panel {
    fn render(&self) {
        let now = self.service.version();
        if self.shown.replace(Some(now)) == Some(now) {
            return;
        }
        let v = &self.view;
        v.set_status(self.service.status().into());
        v.set_updated(self.service.updated().into());
        let s = self.service.state.borrow();
        v.set_location(s.place.as_ref().map(|p| p.name.as_str()).unwrap_or_default().into());
        v.set_stale(now.1 && s.report.is_some());
        v.set_ready(s.report.is_some());
        let Some(r) = &s.report else { return };
        let degrees = |celsius| self.service.degrees(celsius);
        v.set_temperature(degrees(r.temperature).into());
        v.set_condition(r.condition.as_str().into());
        v.set_sky(r.sky as i32);
        v.set_night(r.night);
        if let Some(today) = r.days.first() {
            v.set_high_low(format!("High {}  ·  Low {}", degrees(today.high), degrees(today.low)).into());
        }
        let one = |(i, d): (usize, &Day)| ForecastDay {
            name: if i == 0 { "Today".into() } else { weekday(d.date).into() },
            sky: d.sky as i32,
            condition: d.condition.as_str().into(),
            high: degrees(d.high).into(),
            low: degrees(d.low).into(),
            precipitation: match d.precipitation {
                Some(p) if p >= 10 && d.sky == Sky::Snow => format!("{p}% snow").into(),
                Some(p) if p >= 10 => format!("{p}% rain").into(),
                _ => Default::default(),
            },
        };
        v.set_days(ModelRc::new(VecModel::from_iter(r.days.iter().enumerate().map(one))));
    }
}

impl Widget for Panel {
    /// The bar it opened from keeps the forecast up to date.
    fn poll(&self) {
        self.render();
    }

    engine::theme_glue!(view, ui::Theme);
}
