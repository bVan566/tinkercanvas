//! Slint platform backend: each widget gets a software-rendered window adapter,
//! and frames are drawn straight into a premultiplied BGRA bitmap that Windows
//! can composite with per-pixel alpha.

use super::clipboard;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, TargetPixel,
};
use slint::platform::{Clipboard, Platform, WindowAdapter};
use slint::{PhysicalSize, PlatformError};
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect};
use windows::core::{Error, Result};

thread_local! {
    static CREATED: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct EnginePlatform;

impl Platform for EnginePlatform {
    fn create_window_adapter(&self) -> std::result::Result<Rc<dyn WindowAdapter>, PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        CREATED.set(Some(w.clone()));
        Ok(w)
    }

    fn set_clipboard_text(&self, text: &str, clipboard: Clipboard) {
        if clipboard == Clipboard::DefaultClipboard
            && let Err(e) = clipboard::set(text)
        {
            crate::log!("clipboard: {e}");
        }
    }

    fn clipboard_text(&self, clipboard: Clipboard) -> Option<String> {
        (clipboard == Clipboard::DefaultClipboard).then(clipboard::get).flatten()
    }
}

pub fn install() {
    slint::platform::set_platform(Box::new(EnginePlatform)).expect("Slint platform is installed once");
}

/// Runs a component constructor and returns the adapter Slint asked for.
pub fn with_adapter<T>(
    create: impl FnOnce() -> std::result::Result<T, PlatformError>,
) -> std::result::Result<(T, Rc<MinimalSoftwareWindow>), PlatformError> {
    let component = create()?;
    let adapter = CREATED.take().ok_or_else(|| PlatformError::from("component created no window"))?;
    Ok((component, adapter))
}

/// Lets go of a window's view. Slint keeps a view alive from when it is shown
/// until it is hidden, so without this every closed window would stay in memory.
pub fn retire(adapter: &MinimalSoftwareWindow) {
    if let Err(e) = adapter.window().hide() {
        crate::log!("a view could not be closed: {e}");
    }
}

/// Premultiplied BGRA, the layout GDI and DWM expect.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct Bgra(u32);

impl TargetPixel for Bgra {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let src = u32::from_be_bytes([c.alpha, c.red, c.green, c.blue]);
        // Scale two channels at a time; a * 257 / 256 approximates a / 255.
        let keep = 256 - (c.alpha as u32 + (c.alpha as u32 >> 7));
        let rb = (((self.0 & 0x00ff_00ff) * keep) >> 8) & 0x00ff_00ff;
        let ag = (((self.0 >> 8) & 0x00ff_00ff) * keep) & 0xff00_ff00;
        self.0 = src + (rb | ag);
    }
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self(u32::from_be_bytes([255, r, g, b]))
    }
    fn background() -> Self {
        Self(0)
    }
}

/// A bitmap that one layered window presents.
pub struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut Bgra,
    width: i32,
    height: i32,
    fresh: bool,
}

impl Surface {
    pub fn new(width: i32, height: i32) -> Result<Self> {
        let (width, height) = (width.max(1), height.max(1));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            let mut bits = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let previous = SelectObject(dc, bitmap.into());
            Ok(Self { dc, bitmap, previous, bits: bits.cast(), width, height, fresh: true })
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    /// Renders pending changes and presents them in a layered window. Returns
    /// false if nothing had changed.
    pub fn draw(&mut self, adapter: &MinimalSoftwareWindow, target: HWND) -> bool {
        self.render(adapter).is_some_and(|d| self.present(target, &d).is_ok())
    }

    /// Renders pending changes into the bitmap. Returns the area that changed.
    pub fn render(&mut self, adapter: &MinimalSoftwareWindow) -> Option<RECT> {
        let mut dirty = None;
        adapter.draw_if_needed(|renderer| {
            renderer.set_repaint_buffer_type(if std::mem::take(&mut self.fresh) {
                RepaintBufferType::NewBuffer
            } else {
                RepaintBufferType::ReusedBuffer
            });
            // SAFETY: the section holds width * height 32-bit pixels, lives as
            // long as `self`, and GDI is flushed before we write to it.
            let pixels = unsafe {
                let _ = GdiFlush();
                std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
            };
            let region = renderer.render(pixels, self.width as usize);
            let (o, s) = (region.bounding_box_origin(), region.bounding_box_size());
            if s.width > 0 && s.height > 0 {
                dirty = Some(RECT { left: o.x, top: o.y, right: o.x + s.width as i32, bottom: o.y + s.height as i32 });
            }
        });
        dirty
    }

    /// Copies an area to an ordinary opaque window.
    pub fn copy_to(&self, dc: HDC, r: &RECT) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let _ = unsafe { BitBlt(dc, r.left, r.top, w, h, Some(self.dc), r.left, r.top, SRCCOPY) };
    }

    fn present(&self, target: HWND, dirty: &RECT) -> Result<()> {
        let size = SIZE { cx: self.width, cy: self.height };
        let origin = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &size,
            hdcSrc: self.dc,
            pptSrc: &origin,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            prcDirty: dirty,
            ..Default::default()
        };
        unsafe { UpdateLayeredWindowIndirect(target, &info) }.ok()
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub fn physical(width: i32, height: i32) -> PhysicalSize {
    PhysicalSize::new(width.max(1) as u32, height.max(1) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blending_is_premultiplied_source_over() {
        let c = |alpha, red, green, blue| PremultipliedRgbaColor { red, green, blue, alpha };
        let mut p = Bgra::background();
        p.blend(c(128, 128, 0, 0));
        assert_eq!(p.0, 0x8080_0000);
        p.blend(c(255, 1, 2, 3));
        assert_eq!(p.0, 0xff01_0203);
        p.blend(c(0, 0, 0, 0));
        assert_eq!(p.0, 0xff01_0203);
        for a in 0..=255u8 {
            let mut p = Bgra(0xffff_ffff);
            p.blend(c(a, a, a, a)); // must never overflow into another channel
            assert!(p.0.to_be_bytes().iter().all(|v| *v >= 254), "{a}: {:08x}", p.0);
        }
    }
}
