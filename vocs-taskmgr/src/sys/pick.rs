//! The Windows dialog for choosing a file or folder.

use super::from_wide;
use std::path::PathBuf;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
};

/// Waits until something is chosen, so call it on a thread of its own. `None` when cancelled.
pub fn path(folder: bool) -> Option<PathBuf> {
    unsafe {
        // The dialog needs a single-threaded apartment.
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let chosen = ask(folder);
        if started {
            CoUninitialize();
        }
        chosen.ok()
    }
}

unsafe fn ask(folder: bool) -> windows::core::Result<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        if folder {
            options |= FOS_PICKFOLDERS;
        }
        dialog.SetOptions(options)?;
        dialog.Show(None)?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path.into())
    }
}
