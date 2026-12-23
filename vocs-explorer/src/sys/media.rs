//! Films and music, played by Windows Media Foundation. Frames come out as pixels.

use super::com::Com;
use super::wic::{Pixels, factory};
use std::path::Path;
use std::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Once};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppBGRA, IWICBitmap, WICBitmapCacheOnLoad, WICRect,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFMediaEngine, IMFMediaEngineClassFactory,
    IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_E_NO_AUDIO_PLAYBACK_DEVICE,
    MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDDATA,
    MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION,
    MFCreateAttributes, MFSTARTUP_FULL, MFStartup,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{BSTR, Result};
use windows_core::implement;

#[derive(Default)]
struct State {
    ready: AtomicBool,
    error: AtomicU32,
    /// What Windows says about the error, or 0.
    reason: AtomicU32,
}

/// Without a sound device, Windows does not even open what it could play.
pub const SILENT: &str = "This PC has nothing to play sound with.";

#[implement(IMFMediaEngineNotify)]
struct Listener {
    state: Arc<State>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl IMFMediaEngineNotify_Impl for Listener_Impl {
    fn EventNotify(&self, event: u32, first: usize, second: u32) -> Result<()> {
        let is =
            |e: windows::Win32::Media::MediaFoundation::MF_MEDIA_ENGINE_EVENT| e.0 as u32 == event;
        if is(MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA) || is(MF_MEDIA_ENGINE_EVENT_LOADEDDATA) {
            self.state.ready.store(true, Relaxed);
        } else if is(MF_MEDIA_ENGINE_EVENT_ERROR) {
            self.state.reason.store(second, Relaxed);
            self.state.error.store((first as u32).max(1), Release);
        }
        (self.wake)();
        Ok(())
    }
}

/// Stops and lets go of the file when it is dropped.
pub struct Player {
    engine: IMFMediaEngine,
    state: Arc<State>,
    bitmap: Option<(IWICBitmap, [u32; 2])>,
    stamp: i64,
}

// SAFETY: the media engine may be used from any thread, and so may bitmaps from WIC.
unsafe impl Send for Player {}

/// Larger films are made smaller. More would not be seen in a preview.
const MOST: f32 = 1600.0;

impl Player {
    pub fn open(path: &Path, volume: f32, wake: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        static STARTED: Once = Once::new();
        STARTED.call_once(|| unsafe {
            let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
        });
        let _com = Com::free();
        let state = Arc::new(State::default());
        let listener: IMFMediaEngineNotify =
            Listener { state: state.clone(), wake: Box::new(wake) }.into();
        unsafe {
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attributes, 2)?;
            let attributes = attributes.expect("made just now");
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &listener)?;
            attributes.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )?;
            let engine = factory.CreateInstance(0, &attributes)?;
            engine.SetVolume(f64::from(volume))?;
            engine.SetSource(&BSTR::from(&*path.to_string_lossy()))?;
            engine.Load()?;
            Ok(Self { engine, state, bitmap: None, stamp: i64::MIN })
        }
    }

    /// Length and size are known.
    pub fn is_ready(&self) -> bool {
        self.state.ready.load(Relaxed)
    }

    pub fn error(&self) -> Option<&'static str> {
        let error = self.state.error.load(Acquire);
        let silent = self.state.reason.load(Relaxed) == MF_E_NO_AUDIO_PLAYBACK_DEVICE.0 as u32;
        match error {
            0 => None,
            5 => Some("This is protected against playing here."),
            _ if silent => Some(SILENT),
            _ => Some("Windows has no codec for this."),
        }
    }

    pub fn has_video(&self) -> bool {
        unsafe { self.engine.HasVideo().as_bool() }
    }

    pub fn size(&self) -> [u32; 2] {
        let (mut w, mut h) = (0, 0);
        unsafe {
            let _ = self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h));
        }
        [w, h]
    }

    pub fn duration(&self) -> f64 {
        let d = unsafe { self.engine.GetDuration() };
        if d.is_finite() { d.max(0.0) } else { 0.0 }
    }

    pub fn time(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    pub fn seek(&self, to: f64) {
        unsafe {
            let _ = self.engine.SetCurrentTime(to.clamp(0.0, self.duration()));
        }
    }

    pub fn is_playing(&self) -> bool {
        unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
    }

    pub fn toggle(&self) {
        unsafe {
            let _ = if self.is_playing() { self.engine.Pause() } else { self.engine.Play() };
        }
    }

    pub fn pause(&self) {
        unsafe {
            let _ = self.engine.Pause();
        }
    }

    pub fn set_volume(&self, volume: f32) {
        unsafe {
            let _ = self.engine.SetVolume(f64::from(volume.clamp(0.0, 1.0)));
        }
    }

    /// The picture for right now, if it is another one than last time.
    pub fn frame(&mut self) -> Option<Pixels> {
        if !self.has_video() {
            return None;
        }
        let stamp = unsafe { self.engine.OnVideoStreamTick() }.ok()?;
        if stamp == self.stamp {
            return None;
        }
        let [w, h] = self.size();
        if w == 0 || h == 0 {
            return None;
        }
        let share = (MOST / w.max(h) as f32).min(1.0);
        let small = |n: u32| ((n as f32 * share) as u32).max(1);
        let size = [small(w), small(h)];
        if self.bitmap.as_ref().is_none_or(|(_, s)| *s != size) {
            let format = &GUID_WICPixelFormat32bppBGRA;
            let made = unsafe {
                factory().ok()?.CreateBitmap(size[0], size[1], format, WICBitmapCacheOnLoad)
            };
            self.bitmap = Some((made.ok()?, size));
        }
        let (bitmap, _) = self.bitmap.as_ref()?;
        let all = RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 };
        let mut rgba = vec![0u8; size[0] as usize * size[1] as usize * 4];
        unsafe {
            self.engine.TransferVideoFrame(bitmap, None, &all, None).ok()?;
            let rect = WICRect { X: 0, Y: 0, Width: all.right, Height: all.bottom };
            bitmap.CopyPixels(&rect, size[0] * 4, &mut rgba).ok()?;
        }
        for p in rgba.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
            p[3] = 255;
        }
        // Only now, or a frame that could not be fetched would be missed.
        self.stamp = stamp;
        Some(Pixels { size: [size[0] as usize, size[1] as usize], rgba })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::testing::Scratch;
    use super::*;
    use std::time::{Duration, Instant};

    /// Half a second of a quiet tone.
    pub fn tone() -> Vec<u8> {
        let rate = 8000u32;
        let samples: Vec<u8> = (0..rate / 2)
            .flat_map(|i| (((f64::from(i) * 0.3).sin() * 300.0) as i16).to_le_bytes())
            .collect();
        let mut out = b"RIFF".to_vec();
        out.extend((36 + samples.len() as u32).to_le_bytes());
        out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        out.extend(rate.to_le_bytes());
        out.extend((rate * 2).to_le_bytes());
        out.extend(b"\x02\0\x10\0data");
        out.extend((samples.len() as u32).to_le_bytes());
        out.extend(samples);
        out
    }

    fn wait(player: &Player) {
        let begin = Instant::now();
        while !player.is_ready() && player.error().is_none() {
            assert!(begin.elapsed() < Duration::from_secs(20), "never got ready");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn knows_the_length_of_a_sound() {
        let s = Scratch::new("media");
        let player = Player::open(&s.file("a.wav", &tone()), 0.0, || {}).unwrap();
        wait(&player);
        if player.error() == Some(SILENT) {
            eprintln!("not tested: this PC has nothing to play sound with");
            return;
        }
        let reason = player.state.reason.load(Relaxed);
        assert_eq!(player.error(), None, "Windows says {reason:08X}");
        assert!((player.duration() - 0.5).abs() < 0.05, "{}", player.duration());
        assert!(!player.has_video() && !player.is_playing());
        let bad = Player::open(&s.file("bad.mp4", b"no film"), 0.0, || {}).unwrap();
        wait(&bad);
        assert!(bad.error().is_some());
    }

    #[test]
    fn shows_frames_of_a_film() {
        let s = Scratch::new("film");
        let path = s.path().join("a.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i", "color=red:s=320x240:d=1:r=10"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&path)
            .status();
        if !made.is_ok_and(|m| m.success()) {
            eprintln!("not tested: there is no ffmpeg to make a film");
            return;
        }
        let mut player = Player::open(&path, 0.0, || {}).unwrap();
        wait(&player);
        assert_eq!((player.error(), player.size()), (None, [320, 240]));
        let begin = Instant::now();
        let frame = loop {
            if let Some(f) = player.frame() {
                break f;
            }
            assert!(begin.elapsed() < Duration::from_secs(20), "no frame came");
            std::thread::sleep(Duration::from_millis(5));
        };
        let p = &frame.rgba[(120 * 320 + 160) * 4..][..4];
        assert!(p[0] > 200 && p[1] < 60 && p[2] < 60, "{p:?}");
    }
}
