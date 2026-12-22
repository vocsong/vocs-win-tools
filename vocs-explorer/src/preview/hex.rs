//! The bytes of a file of any size. Only what is on the screen is read.

use crate::sys::long;
use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;
use std::path::Path;

pub const WIDTH: usize = 16;
const PAGE: usize = 16 << 10;

pub struct Hex {
    file: File,
    pub size: u64,
    page: Vec<u8>,
    at: u64,
}

impl Hex {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(long(path))?;
        let size = file.metadata()?.len();
        Ok(Self { file, size, page: Vec::new(), at: u64::MAX })
    }

    pub fn rows(&self, width: usize) -> usize {
        self.size.div_ceil(width as u64) as usize
    }

    /// `width` must divide 16, so that no row lies on two pages.
    pub fn row(&mut self, i: usize, width: usize) -> &[u8] {
        let from = i as u64 * width as u64;
        let page = from / PAGE as u64 * PAGE as u64;
        if page != self.at {
            self.page.resize(PAGE, 0);
            let mut n = 0;
            while n < PAGE {
                match self.file.seek_read(&mut self.page[n..], page + n as u64) {
                    Ok(0) | Err(_) => break,
                    Ok(more) => n += more,
                }
            }
            self.page.truncate(n);
            self.at = page;
        }
        let start = ((from - page) as usize).min(self.page.len());
        &self.page[start..(start + width).min(self.page.len())]
    }
}

/// `0000 48 65 …` and the letters.
pub fn line(bytes: &[u8]) -> (String, String) {
    let mut hex = String::with_capacity(WIDTH * 3 + 1);
    for (i, b) in bytes.iter().enumerate() {
        if i == WIDTH / 2 {
            hex.push(' ');
        }
        hex.push_str(&format!("{b:02x} "));
    }
    let letters =
        bytes.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '·' }).collect();
    (hex, letters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;

    #[test]
    fn any_row_can_be_read() {
        let s = Scratch::new("hex");
        let bytes: Vec<u8> = (0..PAGE * 2 + 5).map(|i| (i / 16) as u8).collect();
        let mut hex = Hex::open(&s.file("a.bin", &bytes)).unwrap();
        assert_eq!(hex.rows(16), PAGE * 2 / 16 + 1);
        assert_eq!(hex.row(hex.rows(16) - 1, 16).len(), 5);
        assert_eq!(hex.row(3, 16), [3; 16]);
        assert_eq!((hex.rows(8), hex.row(7, 8)), (PAGE / 4 + 1, &[3; 8][..]));
        assert!(hex.row(1_000_000, 16).is_empty());
        assert_eq!(line(b"Hi\0"), ("48 69 00 ".into(), "Hi·".into()));
    }
}
