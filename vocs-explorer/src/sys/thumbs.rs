//! Small pictures of files, from the same store that Explorer uses.

use super::Wide;
use super::com::Com;
use super::wic::Pixels;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY,
    SIIGBF_INCACHEONLY, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Want {
    /// The contents if possible, else the icon.
    Any,
    /// Only what is there already. Files in the cloud would have to be downloaded otherwise.
    Known,
    Contents,
    Icon,
}

/// Needs COM on this thread.
pub fn load(path: &Path, size: u32, want: Want) -> Option<Pixels> {
    let flags: SIIGBF = match want {
        Want::Any => SIIGBF_RESIZETOFIT,
        Want::Known => SIIGBF_INCACHEONLY,
        Want::Contents => SIIGBF_THUMBNAILONLY,
        Want::Icon => SIIGBF_ICONONLY,
    };
    let name = Wide::new(path);
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(name.as_pcwstr(), None).ok()?;
        let size = SIZE { cx: size as i32, cy: size as i32 };
        let bitmap = factory.GetImage(size, flags).ok()?;
        let pixels = read(bitmap);
        let _ = DeleteObject(bitmap.into());
        pixels
    }
}

unsafe fn read(bitmap: HBITMAP) -> Option<Pixels> {
    let mut shape = BITMAP::default();
    unsafe {
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut shape).cast()));
    }
    let (w, h) = (shape.bmWidth, shape.bmHeight);
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // From top to bottom.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let lines = unsafe {
        let screen = GetDC(None);
        let to = Some(rgba.as_mut_ptr().cast());
        let lines = GetDIBits(screen, bitmap, 0, h as u32, to, &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        lines
    };
    if lines == 0 {
        return None;
    }
    // Pictures without transparency come with an alpha of zero everywhere.
    let solid = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        if solid {
            p[3] = 255;
        } else {
            // Some are not multiplied, which would look far too bright.
            let a = p[3];
            p[..3].iter_mut().for_each(|c| *c = (*c).min(a));
        }
    }
    Some(Pixels { size: [w as usize, h as usize], rgba })
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Job {
    pub path: PathBuf,
    pub modified: i64,
    pub size: u32,
    pub want: Want,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    closed: bool,
}

/// Loads in the background. What was asked for last comes first, as that is what is on the screen.
pub struct Thumbs {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    done: Receiver<(Job, Option<Pixels>)>,
}

/// Jobs beyond this are for rows that were scrolled past long ago.
const MOST: usize = 400;

impl Thumbs {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let queue: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        let (out, done) = channel();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 3).clamp(2, 8);
        for _ in 0..threads {
            let (queue, out, wake) = (queue.clone(), out.clone(), wake.clone());
            let _ = std::thread::Builder::new()
                .name("thumbs".into())
                .spawn(move || work(&queue, &out, &*wake));
        }
        Self { queue, done }
    }

    pub fn ask(&self, job: Job) {
        let mut q = self.queue.0.lock().unwrap();
        q.jobs.push(job);
        if q.jobs.len() > MOST {
            let dropped = q.jobs.remove(0);
            drop(q);
            // Not loaded, so that it is asked for again when it comes back into view.
            drop(dropped);
        }
        self.queue.1.notify_one();
    }

    /// Forgets what is not needed after going somewhere else.
    pub fn forget(&self) {
        self.queue.0.lock().unwrap().jobs.clear();
    }

    pub fn is_waiting(&self, job: &Job) -> bool {
        self.queue.0.lock().unwrap().jobs.contains(job)
    }

    pub fn next(&self) -> Option<(Job, Option<Pixels>)> {
        self.done.try_recv().ok()
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.queue.0.lock().unwrap().closed = true;
        self.queue.1.notify_all();
    }
}

fn work(
    queue: &(Mutex<Queue>, Condvar),
    out: &Sender<(Job, Option<Pixels>)>,
    wake: &(dyn Fn() + Send + Sync),
) {
    let _com = Com::shell();
    loop {
        let job = {
            let mut q = queue.0.lock().unwrap();
            loop {
                if q.closed {
                    return;
                }
                if let Some(job) = q.jobs.pop() {
                    break job;
                }
                q = queue.1.wait(q).unwrap();
            }
        };
        let pixels = load(&job.path, job.size, job.want);
        if out.send((job, pixels)).is_err() {
            return;
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Scratch;
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn shows_contents_and_icons() {
        let s = Scratch::new("thumbs");
        let picture = s.path().join("a.png");
        image::RgbImage::from_pixel(600, 300, image::Rgb([200, 30, 40])).save(&picture).unwrap();
        let thumbs = Thumbs::new(Arc::new(|| {}));
        let job = |path: &Path, want| Job { path: path.into(), modified: 0, size: 128, want };
        thumbs.ask(job(&picture, Want::Any));
        thumbs.ask(job(Path::new(r"C:\Windows\explorer.exe"), Want::Icon));
        let begin = Instant::now();
        let mut done = Vec::new();
        while done.len() < 2 && begin.elapsed() < Duration::from_secs(20) {
            done.extend(thumbs.next());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(done.len(), 2);
        for (job, pixels) in done {
            let p = pixels.expect("a picture");
            if job.want == Want::Any {
                assert_eq!(p.size, [128, 64]);
                let middle = &p.rgba[(32 * 128 + 64) * 4..][..4];
                assert!(middle[0] > 180 && middle[1] < 60 && middle[3] == 255, "{middle:?}");
            } else {
                assert!(p.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 0), "no transparency");
            }
        }
    }
}
