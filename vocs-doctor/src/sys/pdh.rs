//! A thin wrapper over Performance Counters, used only where Windows has no cheaper source.

use super::{Wide, from_pwstr};
use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
    PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
    PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue, PdhOpenQueryW,
};

/// Doubles, with percentages above 100 let through (0x8000): that is how turbo clocks are reported.
const FORMAT: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);

pub struct Pdh {
    query: PDH_HQUERY,
    buf: Vec<u64>,
}

// SAFETY: a query is used by one thread at a time; it is only moved, never shared.
unsafe impl Send for Pdh {}

#[derive(Clone, Copy)]
pub struct Counter(PDH_HCOUNTER);

unsafe impl Send for Counter {}

impl Pdh {
    pub fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        (unsafe { PdhOpenQueryW(None, 0, &mut query) } == 0)
            .then_some(Self { query, buf: Vec::new() })
    }

    /// English counter names, so this works on every display language.
    pub fn add(&mut self, path: &str) -> Option<Counter> {
        let mut counter = PDH_HCOUNTER::default();
        let path = Wide::new(path);
        let status =
            unsafe { PdhAddEnglishCounterW(self.query, path.as_pcwstr(), 0, &mut counter) };
        (status == 0).then_some(Counter(counter))
    }

    pub fn collect(&mut self) -> bool {
        unsafe { PdhCollectQueryData(self.query) == 0 }
    }

    pub fn value(&self, counter: Counter) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        let status = unsafe { PdhGetFormattedCounterValue(counter.0, FORMAT, None, &mut value) };
        (status == 0 && value.CStatus == 0).then_some(unsafe { value.Anonymous.doubleValue })
    }

    /// Every instance of a wildcard counter with its name.
    pub fn values(&mut self, counter: Counter, mut each: impl FnMut(String, f64)) {
        let (mut size, mut count) = ((self.buf.len() * 8) as u32, 0u32);
        for _ in 0..3 {
            let ptr = (!self.buf.is_empty()).then(|| self.buf.as_mut_ptr().cast());
            let status = unsafe {
                PdhGetFormattedCounterArrayW(counter.0, FORMAT, &mut size, &mut count, ptr)
            };
            if status == PDH_MORE_DATA {
                self.buf.resize((size as usize).div_ceil(8) + 64, 0);
                size = (self.buf.len() * 8) as u32;
                continue;
            }
            if status != 0 {
                return;
            }
            let items = unsafe {
                std::slice::from_raw_parts(
                    self.buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                    count as usize,
                )
            };
            for item in items {
                if item.FmtValue.CStatus == 0 {
                    let name = unsafe { from_pwstr(item.szName.0) };
                    each(name, unsafe { item.FmtValue.Anonymous.doubleValue });
                }
            }
            return;
        }
    }
}

impl Drop for Pdh {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}
