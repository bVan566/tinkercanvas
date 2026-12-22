//! Human-editable TOML configuration.
//!
//! Reading is lenient: a bad value falls back to its default with a warning and
//! never blocks startup. Writing edits the existing document in place, so
//! comments and unrelated keys survive layout saves.

use crate::layout::Rect;
use std::{fs, io, path::PathBuf};
use toml_edit::{DocumentMut, Item, Table, value};

#[derive(Clone, Debug, PartialEq)]
pub struct Appearance {
    pub accent: (u8, u8, u8),
    /// Take colours from the wallpaper while it has any; `accent` is kept.
    pub adaptive_color: bool,
    pub surface_opacity: f32,
    pub corner_radius: f32,
    pub interface_scale: f32,
    pub glass: bool,
    pub animations: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            accent: (0x6c, 0xb6, 0xff),
            adaptive_color: false,
            surface_opacity: 0.45,
            corner_radius: 12.0,
            interface_scale: 1.0,
            glass: true,
            animations: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Monitoring {
    pub interval_ms: u32,
    pub storage_interval_s: u32,
}

impl Default for Monitoring {
    fn default() -> Self {
        Self { interval_ms: 1000, storage_interval_s: 30 }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    /// Stable monitor identifier, or empty for the primary monitor.
    pub monitor: String,
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WidgetSettings {
    pub enabled: bool,
    /// `None` until the widget has been placed.
    pub placement: Option<Placement>,
}

/// What is on the desktop. Each keeps its own layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Widgets placed freely, beneath every window.
    #[default]
    Canvas,
    /// Slim strips at the edges of the screen.
    Stealth,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Canvas => "canvas",
            Mode::Stealth => "stealth",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [Mode::Canvas, Mode::Stealth].into_iter().find(|m| m.name().eq_ignore_ascii_case(s.trim()))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub mode: Mode,
    pub appearance: Appearance,
    pub monitoring: Monitoring,
}

pub struct ConfigStore {
    path: PathBuf,
    doc: DocumentMut,
    /// The file on disk is not valid TOML; keep a copy before overwriting it.
    preserve_broken: bool,
    pub current: Config,
}

impl ConfigStore {
    /// Opens the configuration, creating it from the template if missing.
    /// Always succeeds; problems are returned as warnings.
    pub fn open(path: PathBuf) -> (Self, Vec<String>) {
        let mut store = Self {
            path,
            doc: crate::app::app().template.parse().expect("bundled template is valid"),
            preserve_broken: false,
            current: Config::default(),
        };
        let mut warnings = Vec::new();
        if !store.path.exists()
            && let Err(e) = store.write()
        {
            warnings.push(format!("could not create {}: {e}", store.path.display()));
        }
        warnings.extend(store.reload());
        (store, warnings)
    }

    /// Re-reads the file. If it cannot be parsed, the settings in use are kept.
    pub fn reload(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        let parsed = fs::read_to_string(&self.path)
            .map_err(|e| e.to_string())
            .and_then(|t| t.trim_start_matches('\u{feff}').parse::<DocumentMut>().map_err(|e| e.to_string()));
        match parsed {
            Ok(doc) => {
                self.doc = doc;
                self.preserve_broken = false;
            }
            Err(e) => {
                self.preserve_broken = self.path.exists();
                warnings.push(format!("configuration not readable, keeping current settings: {e}"));
            }
        }
        self.current = read_config(&self.doc, &mut warnings);
        warnings
    }

    /// `enabled_by_default` applies when the file does not say.
    pub fn widget(&self, id: &str, enabled_by_default: bool, warnings: &mut Vec<String>) -> WidgetSettings {
        let (group, name) = section_of(id);
        let table = self.doc.get(group).and_then(|w| w.get(name)).and_then(Item::as_table_like);
        let mut r = Reader { table, section: format!("{group}.{name}"), warnings };
        let enabled = r.bool("enabled", enabled_by_default);
        let has_position = table.is_some_and(|t| t.contains_key("x") && t.contains_key("y"));
        let placement = has_position.then(|| Placement {
            monitor: r.string("monitor", ""),
            rect: Rect {
                x: r.number("x", 0.0, -100_000.0, 100_000.0),
                y: r.number("y", 0.0, -100_000.0, 100_000.0),
                // Zero is raised to the widget's minimum during placement.
                w: r.number("width", 0.0, 0.0, 10_000.0),
                h: r.number("height", 0.0, 0.0, 10_000.0),
            },
        });
        WidgetSettings { enabled, placement }
    }

    /// The widget's own settings, for [`crate::widgets::Widget::configure`].
    pub fn widget_options(&self, id: &str) -> crate::widgets::Options {
        let (group, name) = section_of(id);
        let table = |item: Option<&Item>| match item {
            Some(Item::Table(t)) => t.clone(),
            Some(Item::Value(toml_edit::Value::InlineTable(t))) => t.clone().into_table(),
            _ => Table::new(),
        };
        crate::widgets::Options {
            table: table(self.doc.get(group).and_then(|w| w.get(name))),
            widgets: table(self.doc.get("widgets")),
        }
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        set_value(self.widget_table(id), "enabled", enabled.into());
    }

    pub fn set_widget_setting(&mut self, id: &str, key: &str, setting: &crate::widgets::Setting) {
        apply(self.widget_table(id), key, setting);
    }

    /// Changes a key of a top-level section such as `[appearance]`, creating
    /// the section if needed. Read it back with [`ConfigStore::reload`].
    pub fn set(&mut self, section: &str, key: &str, setting: &crate::widgets::Setting) {
        let table = self.doc.entry(section).or_insert_with(|| Item::Table(Table::new()));
        if !table.is_table_like() {
            *table = Item::Table(Table::new());
        }
        apply(table.as_table_like_mut().unwrap(), key, setting);
    }

    /// `[widgets.<id>]`, created if missing.
    fn widget_table(&mut self, id: &str) -> &mut dyn toml_edit::TableLike {
        let (group, id) = section_of(id);
        let widgets = self.doc.entry(group).or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        if !widgets.is_table_like() {
            *widgets = Item::Table(Table::new());
        }
        let widgets = widgets.as_table_like_mut().unwrap();
        if !widgets.get(id).is_some_and(Item::is_table_like) {
            let mut t = Table::new();
            t["enabled"] = value(true);
            widgets.insert(id, Item::Table(t));
        }
        widgets.get_mut(id).and_then(Item::as_table_like_mut).unwrap()
    }

    pub fn set_placement(&mut self, id: &str, p: &Placement) {
        let t = self.widget_table(id);
        set_value(t, "monitor", p.monitor.as_str().into());
        for (key, v) in [("x", p.rect.x), ("y", p.rect.y), ("width", p.rect.w), ("height", p.rect.h)] {
            set_value(t, key, tidy(v));
        }
    }

    /// A text setting of a module, if present.
    pub fn text(&self, section: &str, key: &str) -> Option<String> {
        self.doc.get(section)?.get(key)?.as_str().map(str::to_owned)
    }

    pub fn set_text(&mut self, section: &str, key: &str, v: &str) {
        let table = self.doc.entry(section).or_insert_with(|| Item::Table(Table::new()));
        if !table.is_table_like() {
            *table = Item::Table(Table::new());
        }
        set_value(table.as_table_like_mut().unwrap(), key, v.into());
    }

    /// Writes through a temporary file so an interrupted save cannot truncate
    /// the configuration.
    pub fn save(&mut self) -> io::Result<()> {
        if self.preserve_broken {
            fs::copy(&self.path, self.path.with_extension("invalid.toml"))?;
            self.preserve_broken = false;
        }
        self.write()
    }

    fn write(&self) -> io::Result<()> {
        let tmp = self.path.with_extension("toml.tmp");
        fs::write(&tmp, self.doc.to_string())?;
        fs::rename(&tmp, &self.path)
    }
}

/// The section of an id: `stealth.bar` has its own, a plain id is a widget's.
fn section_of(id: &str) -> (&str, &str) {
    id.split_once('.').unwrap_or(("widgets", id))
}

fn apply(t: &mut dyn toml_edit::TableLike, key: &str, setting: &crate::widgets::Setting) {
    use crate::widgets::Setting;
    match setting {
        Setting::Text(s) => set_value(t, key, s.as_str().into()),
        Setting::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => set_value(t, key, (*n as i64).into()),
        Setting::Number(n) => set_value(t, key, ((n * 1e4).round() / 1e4).into()),
        Setting::Flag(b) => set_value(t, key, (*b).into()),
        Setting::List(l) => set_value(t, key, l.iter().map(String::as_str).collect::<toml_edit::Array>().into()),
        Setting::Remove => drop(t.remove(key)),
    }
}

/// Keeps an existing value's decoration, so trailing comments stay put.
fn set_value(table: &mut dyn toml_edit::TableLike, key: &str, v: toml_edit::Value) {
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = v;
            *old.decor_mut() = decor;
        }
        None => drop(table.insert(key, Item::Value(v))),
    }
}

/// Whole numbers stay whole in the file.
fn tidy(v: f32) -> toml_edit::Value {
    if v.fract() == 0.0 { (v as i64).into() } else { ((v as f64 * 100.0).round() / 100.0).into() }
}

struct Reader<'a> {
    table: Option<&'a dyn toml_edit::TableLike>,
    section: String,
    warnings: &'a mut Vec<String>,
}

impl Reader<'_> {
    fn get<T>(&mut self, key: &str, default: T, want: &str, f: impl Fn(&Item) -> Option<T>) -> T {
        let Some(item) = self.table.and_then(|t| t.get(key)) else { return default };
        f(item).unwrap_or_else(|| {
            self.warnings.push(format!("[{}] {key}: expected {want}; using default", self.section));
            default
        })
    }
    fn bool(&mut self, key: &str, default: bool) -> bool {
        self.get(key, default, "true or false", Item::as_bool)
    }
    fn string(&mut self, key: &str, default: &str) -> String {
        self.get(key, default.to_owned(), "text", |i| i.as_str().map(str::to_owned))
    }
    fn number(&mut self, key: &str, default: f32, min: f32, max: f32) -> f32 {
        self.get(key, default, &format!("a number from {min} to {max}"), |i| {
            let v = i.as_float().or_else(|| i.as_integer().map(|n| n as f64))? as f32;
            (min..=max).contains(&v).then_some(v)
        })
    }
}

fn read_config(doc: &DocumentMut, warnings: &mut Vec<String>) -> Config {
    let d = Config::default();
    let mut r = Reader { table: doc.get("desktop").and_then(Item::as_table_like), section: "desktop".into(), warnings };
    let mode = r.get("mode", d.mode, "\"canvas\" or \"stealth\"", |i| Mode::parse(i.as_str()?));
    let mut r = Reader {
        table: doc.get("appearance").and_then(Item::as_table_like),
        section: "appearance".into(),
        warnings: r.warnings,
    };
    let appearance = Appearance {
        accent: r.get("accent", d.appearance.accent, "a colour like \"#6cb6ff\"", |i| parse_colour(i.as_str()?)),
        adaptive_color: r.bool("adaptive_color", d.appearance.adaptive_color),
        surface_opacity: r.number("surface_opacity", d.appearance.surface_opacity, 0.0, 1.0),
        corner_radius: r.number("corner_radius", d.appearance.corner_radius, 0.0, 48.0),
        interface_scale: r.number("interface_scale", d.appearance.interface_scale, 0.5, 3.0),
        glass: r.bool("glass", d.appearance.glass),
        animations: r.bool("animations", d.appearance.animations),
    };
    let mut r = Reader {
        table: doc.get("monitoring").and_then(Item::as_table_like),
        section: "monitoring".into(),
        warnings: r.warnings,
    };
    let monitoring = Monitoring {
        interval_ms: r.number("interval_ms", d.monitoring.interval_ms as f32, 250.0, 60_000.0) as u32,
        storage_interval_s: r.number("storage_interval_s", d.monitoring.storage_interval_s as f32, 5.0, 3600.0) as u32,
    };
    Config { mode, appearance, monitoring }
}

/// Problems with an application's bundled template: it must parse, and
/// its values must be the defaults. For each application's tests.
pub fn template_problems(template: &str) -> Vec<String> {
    let doc: DocumentMut = match template.parse() {
        Ok(d) => d,
        Err(e) => return vec![e.to_string()],
    };
    let mut warnings = Vec::new();
    if read_config(&doc, &mut warnings) != Config::default() {
        warnings.push("the template's values differ from the defaults".into());
    }
    warnings
}

fn parse_colour(s: &str) -> Option<(u8, u8, u8)> {
    let hex = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str, text: &str) -> (ConfigStore, Vec<String>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tinkercanvas-engine-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, text).unwrap();
        let (s, w) = ConfigStore::open(path);
        (s, w, dir)
    }

    #[test]
    fn templates_are_checked() {
        assert!(template_problems("[appearance]\n").is_empty());
        assert_eq!(template_problems("[appearance]\ncorner_radius = 3\n").len(), 1);
        assert_eq!(template_problems("[appearance").len(), 1);
    }

    #[test]
    fn bad_values_fall_back_individually() {
        let (s, w, dir) = store("values", "[appearance]\naccent = \"blue\"\nsurface_opacity = 7\ncorner_radius = 20\n");
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(s.current.appearance.accent, Appearance::default().accent);
        assert_eq!(s.current.appearance.corner_radius, 20.0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layout_save_keeps_comments_and_round_trips() {
        let (mut s, _, dir) = store("save", "# mine\n[widgets.cpu]\nenabled = true # yes\nx = 1 # left\ny = 2\n");
        let p = Placement { monitor: "A#1".into(), rect: Rect { x: 8.0, y: 16.5, w: 200.0, h: 80.0 } };
        s.set_placement("cpu", &p);
        s.set_placement("new", &p);
        s.set_text("module", "folder", "C:\\A \"b\"");
        s.save().unwrap();
        let text = fs::read_to_string(dir.join("config.toml")).unwrap();
        assert!(text.contains("# mine") && text.contains("x = 8 # left"), "{text}");
        let (s, w) = ConfigStore::open(dir.join("config.toml"));
        assert!(w.is_empty());
        assert_eq!(s.text("module", "folder").as_deref(), Some("C:\\A \"b\""));
        for id in ["cpu", "new"] {
            assert_eq!(s.widget(id, false, &mut vec![]).placement.as_ref(), Some(&p));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn widget_settings_and_switches_round_trip() {
        use crate::widgets::Setting;
        let (mut s, _, dir) = store("options", "[widgets.cpu]\nenabled = true\n");
        // Absent widgets follow their own default; present ones the file.
        assert!(!s.widget("weather", false, &mut vec![]).enabled);
        assert!(s.widget("weather", true, &mut vec![]).enabled);
        assert!(s.widget("cpu", false, &mut vec![]).enabled);
        s.set_enabled("weather", true);
        s.set_widget_setting("weather", "location", &Setting::Text("Oslo, Norway".into()));
        s.set_widget_setting("weather", "latitude", &Setting::Number(59.91273));
        s.set_widget_setting("weather", "refresh_minutes", &Setting::Number(30.0));
        s.set_widget_setting("weather", "gone", &Setting::Flag(true));
        s.set_widget_setting("weather", "gone", &Setting::Remove);
        s.set_enabled("cpu", false);
        s.save().unwrap();
        let (s, w) = ConfigStore::open(dir.join("config.toml"));
        assert!(w.is_empty());
        assert!(s.widget("weather", false, &mut vec![]).enabled);
        assert!(!s.widget("cpu", true, &mut vec![]).enabled);
        let o = s.widget_options("weather");
        assert_eq!(o.text("location"), Some("Oslo, Norway"));
        assert_eq!(o.number("latitude"), Some(59.9127));
        assert_eq!(o.number("refresh_minutes"), Some(30.0));
        assert_eq!(o.flag("gone"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stealth_mode_has_a_layout_of_its_own() {
        use crate::widgets::Setting;
        let mut warnings = Vec::new();
        let text = "[desktop]\nmode = \"Stealth\"\n[widgets.network]\nunits = \"bytes\"\n";
        let mut s = ConfigStore {
            path: PathBuf::new(),
            doc: text.parse().unwrap(),
            preserve_broken: false,
            current: Config::default(),
        };
        assert_eq!(read_config(&s.doc, &mut warnings).mode, Mode::Stealth);
        let list = vec!["cpu".to_owned(), "clock".to_owned()];
        s.set_widget_setting("stealth.bar", "modules", &Setting::List(list.clone()));
        let o = s.widget_options("stealth.bar");
        assert_eq!(o.list("modules"), Some(list));
        assert_eq!(o.of_widget("network").text("units"), Some("bytes"));
        assert!(s.doc.to_string().contains("[stealth.bar]"), "{}", s.doc);
        assert!(s.doc["widgets"].get("bar").is_none());
        let odd = "[desktop]\nmode = \"x\"\n".parse().unwrap();
        assert_eq!(read_config(&odd, &mut warnings).mode, Mode::Canvas);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn broken_file_is_preserved_before_overwriting() {
        let (mut s, w, dir) = store("broken", "[appearance\naccent=");
        assert_eq!(w.len(), 1);
        assert_eq!(s.current, Config::default());
        s.save().unwrap();
        assert_eq!(fs::read_to_string(dir.join("config.invalid.toml")).unwrap(), "[appearance\naccent=");
        assert!(s.reload().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
