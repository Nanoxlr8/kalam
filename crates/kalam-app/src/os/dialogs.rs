//! The Windows "save as" and "open" dialogs, for exporting and importing data. They block, so call them on a thread of
//! their own.
use super::from_wide;
use std::path::PathBuf;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, FileSaveDialog, IFileDialog, SIGDN_FILESYSPATH};

pub fn save_as(owner: isize, name: &str) -> Option<PathBuf> {
    ask(owner, Some(name))
}

pub fn open(owner: isize) -> Option<PathBuf> {
    ask(owner, None)
}

fn ask(owner: isize, save_as: Option<&str>) -> Option<PathBuf> {
    // SAFETY: COM is initialised for this thread first, and the dialog is released before it is closed again.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let chosen = show(owner, save_as).ok();
        CoUninitialize();
        chosen
    }
}

/// # Safety
/// COM must be initialised on this thread.
unsafe fn show(owner: isize, save_as: Option<&str>) -> windows::core::Result<PathBuf> {
    let class = if save_as.is_some() { &FileSaveDialog } else { &FileOpenDialog };
    let kinds = [COMDLG_FILTERSPEC { pszName: w!("Kalam (*.json)"), pszSpec: w!("*.json") }];
    unsafe {
        let dialog: IFileDialog = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetFileTypes(&kinds)?;
        dialog.SetDefaultExtension(w!("json"))?;
        if let Some(name) = save_as {
            dialog.SetFileName(&HSTRING::from(name))?;
        }
        dialog.Show(Some(HWND(owner as *mut _)))?;
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = from_wide(PCWSTR(path.0).as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(PathBuf::from(text))
    }
}
