//! The system file and folder pickers, a yes-or-no question, and showing a file in Explorer.

use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
    FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, ILCreateFromPathW, ILFree,
    SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MB_SETFOREGROUND, MessageBoxW,
};
use windows::core::{HSTRING, PCWSTR};

/// COM on this thread for as long as it lives. Usually it was there already,
/// which Windows answers with S_FALSE, and that too is undone at the end so
/// the count stays as it was. Nothing is undone after a refusal, as when the
/// thread has COM of the other kind.
struct Com(bool);

impl Com {
    fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Runs its own message loop until closed. `None` if cancelled.
pub fn pick_folder(owner: Option<HWND>, title: &str) -> Option<PathBuf> {
    unsafe {
        let _com = Com::new();
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()?;
        dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        dialog.SetTitle(&HSTRING::from(title)).ok()?;
        dialog.Show(owner).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as _));
        path
    }
}

/// Asks for a file to open, of a kind such as `("Pictures", "*.jpg;*.png")`.
/// As [`pick_folder`] otherwise.
pub fn pick_file(owner: Option<HWND>, title: &str, kind: (&str, &str)) -> Option<PathBuf> {
    unsafe {
        let _com = Com::new();
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        choose(&dialog, owner, title, kind)
    }
}

/// As [`pick_file`], for any number of them. Empty if cancelled.
pub fn pick_files(owner: Option<HWND>, title: &str, kind: (&str, &str)) -> Vec<PathBuf> {
    let pick = || unsafe {
        let _com = Com::new();
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_ALLOWMULTISELECT).ok()?;
        choose(&dialog, owner, title, kind)?;
        let list = dialog.GetResults().ok()?;
        let mut files = Vec::new();
        for i in 0..list.GetCount().ok()? {
            let name = list.GetItemAt(i).ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            files.extend(name.to_string().ok().map(PathBuf::from));
            CoTaskMemFree(Some(name.0 as _));
        }
        Some(files)
    };
    pick().unwrap_or_default()
}

/// Asks where to save a file, suggesting a name. Windows asks before one that
/// exists is replaced. `extension` is added to a name without one.
pub fn save_file(owner: Option<HWND>, title: &str, kind: (&str, &str), name: &str, extension: &str) -> Option<PathBuf> {
    unsafe {
        let _com = Com::new();
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetFileName(&HSTRING::from(name)).ok()?;
        dialog.SetDefaultExtension(&HSTRING::from(extension)).ok()?;
        choose(&dialog, owner, title, kind)
    }
}

unsafe fn choose(dialog: &IFileDialog, owner: Option<HWND>, title: &str, kind: (&str, &str)) -> Option<PathBuf> {
    unsafe {
        let (label, pattern) = (HSTRING::from(kind.0), HSTRING::from(kind.1));
        let filter = COMDLG_FILTERSPEC { pszName: PCWSTR(label.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) };
        dialog.SetFileTypes(&[filter]).ok()?;
        dialog.SetOptions(dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM).ok()?;
        dialog.SetTitle(&HSTRING::from(title)).ok()?;
        dialog.Show(owner).ok()?;
        if dialog.GetOptions().ok()?.contains(FOS_ALLOWMULTISELECT) {
            return Some(PathBuf::new()); // the caller reads the list
        }
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as _));
        path
    }
}

/// Asks before something that cannot be undone. Cancel is the default, so Enter
/// or Escape pressed by accident does nothing. Waits for the answer.
pub fn confirm(title: &str, question: &str) -> bool {
    let style = MB_OKCANCEL | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND;
    unsafe { MessageBoxW(None, &HSTRING::from(question), &HSTRING::from(title), style) == IDOK }
}

pub fn reveal(file: &Path) {
    unsafe {
        let _com = Com::new();
        let item = ILCreateFromPathW(&HSTRING::from(file));
        if !item.is_null() {
            let _ = SHOpenFolderAndSelectItems(item, None, 0);
            ILFree(Some(item));
        }
    }
}
