//! Entries in the Start menu, which is also how Windows and vocs-spotlight find the tools.

use super::Wide;
use std::path::Path;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::Interface;

pub fn create(link: &Path, program: &Path, about: &str) -> Result<(), String> {
    let folder = link.parent().ok_or("There is no Start menu")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    unsafe {
        let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let done = write(link, program, about);
        if ready {
            CoUninitialize();
        }
        done.map_err(|e| e.message())
    }
}

unsafe fn write(link: &Path, program: &Path, about: &str) -> windows::core::Result<()> {
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(Wide::new(program).as_pcwstr())?;
        shell.SetDescription(Wide::new(about).as_pcwstr())?;
        if let Some(folder) = program.parent() {
            shell.SetWorkingDirectory(Wide::new(folder).as_pcwstr())?;
        }
        shell.cast::<IPersistFile>()?.Save(Wide::new(link).as_pcwstr(), true)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_shortcut_is_written() {
        let s = crate::model::place::tests::Scratch::new("shortcut");
        let link = s.0.join(r"menu\vocs test.lnk");
        super::create(&link, r"C:\Windows\explorer.exe".as_ref(), "A test").unwrap();
        let data = std::fs::read(&link).unwrap();
        // How every shortcut begins.
        assert_eq!(data[..4], [0x4c, 0, 0, 0]);
    }
}
