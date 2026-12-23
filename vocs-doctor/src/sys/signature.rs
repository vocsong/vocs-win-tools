//! Who signed a file. Checks the file itself, then the Windows catalogs that cover system files.

use super::{Handle, Wide, from_wide};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, TRUST_E_NOSIGNATURE};
use windows::Win32::Security::Cryptography::Catalog::{
    CATALOG_INFO, CryptCATAdminAcquireContext2, CryptCATAdminCalcHashFromFileHandle2,
    CryptCATAdminEnumCatalogFromHash, CryptCATAdminReleaseCatalogContext,
    CryptCATAdminReleaseContext, CryptCATCatalogInfoFromContext,
};
use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_CATALOG_INFO, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_CATALOG, WTD_CHOICE_FILE,
    WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, OPEN_EXISTING,
};
use windows::core::w;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signature {
    /// Valid, with the signer's name.
    Signed(Arc<str>),
    Unsigned,
    /// Signed, but Windows does not trust it: tampered with, expired or self-signed.
    Untrusted(Arc<str>),
    Unreadable,
}

impl Signature {
    pub fn label(&self) -> String {
        match self {
            Self::Signed(who) => who.to_string(),
            Self::Unsigned => "Not signed".into(),
            Self::Untrusted(who) if who.is_empty() => "Signature not trusted".into(),
            Self::Untrusted(who) => format!("Signature not trusted ({who})"),
            Self::Unreadable => "Could not read the file".into(),
        }
    }
}

/// Checks files, and remembers what it finds out about the catalogs meanwhile. A few of them cover
/// most of Windows, and without that they would take a third of the time.
#[derive(Default)]
pub struct Signatures {
    catalogs: Mutex<HashMap<String, Signature>>,
}

impl Signatures {
    pub fn verify(&self, path: &str) -> Signature {
        let wide = Wide::new(path);
        let Ok(file) = (unsafe {
            CreateFileW(
                wide.as_pcwstr(),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            )
        }) else {
            return Signature::Unreadable;
        };
        let file = Handle(file);
        let mut info = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: wide.as_pcwstr(),
            hFile: file.0,
            ..Default::default()
        };
        let (status, signer) = check(WTD_CHOICE_FILE.0, WINTRUST_DATA_0 { pFile: &mut info });
        if status == 0 {
            return Signature::Signed(signer);
        }
        if status != TRUST_E_NOSIGNATURE.0 {
            return Signature::Untrusted(signer);
        }
        self.catalog(&wide, &file).unwrap_or(Signature::Unsigned)
    }

    /// The signature of the catalog that lists this file. It is found by the hash of the content, so a
    /// file that was changed is in none.
    fn catalog(&self, path: &Wide, file: &Handle) -> Option<Signature> {
        unsafe {
            let mut admin = 0isize;
            CryptCATAdminAcquireContext2(&mut admin, None, w!("SHA256"), None, None).ok()?;
            let result = self.catalog_in(admin, path, file);
            let _ = CryptCATAdminReleaseContext(admin, 0);
            result
        }
    }

    unsafe fn catalog_in(&self, admin: isize, path: &Wide, file: &Handle) -> Option<Signature> {
        unsafe {
            let mut hash = [0u8; 64];
            let mut len = hash.len() as u32;
            CryptCATAdminCalcHashFromFileHandle2(
                admin,
                file.0,
                &mut len,
                Some(hash.as_mut_ptr()),
                None,
            )
            .ok()?;
            let hash = &hash[..len as usize];
            let found = CryptCATAdminEnumCatalogFromHash(admin, hash, None, None);
            if found == 0 {
                return None;
            }
            let mut info =
                CATALOG_INFO { cbStruct: size_of::<CATALOG_INFO>() as u32, ..Default::default() };
            let named = CryptCATCatalogInfoFromContext(found, &mut info, 0).is_ok();
            let result = named.then(|| {
                let name = from_wide(&info.wszCatalogFile);
                let known = self.catalogs.lock().unwrap().get(&name).cloned();
                known.unwrap_or_else(|| {
                    let new = verify_in(admin, &info, hash, path, file);
                    self.catalogs.lock().unwrap().insert(name, new.clone());
                    new
                })
            });
            let _ = CryptCATAdminReleaseCatalogContext(admin, found, 0);
            result
        }
    }
}

fn check(choice: u32, subject: WINTRUST_DATA_0) -> (i32, Arc<str>) {
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: windows::Win32::Security::WinTrust::WINTRUST_DATA_UNION_CHOICE(choice),
        Anonymous: subject,
        dwStateAction: WTD_STATEACTION_VERIFY,
        // Never go online: this must stay quick and private.
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let no_window = HWND(-1isize as *mut c_void);
    unsafe {
        let status = WinVerifyTrust(no_window, &mut action, (&raw mut data).cast());
        let signer = signer_name(&data);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(no_window, &mut action, (&raw mut data).cast());
        (status, signer)
    }
}

unsafe fn signer_name(data: &WINTRUST_DATA) -> Arc<str> {
    unsafe {
        let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
        if provider.is_null() {
            return "".into();
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
        if signer.is_null() || (*signer).csCertChain == 0 || (*signer).pasCertChain.is_null() {
            return "".into();
        }
        let cert = (*(*signer).pasCertChain).pCert;
        let mut name = [0u16; 256];
        CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut name));
        from_wide(&name).into()
    }
}

/// Whether Windows trusts a catalog, asked with a file that is in it.
fn verify_in(
    admin: isize,
    info: &CATALOG_INFO,
    hash: &[u8],
    path: &Wide,
    file: &Handle,
) -> Signature {
    let tag: String = hash.iter().map(|b| format!("{b:02X}")).collect();
    let tag = Wide::new(tag);
    let mut subject = WINTRUST_CATALOG_INFO {
        cbStruct: size_of::<WINTRUST_CATALOG_INFO>() as u32,
        pcwszCatalogFilePath: windows::core::PCWSTR(info.wszCatalogFile.as_ptr()),
        pcwszMemberTag: tag.as_pcwstr(),
        pcwszMemberFilePath: path.as_pcwstr(),
        hMemberFile: file.0,
        pbCalculatedFileHash: hash.as_ptr().cast_mut(),
        cbCalculatedFileHash: hash.len() as u32,
        hCatAdmin: admin,
        ..Default::default()
    };
    let (status, signer) = check(WTD_CHOICE_CATALOG.0, WINTRUST_DATA_0 { pCatalog: &mut subject });
    if status == 0 { Signature::Signed(signer) } else { Signature::Untrusted(signer) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verify(path: &str) -> Signature {
        Signatures::default().verify(path)
    }

    #[test]
    fn a_catalog_that_is_known_says_the_same_again() {
        let all = Signatures::default();
        let path = r"C:\Windows\System32\cmd.exe";
        let first = all.verify(path);
        assert!(matches!(first, Signature::Signed(_)), "{first:?}");
        assert_eq!(all.catalogs.lock().unwrap().len(), 1, "it is signed by a catalog");
        assert_eq!(all.verify(path), first);
        // Knowing catalogs must not make anything else look signed.
        let me = std::env::current_exe().unwrap();
        assert_eq!(all.verify(&me.to_string_lossy()), Signature::Unsigned);
    }

    #[test]
    fn catalog_signed_system_file() {
        // notepad and friends carry no embedded signature; ntdll does.
        for path in [r"C:\Windows\System32\cmd.exe", r"C:\Windows\System32\ntdll.dll"] {
            match verify(path) {
                Signature::Signed(who) => assert!(who.contains("Microsoft"), "{path}: {who}"),
                other => panic!("{path}: {other:?}"),
            }
        }
    }

    #[test]
    fn unsigned_file() {
        let me = std::env::current_exe().unwrap();
        assert_eq!(verify(&me.to_string_lossy()), Signature::Unsigned);
        assert_eq!(verify(r"C:\no\such.exe"), Signature::Unreadable);
    }
}
