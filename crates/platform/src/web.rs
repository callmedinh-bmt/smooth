//! Fetching documents, and new versions of the program.
use std::ffi::c_void;
use windows::core::*;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);
impl Handle {
    fn new(p: *mut c_void) -> Result<Handle> {
        if p.is_null() {
            Err(Error::from_thread())
        } else {
            Ok(Handle(p))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

const LIMIT: usize = 8 << 20;

pub fn get(url: &str) -> Result<String> {
    fetch(url, LIMIT, |_| {}).map(|b| String::from_utf8_lossy(&b).into_owned())
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speed {
    pub ping_ms: f64,
    pub down_mbps: f64,
    pub up_mbps: f64,
}
const PING_REQUESTS: usize = 5;
const SPEED_TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(8);
const SPEED_DOWN_LIMIT: usize = 100_000_000;
// Cloudflare's /__down rejects 100 MB in one request with HTTP 403; 25 MB chunks match its own client.
const SPEED_DOWN_CHUNK: usize = 25_000_000;
const SPEED_UP_LIMIT: usize = 25_000_000;
const SPEED_UP_CHUNK: usize = 2_000_000;

/// Measures the connection against speed.cloudflare.com. Takes some seconds and real traffic.
pub fn speed_test() -> Result<Speed> {
    use std::time::Instant;
    unsafe {
        let agent = HSTRING::from(concat!("Smooth/", env!("CARGO_PKG_VERSION")));
        let s = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(s.0, 5000, 5000, 8000, 10000)?;
        let c = Handle::new(WinHttpConnect(s.0, w!("speed.cloudflare.com"), INTERNET_DEFAULT_HTTPS_PORT, 0))?;

        let check_status = |req: *mut c_void| -> Result<()> {
            let (mut code, mut n) = (0u32, 4u32);
            WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut())?;
            if code != 200 {
                return Err(Error::new(status(code), format!("HTTP {code}")));
            }
            Ok(())
        };

        // Ping: shortest round-trip among a few zero-byte requests.
        let mut ping_ms = f64::INFINITY;
        for _ in 0..PING_REQUESTS {
            let start = Instant::now();
            let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), w!("/__down?bytes=0"), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
            WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
            check_status(r.0)?;
            let mut drain = [0u8; 1024];
            loop {
                let mut n = 0u32;
                WinHttpReadData(r.0, drain.as_mut_ptr() as _, drain.len() as u32, &mut n)?;
                if n == 0 {
                    break;
                }
            }
            ping_ms = ping_ms.min(start.elapsed().as_secs_f64() * 1000.0);
        }

        // Download: sequential 25 MB chunks up to 100 MB or ~8 seconds.
        let mut down_start: Option<Instant> = None;
        let mut down_bytes = 0u64;
        let mut buf = vec![0u8; 65536];
        while (down_bytes as usize) < SPEED_DOWN_LIMIT && down_start.is_none_or(|t| t.elapsed() < SPEED_TIME_LIMIT) {
            let remaining = SPEED_DOWN_LIMIT - down_bytes as usize;
            let chunk = remaining.min(SPEED_DOWN_CHUNK);
            let down_path = HSTRING::from(format!("/__down?bytes={chunk}"));
            let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), &down_path, None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
            WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
            check_status(r.0)?;
            let started = *down_start.get_or_insert_with(Instant::now);
            let before = down_bytes;
            loop {
                let mut n = 0u32;
                WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n)?;
                if n == 0 {
                    break;
                }
                down_bytes += n as u64;
                if down_bytes >= SPEED_DOWN_LIMIT as u64 || started.elapsed() >= SPEED_TIME_LIMIT {
                    break;
                }
            }
            if down_bytes == before {
                break;
            }
        }
        let down_secs = down_start.map_or(0.0, |t| t.elapsed().as_secs_f64());
        let down_mbps = smooth_core::hw::mbps(down_bytes, down_secs);

        // Upload: sequential chunks so stopping at ~8s still completes every HTTP request cleanly.
        let payload = vec![0u8; 65536];
        let up_start = Instant::now();
        let mut up_bytes = 0u64;
        while (up_bytes as usize) < SPEED_UP_LIMIT && up_start.elapsed() < SPEED_TIME_LIMIT {
            let remaining = SPEED_UP_LIMIT - up_bytes as usize;
            let chunk = remaining.min(SPEED_UP_CHUNK);
            let r = Handle::new(WinHttpOpenRequest(c.0, w!("POST"), w!("/__up"), None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
            WinHttpSendRequest(r.0, None, None, 0, chunk as u32, 0)?;
            let mut left = chunk;
            while left > 0 {
                let n = left.min(payload.len());
                let mut written = 0u32;
                WinHttpWriteData(r.0, Some(payload.as_ptr() as _), n as u32, &mut written)?;
                if written == 0 {
                    return Err(Error::new(windows::Win32::Foundation::E_FAIL, "upload write stalled"));
                }
                left -= written as usize;
                up_bytes += written as u64;
            }
            WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
            check_status(r.0)?;
            let mut drain = [0u8; 1024];
            loop {
                let mut n = 0u32;
                WinHttpReadData(r.0, drain.as_mut_ptr() as _, drain.len() as u32, &mut n)?;
                if n == 0 {
                    break;
                }
            }
        }
        let up_mbps = smooth_core::hw::mbps(up_bytes, up_start.elapsed().as_secs_f64());

        Ok(Speed { ping_ms, down_mbps, up_mbps })
    }
}
/// The server has answered that there is no such thing.
pub fn missing(e: &Error) -> bool {
    e.code() == status(404)
}
fn status(code: u32) -> HRESULT {
    HRESULT(0x8019_0000u32 as i32 | code as i32)
}

/// Not more than about `limit` bytes. `so_far` hears how many there are.
pub fn fetch(url: &str, limit: usize, so_far: impl FnMut(usize)) -> Result<Vec<u8>> {
    request(url, "", limit, so_far)
}

/// Like [`get`], with header lines of our own. Redirects are not followed: what is in them is for this host only.
pub fn get_with(url: &str, headers: &str) -> Result<String> {
    request(url, headers, LIMIT, |_| {}).map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn request(url: &str, headers: &str, limit: usize, mut so_far: impl FnMut(usize)) -> Result<Vec<u8>> {
    unsafe {
        let wide: Vec<u16> = url.encode_utf16().collect();
        // A length of 0 tells WinHTTP to look for a terminating NUL, which wide does not have.
        if wide.is_empty() {
            return Err(E_INVALIDARG.into());
        }
        let mut u = URL_COMPONENTS { dwStructSize: size_of::<URL_COMPONENTS>() as u32, dwHostNameLength: u32::MAX, dwUrlPathLength: u32::MAX, ..Default::default() };
        WinHttpCrackUrl(&wide, 0, &mut u)?;
        // Nothing the shell fetches has a reason to travel unencrypted.
        if u.nScheme != WINHTTP_INTERNET_SCHEME_HTTPS {
            return Err(E_INVALIDARG.into());
        }
        let host = HSTRING::from_wide(std::slice::from_raw_parts(u.lpszHostName.0, u.dwHostNameLength as usize));
        // SAFETY: the host pointer lies inside wide, which outlives this block.
        let after = u.lpszHostName.0.offset_from(wide.as_ptr()) as usize + u.dwHostNameLength as usize;
        let path = HSTRING::from_wide(&request_path(&wide[after..]));
        let agent = HSTRING::from(concat!("Smooth/", env!("CARGO_PKG_VERSION")));
        let s = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(s.0, 5000, 5000, 5000, 10000)?;
        // No compression: with it, reading fails on some machines, and the documents are small.
        let c = Handle::new(WinHttpConnect(s.0, &host, u.nPort, 0))?;
        let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), &path, None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        let lines: Vec<u16> = headers.encode_utf16().collect();
        if !lines.is_empty() {
            WinHttpSetOption(Some(r.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()))?;
        }
        WinHttpSendRequest(r.0, (!lines.is_empty()).then_some(&lines[..]), None, 0, 0, 0)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut())?;
        if code != 200 {
            return Err(Error::new(status(code), format!("HTTP {code}")));
        }
        let mut out = vec![];
        let mut b = [0u8; 16384];
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, b.as_mut_ptr() as _, b.len() as u32, &mut n)?;
            if n == 0 || out.len() > limit {
                break;
            }
            out.extend_from_slice(&b[..n as usize]);
            so_far(out.len());
        }
        Ok(out)
    }
}

/// What follows the host in a URL, as the path of a request: `:port` is dropped, a missing path
/// becomes `/` (also before a query), and the `#fragment` is never sent.
fn request_path(rest: &[u16]) -> Vec<u16> {
    let rest = rest.strip_prefix(&[b':' as u16]).map_or(rest, |r| {
        let n = r.iter().take_while(|c| (b'0' as u16..=b'9' as u16).contains(c)).count();
        &r[n..]
    });
    let rest = &rest[..rest.iter().position(|c| *c == b'#' as u16).unwrap_or(rest.len())];
    let mut out = vec![];
    if rest.first() != Some(&(b'/' as u16)) {
        out.push(b'/' as u16);
    }
    out.extend_from_slice(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path(s: &str) -> String {
        String::from_utf16(&request_path(&s.encode_utf16().collect::<Vec<_>>())).unwrap()
    }
    #[test]
    fn a_missing_path_is_the_root() {
        assert_eq!(path(""), "/");
        assert_eq!(path("?ics=1"), "/?ics=1");
        assert_eq!(path(":8443"), "/");
        assert_eq!(path(":8443?x=1#f"), "/?x=1");
    }
    #[test]
    fn paths_stay_and_fragments_go() {
        assert_eq!(path("/a/b?x=1#frag"), "/a/b?x=1");
        assert_eq!(path(":443/cal.ics#top"), "/cal.ics");
    }
    #[test]
    fn only_https_is_fetched() {
        assert!(fetch("http://example.com/a", 10, |_| {}).is_err());
        assert!(fetch("", 10, |_| {}).is_err());
    }
    #[test]
    #[ignore]
    fn run_speed_test() {
        let start = std::time::Instant::now();
        let res = speed_test();
        let elapsed = start.elapsed();
        println!("speed_test ({:.2}s): {:?}", elapsed.as_secs_f64(), res);
        let s = res.expect("speed_test should succeed");
        assert!(s.ping_ms.is_finite() && s.ping_ms > 0.0);
        assert!(s.down_mbps.is_finite() && s.down_mbps > 0.0);
        assert!(s.up_mbps.is_finite() && s.up_mbps > 0.0);
    }
}
