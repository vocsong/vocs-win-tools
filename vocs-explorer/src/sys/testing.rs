//! A folder of its own for every test.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = super::places::whole(std::env::temp_dir())
            .join(format!("vocs-explorer-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn file(&self, name: &str, contents: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    }

    /// Like a photo that iCloud or OneDrive has not downloaded: a size, but nothing on the disk.
    pub fn in_the_cloud(&self, name: &str, size: u64) -> PathBuf {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};
        use windows::Win32::System::IO::DeviceIoControl;
        use windows::Win32::System::Ioctl::FSCTL_SET_SPARSE;
        let path = self.file(name, b"");
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        let handle = HANDLE(file.as_raw_handle());
        unsafe { DeviceIoControl(handle, FSCTL_SET_SPARSE, None, 0, None, 0, None, None) }.unwrap();
        file.set_len(size).unwrap();
        drop(file);
        let wide = super::Wide::new(&path);
        unsafe { SetFileAttributesW(wide.as_pcwstr(), FILE_ATTRIBUTE_OFFLINE) }.unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How long this process has used processors so far: inside of Windows, and in its own code.
pub fn processor_times() -> (Duration, Duration) {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut t = [FILETIME::default(); 4];
    let [made, ended, kernel, own] = &mut t;
    unsafe { GetProcessTimes(GetCurrentProcess(), made, ended, kernel, own) }.unwrap();
    let steps = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let time = |t| Duration::from_nanos(steps(t) * 100);
    (time(t[2]), time(t[3]))
}
