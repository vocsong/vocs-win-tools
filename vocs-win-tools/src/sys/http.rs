//! Downloads with what Windows brings along, so its proxy and certificates are used.

use super::Wide;
use std::ffi::c_void;
use std::mem::size_of;
use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_FLAG_NUMBER64,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts,
};
use windows::core::{PCWSTR, w};

struct Net(*mut c_void);

impl Net {
    fn new(handle: *mut c_void) -> Result<Self, String> {
        if handle.is_null() { Err(offline()) } else { Ok(Self(handle)) }
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn offline() -> String {
    "GitHub cannot be reached. Is there a connection?".into()
}

#[derive(Debug, PartialEq)]
struct Address<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

/// Without encryption only from this PC, which is for trying things out.
fn take_apart(url: &str) -> Option<Address<'_>> {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, url.strip_prefix("http://")?),
    };
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (host, if secure { 443 } else { 80 }),
    };
    let allowed = !host.is_empty() && (secure || host == "127.0.0.1");
    allowed.then_some(Address { secure, host, port, path })
}

/// The whole file. `progress` is told how much is there.
pub fn get(url: &str, most: u64, progress: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
    let a = take_apart(url).ok_or("That is no address to download from")?;
    let (host, path) = (Wide::new(a.host), Wide::new(a.path));
    unsafe {
        let none = PCWSTR::null();
        let agent = w!("vocs-win-tools");
        let session =
            Net::new(WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, none, none, 0))?;
        let _ = WinHttpSetTimeouts(session.0, 10_000, 15_000, 30_000, 30_000);
        let connection = Net::new(WinHttpConnect(session.0, host.as_pcwstr(), a.port, 0))?;
        let how = if a.secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Net::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            path.as_pcwstr(),
            none,
            none,
            std::ptr::null(),
            how,
        ))?;
        // The list of tools changes, and must not come from a cache on the way.
        let fresh: Vec<u16> = "Cache-Control: no-cache\r\n".encode_utf16().collect();
        WinHttpSendRequest(request.0, Some(&fresh), None, 0, 0, 0).map_err(|_| offline())?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|_| offline())?;
        match number(&request, WINHTTP_QUERY_STATUS_CODE) {
            Some(200) => {}
            Some(404) => return Err("Nothing has been published there yet".into()),
            Some(code) => return Err(format!("GitHub answered with error {code}")),
            None => return Err(offline()),
        }
        let expected = number(&request, WINHTTP_QUERY_CONTENT_LENGTH);
        let too_large = || "The download is larger than it should be".to_owned();
        if expected.is_some_and(|size| size > most) {
            return Err(too_large());
        }
        let mut out = Vec::with_capacity(expected.unwrap_or(0) as usize);
        let mut part = vec![0u8; 128 * 1024];
        loop {
            let mut got = 0;
            WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut got)
                .map_err(|_| "The connection broke off".to_owned())?;
            if got == 0 {
                break;
            }
            out.extend(&part[..got as usize]);
            if out.len() as u64 > most {
                return Err(too_large());
            }
            progress(out.len() as u64);
        }
        if expected.is_some_and(|size| size != out.len() as u64) {
            return Err("The connection broke off".into());
        }
        Ok(out)
    }
}

unsafe fn number(request: &Net, what: u32) -> Option<u64> {
    let large = what == WINHTTP_QUERY_CONTENT_LENGTH;
    let how = if large { WINHTTP_QUERY_FLAG_NUMBER64 } else { WINHTTP_QUERY_FLAG_NUMBER };
    let mut value = 0u64;
    let mut size = if large { size_of::<u64>() } else { size_of::<u32>() } as u32;
    unsafe {
        let to = Some((&raw mut value).cast());
        let index = std::ptr::null_mut();
        WinHttpQueryHeaders(request.0, what | how, PCWSTR::null(), to, &mut size, index).ok()?;
    }
    Some(value)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Serves these from this PC for as long as the test runs. Returns the address.
    pub fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let path = first.split(' ').nth(1).unwrap().trim_start_matches('/').to_owned();
                let found = files.iter().find(|(name, _)| *name == path);
                let (status, body) = match found {
                    Some((_, body)) => ("200 OK", body.as_slice()),
                    None => ("404 Not Found", &b""[..]),
                };
                let length = if path == "short" { body.len() + 9 } else { body.len() };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(body);
            }
        });
        at
    }

    #[test]
    fn whole_files_arrive_and_everything_else_is_an_error() {
        let large: Vec<u8> = (0..700_000u32).map(|i| i as u8).collect();
        let at = serve(vec![("large", large.clone()), ("short", b"half".to_vec())]);
        let mut seen = Vec::new();
        let got = get(&format!("{at}/large"), 1 << 20, &mut |n| seen.push(n)).unwrap();
        assert_eq!(got, large);
        assert!(seen.is_sorted() && seen.last() == Some(&700_000));
        let fails = |name: &str, most| get(&format!("{at}/{name}"), most, &mut |_| {}).unwrap_err();
        assert!(fails("large", 1000).contains("larger"));
        assert!(fails("nothing", 1000).contains("published"));
        assert!(fails("short", 1000).contains("broke off"));
        assert!(get("http://127.0.0.1:1/x", 10, &mut |_| {}).is_err());
    }

    #[test]
    fn only_encrypted_addresses_except_here() {
        let a = take_apart("https://github.com/a/b?c").unwrap();
        assert_eq!((a.secure, a.host, a.port, a.path), (true, "github.com", 443, "/a/b?c"));
        assert_eq!(take_apart("http://127.0.0.1:81/x").unwrap().port, 81);
        for url in ["http://github.com/a", "ftp://a/b", "https:///x", "https://a", "x"] {
            assert_eq!(take_apart(url), None, "{url}");
        }
    }
}
