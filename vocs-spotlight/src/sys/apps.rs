//! Every app in the Start menu, from the desktop and from the Store.

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};
use windows::core::{GUID, Interface, PWSTR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// What Windows starts it by.
    pub id: String,
    /// The program file. Store apps do not have one.
    pub path: Option<String>,
}

/// System.Link.TargetParsingPath
const TARGET: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };

/// Takes a tenth of a second or so. Needs `Com` on this thread.
pub fn list() -> Vec<App> {
    unsafe { read() }.unwrap_or_default()
}

unsafe fn target(item: &IShellItem) -> Option<String> {
    let text = unsafe { item.cast::<IShellItem2>().ok()?.GetString(&TARGET).ok()? };
    unsafe { take(text) }.filter(|p| p.contains(":\\"))
}

unsafe fn read() -> windows::core::Result<Vec<App>> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut out = Vec::new();
        loop {
            let mut batch = [const { None }; 32];
            let mut got = 0;
            // The end is reported as a success with fewer items, and some versions fail instead.
            let _ = items.Next(&mut batch, Some(&mut got));
            if got == 0 {
                break;
            }
            for item in batch.into_iter().take(got as usize).flatten() {
                let (Some(name), Some(id)) =
                    (text(&item, SIGDN_NORMALDISPLAY), text(&item, SIGDN_PARENTRELATIVEPARSING))
                else {
                    continue;
                };
                let path = target(&item);
                out.push(App { name, id, path });
            }
        }
        out.retain(is_app);
        Ok(out)
    }
}

unsafe fn text(item: &IShellItem, form: SIGDN) -> Option<String> {
    unsafe { take(item.GetDisplayName(form).ok()?) }
}

unsafe fn take(text: PWSTR) -> Option<String> {
    unsafe {
        let out = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        out.filter(|t| !t.is_empty())
    }
}

/// Installers also put web links, manuals and their own removal there.
fn is_app(app: &App) -> bool {
    let name = app.name.to_lowercase();
    let file = app.path.as_deref().unwrap_or(&app.id).to_lowercase();
    let page = file.starts_with("http")
        || [".url", ".chm", ".txt", ".htm", ".html", ".pdf", ".rtf", ".ini"]
            .iter()
            .any(|e| file.ends_with(e));
    !page && !name.starts_with("uninstall") && !file.ends_with("uninstall.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_every_windows_has() {
        let _com = crate::sys::Com::new();
        let apps = list();
        assert!(apps.len() > 20, "{}", apps.len());
        let explorer = apps.iter().find(|a| a.id == "Microsoft.Windows.Explorer");
        assert!(explorer.is_some());
        assert!(apps.iter().any(|a| a.path.is_some()) && apps.iter().any(|a| a.path.is_none()));
    }

    #[test]
    fn manuals_and_removers_are_no_apps() {
        let app = |name: &str, path: &str| App {
            name: name.into(),
            id: "x".into(),
            path: Some(path.into()),
        };
        assert!(is_app(&app("Blender", r"C:\b\blender.exe")));
        assert!(!is_app(&app("Uninstall Blender", r"C:\b\u.exe")));
        assert!(!is_app(&app("Blender Manual", r"C:\b\manual.chm")));
        assert!(!is_app(&app("Website", "https://blender.org/")));
    }
}
