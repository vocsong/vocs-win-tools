//! COM on this thread.

use std::marker::PhantomData;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED, CoInitializeEx,
    CoUninitialize,
};

/// Keeps COM usable on this thread until it is dropped.
pub struct Com {
    entered: bool,
    _this_thread: PhantomData<*const ()>,
}

impl Com {
    /// For work that needs no window messages.
    pub fn free() -> Self {
        Self::enter(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }

    /// The kind most parts of the Windows shell ask for.
    pub fn shell() -> Self {
        let how = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        Self::enter(unsafe { CoInitializeEx(None, how) }.is_ok())
    }

    fn enter(entered: bool) -> Self {
        Self { entered, _this_thread: PhantomData }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.entered {
            unsafe { CoUninitialize() };
        }
    }
}
