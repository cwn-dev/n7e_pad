//! Persisted preferences, in the plain-text file `~\.n7e_pad\config`.
//!
//! The format is the simplest a person can read and edit: one `name=value`
//! per line, written as UTF-8. Blank lines, lines starting with `#` or `;`,
//! lines without `=`, unknown names and values that don't parse are all
//! ignored, and the last line naming a setting wins. Names are matched with
//! ASCII case ignored, and spaces around the name and the value are trimmed.
//!
//! Saving rewrites only the lines of settings that changed while this window
//! was open (and adds those the file has never named), keeping every other
//! line as it is: comments, unknown names, and a setting someone else changed
//! or deleted meanwhile (a person editing the file, or another window closing
//! first). Windows saving at once take turns (`save`).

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
    /// Tab and indenting put spaces up to the next tab stop instead of a tab
    /// (v2, issue 12). No menu item: set in the file.
    pub tabs_to_spaces: bool,
    /// A file named on the command line is handed to a window already open
    /// (one with this same config file) instead of opening a new window (v2,
    /// issue 45). No menu item: set in the file.
    pub open_in_existing_window: bool,
    /// A larger file (in MB) opens a section at a time, for viewing only (v2,
    /// issue 4; `large.rs`). No menu item: set in the file.
    pub large_file_mb: i32,
    pub x: i32, pub y: i32, pub w: i32, pub h: i32,
    pub maximized: bool,
    /// Find options: search up, wrap around, match case.
    pub reverse: bool,
    pub wrap_around: bool,
    pub match_case: bool,
    /// The Find dialogs' check box for a plugin's search mode (Regex mode,
    /// with regex.dll) is ticked: v2, issue 6. Ignored without such a plugin.
    pub find_mode: bool,
    /// Set once Find or Replace has been used. As in the original, the find
    /// options are only saved then.
    pub find_used: bool,
    /// Which settings the config file named when it was last read or written
    /// (bit `i` for `NAMES[i]`), whatever their values. A setting it named
    /// then and doesn't now was deleted by someone, so `save` doesn't add it
    /// back unless it changed.
    pub in_file: u32,
}

impl Default for Settings {
    fn default() -> Self {
        let mut face = [0u16; 32];
        for (i, c) in "Consolas".encode_utf16().enumerate() { face[i] = c; }
        Settings {
            face, point10: 110, weight: 400, italic: 0, charset: 1, pitch: 0x31,
            wrap: false, status_bar: true, tabs_to_spaces: true, open_in_existing_window: true, large_file_mb: 32,
            x: CW_USEDEFAULT, y: CW_USEDEFAULT, w: CW_USEDEFAULT, h: CW_USEDEFAULT, maximized: false,
            reverse: false, wrap_around: false, match_case: false, find_mode: false, find_used: false, in_file: 0,
        }
    }
}

/// Every setting's name, in the order `entries` gives them and a new file
/// lists them.
pub const NAMES: [&str; 20] = [
    "font", "font_size", "font_weight", "font_italic", "font_charset", "font_pitch_and_family",
    "word_wrap", "status_bar", "tabs_to_spaces", "open_in_existing_window", "large_file_mb", "window_x", "window_y", "window_width", "window_height", "window_maximized",
    "find_up", "find_wrap_around", "find_match_case", "find_mode",
];

/// The names of the Find options, written only once Find or Replace was used.
const FIND_NAMES: [&str; 4] = ["find_up", "find_wrap_around", "find_match_case", "find_mode"];

/// What a new config file starts with (its lines end as the file's do).
const HEADER: [&str; 2] = [
    "# n7e pad settings: one name=value per line. Lines starting with # are comments.",
    "# n7e pad writes the settings you change in it when it closes, and keeps every other line.",
];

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
        // Up to what the edit control holds (`text::MAX_FILE_SIZE`).
        self.large_file_mb = self.large_file_mb.clamp(1, 2047);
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
            if let Some(i) = NAMES.iter().position(|n| n.eq_ignore_ascii_case(name)) { s.in_file |= 1 << i; }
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
                "tabs_to_spaces" => set!(s.tabs_to_spaces, flag()),
                "open_in_existing_window" => set!(s.open_in_existing_window, flag()),
                "large_file_mb" => set!(s.large_file_mb, int()),
                "window_x" => set!(s.x, int()),
                "window_y" => set!(s.y, int()),
                "window_width" => set!(s.w, int()),
                "window_height" => set!(s.h, int()),
                "window_maximized" => set!(s.maximized, flag()),
                "find_up" => set!(s.reverse, flag()),
                "find_wrap_around" => set!(s.wrap_around, flag()),
                "find_match_case" => set!(s.match_case, flag()),
                "find_mode" => set!(s.find_mode, flag()),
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
        let values = [
            String::from_utf16_lossy(&self.face[..n]),
            format_tenths(self.point10),
            self.weight.to_string(),
            b(self.italic != 0),
            self.charset.to_string(),
            self.pitch.to_string(),
            b(self.wrap),
            b(self.status_bar),
            b(self.tabs_to_spaces),
            b(self.open_in_existing_window),
            self.large_file_mb.to_string(),
            self.x.to_string(),
            self.y.to_string(),
            self.w.to_string(),
            self.h.to_string(),
            b(self.maximized),
            b(self.reverse),
            b(self.wrap_around),
            b(self.match_case),
            b(self.find_mode),
        ];
        NAMES.into_iter().zip(values).collect()
    }

    /// What to write, given the settings as they were last read or written,
    /// for `merge`: (name, value, changed since then). Left out: an unchanged
    /// setting the file named then (its line is kept as it is now, or stays
    /// deleted), and the Find options until Find or Replace has been used.
    pub fn changes(&self, saved: &Settings) -> Vec<Change> {
        self.entries().into_iter().zip(saved.entries()).enumerate()
            .filter(|(_, ((name, _), _))| self.find_used || !FIND_NAMES.contains(name))
            .filter_map(|(i, ((name, v), (_, was)))| {
                let changed = v != was;
                (changed || saved.in_file & 1 << i == 0).then_some((name, v, changed))
            })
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
/// those of unchanged settings. Lines end as the file's first one does (LF
/// or CRLF; CRLF for a new file); a new file starts with a comment saying
/// what it is.
pub fn merge(old: &str, list: &[Change]) -> String {
    if old.is_empty() && list.is_empty() { return String::new(); }
    let eol = match old.find('\n') { Some(i) if !old[..i].ends_with('\r') => "\n", _ => "\r\n" };
    let mut out = String::with_capacity(old.len() + 512);
    if old.is_empty() { for h in HEADER { out.push_str(h); out.push_str(eol); } }
    let mut named = vec![false; list.len()];
    for line in old.lines() {
        let i = entry(line).and_then(|(name, _)| list.iter().position(|(n, _, _)| n.eq_ignore_ascii_case(name)));
        match i {
            Some(i) if list[i].2 => { out.push_str(list[i].0); out.push('='); out.push_str(&list[i].1); }
            _ => out.push_str(line),
        }
        if let Some(i) = i { named[i] = true; }
        out.push_str(eol);
    }
    for ((n, v, _), _) in list.iter().zip(&named).filter(|(_, named)| !**named) {
        out.push_str(n); out.push('='); out.push_str(v); out.push_str(eol);
    }
    out
}

/// The config file's full path, NUL-terminated: `N7E_PAD_CONFIG` if set (the
/// tests give every instance a file of its own with it, so they never touch
/// the user's), else `.n7e_pad\config` in `%HOME%`, or `%USERPROFILE%` if
/// HOME isn't set, as for sessions.dll's session and Vim keys' vimrc. Worked out
/// once, at `load`, so a relative path means the same file at `save`, after
/// the Open and Save As dialogs have changed the current folder.
pub fn path() -> Option<&'static [u16]> {
    static PATH: std::sync::OnceLock<Option<Vec<u16>>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        use std::os::windows::ffi::OsStrExt;
        let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty());
        let mut p: Vec<u16> = match var("N7E_PAD_CONFIG") {
            Some(p) => p.encode_wide().chain(Some(0)).collect(),
            None => {
                let mut p: Vec<u16> = var("HOME").or_else(|| var("USERPROFILE"))?.encode_wide().collect();
                if !matches!(p.last(), Some(&c) if c == b'\\' as u16 || c == b'/' as u16) { p.push(b'\\' as u16); }
                p.extend(".n7e_pad\\config\0".encode_utf16());
                p
            }
        };
        let n = unsafe { GetFullPathNameW(p.as_ptr(), 0, null_mut(), null_mut()) };
        if n > 0 {
            let mut full = vec![0u16; n as usize];
            let got = unsafe { GetFullPathNameW(p.as_ptr(), n, full.as_mut_ptr(), null_mut()) };
            if got > 0 && got < n { full.truncate(got as usize + 1); p = full; }
        }
        Some(p)
    }).as_deref()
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
    let text = path().and_then(|p| read(p).ok()).unwrap_or_default();
    let mut s = Settings::parse(&text);
    s.sanitize();
    s
}

/// How long `save` waits for another window's save to finish.
const LOCK_WAIT_MS: u32 = 2000;

/// Write the settings that changed since `saved`, the settings as last read
/// or written (see `Settings::changes`), and on success make `saved` the
/// settings now written. Fails quietly, as the registry write did: no HOME, a
/// folder that can't be made or written, a config file that can't be read
/// (it is then left alone), another window's save not done in
/// `LOCK_WAIT_MS`.
///
/// `config.lock` beside the file, opened with no sharing, is held from the
/// read to the move, so windows closing together (Close all windows, logoff)
/// take turns, each merging into the file the last one left. The file is
/// written whole to a temp file beside it, flushed, and moved over it, so a
/// crash or power cut leaves the old file or the new one.
pub fn save(s: &Settings, saved: &mut Settings) {
    let Some(path) = path() else { return };
    let body = &path[..path.len() - 1];
    let beside = |ext: &str| -> Vec<u16> { body.iter().copied().chain(ext.encode_utf16()).chain(Some(0)).collect() };
    // The folder, if it isn't there yet (failure shows up below).
    if let Some(i) = body.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) {
        let dir: Vec<u16> = body[..i].iter().copied().chain(Some(0)).collect();
        unsafe { CreateDirectoryW(dir.as_ptr(), null_mut()) };
    }
    let lock_name = beside(".lock");
    let mut waited = 0;
    let lock = loop {
        let h = unsafe { CreateFileW(lock_name.as_ptr(), GENERIC_WRITE, 0, null_mut(), OPEN_ALWAYS, 0, 0) };
        if h != INVALID_HANDLE_VALUE { break h; }
        if unsafe { GetLastError() } != ERROR_SHARING_VIOLATION || waited >= LOCK_WAIT_MS { return; }
        std::thread::sleep(std::time::Duration::from_millis(10));
        waited += 10;
    };
    if let Some(named) = write_locked(s, saved, path, &beside(&format!(".{}.tmp", std::process::id()))) {
        *saved = Settings { in_file: named, ..s.clone() };
    }
    unsafe { CloseHandle(lock) };
}

/// `save`'s read, merge and write, under the lock: on success, the
/// settings the file now names (`Settings::in_file`).
fn write_locked(s: &Settings, saved: &Settings, path: &[u16], tmp: &[u16]) -> Option<u32> {
    let old = read(path).ok()?;
    let new = merge(&old, &s.changes(saved));
    let named = Settings::parse(&new).in_file;
    if new == old { return Some(named); }
    unsafe {
        let h = CreateFileW(tmp.as_ptr(), GENERIC_WRITE, 0, null_mut(), CREATE_ALWAYS, 0, 0);
        if h == INVALID_HANDLE_VALUE { return None; }
        let mut w = 0u32;
        let ok = WriteFile(h, new.as_ptr(), new.len() as u32, &mut w, null_mut()) != 0 && w as usize == new.len()
            && FlushFileBuffers(h) != 0;
        CloseHandle(h);
        if ok && MoveFileExW(tmp.as_ptr(), path.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) != 0 {
            return Some(named);
        }
        DeleteFileW(tmp.as_ptr());
        None
    }
}
