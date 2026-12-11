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

#[derive(Debug, PartialEq, Eq)]
pub enum LoadError { NotFound, AccessDenied, Other, TooLarge }

/// Largest file we will open, in bytes.
pub const MAX_FILE_SIZE: i64 = 0x7FFF_FFFE;

pub fn read_file(path: &[u16]) -> Result<Vec<u8>, LoadError> { read_file_max(path, MAX_FILE_SIZE) }

/// `read_file`, refusing a file larger than `max` bytes as `TooLarge`.
pub fn read_file_max(path: &[u16], max: i64) -> Result<Vec<u8>, LoadError> {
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
        if GetFileSizeEx(h, &mut size) == 0 || size < 0 {
            // Not a regular file (a device, say): don't show it as empty.
            CloseHandle(h);
            return Err(LoadError::Other);
        }
        // The edit control tops out around 2^31 chars; refuse anything larger,
        // or anything there isn't memory for.
        let mut buf: Vec<u8> = Vec::new();
        if size > max || buf.try_reserve_exact(size as usize).is_err() {
            CloseHandle(h);
            return Err(LoadError::TooLarge);
        }
        let mut total = 0usize;
        while total < size as usize {
            let want = ((size as usize - total).min(1 << 30)) as u32;
            let mut got = 0u32;
            if ReadFile(h, buf.as_mut_ptr().add(total), want, &mut got, null_mut()) == 0 {
                CloseHandle(h);
                return Err(LoadError::Other);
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
    // IsTextUnicode only matters for BOM-less UTF-16, which always contains NUL bytes
    // for typical text; skip the call when there are none (keeps the fast path fast).
    if b.len() >= 2 && b.len() % 2 == 0 && memchr0(b) {
        let mut flags: i32 = -1;
        let r = unsafe { IsTextUnicode(b.as_ptr().cast(), b.len() as i32, &mut flags) };
        // Same rule as the original: a weak "statistics" hit (flag 2) on tiny files is ignored.
        if r != 0 && !(flags == 2 && b.len() < 100) { return Encoding::Utf16Le; }
    }
    if core::str::from_utf8(b).is_ok() { Encoding::Utf8 } else { Encoding::Ansi }
}

fn memchr0(b: &[u8]) -> bool { b.iter().take(4096).any(|&c| c == 0) }

/// Decode to NUL-terminated UTF-16 ready for WM_SETTEXT. A BOM is removed
/// only if it matches `enc`. NUL characters inside the text become spaces,
/// as in the original; otherwise the edit control would stop at the first
/// one and saving would truncate the file.
pub fn decode(b: &[u8], enc: Encoding) -> Vec<u16> {
    let mut v = match enc {
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let le = enc == Encoding::Utf16Le;
            let bom: &[u8] = if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] };
            let body = b.strip_prefix(bom).unwrap_or(b);
            let mut v: Vec<u16> = Vec::with_capacity(body.len() / 2 + 1);
            if le {
                v.extend(body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
            } else {
                v.extend(body.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])));
            }
            v
        }
        Encoding::Utf8 | Encoding::Utf8Bom | Encoding::Ansi => {
            let body = if enc == Encoding::Utf8Bom { b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b) } else { b };
            let cp = if enc == Encoding::Ansi { CP_ACP } else { CP_UTF8 };
            mb_to_wide(cp, body)
        }
    };
    crate::logic::nul_to_space(&mut v);
    v.push(0);
    v
}

/// Without the terminating NUL.
fn mb_to_wide(cp: u32, s: &[u8]) -> Vec<u16> {
    if s.is_empty() { return Vec::new(); }
    unsafe {
        // Converting in one call is fastest, but the API takes i32 lengths;
        // anything we accept already fits (size is capped in read_file).
        let len = s.len().min(i32::MAX as usize) as i32;
        let n = MultiByteToWideChar(cp, 0, s.as_ptr(), len, null_mut(), 0).max(0);
        let mut v: Vec<u16> = Vec::with_capacity(n as usize + 1);
        let got = MultiByteToWideChar(cp, 0, s.as_ptr(), len, v.as_mut_ptr(), n).max(0);
        v.set_len(got.min(n) as usize);
        v
    }
}

/// Encode text for saving. Returns `(bytes, lost_chars)`; `lost_chars` is set
/// when saving as ANSI would replace characters with '?'. `None` means the
/// conversion failed, or there wasn't memory for it, so the caller must not
/// write an empty or partial file.
pub fn encode(text: &[u16], enc: Encoding) -> Option<(Vec<u8>, bool)> {
    match enc {
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let mut out = Vec::new();
            out.try_reserve_exact(text.len().checked_mul(2)?.checked_add(2)?).ok()?;
            let le = enc == Encoding::Utf16Le;
            out.extend_from_slice(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
            for &c in text { out.extend_from_slice(&if le { c.to_le_bytes() } else { c.to_be_bytes() }); }
            Some((out, false))
        }
        Encoding::Utf8 | Encoding::Utf8Bom | Encoding::Ansi => {
            let mut out = Vec::new();
            if enc == Encoding::Utf8Bom { out.extend_from_slice(&[0xEF, 0xBB, 0xBF]); }
            if text.is_empty() { return Some((out, false)); }
            let len = i32::try_from(text.len()).ok()?;
            // As in the original: without WC_NO_BEST_FIT_CHARS, Windows silently saves a
            // look-alike (Ł as L) and doesn't report it. UTF-8, which can also be the
            // ANSI code page, accepts neither that flag nor the report.
            let cp = if enc == Encoding::Ansi { unsafe { GetACP() } } else { CP_UTF8 };
            let lossy = cp != CP_UTF8;
            let flags = if lossy { WC_NO_BEST_FIT_CHARS } else { 0 };
            let mut used: BOOL = 0;
            let used_ptr: *mut BOOL = if lossy { &mut used } else { null_mut() };
            unsafe {
                let n = WideCharToMultiByte(cp, flags, text.as_ptr(), len, null_mut(), 0, null(), null_mut());
                if n <= 0 { return None; }
                let start = out.len();
                out.try_reserve_exact(n as usize).ok()?;
                let got = WideCharToMultiByte(cp, flags, text.as_ptr(), len, out.as_mut_ptr().add(start), n, null(), used_ptr);
                if got != n { return None; }
                out.set_len(start + n as usize);
            }
            Some((out, used != 0))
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
            if WriteFile(h, data.as_ptr().add(off), chunk, &mut w, null_mut()) == 0 || w == 0 {
                let e = GetLastError();
                CloseHandle(h);
                return Err(if e == 0 { 29 /* ERROR_WRITE_FAULT */ } else { e });
            }
            off += w as usize;
        }
        let ok = SetEndOfFile(h);
        let e = GetLastError();
        CloseHandle(h);
        if ok == 0 { Err(e) } else { Ok(()) }
    }
}

/// A file's (last-write time, size), to notice another program changing it.
pub type Stamp = (u64, u64);

/// The file's `Stamp` (`path` NUL-terminated). `None` if it can't be read
/// (missing, say). Opens no handle, so it never gets in a writer's way.
pub fn stamp(path: &[u16]) -> Option<Stamp> {
    let mut d = WIN32_FILE_ATTRIBUTE_DATA::default();
    // 0: GetFileExInfoStandard.
    if unsafe { GetFileAttributesExW(path.as_ptr(), 0, &mut d) } == 0 { return None; }
    let w = d.ftLastWriteTime;
    Some(((w[1] as u64) << 32 | w[0] as u64, (d.nFileSizeHigh as u64) << 32 | d.nFileSizeLow as u64))
}
