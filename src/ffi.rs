//! Hand-written Win32 bindings. Only what the app needs.
//!
//! DLLs needed at startup (kernel32/user32/gdi32/comctl32/advapi32) are linked
//! normally. Heavy DLLs only needed for user actions (comdlg32,
//! shell32) are loaded lazily on first use, like the original's delay-loads,
//! which keeps them off the startup path.
#![allow(non_snake_case, non_camel_case_types, clippy::upper_case_acronyms, dead_code)]

use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};

pub type HANDLE = isize;
pub type HWND = isize;
pub type HMENU = isize;
pub type HINSTANCE = isize;
pub type HFONT = isize;
pub type HDC = isize;
pub type HACCEL = isize;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type LRESULT = isize;
pub type BOOL = i32;
pub type WNDPROC = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
pub type DLGPROC = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> isize;
pub type WINEVENTPROC = unsafe extern "system" fn(isize, u32, HWND, i32, i32, u32, u32);

/// Compile-time UTF-16, NUL-terminated wide string literal: `wz!("text")`.
#[macro_export]
macro_rules! wz {
    ($s:expr) => {{
        const S: &str = concat!($s, "\0");
        const N: usize = $crate::ffi::utf16_len(S);
        static W: [u16; N] = $crate::ffi::utf16_arr::<N>(S);
        W.as_ptr()
    }};
}

pub const fn utf16_len(s: &str) -> usize {
    let b = s.as_bytes();
    let (mut i, mut n) = (0, 0);
    while i < b.len() {
        let c = b[i];
        if c < 0x80 { i += 1; n += 1 } else if c < 0xE0 { i += 2; n += 1 } else if c < 0xF0 { i += 3; n += 1 } else { i += 4; n += 2 }
    }
    n
}

pub const fn utf16_arr<const N: usize>(s: &str) -> [u16; N] {
    let b = s.as_bytes();
    let mut out = [0u16; N];
    let (mut i, mut o) = (0, 0);
    while i < b.len() {
        let c = b[i] as u32;
        let (cp, len) = if c < 0x80 { (c, 1) }
            else if c < 0xE0 { (((c & 0x1F) << 6) | (b[i + 1] as u32 & 0x3F), 2) }
            else if c < 0xF0 { (((c & 0x0F) << 12) | ((b[i + 1] as u32 & 0x3F) << 6) | (b[i + 2] as u32 & 0x3F), 3) }
            else { (((c & 0x07) << 18) | ((b[i + 1] as u32 & 0x3F) << 12) | ((b[i + 2] as u32 & 0x3F) << 6) | (b[i + 3] as u32 & 0x3F), 4) };
        if cp >= 0x10000 {
            let v = cp - 0x10000;
            out[o] = (0xD800 + (v >> 10)) as u16; out[o + 1] = (0xDC00 + (v & 0x3FF)) as u16; o += 2;
        } else { out[o] = cp as u16; o += 1; }
        i += len;
    }
    out
}

/// Runtime &str -> NUL-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

#[repr(C)] #[derive(Clone, Copy, Default)] pub struct POINT { pub x: i32, pub y: i32 }
#[repr(C)] pub struct GUITHREADINFO { pub cbSize: u32, pub flags: u32, pub hwnds: [HWND; 6], pub rcCaret: RECT }
#[repr(C)] pub struct COPYDATASTRUCT { pub dwData: usize, pub cbData: u32, pub lpData: *const core::ffi::c_void }
#[repr(C)] #[derive(Clone, Copy, Default)] pub struct RECT { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }
#[repr(C)] #[derive(Default)]
pub struct SCROLLINFO { pub cbSize: u32, pub fMask: u32, pub nMin: i32, pub nMax: i32, pub nPage: u32, pub nPos: i32, pub nTrackPos: i32 }

#[repr(C)]
pub struct MSG { pub hwnd: HWND, pub message: u32, pub wParam: WPARAM, pub lParam: LPARAM, pub time: u32, pub pt: POINT, pub lPrivate: u32 }

#[repr(C)]
pub struct WNDCLASSEXW {
    pub cbSize: u32, pub style: u32, pub lpfnWndProc: WNDPROC, pub cbClsExtra: i32, pub cbWndExtra: i32,
    pub hInstance: HINSTANCE, pub hIcon: HANDLE, pub hCursor: HANDLE, pub hbrBackground: HANDLE,
    pub lpszMenuName: *const u16, pub lpszClassName: *const u16, pub hIconSm: HANDLE,
}

#[repr(C)] #[derive(Clone, Copy)]
pub struct ACCEL { pub fVirt: u8, pub key: u16, pub cmd: u16 }

#[repr(C)] #[derive(Clone, Copy)]
pub struct LOGFONTW {
    pub lfHeight: i32, pub lfWidth: i32, pub lfEscapement: i32, pub lfOrientation: i32, pub lfWeight: i32,
    pub lfItalic: u8, pub lfUnderline: u8, pub lfStrikeOut: u8, pub lfCharSet: u8, pub lfOutPrecision: u8,
    pub lfClipPrecision: u8, pub lfQuality: u8, pub lfPitchAndFamily: u8, pub lfFaceName: [u16; 32],
}

#[repr(C)]
pub struct TEXTMETRICW {
    pub tmHeight: i32, pub tmAscent: i32, pub tmDescent: i32, pub tmInternalLeading: i32, pub tmExternalLeading: i32,
    pub tmAveCharWidth: i32, pub tmMaxCharWidth: i32, pub tmWeight: i32, pub tmOverhang: i32,
    pub tmDigitizedAspectX: i32, pub tmDigitizedAspectY: i32, pub tmFirstChar: u16, pub tmLastChar: u16,
    pub tmDefaultChar: u16, pub tmBreakChar: u16, pub tmItalic: u8, pub tmUnderlined: u8, pub tmStruckOut: u8,
    pub tmPitchAndFamily: u8, pub tmCharSet: u8,
}

#[repr(C)]
pub struct WINDOWPLACEMENT { pub length: u32, pub flags: u32, pub showCmd: u32, pub ptMinPosition: POINT, pub ptMaxPosition: POINT, pub rcNormalPosition: RECT }

#[repr(C)]
pub struct INITCOMMONCONTROLSEX { pub dwSize: u32, pub dwICC: u32 }

#[repr(C)]
pub struct OPENFILENAMEW {
    pub lStructSize: u32, pub hwndOwner: HWND, pub hInstance: HINSTANCE, pub lpstrFilter: *const u16,
    pub lpstrCustomFilter: *mut u16, pub nMaxCustFilter: u32, pub nFilterIndex: u32, pub lpstrFile: *mut u16,
    pub nMaxFile: u32, pub lpstrFileTitle: *mut u16, pub nMaxFileTitle: u32, pub lpstrInitialDir: *const u16,
    pub lpstrTitle: *const u16, pub Flags: u32, pub nFileOffset: u16, pub nFileExtension: u16,
    pub lpstrDefExt: *const u16, pub lCustData: isize, pub lpfnHook: usize, pub lpTemplateName: *const u16,
    pub pvReserved: *mut c_void, pub dwReserved: u32, pub FlagsEx: u32,
}

#[repr(C)]
pub struct CHOOSEFONTW {
    pub lStructSize: u32, pub hwndOwner: HWND, pub hDC: HDC, pub lpLogFont: *mut LOGFONTW, pub iPointSize: i32,
    pub Flags: u32, pub rgbColors: u32, pub lCustData: isize, pub lpfnHook: usize, pub lpTemplateName: *const u16,
    pub hInstance: HINSTANCE, pub lpszStyle: *mut u16, pub nFontType: u16, pub _align: u16, pub nSizeMin: i32, pub nSizeMax: i32,
}

#[repr(C)]
pub struct FINDREPLACEW {
    pub lStructSize: u32, pub hwndOwner: HWND, pub hInstance: HINSTANCE, pub Flags: u32,
    pub lpstrFindWhat: *mut u16, pub lpstrReplaceWith: *mut u16, pub wFindWhatLen: u16, pub wReplaceWithLen: u16,
    pub lCustData: isize, pub lpfnHook: usize, pub lpTemplateName: *const u16,
}


#[repr(C)]
pub struct WIN32_FIND_DATAW {
    pub dwFileAttributes: u32,
    pub ftCreationTime: [u32; 2], pub ftLastAccessTime: [u32; 2], pub ftLastWriteTime: [u32; 2],
    pub nFileSizeHigh: u32, pub nFileSizeLow: u32, pub dwReserved0: u32, pub dwReserved1: u32,
    pub cFileName: [u16; 260], pub cAlternateFileName: [u16; 14],
    // Documented as obsolete but present in the struct Windows fills.
    pub dwFileType: u32, pub dwCreatorType: u32, pub wFinderFlags: u16,
}

/// What GetFileAttributesExW fills (GetFileExInfoStandard).
#[repr(C)] #[derive(Default)]
pub struct WIN32_FILE_ATTRIBUTE_DATA {
    pub dwFileAttributes: u32, pub ftCreationTime: [u32; 2], pub ftLastAccessTime: [u32; 2],
    pub ftLastWriteTime: [u32; 2], pub nFileSizeHigh: u32, pub nFileSizeLow: u32,
}

#[link(name = "kernel32")]
extern "system" {
    pub fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
    pub fn LoadLibraryW(name: *const u16) -> HINSTANCE;
    pub fn LoadLibraryExW(name: *const u16, file: HANDLE, flags: u32) -> HINSTANCE;
    pub fn GetProcAddress(m: HINSTANCE, name: *const u8) -> usize;
    pub fn GetModuleFileNameW(m: HINSTANCE, buf: *mut u16, n: u32) -> u32;
    pub fn GetCommandLineW() -> *const u16;
    pub fn GetACP() -> u32;
    pub fn IsDBCSLeadByteEx(cp: u32, c: u8) -> BOOL;
    pub fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *mut c_void, disp: u32, flags: u32, tmpl: HANDLE) -> HANDLE;
    pub fn ReadFile(h: HANDLE, buf: *mut u8, n: u32, read: *mut u32, ov: *mut c_void) -> BOOL;
    pub fn WriteFile(h: HANDLE, buf: *const u8, n: u32, written: *mut u32, ov: *mut c_void) -> BOOL;
    pub fn SetEndOfFile(h: HANDLE) -> BOOL;
    pub fn FlushFileBuffers(h: HANDLE) -> BOOL;
    pub fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> BOOL;
    pub fn DeleteFileW(name: *const u16) -> BOOL;
    pub fn GetFullPathNameW(name: *const u16, n: u32, buf: *mut u16, file_part: *mut *mut u16) -> u32;
    pub fn GetLongPathNameW(short: *const u16, long: *mut u16, n: u32) -> u32;
    pub fn GetShortPathNameW(long: *const u16, short: *mut u16, n: u32) -> u32; // unit tests only
    pub fn CreateDirectoryW(name: *const u16, sa: *mut c_void) -> BOOL;
    pub fn GetFileSizeEx(h: HANDLE, size: *mut i64) -> BOOL;
    pub fn GetFileTime(h: HANDLE, created: *mut [u32; 2], accessed: *mut [u32; 2], written: *mut [u32; 2]) -> BOOL;
    pub fn CloseHandle(h: HANDLE) -> BOOL;
    pub fn GetLastError() -> u32;
    pub fn MultiByteToWideChar(cp: u32, flags: u32, src: *const u8, n: i32, dst: *mut u16, cap: i32) -> i32;
    pub fn WideCharToMultiByte(cp: u32, flags: u32, src: *const u16, n: i32, dst: *mut u8, cap: i32, def: *const u8, used: *mut BOOL) -> i32;
    pub fn GetTimeFormatEx(loc: *const u16, flags: u32, t: *const c_void, fmt: *const u16, out: *mut u16, n: i32) -> i32;
    pub fn GetDateFormatEx(loc: *const u16, flags: u32, t: *const c_void, fmt: *const u16, out: *mut u16, n: i32, cal: *const u16) -> i32;
    pub fn GlobalAlloc(flags: u32, n: usize) -> *mut c_void;
    pub fn GlobalFree(h: *mut c_void) -> *mut c_void;
    pub fn GlobalLock(h: *mut c_void) -> *mut c_void;
    pub fn GlobalSize(h: *mut c_void) -> usize;
    pub fn GlobalUnlock(h: *mut c_void) -> BOOL;
    pub fn LocalLock(h: HANDLE) -> *mut u16;
    pub fn LocalUnlock(h: HANDLE) -> BOOL;
    pub fn GetFileAttributesW(name: *const u16) -> u32;
    pub fn GetFileAttributesExW(name: *const u16, level: i32, info: *mut WIN32_FILE_ATTRIBUTE_DATA) -> BOOL;
    pub fn FindFirstChangeNotificationW(dir: *const u16, subtree: BOOL, filter: u32) -> HANDLE;
    pub fn FindNextChangeNotification(h: HANDLE) -> BOOL;
    pub fn FindCloseChangeNotification(h: HANDLE) -> BOOL;
    pub fn CreateEventW(sa: *mut c_void, manual_reset: BOOL, initial: BOOL, name: *const u16) -> HANDLE;
    pub fn SetEvent(h: HANDLE) -> BOOL;
    pub fn WaitForMultipleObjects(n: u32, hs: *const HANDLE, all: BOOL, ms: u32) -> u32;
    pub fn WaitForSingleObject(h: HANDLE, ms: u32) -> u32;
    pub fn CreateSemaphoreW(sa: *mut c_void, initial: i32, max: i32, name: *const u16) -> HANDLE;
    pub fn OpenSemaphoreW(access: u32, inherit: BOOL, name: *const u16) -> HANDLE;
    pub fn GetCurrentProcessId() -> u32;
    pub fn GetCurrentThreadId() -> u32;
    pub fn FindFirstFileW(pattern: *const u16, data: *mut WIN32_FIND_DATAW) -> HANDLE;
    pub fn FindNextFileW(h: HANDLE, data: *mut WIN32_FIND_DATAW) -> BOOL;
    pub fn FindClose(h: HANDLE) -> BOOL;
    pub fn FreeLibrary(m: HINSTANCE) -> BOOL;
    pub fn SetThreadErrorMode(mode: u32, old: *mut u32) -> BOOL;
}

#[link(name = "user32")]
extern "system" {
    pub fn RegisterClassExW(wc: *const WNDCLASSEXW) -> u16;
    pub fn MonitorFromRect(r: *const RECT, flags: u32) -> HANDLE;
    pub fn CreateDialogIndirectParamW(inst: HINSTANCE, t: *const c_void, owner: HWND, proc_: DLGPROC, param: LPARAM) -> HWND;
    pub fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32,
                           parent: HWND, menu: HMENU, inst: HINSTANCE, param: *mut c_void) -> HWND;
    pub fn DefWindowProcW(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    pub fn CallWindowProcW(p: usize, h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    pub fn PeekMessageW(msg: *mut MSG, h: HWND, a: u32, b: u32, remove: u32) -> BOOL;
    pub fn GetMessageW(msg: *mut MSG, h: HWND, a: u32, b: u32) -> BOOL;
    pub fn TranslateMessage(msg: *const MSG) -> BOOL;
    pub fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    pub fn TranslateAcceleratorW(h: HWND, a: HACCEL, msg: *const MSG) -> i32;
    pub fn CreateAcceleratorTableW(a: *const ACCEL, n: i32) -> HACCEL;
    pub fn IsDialogMessageW(h: HWND, msg: *const MSG) -> BOOL;
    pub fn PostQuitMessage(code: i32);
    pub fn PostMessageW(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> BOOL;
    pub fn SendMessageW(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    pub fn SetWindowTextW(h: HWND, s: *const u16) -> BOOL;
    pub fn GetWindowTextW(h: HWND, buf: *mut u16, n: i32) -> i32;
    pub fn GetWindowTextLengthW(h: HWND) -> i32;
    pub fn MoveWindow(h: HWND, x: i32, y: i32, w: i32, hh: i32, repaint: BOOL) -> BOOL;
    pub fn SetWindowPos(h: HWND, after: HWND, x: i32, y: i32, w: i32, hh: i32, flags: u32) -> BOOL;
    pub fn GetClientRect(h: HWND, r: *mut RECT) -> BOOL;
    pub fn GetWindowRect(h: HWND, r: *mut RECT) -> BOOL;
    pub fn ShowWindow(h: HWND, cmd: i32) -> BOOL;
    pub fn LoadCursorW(i: HINSTANCE, name: *const u16) -> HANDLE;
    pub fn LoadIconW(i: HINSTANCE, name: *const u16) -> HANDLE;
    pub fn MessageBoxW(h: HWND, text: *const u16, cap: *const u16, t: u32) -> i32;
    pub fn MessageBeep(t: u32) -> BOOL;
    pub fn SetFocus(h: HWND) -> HWND;
    pub fn DestroyWindow(h: HWND) -> BOOL;
    pub fn CreateMenu() -> HMENU;
    pub fn CreatePopupMenu() -> HMENU;
    pub fn AppendMenuW(m: HMENU, flags: u32, id: usize, s: *const u16) -> BOOL;
    pub fn CheckMenuItem(m: HMENU, id: u32, f: u32) -> u32;
    pub fn InsertMenuW(m: HMENU, pos: u32, flags: u32, id: usize, s: *const u16) -> BOOL;
    pub fn GetMenuItemCount(m: HMENU) -> i32;
    pub fn DrawMenuBar(h: HWND) -> BOOL;
    pub fn EnableMenuItem(m: HMENU, id: u32, f: u32) -> BOOL;
    pub fn SetWindowLongPtrW(h: HWND, i: i32, v: isize) -> isize;
    pub fn GetWindowLongPtrW(h: HWND, i: i32) -> isize;
    pub fn GetScrollInfo(h: HWND, bar: i32, si: *mut SCROLLINFO) -> BOOL;
    pub fn SetScrollInfo(h: HWND, bar: i32, si: *const SCROLLINFO, redraw: BOOL) -> i32;
    pub fn GetCapture() -> HWND;
    pub fn GetSystemMetricsForDpi(i: i32, dpi: u32) -> i32;
    pub fn GetSystemMetrics(i: i32) -> i32;
    pub fn SetCapture(h: HWND) -> HWND;
    pub fn ReleaseCapture() -> BOOL;
    pub fn GetMessageTime() -> i32;
    pub fn GetDoubleClickTime() -> u32;
    pub fn RegisterWindowMessageW(s: *const u16) -> u32;
    pub fn IsClipboardFormatAvailable(f: u32) -> BOOL;
    pub fn OpenClipboard(h: HWND) -> BOOL;
    pub fn EmptyClipboard() -> BOOL;
    pub fn GetClipboardData(f: u32) -> *mut c_void;
    pub fn SetClipboardData(f: u32, h: *mut c_void) -> *mut c_void;
    pub fn CloseClipboard() -> BOOL;
    pub fn GetDlgItem(h: HWND, id: i32) -> HWND;
    pub fn GetDlgItemInt(h: HWND, id: i32, ok: *mut BOOL, signed: BOOL) -> u32;
    pub fn SetDlgItemInt(h: HWND, id: i32, v: u32, signed: BOOL) -> BOOL;
    pub fn EndDialog(h: HWND, r: isize) -> BOOL;
    pub fn DialogBoxIndirectParamW(i: HINSTANCE, t: *const u8, parent: HWND, p: DLGPROC, l: LPARAM) -> isize;
    pub fn GetWindowPlacement(h: HWND, p: *mut WINDOWPLACEMENT) -> BOOL;
    pub fn SetWindowPlacement(h: HWND, p: *const WINDOWPLACEMENT) -> BOOL;
    pub fn GetDpiForWindow(h: HWND) -> u32;
    pub fn GetKeyState(vk: i32) -> i16;
    pub fn SetWinEventHook(min: u32, max: u32, m: HINSTANCE, p: WINEVENTPROC, pid: u32, tid: u32, f: u32) -> isize;
    pub fn UnhookWinEvent(h: isize) -> BOOL;
    pub fn CharLowerBuffW(s: *mut u16, n: u32) -> u32;
    pub fn GetDC(h: HWND) -> HDC;
    pub fn ReleaseDC(h: HWND, dc: HDC) -> i32;
    pub fn SetForegroundWindow(h: HWND) -> BOOL;
    pub fn IsIconic(h: HWND) -> BOOL;
    pub fn IsWindowEnabled(h: HWND) -> BOOL;
    pub fn IsWindowVisible(h: HWND) -> BOOL;
    pub fn GetGUIThreadInfo(tid: u32, info: *mut GUITHREADINFO) -> BOOL;
    pub fn SetTimer(h: HWND, id: usize, ms: u32, f: *const c_void) -> usize;
    pub fn KillTimer(h: HWND, id: usize) -> BOOL;
    pub fn FindWindowExW(parent: HWND, after: HWND, class: *const u16, title: *const u16) -> HWND;
    pub fn SendMessageTimeoutW(h: HWND, m: u32, w: WPARAM, l: LPARAM, flags: u32, ms: u32, result: *mut usize) -> LRESULT;
    pub fn GetWindowThreadProcessId(h: HWND, pid: *mut u32) -> u32;
    pub fn AllowSetForegroundWindow(pid: u32) -> BOOL;
    pub fn GetFocus() -> HWND;
    pub fn CreateCaret(h: HWND, bmp: HANDLE, w: i32, hh: i32) -> BOOL;
    pub fn ShowCaret(h: HWND) -> BOOL;
    pub fn SetCaretPos(x: i32, y: i32) -> BOOL;
    pub fn InvalidateRect(h: HWND, r: *const RECT, erase: BOOL) -> BOOL;
    pub fn UpdateWindow(h: HWND) -> BOOL;
    pub fn DisableProcessWindowsGhosting();
    pub fn SystemParametersInfoW(action: u32, param: u32, pv: *mut c_void, ini: u32) -> BOOL;
    pub fn GetWindow(h: HWND, cmd: u32) -> HWND;
    pub fn MapWindowPoints(from: HWND, to: HWND, pts: *mut POINT, n: u32) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    pub fn CreateFontIndirectW(lf: *const LOGFONTW) -> HFONT;
    pub fn DeleteObject(h: HANDLE) -> BOOL;
    pub fn CreateBitmap(w: i32, h: i32, planes: u32, bpp: u32, bits: *const c_void) -> HANDLE;
    pub fn SelectObject(dc: HDC, h: HANDLE) -> HANDLE;
    pub fn GetDeviceCaps(dc: HDC, i: i32) -> i32;
    pub fn GetTextMetricsW(dc: HDC, tm: *mut TEXTMETRICW) -> BOOL;
}

#[link(name = "comctl32")]
extern "system" {
    pub fn InitCommonControlsEx(i: *const INITCOMMONCONTROLSEX) -> BOOL;
}

#[link(name = "advapi32")]
extern "system" {
    pub fn IsTextUnicode(buf: *const c_void, len: i32, res: *mut i32) -> BOOL;
}

/// Resolve a function from a system DLL on first call and cache the pointer.
macro_rules! lazy_fn {
    ($dll:literal, $name:ident ( $($arg:ident : $ty:ty),* ) -> $ret:ty) => {
        pub unsafe fn $name($($arg: $ty),*) -> $ret {
            static P: AtomicUsize = AtomicUsize::new(0);
            let mut p = P.load(Ordering::Relaxed);
            if p == 0 {
                // LOAD_LIBRARY_SEARCH_SYSTEM32: never pick up a DLL planted next to the exe.
                let m = LoadLibraryExW(wz!($dll), 0, 0x800);
                p = GetProcAddress(m, concat!(stringify!($name), "\0").as_ptr());
                if p == 0 { panic!(concat!("missing ", stringify!($name))); }
                P.store(p, Ordering::Relaxed);
            }
            let f: unsafe extern "system" fn($($ty),*) -> $ret = core::mem::transmute(p);
            f($($arg),*)
        }
    };
}

lazy_fn!("comdlg32.dll", GetOpenFileNameW(o: *mut OPENFILENAMEW) -> BOOL);
lazy_fn!("comdlg32.dll", GetSaveFileNameW(o: *mut OPENFILENAMEW) -> BOOL);
lazy_fn!("comdlg32.dll", ChooseFontW(c: *mut CHOOSEFONTW) -> BOOL);
lazy_fn!("comdlg32.dll", FindTextW(f: *mut FINDREPLACEW) -> HWND);
lazy_fn!("comdlg32.dll", ReplaceTextW(f: *mut FINDREPLACEW) -> HWND);
lazy_fn!("shell32.dll", DragQueryFileW(h: HANDLE, i: u32, buf: *mut u16, n: u32) -> u32);
lazy_fn!("shell32.dll", DragFinish(h: HANDLE) -> ());
lazy_fn!("shell32.dll", ShellExecuteW(h: HWND, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> HINSTANCE);

// ---- constants ----
pub const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
pub const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
pub const WS_CHILD: u32 = 0x4000_0000;
pub const WS_VISIBLE: u32 = 0x1000_0000;
pub const WS_VSCROLL: u32 = 0x0020_0000;
pub const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
pub const WS_HSCROLL: u32 = 0x0010_0000;
pub const WS_TABSTOP: u32 = 0x0001_0000;
pub const WS_BORDER: u32 = 0x0080_0000;
pub const WS_POPUP: u32 = 0x8000_0000;
pub const WS_CAPTION: u32 = 0x00C0_0000;
pub const WS_SYSMENU: u32 = 0x0008_0000;
pub const WS_EX_ACCEPTFILES: u32 = 0x10;
pub const WS_EX_CLIENTEDGE: u32 = 0x200;
pub const ES_MULTILINE: u32 = 0x4;
pub const ES_AUTOVSCROLL: u32 = 0x40;
pub const ES_AUTOHSCROLL: u32 = 0x80;
pub const ES_NOHIDESEL: u32 = 0x100;
pub const ES_NUMBER: u32 = 0x2000;
pub const DS_SETFONT: u32 = 0x40;
pub const DS_MODALFRAME: u32 = 0x80;
pub const DS_CENTER: u32 = 0x800;
pub const BS_DEFPUSHBUTTON: u32 = 1;
pub const BS_AUTOCHECKBOX: u32 = 3;
pub const BM_GETCHECK: u32 = 0x00F0;
pub const BM_SETCHECK: u32 = 0x00F1;
pub const WM_GETDLGCODE: u32 = 0x0087;
pub const DLGC_BUTTON: isize = 0x2000;
pub const GW_HWNDNEXT: u32 = 2;
pub const GW_CHILD: u32 = 5;
pub const SBARS_SIZEGRIP: u32 = 0x100;

pub const WM_CREATE: u32 = 0x0001;
pub const WM_DESTROY: u32 = 0x0002;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_SETFOCUS: u32 = 0x0007;
pub const WM_NCDESTROY: u32 = 0x0082;
pub const WM_SETTEXT: u32 = 0x000C;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_QUERYENDSESSION: u32 = 0x0011;
pub const WM_ENDSESSION: u32 = 0x0016;
pub const WM_SETFONT: u32 = 0x0030;
pub const WM_GETFONT: u32 = 0x0031;
pub const WM_NULL: u32 = 0x0000;
pub const WM_SETREDRAW: u32 = 0x000B;
pub const WM_CTLCOLOREDIT: u32 = 0x0133;
pub const WM_CTLCOLORSTATIC: u32 = 0x0138;
pub const WM_COMMAND: u32 = 0x0111;
pub const WM_INITDIALOG: u32 = 0x0110;
pub const WM_INITMENUPOPUP: u32 = 0x0117;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const VK_MENU: usize = 0x12;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
pub const WM_IME_COMPOSITION: u32 = 0x010F;
pub const GCS_RESULTSTR: isize = 0x0800;
pub const WM_IME_CHAR: u32 = 0x0286;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_DROPFILES: u32 = 0x0233;
pub const WM_DPICHANGED: u32 = 0x02E0;
pub const WM_CUT: u32 = 0x0300;
pub const WM_COPY: u32 = 0x0301;
pub const WM_PASTE: u32 = 0x0302;
pub const WM_CLEAR: u32 = 0x0303;
pub const WM_UNDO: u32 = 0x0304;
pub const WM_USER: u32 = 0x0400;
pub const WM_APP: u32 = 0x8000;

pub const EM_GETSEL: u32 = 0x00B0;
pub const EM_SETSEL: u32 = 0x00B1;
pub const EM_SCROLLCARET: u32 = 0x00B7;
pub const EM_GETMODIFY: u32 = 0x00B8;
pub const EM_SETMODIFY: u32 = 0x00B9;
pub const EM_GETLINECOUNT: u32 = 0x00BA;
pub const EM_LINEINDEX: u32 = 0x00BB;
pub const EM_SCROLL: u32 = 0x00B5;
pub const EM_SETHANDLE: u32 = 0x00BC;
pub const EM_GETHANDLE: u32 = 0x00BD;
pub const EM_SETREADONLY: u32 = 0x00CF;
pub const EM_LINELENGTH: u32 = 0x00C1;
pub const EM_REPLACESEL: u32 = 0x00C2;
pub const EM_LIMITTEXT: u32 = 0x00C5;
pub const EM_CANUNDO: u32 = 0x00C6;
pub const EM_UNDO: u32 = 0x00C7;
pub const EM_LINEFROMCHAR: u32 = 0x00C9;
pub const EM_SETTABSTOPS: u32 = 0x00CB;
pub const EM_EMPTYUNDOBUFFER: u32 = 0x00CD;
pub const EM_SETMARGINS: u32 = 0x00D3;
pub const EC_LEFTMARGIN: usize = 1;
pub const EC_RIGHTMARGIN: usize = 2;
pub const EM_GETZOOM: u32 = WM_USER + 224;
pub const EM_SETZOOM: u32 = WM_USER + 225;
pub const ECM_FIRST: u32 = 0x1500;
pub const EM_SETEXTENDEDSTYLE: u32 = ECM_FIRST + 10;
pub const EM_SETENDOFLINE: u32 = ECM_FIRST + 12;
pub const EM_GETENDOFLINE: u32 = ECM_FIRST + 13;
pub const EM_GETCARETINDEX: u32 = ECM_FIRST + 18;
pub const EM_FILELINEFROMCHAR: u32 = ECM_FIRST + 19;
pub const EM_FILELINEINDEX: u32 = ECM_FIRST + 20;
pub const EM_GETFILELINECOUNT: u32 = ECM_FIRST + 23;
pub const ES_EX_ALLOWEOL_ALL: usize = 0x3;
pub const ES_EX_CONVERT_EOL_ON_PASTE: usize = 0x4;
pub const ES_EX_ZOOMABLE: usize = 0x10;
pub const EC_ENDOFLINE_DETECTFROMCONTENT: usize = 0;
pub const EC_ENDOFLINE_CRLF: usize = 1;
pub const EC_ENDOFLINE_CR: usize = 2;
pub const EC_ENDOFLINE_LF: usize = 3;
pub const EN_CHANGE: u16 = 0x0300;
pub const EN_ERRSPACE: u16 = 0x0500;
pub const EN_MAXTEXT: u16 = 0x0501;

pub const SB_SETPARTS: u32 = WM_USER + 4;
pub const SB_SETTEXTW: u32 = WM_USER + 11;

pub const MF_STRING: u32 = 0;
pub const MF_POPUP: u32 = 0x10;
pub const MF_SEPARATOR: u32 = 0x800;
pub const MF_CHECKED: u32 = 8;
pub const MF_UNCHECKED: u32 = 0;
pub const MF_ENABLED: u32 = 0;
pub const MF_GRAYED: u32 = 1;
pub const MF_BYPOSITION: u32 = 0x400;

pub const FVIRTKEY: u8 = 1;
pub const FSHIFT: u8 = 4;
pub const FCONTROL: u8 = 8;

pub const MB_OK: u32 = 0;
pub const MB_OKCANCEL: u32 = 1;
pub const MB_YESNOCANCEL: u32 = 3;
pub const MB_YESNO: u32 = 4;
pub const MB_ICONERROR: u32 = 0x10;
pub const MB_ICONWARNING: u32 = 0x30;
pub const MB_ICONINFORMATION: u32 = 0x40;
pub const MB_DEFBUTTON2: u32 = 0x100;
pub const WM_ACTIVATE: u32 = 0x0006;
pub const WM_ACTIVATEAPP: u32 = 0x001C;
pub const FILE_NOTIFY_CHANGE_FILE_NAME: u32 = 0x1;
pub const FILE_NOTIFY_CHANGE_SIZE: u32 = 0x8;
pub const FILE_NOTIFY_CHANGE_LAST_WRITE: u32 = 0x10;
pub const INFINITE: u32 = 0xFFFF_FFFF;
pub const WAIT_OBJECT_0: u32 = 0;
pub const WAIT_TIMEOUT: u32 = 0x102;
pub const WA_INACTIVE: u16 = 0;
pub const SIZE_MINIMIZED: usize = 1;
pub const IDOK: i32 = 1;
pub const IDCANCEL: i32 = 2;
pub const IDYES: i32 = 6;
pub const IDNO: i32 = 7;

pub const GENERIC_READ: u32 = 0x8000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;
pub const FILE_SHARE_READ: u32 = 1;
pub const FILE_SHARE_WRITE: u32 = 2;
pub const FILE_SHARE_DELETE: u32 = 4;
pub const OPEN_EXISTING: u32 = 3;
pub const OPEN_ALWAYS: u32 = 4;
pub const CREATE_ALWAYS: u32 = 2;
pub const MOVEFILE_REPLACE_EXISTING: u32 = 1;
pub const MOVEFILE_WRITE_THROUGH: u32 = 8;
pub const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
pub const INVALID_HANDLE_VALUE: HANDLE = -1;
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x100;
pub const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
pub const SEM_FAILCRITICALERRORS: u32 = 0x1;
pub const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;
pub const SS_NOPREFIX: u32 = 0x80;
pub const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
pub const ERROR_FILE_NOT_FOUND: u32 = 2;
pub const ERROR_ACCESS_DENIED: u32 = 5;
pub const ERROR_SHARING_VIOLATION: u32 = 32;
pub const ERROR_HANDLE_EOF: u32 = 38;

pub const CP_ACP: u32 = 0;
pub const CP_UTF8: u32 = 65001;
pub const MB_ERR_INVALID_CHARS: u32 = 8;
pub const WC_NO_BEST_FIT_CHARS: u32 = 0x400;

pub const OFN_OVERWRITEPROMPT: u32 = 0x2;
pub const OFN_HIDEREADONLY: u32 = 0x4;
pub const OFN_PATHMUSTEXIST: u32 = 0x800;
pub const OFN_FILEMUSTEXIST: u32 = 0x1000;
pub const OFN_EXPLORER: u32 = 0x80000;
pub const OFN_ENABLESIZING: u32 = 0x800000;

pub const CF_SCREENFONTS: u32 = 1;
pub const CF_INITTOLOGFONTSTRUCT: u32 = 0x40;
pub const CF_NOVERTFONTS: u32 = 0x0100_0000;
pub const CF_UNICODETEXT: u32 = 13;
pub const GMEM_MOVEABLE: u32 = 2;
pub const MK_SHIFT: usize = 4;

pub const FR_DOWN: u32 = 1;
pub const FR_MATCHCASE: u32 = 4;
pub const FR_FINDNEXT: u32 = 8;
pub const FR_REPLACE: u32 = 0x10;
pub const FR_REPLACEALL: u32 = 0x20;
pub const FR_DIALOGTERM: u32 = 0x40;
pub const FR_ENABLEHOOK: u32 = 0x100;
pub const FR_HIDEWHOLEWORD: u32 = 0x10000;
pub const FR_NOWHOLEWORD: u32 = 0x1000;
/// Windows 10 1809+: show the "Wrap around" check box in Find / Replace.
pub const FR_SHOWWRAPAROUND: u32 = 0x40000;
/// The "Wrap around" check box state (in and out).
pub const FR_WRAPAROUND: u32 = 0x100000;

pub const LOGPIXELSY: i32 = 90;

pub const ICC_BAR_CLASSES: u32 = 4;
pub const SW_SHOWNORMAL: i32 = 1;
pub const SW_SHOWMAXIMIZED: i32 = 3;
pub const SW_HIDE: i32 = 0;
pub const SW_SHOW: i32 = 5;
pub const SW_RESTORE: i32 = 9;
pub const WM_COPYDATA: u32 = 0x004A;
pub const SMTO_BLOCK: u32 = 1;
pub const SMTO_ABORTIFHUNG: u32 = 2;
pub const WM_TIMER: u32 = 0x0113;
pub const GUI_INMENUMODE: u32 = 4;
pub const SYNCHRONIZE: u32 = 0x0010_0000;
pub const SWP_NOSIZE: u32 = 1;
pub const SWP_NOMOVE: u32 = 2;
pub const SWP_NOZORDER: u32 = 4;
pub const SWP_NOACTIVATE: u32 = 0x10;
pub const GWLP_WNDPROC: i32 = -4;
pub const GWLP_ID: i32 = -12;
pub const GWL_STYLE: i32 = -16;
pub const HWND_TOP: HWND = 0;
pub const HWND_BOTTOM: HWND = 1;
pub const SWP_SHOWWINDOW: u32 = 0x40;
pub const SB_HORZ: i32 = 0;
pub const SB_VERT: i32 = 1;
pub const SB_CTL: i32 = 2;
pub const SB_LEFT: usize = 6;
// Scroll bar requests (WM_VSCROLL, WM_HSCROLL).
pub const SB_LINEDOWN: usize = 1;
pub const SB_PAGEDOWN: usize = 3;
pub const SB_THUMBPOSITION: usize = 4;
pub const SB_THUMBTRACK: usize = 5;
pub const SB_TOP: usize = 6;
pub const SB_BOTTOM: usize = 7;
pub const SB_ENDSCROLL: usize = 8;
pub const WM_HSCROLL: u32 = 0x0114;
pub const WM_VSCROLL: u32 = 0x0115;
pub const SIF_RANGE: u32 = 1;
pub const SIF_PAGE: u32 = 2;
pub const SIF_POS: u32 = 4;
pub const SIF_TRACKPOS: u32 = 0x10;
pub const SBS_VERT: u32 = 1;
pub const SM_CXVSCROLL: i32 = 2;
pub const SM_CYHSCROLL: i32 = 3;
pub const IDC_IBEAM: *const u16 = 32513 as *const u16;
pub const IDC_ARROW: *const u16 = 32512 as *const u16;
pub const IDI_APPLICATION: *const u16 = 32512 as *const u16;
pub const VK_SHIFT: i32 = 0x10;
pub const VK_CONTROL: i32 = 0x11;
pub const VK_TAB: u16 = 0x09;
pub const VK_BACK: usize = 0x08;
pub const VK_PRIOR: usize = 0x21; // Page Up; Page Down, End, Home and the arrows follow, to VK_DOWN
pub const VK_NEXT: usize = 0x22; // Page Down
pub const VK_END: usize = 0x23;
pub const VK_HOME: usize = 0x24;
pub const VK_LEFT: usize = 0x25;
pub const VK_UP: usize = 0x26;
pub const VK_RIGHT: usize = 0x27;
pub const VK_DOWN: usize = 0x28;
pub const VK_ESCAPE: usize = 0x1B;
pub const VK_INSERT: usize = 0x2D;
pub const VK_DELETE: usize = 0x2E;
pub const VK_F3: u16 = 0x72;
pub const VK_F4: u16 = 0x73;
pub const VK_F5: u16 = 0x74;
pub const VK_ADD: u16 = 0x6B;
pub const VK_SUBTRACT: u16 = 0x6D;
pub const VK_NUMPAD0: u16 = 0x60;
pub const VK_OEM_PLUS: u16 = 0xBB;
pub const VK_OEM_MINUS: u16 = 0xBD;
pub const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
pub const EVENT_SYSTEM_MENUPOPUPSTART: u32 = 0x0006;
pub const WM_CONTEXTMENU: u32 = 0x007B;
pub const MN_GETHMENU: u32 = 0x01E1;
pub const OBJID_CARET: i32 = -8;
pub const WINEVENT_OUTOFCONTEXT: u32 = 0;
pub const TIME_NOSECONDS: u32 = 2;
pub const DATE_SHORTDATE: u32 = 1;
pub const WHEEL_DELTA: i32 = 120;

// Plugin host services (caret, scrolling) and the About dialog.
pub const EM_LINESCROLL: u32 = 0x00B6;
pub const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
pub const EM_POSFROMCHAR: u32 = 0x00D6;
// Double and triple clicks in the text.
pub const EM_CHARFROMPOS: u32 = 0x00D7;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
pub const WM_CAPTURECHANGED: u32 = 0x0215;
pub const SM_CXDOUBLECLK: i32 = 36;
pub const SM_CYDOUBLECLK: i32 = 37;
pub const SS_ICON: u32 = 3;
pub const STM_SETICON: u32 = 0x0170;
pub const SPI_GETCARETWIDTH: u32 = 0x2006;
