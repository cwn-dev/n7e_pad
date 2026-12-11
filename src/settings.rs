//! Persisted preferences, in the plain-text file `~\.n7e_pad\config`.
//!
//! The format is the simplest a person can read and edit: one `name=value`
//! per line, written as UTF-8. Blank lines, lines starting with `#` or `;`,
//! lines without `=`, unknown names and values that don't parse are all
//! ignored, and the last line naming a setting wins. Names are matched with
//! ASCII case ignored, and spaces around the name and the value are trimmed.
//!
//! Saving rewrites only the lines of settings that changed while this window
//! was open (and adds the ones missing), keeping every other line as it is:
//! comments, unknown names, and a setting someone else changed meanwhile (a
//! person editing the file, or another window closing first).

use crate::ffi::*;
use core::ptr::null_mut;

#[derive(Clone)]
pub struct Settings {
    pub face: [u16; 32],
    pub point10: i32,
    pub weight: i32,
    pub italic: u8,
    pub charset: u8,
    pub pitch: u8,
    pub wrap: bool,
    pub status_bar: bool,
    pub x: i32, pub y: i32, pub w: i32, pub h: i32,
    pub maximized: bool,
    /// Find options: search up, wrap around, match case.
    pub reverse: bool,
    pub wrap_around: bool,
    pub match_case: bool,
    /// Set once Find or Replace has been used. As in the original, the find
    /// options are only saved then.
    pub find_used: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let mut face = [0u16; 32];
        for (i, c) in "Consolas".encode_utf16().enumerate() { face[i] = c; }
        Settings {
            face, point10: 110, weight: 400, italic: 0, charset: 1, pitch: 0x31,
            wrap: false, status_bar: true,
            x: CW_USEDEFAULT, y: CW_USEDEFAULT, w: CW_USEDEFAULT, h: CW_USEDEFAULT, maximized: false,
            reverse: false, wrap_around: false, match_case: false, find_used: false,
        }
    }
}

/// The names of the Find options, written only once Find or Replace was used.
const FIND_NAMES: [&str; 3] = ["find_up", "find_wrap_around", "find_match_case"];

/// What a new config file starts with.
const HEADER: &str = "# n7e pad settings: one name=value per line. Lines starting with # are comments.\r\n\
# n7e pad writes the settings you change in it when it closes, and keeps every other line.\r\n";

/// A config file larger than this isn't one: it is neither read nor written over.
const MAX_SIZE: i64 = 1 << 20;

impl Settings {
    /// Let Windows choose the window position and size.
    pub fn forget_position(&mut self) {
        self.x = CW_USEDEFAULT; self.y = CW_USEDEFAULT; self.w = CW_USEDEFAULT; self.h = CW_USEDEFAULT;
    }

    /// Clamp values read from the config file, which anyone can edit, to
    /// ranges the rest of the program can rely on (no overflow in the font
    /// size maths, no zero-sized or absurdly large window, a NUL-terminated
    /// face name).
    pub fn sanitize(&mut self) {
        if !(10..=7200).contains(&self.point10) { self.point10 = 110; }
        if !(0..=1000).contains(&self.weight) { self.weight = 400; }
        self.italic = (self.italic != 0) as u8;
        self.face[31] = 0;
        if self.face[0] == 0 { self.face = Settings::default().face; }
        let pos_ok = self.w != CW_USEDEFAULT && self.h != CW_USEDEFAULT
            && (1..=32767).contains(&self.w) && (1..=32767).contains(&self.h)
            && (-32768..=32767).contains(&self.x) && (-32768..=32767).contains(&self.y);
        if !pos_ok { self.forget_position(); }
    }

    /// The settings in a config file's text, over the defaults. Not clamped:
    /// call `sanitize` after.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for (name, v) in text.lines().filter_map(entry) {
            let int = || v.parse::<i32>().ok();
            let byte = || v.parse::<u8>().ok();
            let flag = || parse_bool(v);
            macro_rules! set { ($f:expr, $p:expr) => { if let Some(x) = $p { $f = x; } } }
            match name.to_ascii_lowercase().as_str() {
                "font" => if let Some(f) = face(v) { s.face = f },
                "font_size" => set!(s.point10, parse_tenths(v)),
                "font_weight" => set!(s.weight, int()),
                "font_italic" => set!(s.italic, flag().map(u8::from)),
                "font_charset" => set!(s.charset, byte()),
                "font_pitch_and_family" => set!(s.pitch, byte()),
                "word_wrap" => set!(s.wrap, flag()),
                "status_bar" => set!(s.status_bar, flag()),
                "window_x" => set!(s.x, int()),
                "window_y" => set!(s.y, int()),
                "window_width" => set!(s.w, int()),
                "window_height" => set!(s.h, int()),
                "window_maximized" => set!(s.maximized, flag()),
                "find_up" => set!(s.reverse, flag()),
                "find_wrap_around" => set!(s.wrap_around, flag()),
                "find_match_case" => set!(s.match_case, flag()),
                _ => {}
            }
        }
        s
    }

    /// Every setting as the config file writes it: (name, value), in the
    /// order a new file lists them.
    pub fn entries(&self) -> Vec<(&'static str, String)> {
        let n = self.face.iter().position(|&c| c == 0).unwrap_or(self.face.len());
        let b = |v: bool| String::from(if v { "true" } else { "false" });
        vec![
            ("font", String::from_utf16_lossy(&self.face[..n])),
            ("font_size", format_tenths(self.point10)),
            ("font_weight", self.weight.to_string()),
            ("font_italic", b(self.italic != 0)),
            ("font_charset", self.charset.to_string()),
            ("font_pitch_and_family", self.pitch.to_string()),
            ("word_wrap", b(self.wrap)),
            ("status_bar", b(self.status_bar)),
            ("window_x", self.x.to_string()),
            ("window_y", self.y.to_string()),
            ("window_width", self.w.to_string()),
            ("window_height", self.h.to_string()),
            ("window_maximized", b(self.maximized)),
            (FIND_NAMES[0], b(self.reverse)),
            (FIND_NAMES[1], b(self.wrap_around)),
            (FIND_NAMES[2], b(self.match_case)),
        ]
    }

    /// What to write, given the settings as they were loaded, for `merge`:
    /// (name, value, changed since then). The Find options are left out
    /// until Find or Replace has been used.
    pub fn changes(&self, loaded: &Settings) -> Vec<Change> {
        self.entries().into_iter().zip(loaded.entries())
            .filter(|((name, _), _)| self.find_used || !FIND_NAMES.contains(name))
            .map(|((name, v), (_, was))| { let changed = v != was; (name, v, changed) })
            .collect()
    }
}

/// A setting for `merge`: (name, value, changed).
pub type Change = (&'static str, String, bool);

/// A line's (name, value), trimmed; `None` for a blank line, a comment or a
/// line without `=`.
fn entry(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.starts_with('#') || t.starts_with(';') { return None; }
    let (name, value) = t.split_once('=')?;
    let name = name.trim();
    (!name.is_empty()).then(|| (name, value.trim()))
}

fn parse_bool(v: &str) -> Option<bool> {
    const YES: [&str; 4] = ["true", "1", "yes", "on"];
    const NO: [&str; 4] = ["false", "0", "no", "off"];
    if YES.iter().any(|y| v.eq_ignore_ascii_case(y)) { Some(true) }
    else if NO.iter().any(|n| v.eq_ignore_ascii_case(n)) { Some(false) }
    else { None }
}

/// A point size in tenths: `11` is 110, `10.5` is 105 (digits after the
/// first decimal one are dropped). Anything out of range is left to `sanitize`.
pub fn parse_tenths(v: &str) -> Option<i32> {
    let (neg, v) = match v.strip_prefix('-') { Some(v) => (true, v), None => (false, v) };
    let (whole, frac) = match v.split_once('.') { Some((w, f)) => (w, Some(f)), None => (v, None) };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    if !digits(whole) { return None; }
    let tenth = match frac {
        None => 0,
        Some(f) if digits(f) => (f.as_bytes()[0] - b'0') as i64,
        Some(_) => return None,
    };
    let t = whole.parse::<i64>().ok()?.checked_mul(10)?.checked_add(tenth)?;
    i32::try_from(if neg { -t } else { t }).ok()
}

/// `parse_tenths` backwards: 110 is `11`, 105 is `10.5`.
pub fn format_tenths(t: i32) -> String {
    let sign = if t < 0 { "-" } else { "" };
    let a = t.unsigned_abs();
    if a % 10 == 0 { format!("{sign}{}", a / 10) } else { format!("{sign}{}.{}", a / 10, a % 10) }
}

/// A font face name, cut to the 31 UTF-16 units a LOGFONT holds (without
/// splitting a surrogate pair); `None` if empty.
fn face(v: &str) -> Option<[u16; 32]> {
    let mut f = [0u16; 32];
    let mut n = 0;
    for c in v.chars() {
        let mut buf = [0u16; 2];
        let u = c.encode_utf16(&mut buf);
        if n + u.len() > 31 { break; }
        f[n..n + u.len()].copy_from_slice(u);
        n += u.len();
    }
    (n > 0).then_some(f)
}

/// `old`, the config file's text as it is now, with every line naming a
/// changed setting given its new value, and each setting no line names
/// appended, in `list`'s order. Every other line is kept as it is, including
/// those of unchanged settings. Lines end in CRLF; a new file starts with a
/// comment saying what it is.
pub fn merge(old: &str, list: &[Change]) -> String {
    let mut out = String::with_capacity(old.len() + 512);
    if old.is_empty() { out.push_str(HEADER); }
    let mut named = vec![false; list.len()];
    for line in old.lines() {
        let i = entry(line).and_then(|(name, _)| list.iter().position(|(n, _, _)| n.eq_ignore_ascii_case(name)));
        match i {
            Some(i) if list[i].2 => { out.push_str(list[i].0); out.push('='); out.push_str(&list[i].1); }
            _ => out.push_str(line),
        }
        if let Some(i) = i { named[i] = true; }
        out.push_str("\r\n");
    }
    for ((n, v, _), _) in list.iter().zip(&named).filter(|(_, named)| !**named) {
        out.push_str(n); out.push('='); out.push_str(v); out.push_str("\r\n");
    }
    out
}

/// The config file's path, NUL-terminated: `N7E_PAD_CONFIG` if set (the
/// tests give every instance a file of its own with it, so they never touch
/// the user's), else `.n7e_pad\config` in `%HOME%`, or `%USERPROFILE%` if
/// HOME isn't set, as for files.dll's session and Vim keys' vimrc.
fn path() -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty());
    if let Some(p) = var("N7E_PAD_CONFIG") { return Some(p.encode_wide().chain(Some(0)).collect()); }
    let mut p: Vec<u16> = var("HOME").or_else(|| var("USERPROFILE"))?.encode_wide().collect();
    if !matches!(p.last(), Some(&c) if c == b'\\' as u16 || c == b'/' as u16) { p.push(b'\\' as u16); }
    p.extend(".n7e_pad\\config\0".encode_utf16());
    Some(p)
}

/// The config file's text: `Ok("")` if there is none, `Err` if it is there
/// but can't be read (or is too large to be a config file). Any encoding
/// n7e pad opens is read, so the file may be edited in any of them.
fn read(path: &[u16]) -> Result<String, ()> {
    match crate::text::read_file_max(path, MAX_SIZE) {
        Ok(b) => {
            let mut w = crate::text::decode(&b, crate::text::detect(&b));
            w.pop(); // decode's NUL
            Ok(String::from_utf16_lossy(&w))
        }
        Err(crate::text::LoadError::NotFound) => Ok(String::new()),
        Err(_) => Err(()),
    }
}

/// The saved settings, clamped; the defaults where the file has none.
pub fn load() -> Settings {
    let text = path().and_then(|p| read(&p).ok()).unwrap_or_default();
    let mut s = Settings::parse(&text);
    s.sanitize();
    s
}

/// Write the settings that changed since `loaded` (see `Settings::changes`).
/// Fails quietly, as the registry write did: no HOME, a folder that can't be
/// made or written, a config file that can't be read (it is then left alone).
/// The file is written whole to a temp file beside it, flushed, and moved
/// over it, so a crash or power cut leaves the old file or the new one.
/// Returns whether the file now holds `s`.
pub fn save(s: &Settings, loaded: &Settings) -> bool {
    let Some(path) = path() else { return false };
    let Ok(old) = read(&path) else { return false };
    let new = merge(&old, &s.changes(loaded));
    if new == old { return true; }
    let body = &path[..path.len() - 1];
    // The folder, if it isn't there yet (failure shows up below).
    if let Some(i) = body.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) {
        let dir: Vec<u16> = body[..i].iter().copied().chain(Some(0)).collect();
        unsafe { CreateDirectoryW(dir.as_ptr(), null_mut()) };
    }
    // One temp file per process, so two windows closing at once don't clash.
    let tmp: Vec<u16> = body.iter().copied()
        .chain(format!(".{}.tmp", std::process::id()).encode_utf16()).chain(Some(0)).collect();
    unsafe {
        let h = CreateFileW(tmp.as_ptr(), GENERIC_WRITE, 0, null_mut(), CREATE_ALWAYS, 0, 0);
        if h == INVALID_HANDLE_VALUE { return false; }
        let mut w = 0u32;
        let ok = WriteFile(h, new.as_ptr(), new.len() as u32, &mut w, null_mut()) != 0 && w as usize == new.len()
            && FlushFileBuffers(h) != 0;
        CloseHandle(h);
        if ok && MoveFileExW(tmp.as_ptr(), path.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) != 0 {
            return true;
        }
        DeleteFileW(tmp.as_ptr());
        false
    }
}
