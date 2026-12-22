//! The wallpaper of each monitor, through `IDesktopWallpaper`: what it is, and
//! changing it. What Windows showed before can be remembered and put back.
//!
//! The calls go to Explorer and may take a moment, so they belong on a thread
//! of their own, with COM started on it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    DESKTOP_SLIDESHOW_OPTIONS, DESKTOP_WALLPAPER_POSITION, DSO_SHUFFLEIMAGES, DSS_SLIDESHOW, DWPOS_FILL,
    DesktopWallpaper, IDesktopWallpaper, ILCreateFromPathW, ILFree, SHCreateShellItemArrayFromIDLists,
    SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// Windows' name for it, to set its wallpaper by.
    pub id: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// What Windows showed, to go back to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Before {
    pub kind: Kind,
    /// How Windows fits pictures to the screen.
    pub position: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Picture(PathBuf),
    /// Folders or pictures, whether they are shuffled, and milliseconds between them.
    Slideshow(Vec<PathBuf>, bool, u32),
    Colour,
}

pub struct Desktop(IDesktopWallpaper);

impl Desktop {
    pub fn new() -> Result<Self> {
        unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }.map(Self)
    }

    /// The monitors in use: the primary one, then from left to right.
    pub fn screens(&self) -> Result<Vec<Screen>> {
        let mut all = Vec::new();
        unsafe {
            for i in 0..self.0.GetMonitorDevicePathCount()? {
                let Ok(id) = self.0.GetMonitorDevicePathAt(i) else { continue };
                // Fails for monitors that are not connected any more.
                let rect = self.0.GetMonitorRECT(PCWSTR(id.0));
                let id = take(id);
                if let Ok(r) = rect
                    && r.right > r.left
                    && r.bottom > r.top
                {
                    let (width, height) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
                    all.push(Screen { id, left: r.left, top: r.top, width, height });
                }
            }
        }
        sort(&mut all);
        Ok(all)
    }

    pub fn wallpaper(&self, screen: &Screen) -> Option<PathBuf> {
        let path = unsafe { self.0.GetWallpaper(&HSTRING::from(&screen.id)).map(|s| take(s)) }.ok()?;
        (!path.is_empty()).then(|| path.into())
    }

    /// Shows a picture that was made for the screen, pixel for pixel.
    pub fn show(&self, screen: &Screen, picture: &Path) -> Result<()> {
        unsafe {
            if self.0.GetPosition()? != DWPOS_FILL {
                self.0.SetPosition(DWPOS_FILL)?;
            }
            self.0.SetWallpaper(&HSTRING::from(&screen.id), &HSTRING::from(picture))
        }
    }

    pub fn before(&self) -> Result<Before> {
        unsafe {
            let position = self.0.GetPosition()?.0;
            let kind = if self.0.GetStatus().is_ok_and(|s| s.0 & DSS_SLIDESHOW.0 != 0)
                && let Some(show) = self.slideshow()
            {
                show
            } else {
                match self.0.GetWallpaper(PCWSTR::null()).map(|s| take(s)) {
                    Ok(p) if !p.is_empty() => Kind::Picture(p.into()),
                    _ => match self.screens()?.first().and_then(|s| self.wallpaper(s)) {
                        Some(p) => Kind::Picture(p),
                        None => Kind::Colour,
                    },
                }
            };
            Ok(Before { kind, position })
        }
    }

    unsafe fn slideshow(&self) -> Option<Kind> {
        unsafe {
            let list = self.0.GetSlideshow().ok()?;
            let mut from = Vec::new();
            for i in 0..list.GetCount().ok()? {
                let name = list.GetItemAt(i).and_then(|item| item.GetDisplayName(SIGDN_FILESYSPATH));
                from.extend(name.ok().map(|n| PathBuf::from(take(n))));
            }
            let (mut options, mut tick) = (DESKTOP_SLIDESHOW_OPTIONS::default(), 0);
            self.0.GetSlideshowOptions(&mut options, &mut tick).ok()?;
            (!from.is_empty()).then_some(Kind::Slideshow(from, options.0 & DSO_SHUFFLEIMAGES.0 != 0, tick))
        }
    }

    pub fn restore(&self, before: &Before) -> Result<()> {
        unsafe {
            match &before.kind {
                Kind::Picture(p) => self.0.SetWallpaper(PCWSTR::null(), &HSTRING::from(p.as_path()))?,
                Kind::Colour => self.0.Enable(false)?,
                Kind::Slideshow(from, shuffle, tick) => {
                    let lists: Vec<_> = from.iter().map(|p| ILCreateFromPathW(&HSTRING::from(p.as_path()))).collect();
                    let there: Vec<_> = lists.iter().filter(|l| !l.is_null()).map(|l| l.cast_const()).collect();
                    let array = SHCreateShellItemArrayFromIDLists(&there);
                    lists.iter().filter(|l| !l.is_null()).for_each(|l| ILFree(Some(*l)));
                    self.0.SetSlideshow(&array?)?;
                    let options = if *shuffle { DSO_SHUFFLEIMAGES } else { DESKTOP_SLIDESHOW_OPTIONS(0) };
                    self.0.SetSlideshowOptions(options, *tick)?;
                }
            }
            self.0.SetPosition(DESKTOP_WALLPAPER_POSITION(before.position))
        }
    }
}

/// The primary monitor is the one at the origin.
fn sort(screens: &mut [Screen]) {
    screens.sort_by_key(|s| ((s.left, s.top) != (0, 0), s.left, s.top));
}

/// Copies and frees a string the shell allocated.
unsafe fn take(s: PWSTR) -> String {
    unsafe {
        let text = s.to_string().unwrap_or_default();
        CoTaskMemFree(Some(s.0 as _));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_primary_screen_comes_first() {
        let s = |id: &str, left, top| Screen { id: id.into(), left, top, width: 10, height: 10 };
        let mut all = vec![s("right", 1920, 0), s("left", -1280, 40), s("main", 0, 0)];
        sort(&mut all);
        assert_eq!(all.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["main", "left", "right"]);
    }

    #[test]
    fn what_was_there_before_is_kept_in_full() {
        let b = Before { kind: Kind::Slideshow(vec!["C:\\Pictures".into()], true, 60_000), position: 3 };
        let text = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<Before>(&text).unwrap(), b);
    }
}
