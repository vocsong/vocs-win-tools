//! Screens: how they are set, and what they could do.

use super::{Wide, from_wide};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS,
    ENUM_DISPLAY_SETTINGS_MODE, EnumDisplayDevicesW, EnumDisplaySettingsExW,
};
use windows::core::PCWSTR;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Display {
    /// `Generic PnP Monitor`, or what the screen calls itself.
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub hertz: u32,
    /// The most it can do at this size.
    pub best_hertz: u32,
}

pub fn list() -> Vec<Display> {
    let mut out = Vec::new();
    for index in 0..32 {
        let mut adapter = device();
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut adapter, 0) }.as_bool() {
            break;
        }
        if !adapter.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) {
            continue;
        }
        let place = Wide::new(from_wide(&adapter.DeviceName));
        let Some(now) = mode(&place, ENUM_CURRENT_SETTINGS) else { continue };
        let mut screen = device();
        unsafe {
            let _ = EnumDisplayDevicesW(place.as_pcwstr(), 0, &mut screen, 0);
        }
        let same = |m: &DEVMODEW| {
            (m.dmPelsWidth, m.dmPelsHeight, m.dmBitsPerPel)
                == (now.dmPelsWidth, now.dmPelsHeight, now.dmBitsPerPel)
        };
        let modes = (0..2000).map_while(|i| mode(&place, ENUM_DISPLAY_SETTINGS_MODE(i)));
        let best = modes.filter(same).map(|m| m.dmDisplayFrequency).max();
        out.push(Display {
            name: from_wide(&screen.DeviceString),
            width: now.dmPelsWidth,
            height: now.dmPelsHeight,
            hertz: now.dmDisplayFrequency,
            best_hertz: best.unwrap_or(now.dmDisplayFrequency).max(now.dmDisplayFrequency),
        });
    }
    out
}

fn device() -> DISPLAY_DEVICEW {
    DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() }
}

fn mode(place: &Wide, which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut out = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    let found =
        unsafe { EnumDisplaySettingsExW(place.as_pcwstr(), which, &mut out, Default::default()) };
    found.as_bool().then_some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn screens_of_this_pc() {
        // A build server may have none.
        for d in super::list() {
            assert!(d.width >= 320 && d.height >= 200, "{d:?}");
            assert!(d.best_hertz >= d.hertz, "{d:?}");
        }
    }
}
