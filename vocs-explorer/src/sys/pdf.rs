//! PDF pages, drawn by Windows.

use super::com::Com;
use super::wic::{Pixels, decode_stream};
use super::{Wide, long};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{IRandomAccessStream, InMemoryRandomAccessStream};
use windows::Win32::System::Com::IStream;
use windows::Win32::System::WinRT::{
    CreateRandomAccessStreamOnFile, CreateStreamOverRandomAccessStream,
};
use windows::core::{GUID, Result};

/// The encoder for plain bitmaps. Packing pages as PNG only to unpack them takes far longer.
const BMP: GUID = GUID::from_u128(0x69be8bb4_d66d_47c8_865a_ed1589433782);

pub struct Page {
    pub index: usize,
    pub width: u32,
    pub pixels: Option<Pixels>,
}

/// An open document. It has a thread of its own, which ends when this is dropped.
pub struct Pdf {
    /// Width and height of every page.
    pub pages: Vec<[f32; 2]>,
    ask: Sender<(usize, u32)>,
    done: Receiver<Page>,
    /// Says nothing, but is cut off when the thread ends.
    ended: Receiver<()>,
}

impl Pdf {
    /// Waits a moment until the file is free, so that it can be moved or deleted. A page that takes
    /// for ever to draw is not waited for, as the window stands still meanwhile.
    pub fn close(self) {
        let Self { ask, done, ended, .. } = self;
        drop((ask, done));
        let _ = ended.recv_timeout(std::time::Duration::from_millis(300));
    }

    pub fn open(
        path: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> std::result::Result<Self, String> {
        let (tell, told) = channel();
        let (ask, asked) = channel();
        let (out, done) = channel();
        let path: PathBuf = path.into();
        let (alive, ended) = channel::<()>();
        std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || {
                let _alive = alive;
                let _com = Com::free();
                match open(&path) {
                    Ok((document, pages)) => {
                        let _ = tell.send(Ok(pages));
                        run(&document, &asked, &out, &wake);
                    }
                    Err(e) => {
                        const WRONG_PASSWORD: i32 = 0x8007_052Bu32 as i32;
                        let _ = tell.send(Err(match e.code().0 {
                            WRONG_PASSWORD => "This PDF is protected by a password.".into(),
                            _ => "This PDF is damaged.".to_owned(),
                        }));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let pages = told.recv().map_err(|_| "This PDF is damaged.")??;
        Ok(Self { pages, ask, done, ended })
    }

    /// Asks for a page that many pixels wide.
    pub fn ask(&self, index: usize, width: u32) {
        let _ = self.ask.send((index, width));
    }

    pub fn next(&self) -> Option<Page> {
        self.done.try_recv().ok()
    }
}

fn open(path: &Path) -> Result<(PdfDocument, Vec<[f32; 2]>)> {
    let name = Wide::new(long(path));
    let stream: IRandomAccessStream =
        unsafe { CreateRandomAccessStreamOnFile(name.as_pcwstr(), 0) }?;
    let document = PdfDocument::LoadFromStreamAsync(&stream)?.join()?;
    let mut pages = Vec::new();
    for i in 0..document.PageCount()? {
        let size = document.GetPage(i)?.Size()?;
        pages.push([size.Width.max(1.0), size.Height.max(1.0)]);
    }
    Ok((document, pages))
}

fn run(
    document: &PdfDocument,
    asked: &Receiver<(usize, u32)>,
    out: &Sender<Page>,
    wake: &dyn Fn(),
) {
    let mut waiting: Vec<(usize, u32)> = Vec::new();
    loop {
        if waiting.is_empty() {
            match asked.recv() {
                Ok(job) => waiting.push(job),
                Err(_) => return,
            }
        }
        loop {
            match asked.try_recv() {
                Ok(job) => waiting.push(job),
                Err(TryRecvError::Empty) => break,
                // Closed. What is still waiting would be drawn for nobody.
                Err(TryRecvError::Disconnected) => return,
            }
        }
        // The newest wish is what is on the screen now.
        let Some((index, width)) = waiting.pop() else { continue };
        waiting.retain(|(i, _)| *i != index);
        let pixels = draw(document, index as u32, width).ok();
        if out.send(Page { index, width, pixels }).is_err() {
            return;
        }
        wake();
    }
}

fn draw(document: &PdfDocument, index: u32, width: u32) -> Result<Pixels> {
    let page = document.GetPage(index)?;
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    options.SetBitmapEncoderId(BMP)?;
    let memory = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&memory, &options)?.join()?;
    let stream: IStream = unsafe { CreateStreamOverRandomAccessStream(&memory) }?;
    Ok(decode_stream(&stream, 16_384)?.pixels)
}

#[cfg(test)]
pub mod tests {
    use super::super::testing::Scratch;
    use super::*;
    use std::time::Duration;

    /// Two pages, the first with a black square in its lower left corner.
    pub fn sample() -> Vec<u8> {
        let content = "0 0 100 100 re f";
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
            "<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>".into(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 400]/Contents 4 0 R>>".into(),
            format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]>>".into(),
        ];
        let mut out = "%PDF-1.4\n".to_owned();
        let mut at = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            at.push(out.len());
            out += &format!("{} 0 obj{o}endobj\n", i + 1);
        }
        let start = out.len();
        out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for a in at {
            out += &format!("{a:010} 00000 n \n");
        }
        out += &format!(
            "trailer<</Size {}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF",
            objects.len() + 1
        );
        out.into_bytes()
    }

    #[test]
    fn draws_pages_at_any_width() {
        let s = Scratch::new("pdf");
        let (tell, told) = channel();
        let pdf = Pdf::open(&s.file("a.pdf", &sample()), move || {
            let _ = tell.send(());
        })
        .unwrap();
        assert_eq!(pdf.pages.len(), 2);
        assert!((pdf.pages[0][1] / pdf.pages[0][0] - 2.0).abs() < 0.01);
        pdf.ask(0, 400);
        told.recv_timeout(Duration::from_secs(20)).unwrap();
        let page = pdf.next().unwrap();
        let p = page.pixels.unwrap();
        assert_eq!((page.index, p.size), (0, [400, 800]));
        let at = |x: usize, y: usize| p.rgba[(y * 400 + x) * 4];
        assert_eq!((at(50, 750), at(350, 50)), (0, 255), "a black square on white paper");
        (0..500).for_each(|i| pdf.ask(i % 2, 3000 + i as u32));
        let begin = std::time::Instant::now();
        pdf.close();
        assert!(begin.elapsed() < Duration::from_millis(350), "waits for all that was asked for");
        // One page may still be on its way.
        std::thread::sleep(Duration::from_millis(400));
        std::fs::rename(s.path().join("a.pdf"), s.path().join("b.pdf")).expect("the file is free");
        assert!(Pdf::open(&s.file("bad.pdf", b"nope"), || {}).is_err());
    }
}
