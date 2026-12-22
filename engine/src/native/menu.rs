//! Popup menus described by [`MenuItem`]s, shown at the pointer.

use crate::widgets::MenuItem;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result};

/// Shows the menu and waits for a choice. `None` if it was dismissed.
pub fn popup(owner: HWND, items: &[MenuItem]) -> Option<u32> {
    unsafe {
        let menu = build(items).ok()?;
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Documented requirement, so that clicking elsewhere closes the menu.
        let _ = SetForegroundWindow(owner);
        let flags = TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY;
        let chosen = TrackPopupMenuEx(menu, flags.0, at.x, at.y, owner, None);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu); // and its submenus
        (chosen.0 > 0).then_some(chosen.0 as u32)
    }
}

/// Appends `items` to a new popup menu.
pub fn build(items: &[MenuItem]) -> Result<HMENU> {
    unsafe {
        let menu = CreatePopupMenu()?;
        for item in items {
            match item {
                MenuItem::Item { id, label, checked, enabled } => {
                    let mut flags = MF_STRING;
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    if !*enabled {
                        flags |= MF_GRAYED;
                    }
                    AppendMenuW(menu, flags, *id as usize, &HSTRING::from(escape(label)))?;
                }
                MenuItem::Submenu { label, items } => {
                    let sub = build(items)?;
                    AppendMenuW(menu, MF_STRING | MF_POPUP, sub.0 as usize, &HSTRING::from(escape(label)))?;
                }
                MenuItem::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?,
            }
        }
        Ok(menu)
    }
}

/// An ampersand in a name is shown, not taken as a keyboard accelerator.
fn escape(label: &str) -> String {
    label.replace('&', "&&")
}
