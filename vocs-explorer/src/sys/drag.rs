//! Dragging files out of the window, and where the mouse is while they are dragged in.

use super::Wide;
use std::path::PathBuf;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, IDropSource,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, ILFree, IShellItemArray, SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Paths as the shell knows them. Freed when dropped.
pub struct Items(Vec<*mut ITEMIDLIST>);

impl Items {
    pub fn new(paths: &[PathBuf]) -> Option<Self> {
        let mut out = Self(Vec::new());
        for path in paths {
            let name = Wide::new(path);
            let mut id = std::ptr::null_mut();
            unsafe { SHParseDisplayName(name.as_pcwstr(), None, &mut id, 0, None) }.ok()?;
            out.0.push(id);
        }
        (!out.0.is_empty()).then_some(out)
    }

    pub fn array(&self) -> Option<IShellItemArray> {
        let ids: Vec<*const ITEMIDLIST> = self.0.iter().map(|p| p.cast_const()).collect();
        unsafe { SHCreateShellItemArrayFromIDLists(&ids) }.ok()
    }
}

impl Drop for Items {
    fn drop(&mut self) {
        for id in &self.0 {
            unsafe { ILFree(Some(*id)) };
        }
    }
}

/// What other programs get when the files are dropped on them.
fn data(paths: &[PathBuf]) -> Option<IDataObject> {
    let array = Items::new(paths)?.array()?;
    unsafe { array.BindToHandler(None, &BHID_DataObject) }.ok()
}

/// Runs until the mouse button is released. Call from the thread of the window.
pub fn start(window: isize, paths: &[PathBuf]) -> bool {
    let Some(data) = data(paths) else { return false };
    let allowed: DROPEFFECT = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    unsafe { SHDoDragDrop(Some(HWND(window as _)), &data, None::<&IDropSource>, allowed) }.is_ok()
}

/// In pixels of the window. egui does not hear about the mouse during a drag from outside.
pub fn pointer(window: isize) -> Option<(i32, i32)> {
    let mut at = POINT::default();
    unsafe {
        GetCursorPos(&mut at).ok()?;
        ScreenToClient(HWND(window as _), &mut at).ok().ok()?;
    }
    Some((at.x, at.y))
}

/// Control and shift right now.
pub fn keys() -> (bool, bool) {
    let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
    (down(VK_CONTROL.0), down(VK_SHIFT.0))
}

#[cfg(test)]
mod tests {
    use super::super::com::Com;
    use super::super::testing::Scratch;
    use super::*;
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Ole::{CF_HDROP, ReleaseStgMedium};
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

    #[test]
    fn dragged_files_reach_other_programs_from_any_folder() {
        let s = Scratch::new("drag");
        let paths = [s.file("ü one.txt", b"1"), s.file(r"deep\two.txt", b"2")];
        let _com = Com::shell();
        let data = data(&paths).unwrap();
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
            ..Default::default()
        };
        let got: Vec<PathBuf> = unsafe {
            let mut medium = data.GetData(&format).unwrap();
            let files = HDROP(medium.u.hGlobal.0);
            let names = (0..DragQueryFileW(files, u32::MAX, None)).map(|i| {
                let mut name = [0u16; 1024];
                DragQueryFileW(files, i, Some(&mut name));
                super::super::from_wide(&name).into()
            });
            let names = names.collect();
            ReleaseStgMedium(&mut medium);
            names
        };
        assert_eq!(got, paths);
        assert!(super::data(&[s.path().join("missing")]).is_none());
    }
}
