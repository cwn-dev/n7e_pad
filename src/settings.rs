//! Persisted preferences in HKCU\Software\n7e_pad.

use crate::ffi::*;
use core::ptr::null_mut;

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
    /// Page margins in thousandths of an inch.
    pub margins: RECT,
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
            margins: RECT { left: 750, top: 1000, right: 750, bottom: 1000 },
            reverse: false, wrap_around: false, match_case: false, find_used: false,
        }
    }
}

/// `HKCU\Software\n7e_pad`, or `HKCU\Software\<N7E_PAD_SETTINGS_KEY>` when
/// that variable is set. The integration tests use it so they never touch the
/// user's real settings.
fn key() -> Vec<u16> {
    match std::env::var_os("N7E_PAD_SETTINGS_KEY") {
        Some(v) if !v.is_empty() => {
            use std::os::windows::ffi::OsStrExt;
            "Software\\".encode_utf16().chain(v.encode_wide()).chain(Some(0)).collect()
        }
        _ => wide("Software\\n7e_pad"),
    }
}

impl Settings {
    /// Let Windows choose the window position and size.
    pub fn forget_position(&mut self) {
        self.x = CW_USEDEFAULT; self.y = CW_USEDEFAULT; self.w = CW_USEDEFAULT; self.h = CW_USEDEFAULT;
    }

    /// Clamp values read from the registry, which anyone can edit, to ranges
    /// the rest of the program can rely on (no overflow in the print maths,
    /// no zero-sized or absurdly large window, a NUL-terminated face name).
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
        // Margins: 0 to 20 inches, in thousandths.
        let m = &mut self.margins;
        for v in [&mut m.left, &mut m.top, &mut m.right, &mut m.bottom] { *v = (*v).clamp(0, 20_000); }
    }
}

unsafe fn get_dword(k: HKEY, name: *const u16) -> Option<i32> {
    let mut v = 0u32; let mut len = 4u32; let mut ty = 0u32;
    if RegQueryValueExW(k, name, null_mut(), &mut ty, (&mut v as *mut u32).cast(), &mut len) == 0 && ty == REG_DWORD {
        Some(v as i32)
    } else { None }
}

unsafe fn set_dword(k: HKEY, name: *const u16, v: i32) {
    RegSetValueExW(k, name, 0, REG_DWORD, (&v as *const i32).cast(), 4);
}

pub fn load() -> Settings {
    let mut s = Settings::default();
    unsafe {
        let mut k: HKEY = 0;
        if RegOpenKeyExW(HKEY_CURRENT_USER, key().as_ptr(), 0, KEY_READ, &mut k) != 0 { return s; }
        let mut face = [0u16; 32]; let mut len = 64u32; let mut ty = 0u32;
        if RegQueryValueExW(k, wz!("lfFaceName"), null_mut(), &mut ty, face.as_mut_ptr().cast(), &mut len) == 0 && ty == REG_SZ && face[0] != 0 {
            face[31] = 0;
            s.face = face;
        }
        macro_rules! rd { ($n:literal, $f:expr) => { if let Some(v) = get_dword(k, wz!($n)) { $f(v) } } }
        rd!("iPointSize", |v: i32| s.point10 = v);
        rd!("lfWeight", |v: i32| s.weight = v);
        rd!("lfItalic", |v: i32| s.italic = v as u8);
        rd!("lfCharSet", |v: i32| s.charset = v as u8);
        rd!("lfPitchAndFamily", |v: i32| s.pitch = v as u8);
        rd!("fWrap", |v: i32| s.wrap = v != 0);
        rd!("StatusBar", |v: i32| s.status_bar = v != 0);
        rd!("iWindowPosX", |v: i32| s.x = v);
        rd!("iWindowPosY", |v: i32| s.y = v);
        rd!("iWindowPosDX", |v: i32| s.w = v);
        rd!("iWindowPosDY", |v: i32| s.h = v);
        rd!("fMaximized", |v: i32| s.maximized = v != 0);
        rd!("iMarginLeft", |v: i32| s.margins.left = v);
        rd!("iMarginTop", |v: i32| s.margins.top = v);
        rd!("iMarginRight", |v: i32| s.margins.right = v);
        rd!("iMarginBottom", |v: i32| s.margins.bottom = v);
        rd!("fReverse", |v: i32| s.reverse = v != 0);
        rd!("fWrapAround", |v: i32| s.wrap_around = v != 0);
        rd!("fMatchCase", |v: i32| s.match_case = v != 0);
        RegCloseKey(k);
    }
    s.sanitize();
    s
}

pub fn save(s: &Settings) {
    unsafe {
        let mut k: HKEY = 0;
        if RegCreateKeyExW(HKEY_CURRENT_USER, key().as_ptr(), 0, core::ptr::null(), 0, KEY_WRITE, null_mut(), &mut k, null_mut()) != 0 { return; }
        let n = s.face.iter().position(|&c| c == 0).unwrap_or(31);
        RegSetValueExW(k, wz!("lfFaceName"), 0, REG_SZ, s.face.as_ptr().cast(), ((n + 1) * 2) as u32);
        set_dword(k, wz!("iPointSize"), s.point10);
        set_dword(k, wz!("lfWeight"), s.weight);
        set_dword(k, wz!("lfItalic"), s.italic as i32);
        set_dword(k, wz!("lfCharSet"), s.charset as i32);
        set_dword(k, wz!("lfPitchAndFamily"), s.pitch as i32);
        set_dword(k, wz!("fWrap"), s.wrap as i32);
        set_dword(k, wz!("StatusBar"), s.status_bar as i32);
        set_dword(k, wz!("iWindowPosX"), s.x);
        set_dword(k, wz!("iWindowPosY"), s.y);
        set_dword(k, wz!("iWindowPosDX"), s.w);
        set_dword(k, wz!("iWindowPosDY"), s.h);
        set_dword(k, wz!("fMaximized"), s.maximized as i32);
        set_dword(k, wz!("iMarginLeft"), s.margins.left);
        set_dword(k, wz!("iMarginTop"), s.margins.top);
        set_dword(k, wz!("iMarginRight"), s.margins.right);
        set_dword(k, wz!("iMarginBottom"), s.margins.bottom);
        if s.find_used {
            set_dword(k, wz!("fReverse"), s.reverse as i32);
            set_dword(k, wz!("fWrapAround"), s.wrap_around as i32);
            set_dword(k, wz!("fMatchCase"), s.match_case as i32);
        }
        RegCloseKey(k);
    }
}
