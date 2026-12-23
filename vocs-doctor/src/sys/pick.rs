//! The Windows dialog for saving a file.

use super::{Wide, from_wide};
use std::path::PathBuf;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};

/// Asks where to save something. Waits for the answer, so call it on a thread of its own. `None`
/// when cancelled.
pub fn save(name: &str, kind: &str, extension: &str) -> Option<PathBuf> {
    unsafe {
        // The dialog needs a single-threaded apartment.
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let chosen = ask(name, kind, extension);
        if started {
            CoUninitialize();
        }
        chosen.ok()
    }
}

unsafe fn ask(name: &str, kind: &str, extension: &str) -> windows::core::Result<PathBuf> {
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)?;
        let (name, kind) = (Wide::new(name), Wide::new(kind));
        let (pattern, extension) = (Wide::new(format!("*.{extension}")), Wide::new(extension));
        let types = [COMDLG_FILTERSPEC { pszName: kind.as_pcwstr(), pszSpec: pattern.as_pcwstr() }];
        dialog.SetFileTypes(&types)?;
        dialog.SetDefaultExtension(extension.as_pcwstr())?;
        dialog.SetFileName(name.as_pcwstr())?;
        dialog.Show(None)?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path.into())
    }
}
