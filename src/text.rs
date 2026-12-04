//! File I/O and encoding detection / conversion.
//!
//! Detection order mirrors the original (see FUN_140008074 in the Ghidra
//! output): UTF-8 BOM, UTF-16 LE BOM, UTF-16 BE BOM, IsTextUnicode, strict
//! UTF-8 validation, otherwise the ANSI code page.

use crate::ffi::*;
use core::ptr::{null, null_mut};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding { Ansi, Utf16Le, Utf16Be, Utf8, Utf8Bom }

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Ansi => "ANSI",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 with BOM",
        }
    }
}

pub enum LoadError { NotFound, AccessDenied, Other, TooLarge }

pub fn read_file(path: &[u16]) -> Result<Vec<u8>, LoadError> {
    unsafe {
        let h = CreateFileW(path.as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                            null_mut(), OPEN_EXISTING, FILE_FLAG_SEQUENTIAL_SCAN, 0);
        if h == INVALID_HANDLE_VALUE {
            return Err(match GetLastError() {
                ERROR_FILE_NOT_FOUND | 3 => LoadError::NotFound,
                ERROR_ACCESS_DENIED => LoadError::AccessDenied,
                _ => LoadError::Other,
            });
        }
        let mut size = 0i64;
        GetFileSizeEx(h, &mut size);
        // The edit control tops out around 2^31 chars; refuse anything larger.
        if size > 0x7FFF_FFFE {
            CloseHandle(h);
            return Err(LoadError::TooLarge);
        }
        let mut buf: Vec<u8> = Vec::with_capacity(size as usize);
        let mut total = 0usize;
        while total < size as usize {
            let want = ((size as usize - total).min(1 << 30)) as u32;
            let mut got = 0u32;
            if ReadFile(h, buf.as_mut_ptr().add(total), want, &mut got, null_mut()) == 0 {
                let e = GetLastError();
                CloseHandle(h);
                let _ = e; return Err(LoadError::Other);
            }
            if got == 0 { break; }
            total += got as usize;
        }
        buf.set_len(total);
        CloseHandle(h);
        Ok(buf)
    }
}

pub fn detect(b: &[u8]) -> Encoding {
    if b.len() >= 3 && b[0] == 0xEF && b[1] == 0xBB && b[2] == 0xBF { return Encoding::Utf8Bom; }
    if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE { return Encoding::Utf16Le; }
    if b.len() >= 2 && b[0] == 0xFE && b[1] == 0xFF { return Encoding::Utf16Be; }
    if b.is_empty() { return Encoding::Utf8; }
    // Cheap check first: valid UTF-8 (which includes pure ASCII) is by far the common case.
    let utf8_ok = core::str::from_utf8(b).is_ok();
    // IsTextUnicode only matters for BOM-less UTF-16, which always contains NUL bytes
    // for typical text; skip the call when there are none (keeps the fast path fast).
    if b.len() >= 2 && b.len() % 2 == 0 && memchr0(b) {
        let mut flags: i32 = -1;
        let r = unsafe { IsTextUnicode(b.as_ptr().cast(), b.len() as i32, &mut flags) };
        // Same rule as the original: a weak "statistics" hit (flag 2) on tiny files is ignored.
        if r != 0 && !(flags == 2 && b.len() < 100) { return Encoding::Utf16Le; }
    }
    if utf8_ok { Encoding::Utf8 } else { Encoding::Ansi }
}

fn memchr0(b: &[u8]) -> bool { b.iter().take(4096).any(|&c| c == 0) }

/// Decode to NUL-terminated UTF-16 ready for WM_SETTEXT.
pub fn decode(b: &[u8], enc: Encoding) -> Vec<u16> {
    match enc {
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let body = if b.len() >= 2 && ((b[0] == 0xFF && b[1] == 0xFE) || (b[0] == 0xFE && b[1] == 0xFF)) { &b[2..] } else { b };
            let mut v: Vec<u16> = Vec::with_capacity(body.len() / 2 + 1);
            if enc == Encoding::Utf16Le {
                v.extend(body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
            } else {
                v.extend(body.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])));
            }
            v.push(0);
            v
        }
        Encoding::Utf8 | Encoding::Utf8Bom | Encoding::Ansi => {
            let body = if enc == Encoding::Utf8Bom { &b[3..] } else { b };
            let cp = if enc == Encoding::Ansi { CP_ACP } else { CP_UTF8 };
            mb_to_wide(cp, body)
        }
    }
}

fn mb_to_wide(cp: u32, s: &[u8]) -> Vec<u16> {
    if s.is_empty() { return vec![0]; }
    unsafe {
        // Converting in one call is fastest, but the API takes i32 lengths;
        // anything we accept already fits (size is capped in read_file).
        let n = MultiByteToWideChar(cp, 0, s.as_ptr(), s.len() as i32, null_mut(), 0);
        let mut v: Vec<u16> = Vec::with_capacity(n as usize + 1);
        MultiByteToWideChar(cp, 0, s.as_ptr(), s.len() as i32, v.as_mut_ptr(), n);
        v.set_len(n as usize);
        v.push(0);
        v
    }
}

/// Encode text for saving. Returns `(bytes, lost_chars)`; `lost_chars` is set
/// when saving as ANSI would replace characters with '?'.
pub fn encode(text: &[u16], enc: Encoding) -> (Vec<u8>, bool) {
    unsafe {
        match enc {
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let mut out = Vec::with_capacity(text.len() * 2 + 2);
                let le = enc == Encoding::Utf16Le;
                out.extend_from_slice(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
                for &c in text { out.extend_from_slice(&if le { c.to_le_bytes() } else { c.to_be_bytes() }); }
                (out, false)
            }
            Encoding::Utf8 | Encoding::Utf8Bom | Encoding::Ansi => {
                let mut out = Vec::new();
                if enc == Encoding::Utf8Bom { out.extend_from_slice(&[0xEF, 0xBB, 0xBF]); }
                if text.is_empty() { return (out, false); }
                let cp = if enc == Encoding::Ansi { CP_ACP } else { CP_UTF8 };
                let mut used: BOOL = 0;
                let used_ptr = if enc == Encoding::Ansi { &mut used as *mut BOOL } else { null_mut() };
                let n = WideCharToMultiByte(cp, 0, text.as_ptr(), text.len() as i32, null_mut(), 0, null(), null_mut());
                let start = out.len();
                out.reserve(n as usize);
                WideCharToMultiByte(cp, 0, text.as_ptr(), text.len() as i32, out.as_mut_ptr().add(start), n, null(), used_ptr);
                out.set_len(start + n as usize);
                (out, used != 0)
            }
        }
    }
}

/// Write in place (OPEN_ALWAYS + truncate) so the file keeps its ACLs,
/// attributes, streams and hard links, as the original does.
pub fn write_file(path: &[u16], data: &[u8]) -> Result<(), u32> {
    unsafe {
        let h = CreateFileW(path.as_ptr(), GENERIC_WRITE, FILE_SHARE_READ, null_mut(), OPEN_ALWAYS, 0, 0);
        if h == INVALID_HANDLE_VALUE { return Err(GetLastError()); }
        let mut off = 0usize;
        while off < data.len() {
            let chunk = ((data.len() - off).min(1 << 30)) as u32;
            let mut w = 0u32;
            if WriteFile(h, data.as_ptr().add(off), chunk, &mut w, null_mut()) == 0 {
                let e = GetLastError();
                CloseHandle(h);
                return Err(e);
            }
            off += w as usize;
        }
        let ok = SetEndOfFile(h);
        let e = GetLastError();
        CloseHandle(h);
        if ok == 0 { Err(e) } else { Ok(()) }
    }
}
