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
pub enum LoadError { NotFound, AccessDenied, InUse, Other, TooLarge }

/// Largest file we will open, in bytes.
pub const MAX_FILE_SIZE: i64 = 0x7FFF_FFFE;

/// A file open for reading, which other programs may read, write and delete meanwhile.
pub struct File { h: HANDLE, pub size: i64 }

impl Drop for File {
    fn drop(&mut self) { unsafe { CloseHandle(self.h) }; }
}

impl File {
    /// `path` is NUL-terminated.
    pub fn open(path: &[u16]) -> Result<File, LoadError> { File::share(path, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE) }

    /// Open it so that other programs can only read it: they can't write,
    /// rename or delete it until this is dropped. `InUse` if one has it open
    /// for that already.
    pub fn lock(path: &[u16]) -> Result<File, LoadError> { File::share(path, FILE_SHARE_READ) }

    fn share(path: &[u16], share: u32) -> Result<File, LoadError> {
        let h = unsafe { CreateFileW(path.as_ptr(), GENERIC_READ, share, null_mut(), OPEN_EXISTING, FILE_FLAG_SEQUENTIAL_SCAN, 0) };
        if h == INVALID_HANDLE_VALUE {
            return Err(match unsafe { GetLastError() } {
                ERROR_FILE_NOT_FOUND | 3 => LoadError::NotFound,
                ERROR_ACCESS_DENIED => LoadError::AccessDenied,
                ERROR_SHARING_VIOLATION => LoadError::InUse,
                _ => LoadError::Other,
            });
        }
        let mut f = File { h, size: 0 };
        // Not a regular file (a device, say): don't show it as empty.
        if unsafe { GetFileSizeEx(h, &mut f.size) } == 0 || f.size < 0 { return Err(LoadError::Other); }
        Ok(f)
    }

    /// Its `Stamp` now. None if it can't be reached any more.
    pub fn stamp(&self) -> Option<Stamp> {
        let (mut w, mut size) = ([0u32; 2], 0);
        if unsafe { GetFileTime(self.h, null_mut(), null_mut(), &mut w) == 0 || GetFileSizeEx(self.h, &mut size) == 0 } { return None; }
        Some(((w[1] as u64) << 32 | w[0] as u64, size as u64))
    }

    /// One whose drive has been taken out.
    #[cfg(test)]
    pub fn unplugged() -> File { File { h: INVALID_HANDLE_VALUE, size: 0 } }

    /// Up to `n` bytes from byte `at`: fewer only at the end of the file.
    /// `TooLarge` if there isn't memory for them.
    pub fn read(&self, at: u64, n: usize) -> Result<Vec<u8>, LoadError> {
        let mut buf: Vec<u8> = Vec::new();
        if buf.try_reserve_exact(n).is_err() { return Err(LoadError::TooLarge); }
        let mut total = 0usize;
        while total < n {
            let want = (n - total).min(1 << 30) as u32;
            let mut got = 0u32;
            // An OVERLAPPED, whose third field is where to read.
            let mut ov = [0u64, 0, at + total as u64, 0];
            if unsafe { ReadFile(self.h, buf.as_mut_ptr().add(total), want, &mut got, ov.as_mut_ptr().cast()) } == 0
                && unsafe { GetLastError() } != ERROR_HANDLE_EOF { return Err(LoadError::Other); }
            if got == 0 { break; }
            total += got as usize;
        }
        unsafe { buf.set_len(total) };
        Ok(buf)
    }
}

/// `path`'s contents, refusing a file larger than `max` bytes as `TooLarge`.
pub fn read_file_max(path: &[u16], max: i64) -> Result<Vec<u8>, LoadError> {
    let f = File::open(path)?;
    if f.size > max { return Err(LoadError::TooLarge); }
    f.read(0, f.size as usize)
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
    let mut v = decode_part(&b[bom_len(b, enc)..], enc);
    v.push(0);
    v
}

/// The byte order mark a file in `enc` is saved with.
pub fn bom(enc: Encoding) -> &'static [u8] {
    match enc {
        Encoding::Utf16Le => &[0xFF, 0xFE],
        Encoding::Utf16Be => &[0xFE, 0xFF],
        Encoding::Utf8Bom => &[0xEF, 0xBB, 0xBF],
        Encoding::Utf8 | Encoding::Ansi => &[],
    }
}

/// The length of the byte order mark `b` starts with, if it is `enc`'s.
pub fn bom_len(b: &[u8], enc: Encoding) -> usize { if b.starts_with(bom(enc)) { bom(enc).len() } else { 0 } }

/// `decode` for bytes from anywhere in a file: no byte order mark is
/// removed and no NUL added (there is room for one).
pub fn decode_part(b: &[u8], enc: Encoding) -> Vec<u16> {
    let mut v = match enc {
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let mut v: Vec<u16> = Vec::with_capacity(b.len() / 2 + 1);
            if enc == Encoding::Utf16Le {
                v.extend(b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
            } else {
                v.extend(b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])));
            }
            v
        }
        Encoding::Utf8 | Encoding::Utf8Bom | Encoding::Ansi => mb_to_wide(if enc == Encoding::Ansi { acp() } else { CP_UTF8 }, b),
    };
    crate::logic::nul_to_space(&mut v);
    v
}

#[cfg(test)]
thread_local! {
    /// The ANSI code page a test has instead of Windows' own, unless 0.
    pub static ACP: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The ANSI code page.
fn acp() -> u32 {
    #[cfg(test)]
    if ACP.get() != 0 { return ACP.get(); }
    unsafe { GetACP() }
}

/// The ANSI code page is UTF-8 (a Windows setting).
pub fn acp_is_utf8() -> bool { acp() == CP_UTF8 }

/// `c` starts a two-byte character of the ANSI code page. Windows is asked
/// once: whoever calls this does so for each byte of a megabyte.
pub fn is_lead_byte(c: u8) -> bool {
    #[cfg(test)]
    if ACP.get() != 0 { return unsafe { IsDBCSLeadByteEx(ACP.get(), c) } != 0; }
    static LEAD: std::sync::OnceLock<[bool; 256]> = std::sync::OnceLock::new();
    LEAD.get_or_init(|| core::array::from_fn(|c| unsafe { IsDBCSLeadByteEx(acp(), c as u8) != 0 }))[c as usize]
}

/// Without the terminating NUL.
fn mb_to_wide(cp: u32, s: &[u8]) -> Vec<u16> {
    if s.is_empty() { return Vec::new(); }
    unsafe {
        // Converting in one call is fastest, but the API takes i32 lengths;
        // anything we accept already fits (size is capped by MAX_FILE_SIZE).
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
            out.extend_from_slice(bom(enc));
            for &c in text { out.extend_from_slice(&if le { c.to_le_bytes() } else { c.to_be_bytes() }); }
            Some((out, false))
        }
        Encoding::Utf8 | Encoding::Utf8Bom | Encoding::Ansi => {
            let mut out = bom(enc).to_vec();
            if text.is_empty() { return Some((out, false)); }
            let len = i32::try_from(text.len()).ok()?;
            // As in the original: without WC_NO_BEST_FIT_CHARS, Windows silently saves a
            // look-alike (Ł as L) and doesn't report it. UTF-8, which can also be the
            // ANSI code page, accepts neither that flag nor the report.
            let cp = if enc == Encoding::Ansi { acp() } else { CP_UTF8 };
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

/// `path` (full, not NUL-terminated) with its 8.3 short names expanded, so
/// `C:\PROGRA~1\a.txt` and `C:\Program Files\a.txt` are one file to `find_doc`.
/// A file that isn't there yet gets its folder expanded. Unchanged if neither
/// can be looked up. Touches the disk: call it only for a path about to be
/// read or written anyway (an offline share would block it).
pub fn long_path(path: Vec<u16>) -> Vec<u16> {
    // Generated short names always hold a `~`. Other paths are left as typed:
    // the lookup would also give every component its case on disk.
    if !path.contains(&(b'~' as u16)) { return path; }
    fn long(p: &[u16]) -> Option<Vec<u16>> {
        let mut z = p.to_vec();
        z.push(0);
        let mut buf = vec![0u16; 260];
        loop {
            let n = unsafe { GetLongPathNameW(z.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
            if n == 0 { return None; }
            // Too small: n is the size needed, NUL included.
            if n < buf.len() { buf.truncate(n); return Some(buf); }
            buf.resize(n, 0);
        }
    }
    if let Some(l) = long(&path) { return l; }
    let Some(i) = path.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) else { return path };
    // The folder with its separator, so a drive root stays `C:\`, not `C:`.
    let Some(mut l) = long(&path[..=i]) else { return path };
    if !matches!(l.last(), Some(&c) if c == b'\\' as u16 || c == b'/' as u16) { l.push(b'\\' as u16); }
    l.extend_from_slice(&path[i + 1..]);
    l
}
