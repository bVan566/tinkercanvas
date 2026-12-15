//! Blurred backdrop behind a window, using Windows.UI.Composition's host
//! backdrop brush.
//!
//! `DWMWA_SYSTEMBACKDROP_TYPE` would be simpler, but DWM replaces it with a flat
//! colour whenever the window is inactive, and desktop widgets always are. It
//! also fixes the corner radius. Composition has neither limitation, and blurs
//! inside DWM, so this process needs no graphics device.

use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionRoundedRectangleGeometry, Compositor, SpriteVisual};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::core::{Interface, Result};
use windows_numerics::Vector2;

/// The thread's compositor, shared by every widget.
pub struct Glass {
    compositor: Compositor,
    _queue: windows::System::DispatcherQueueController,
}

impl Glass {
    pub fn new() -> Result<Self> {
        let queue = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?
        };
        Ok(Self { compositor: Compositor::new()?, _queue: queue })
    }

    pub fn attach(&self, hwnd: HWND) -> Result<Backdrop> {
        let on = 1i32;
        unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&raw const on).cast(), 4)? };
        let interop: ICompositorDesktopInterop = self.compositor.cast()?;
        // Not topmost: child windows, which carry the widget, stay in front.
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let visual = self.compositor.CreateSpriteVisual()?;
        visual.SetBrush(&self.compositor.CreateHostBackdropBrush()?)?;
        let shape = self.compositor.CreateRoundedRectangleGeometry()?;
        visual.SetClip(&self.compositor.CreateGeometricClipWithGeometry(&shape)?)?;
        target.SetRoot(&visual)?;
        Ok(Backdrop { target, visual, shape })
    }
}

pub struct Backdrop {
    target: DesktopWindowTarget,
    visual: SpriteVisual,
    shape: CompositionRoundedRectangleGeometry,
}

impl Backdrop {
    /// Physical pixels. Inset slightly so the blur's edge stays beneath the
    /// widget's own antialiased border.
    pub fn resize(&self, width: i32, height: i32, radius: f32) -> Result<()> {
        const INSET: f32 = 0.5;
        let size = Vector2 { X: width as f32, Y: height as f32 };
        self.visual.SetSize(size)?;
        self.shape.SetOffset(Vector2 { X: INSET, Y: INSET })?;
        self.shape.SetSize(Vector2 { X: size.X - 2.0 * INSET, Y: size.Y - 2.0 * INSET })?;
        let r = radius.min(size.X / 2.0).min(size.Y / 2.0);
        self.shape.SetCornerRadius(Vector2 { X: r, Y: r })
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        let _ = self.target.Close();
    }
}
