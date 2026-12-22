//! Prepared wallpapers and small copies, kept so that each is made once.
//!
//! A file's name is made from everything its contents depend on: the picture
//! and its state, the screen's size and the way it is fitted. When any of these
//! changes it is simply another file, and the old one is the first to go when
//! the folder reaches its limit. All of it can be deleted at any time.

use super::fit::{self, Raster, Recipe};
use super::source::{self, Source};
use std::fs::{self, FileTimes};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Goes up when the same choices would give another result.
const VERSION: u32 = 2;
const QUALITY: f32 = 0.95;
/// The longest side of a small copy.
const SMALL: u32 = 480;
/// Pictures are reduced to this to look for the subject.
const SAMPLE: u32 = 96;

#[derive(Clone)]
pub struct Cache {
    folder: PathBuf,
}

/// A source file's size and time of change, in nanoseconds as finely as the
/// disk keeps it, to notice that it is another picture now. Whole seconds
/// would miss a picture replaced by one of the same size within a second.
pub fn state(path: &Path) -> std::io::Result<(u64, u64)> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let since = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    let modified = since.map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    Ok((meta.len(), modified))
}

/// FNV-1a: stays the same from one version of the program to the next.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// The part of a file's name that tells which picture it was made from.
fn whose(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    format!("{:016x}", hash(&format!("{VERSION}|{path}")))
}

/// The part that tells which state of the picture.
fn when(path: &Path) -> std::io::Result<String> {
    let (bytes, modified) = state(path)?;
    Ok(format!("{:016x}", hash(&format!("{bytes}|{modified}"))))
}

/// Why a picture cannot be used, in words.
pub fn explain(path: &Path, e: impl std::fmt::Display) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    match fs::metadata(path) {
        Err(_) => format!("{name} is not there any more"),
        Ok(_) => format!("{name} could not be read ({e})"),
    }
}

/// Makes what a screen shows, from a picture or a copy of one.
pub fn render(source: &Source, recipe: &Recipe, screen: (u32, u32)) -> windows::core::Result<Raster> {
    let focus = match recipe {
        Recipe::Cover { smart: true } => fit::focus(&source.reduced(SAMPLE)?, screen),
        _ => (0.5, 0.5),
    };
    let (place, backdrop) = fit::place(recipe, source.size(), screen, focus);
    fit::compose(place, backdrop, screen, |part, w, h| source.part(part, w, h))
}

impl Cache {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// The kind, then which picture, which state of it, and the rest, so that
    /// [`Cache::forget`] can find what was made from one picture.
    fn file(&self, kind: char, path: &Path, about: &str) -> std::io::Result<PathBuf> {
        let (whose, when) = (whose(path), when(path)?);
        Ok(self.folder.join(format!("{kind}{whose}{when}{:016x}.jpg", hash(about))))
    }

    /// Deletes the wallpapers and small copies made from earlier states of a
    /// picture that changed. Nothing made from other pictures, nor from this
    /// one as it is now, nor anything in `in_use`.
    pub fn forget(&self, path: &Path, in_use: &[PathBuf]) -> usize {
        let (whose, now) = (whose(path), when(path).ok());
        let mut gone = 0;
        for e in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix(['w', 's']).and_then(|n| n.strip_prefix(whose.as_str())) else {
                continue;
            };
            let current = now.as_deref().is_some_and(|now| rest.starts_with(now));
            if !current && !in_use.contains(&e.path()) && fs::remove_file(e.path()).is_ok() {
                gone += 1;
            }
        }
        gone
    }

    fn make(&self, file: &Path, f: impl FnOnce() -> windows::core::Result<()>) -> windows::core::Result<()> {
        if file.exists() {
            // Remembers when it was last used. The time of change stays, which
            // tells the adaptive colour that the picture is still the same.
            let open = fs::File::options().write(true).open(file);
            let _ = open.and_then(|f| f.set_times(FileTimes::new().set_accessed(SystemTime::now())));
            return Ok(());
        }
        fs::create_dir_all(&self.folder)?;
        f()
    }

    /// The picture as a screen shows it, made now if it has not been.
    pub fn wallpaper(&self, path: &Path, recipe: &Recipe, screen: (u32, u32)) -> Result<PathBuf, String> {
        let about = format!("{}x{} {recipe:?}", screen.0, screen.1);
        let file = self.file('w', path, &about).map_err(|e| explain(path, e))?;
        let make = || source::save(&render(&Source::open(path)?, recipe, screen)?, &file, QUALITY);
        self.make(&file, make).map_err(|e| explain(path, e.message()))?;
        Ok(file)
    }

    /// A small copy of the whole picture.
    pub fn small(&self, path: &Path) -> Result<PathBuf, String> {
        let file = self.file('s', path, "").map_err(|e| explain(path, e))?;
        let make = || source::save(&Source::open(path)?.reduced(SMALL)?, &file, 0.85);
        self.make(&file, make).map_err(|e| explain(path, e.message()))?;
        Ok(file)
    }

    fn files(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        entries
            .filter_map(|e| {
                let meta = e.metadata().ok().filter(|m| m.is_file())?;
                Some((e.path(), meta.len(), meta.accessed().or_else(|_| meta.modified()).ok()?))
            })
            .collect()
    }

    pub fn bytes(&self) -> u64 {
        self.files().iter().map(|f| f.1).sum()
    }

    /// Deletes what was not used for longest until the rest fits `limit`.
    /// What is in use stays, however large.
    pub fn trim(&self, limit: u64, in_use: &[PathBuf]) -> usize {
        let mut files = self.files();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        files.sort_by_key(|f| f.2);
        let mut gone = 0;
        for (path, bytes, _) in files {
            if total <= limit {
                break;
            }
            if !in_use.contains(&path) && fs::remove_file(&path).is_ok() {
                total -= bytes;
                gone += 1;
            }
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{prepare_thread, tests::png};
    use crate::wallpaper::fit::Backdrop;
    use std::time::Duration;

    fn setup(name: &str) -> (PathBuf, Cache) {
        prepare_thread();
        let dir = std::env::temp_dir().join(format!("tinkercanvas-cache-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = Cache::new(dir.join("cache"));
        (dir, cache)
    }

    #[test]
    fn each_is_made_once_and_again_when_something_changed() {
        let (dir, cache) = setup("once");
        let picture = dir.join("a.png");
        fs::write(&picture, png(60, 40)).unwrap();
        let before = fs::read(&picture).unwrap();
        let blur = Recipe::Whole(Backdrop::Blur);
        let first = cache.wallpaper(&picture, &blur, (160, 90)).unwrap();
        assert_eq!(Source::open(&first).unwrap().size(), (160, 90));
        let made = fs::metadata(&first).unwrap().modified().unwrap();
        assert_eq!(cache.wallpaper(&picture, &blur, (160, 90)).unwrap(), first);
        assert_eq!(fs::metadata(&first).unwrap().modified().unwrap(), made, "not made again");
        assert_ne!(cache.wallpaper(&picture, &blur, (90, 160)).unwrap(), first, "another screen");
        let fill = Recipe::Cover { smart: true };
        assert_ne!(cache.wallpaper(&picture, &fill, (160, 90)).unwrap(), first, "another fit");
        assert_eq!(fs::read(&picture).unwrap(), before, "the original is untouched");
        fs::write(&picture, png(80, 40)).unwrap();
        assert_ne!(cache.wallpaper(&picture, &blur, (160, 90)).unwrap(), first, "another picture");
        fs::remove_dir_all(dir).unwrap();
    }

    /// A PNG of one colour, stored without compression so that every colour
    /// gives a file of the same length.
    fn flat(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let crc = |b: &[u8]| {
            !b.iter().fold(!0u32, |c, b| {
                (0..8).fold(c ^ *b as u32, |c, _| if c & 1 != 0 { 0xedb8_8320 ^ c >> 1 } else { c >> 1 })
            })
        };
        let row: Vec<u8> = std::iter::once(0).chain((0..w).flat_map(|_| rgb)).collect();
        let raw = row.repeat(h as usize);
        let mut head = [w.to_be_bytes(), h.to_be_bytes()].concat();
        head.extend([8, 2, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let data = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 0);
        for (kind, data) in [(b"IHDR", head), (b"IDAT", data), (b"IEND", vec![])] {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [kind.as_slice(), &data].concat();
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        out
    }

    /// Whether a prepared picture is mostly blue (else mostly red).
    fn blue(file: &Path) -> bool {
        let r = Source::open(file).unwrap().reduced(8).unwrap();
        let i = ((r.h / 2 * r.w + r.w / 2) * 4) as usize;
        r.px[i] > r.px[i + 2] // blue, green, red
    }

    /// A picture replaced twice within a moment by others of the same size,
    /// as a quick copy over it does, is prepared again each time, both for
    /// the screen and as a small copy; nothing made from others is touched.
    #[test]
    fn a_quick_replacement_of_the_same_size_is_noticed() {
        let (dir, cache) = setup("quick");
        let (picture, other) = (dir.join("a.png"), dir.join("b.png"));
        let (red, blu) = (flat(60, 40, [255, 0, 0]), flat(60, 40, [0, 0, 255]));
        assert_eq!(red.len(), blu.len());
        fs::write(&picture, &red).unwrap();
        fs::write(&other, &red).unwrap();
        let fill = Recipe::Cover { smart: false };
        let screen = (32, 18);
        let mut last = (cache.wallpaper(&picture, &fill, screen).unwrap(), cache.small(&picture).unwrap());
        let theirs = (cache.wallpaper(&other, &fill, screen).unwrap(), cache.small(&other).unwrap());
        assert!(!blue(&last.0) && !blue(&last.1));
        let start = std::time::Instant::now();
        for (bytes, is_blue) in [(&blu, true), (&red, false)] {
            fs::write(&picture, bytes).unwrap();
            let next = (cache.wallpaper(&picture, &fill, screen).unwrap(), cache.small(&picture).unwrap());
            assert_ne!(next.0, last.0, "the wallpaper is made again");
            assert_ne!(next.1, last.1, "so is the small copy");
            assert_eq!((blue(&next.0), blue(&next.1)), (is_blue, is_blue), "both show the new picture");
            assert_eq!(cache.forget(&picture, &[]), 2, "what was made before goes");
            assert!(next.0.exists() && next.1.exists(), "what is current stays");
            assert!(!last.0.exists() && !last.1.exists());
            last = next;
        }
        assert!(start.elapsed() < Duration::from_secs(1), "all within a second");
        assert!(theirs.0.exists() && theirs.1.exists(), "another picture's stay");
        assert_eq!(cache.forget(&other, &[]), 0);
        fs::write(&picture, &blu).unwrap();
        assert_eq!(cache.forget(&picture, &[last.0.clone()]), 1, "only the one in use stays");
        assert!(last.0.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unusable_pictures_are_explained() {
        let (dir, cache) = setup("bad");
        let bad = dir.join("bad.jpg");
        fs::write(&bad, b"not a picture").unwrap();
        let fill = Recipe::Cover { smart: false };
        assert!(cache.wallpaper(&bad, &fill, (16, 9)).unwrap_err().starts_with("bad.jpg could not be read"));
        assert!(cache.small(&dir.join("none.jpg")).unwrap_err().ends_with("is not there any more"));
        assert!(cache.small(&dir).is_err(), "a folder");
        assert_eq!(cache.bytes(), 0, "nothing broken is kept");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_least_used_go_first() {
        let (dir, cache) = setup("trim");
        fs::create_dir_all(&cache.folder).unwrap();
        for (i, name) in ["old", "used", "new"].iter().enumerate() {
            let file = cache.folder.join(name);
            fs::write(&file, [0; 100]).unwrap();
            let when = SystemTime::now() - Duration::from_secs(1000 - i as u64 * 100);
            let f = fs::File::options().write(true).open(&file).unwrap();
            f.set_times(FileTimes::new().set_accessed(when)).unwrap();
        }
        assert_eq!(cache.trim(300, &[]), 0);
        assert_eq!(cache.trim(200, &[cache.folder.join("old")]), 1);
        assert!(cache.folder.join("old").exists() && !cache.folder.join("used").exists());
        assert_eq!(cache.trim(0, &[]), 2);
        assert_eq!(cache.bytes(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    /// For looking at: every way to fit every picture of a folder.
    /// `TC_FROM=<folder> TC_TO=<folder> cargo test --release samples -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn samples() {
        use crate::wallpaper::fit::{Fit, METHODS, Manual, Preference, decide};
        prepare_thread();
        let folder = |name| PathBuf::from(std::env::var(name).expect(name));
        let (from, to) = (folder("TC_FROM"), folder("TC_TO"));
        fs::create_dir_all(&to).unwrap();
        for e in fs::read_dir(from).unwrap().flatten().filter(|e| source::is_picture(&e.path())) {
            let path = e.path();
            let s = Source::open(&path).unwrap();
            for method in METHODS {
                let own = Fit { method, manual: Manual { zoom: 1.4, x: 0.2, y: 0.3, backdrop: Backdrop::Mirror } };
                let start = std::time::Instant::now();
                let recipe = decide(Some(own), &Preference::default(), s.size(), (1920, 1080));
                let out = render(&Source::open(&path).unwrap(), &recipe, (1920, 1080)).unwrap();
                let name = format!("{}-{}.jpg", path.file_stem().unwrap().to_string_lossy(), method.id());
                source::save(&out, &to.join(&name), QUALITY).unwrap();
                println!("{name} {:?} {recipe:?} {} ms", s.size(), start.elapsed().as_millis());
            }
        }
    }
}
