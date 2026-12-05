//! A Notepad-compatible plain text editor for Windows, written in Rust.
//!
//! Architecture follows what Ghidra showed of the original: one top-level
//! window hosting a stock Win32 "Edit" control (with the Windows 10 1809+
//! extended styles for mixed line endings and zoom), an optional status bar,
//! a modeless Find/Replace dialog, and a WinEvent hook on caret movement to
//! refresh "Ln, Col".
#![cfg_attr(not(test), windows_subsystem = "windows")]

#[macro_use]
mod ffi;
mod logic;
mod print;
mod settings;
mod text;
mod vim;
#[cfg(test)]
mod tests;

use core::cell::UnsafeCell;
use core::ptr::{null, null_mut};
use ffi::*;
use text::Encoding;

// Command ids: identical to the original menu resource.
const IDM_NEW: u16 = 1;
const IDM_OPEN: u16 = 2;
const IDM_SAVE: u16 = 3;
const IDM_SAVEAS: u16 = 4;
const IDM_PAGESETUP: u16 = 5;
const IDM_PRINT: u16 = 6;
const IDM_EXIT: u16 = 7;
const IDM_NEWWINDOW: u16 = 8;
const IDM_UNDO: u16 = 16;
const IDM_FIND: u16 = 21;
const IDM_FINDNEXT: u16 = 22;
const IDM_REPLACE: u16 = 23;
const IDM_GOTO: u16 = 24;
const IDM_SELECTALL: u16 = 25;
const IDM_TIMEDATE: u16 = 26;
const IDM_STATUSBAR: u16 = 27;
const IDM_SEARCHWEB: u16 = 28;
const IDM_FINDPREV: u16 = 29;
const IDM_WRAP: u16 = 32;
const IDM_FONT: u16 = 33;
const IDM_ZOOMIN: u16 = 34;
const IDM_ZOOMOUT: u16 = 35;
const IDM_ZOOMRESET: u16 = 36;
const IDM_HELP: u16 = 64;
const IDM_ABOUT: u16 = 65;
const IDM_CUT: u16 = 768;
const IDM_COPY: u16 = 769;
const IDM_PASTE: u16 = 770;
const IDM_DELETE: u16 = 771;

const ID_EDIT: isize = 15; // same control id as the original (0xf)
const ID_STATUS: isize = 16;

const APP_NAME: &str = "Notepad";

pub struct App {
    hinst: HINSTANCE,
    hwnd: HWND,
    edit: HWND,
    status: HWND,
    menu: HMENU,
    accel: HACCEL,
    find_dlg: HWND,
    find_is_replace: bool,
    fr_msg: u32,
    fr: FINDREPLACEW,
    find_buf: [u16; 256],
    repl_buf: [u16; 256],
    font: HFONT,
    pub s: settings::Settings,
    path: Vec<u16>, // full path without NUL; empty == Untitled
    encoding: Encoding,
    eol: usize,
    title_dirty: bool,
    last_status: (isize, isize, u32),
    edit_proc: usize,
    caret_hook: isize,
    dev_mode: HANDLE,
    dev_names: HANDLE,
    /// Vim key handling; None unless the user turned it on in Help > About.
    vim: Option<Box<vim::Vim>>,
    /// The title bar is showing the Vim command line (status bar hidden).
    vim_title: bool,
    /// Character cell (width, height) at the current font and zoom.
    cell: (i32, i32),
    /// Nesting of calls into the stock edit control's window procedure.
    edit_depth: u32,
}

struct Global(UnsafeCell<Option<App>>);
unsafe impl Sync for Global {}
static APP: Global = Global(UnsafeCell::new(None));

/// The UI is single-threaded; all access happens on the window thread.
#[inline(always)]
fn app() -> &'static mut App { unsafe { (*APP.0.get()).as_mut().unwrap_unchecked() } }

#[inline] fn loword(x: usize) -> u16 { x as u16 }
#[inline] fn hiword(x: usize) -> u16 { (x >> 16) as u16 }
#[inline] unsafe fn send(h: HWND, m: u32, w: usize, l: isize) -> isize { SendMessageW(h, m, w, l) }

fn msgbox(owner: HWND, text: &str, flags: u32) -> i32 {
    let t = wide(text);
    let c = wide(APP_NAME);
    unsafe { MessageBoxW(owner, t.as_ptr(), c.as_ptr(), flags) }
}

fn display_name() -> String {
    let a = app();
    if a.path.is_empty() { return "Untitled".into(); }
    String::from_utf16_lossy(logic::file_name(&a.path))
}

fn update_title() {
    let a = app();
    let modified = unsafe { send(a.edit, EM_GETMODIFY, 0, 0) } != 0;
    let t = wide(&format!("{}{} - {}", if modified { "*" } else { "" }, display_name(), APP_NAME));
    unsafe { SetWindowTextW(a.hwnd, t.as_ptr()) };
    a.title_dirty = modified;
}

/// Borrow the edit control's buffer directly (no copy), like the original.
fn with_text<R>(f: impl FnOnce(&[u16]) -> R) -> R {
    let a = app();
    unsafe {
        let len = GetWindowTextLengthW(a.edit).max(0) as usize;
        let h = send(a.edit, EM_GETHANDLE, 0, 0);
        let p = LocalLock(h);
        let r = if p.is_null() { f(&[]) } else { f(core::slice::from_raw_parts(p, len)) };
        LocalUnlock(h);
        r
    }
}

fn get_sel() -> (usize, usize) {
    let (mut s, mut e) = (0u32, 0u32);
    unsafe { send(app().edit, EM_GETSEL, &mut s as *mut u32 as usize, &mut e as *mut u32 as isize) };
    (s as usize, e as usize)
}

fn set_sel(s: usize, e: usize) {
    unsafe {
        send(app().edit, EM_SETSEL, s, e as isize);
        send(app().edit, EM_SCROLLCARET, 0, 0);
    }
}

fn replace_sel(t: &[u16]) {
    let mut v = t.to_vec();
    v.push(0);
    unsafe { send(app().edit, EM_REPLACESEL, 1, v.as_ptr() as isize) };
}

// ---------------------------------------------------------------- fonts / zoom

fn dpi() -> u32 { unsafe { GetDpiForWindow(app().hwnd).max(96) } }

pub fn logfont(height: i32) -> LOGFONTW {
    let s = &app().s;
    LOGFONTW {
        lfHeight: height, lfWidth: 0, lfEscapement: 0, lfOrientation: 0, lfWeight: s.weight,
        lfItalic: s.italic, lfUnderline: 0, lfStrikeOut: 0, lfCharSet: s.charset, lfOutPrecision: 0,
        lfClipPrecision: 0, lfQuality: 0, lfPitchAndFamily: s.pitch, lfFaceName: s.face,
    }
}

pub fn point10() -> i32 { app().s.point10 }

fn apply_font() {
    let a = app();
    let h = -((a.s.point10 * dpi() as i32 + 360) / 720);
    let lf = logfont(h);
    unsafe {
        let f = CreateFontIndirectW(&lf);
        send(a.edit, WM_SETFONT, f as usize, 1);
        if a.font != 0 { DeleteObject(a.font); }
        a.font = f;
    }
}

fn zoom_percent() -> u32 {
    let (mut n, mut d) = (0i32, 0i32);
    unsafe { send(app().edit, EM_GETZOOM, &mut n as *mut i32 as usize, &mut d as *mut i32 as isize) };
    if n <= 0 || d <= 0 { 100 } else { ((n as i64 * 100 + d as i64 / 2) / d as i64) as u32 }
}

fn set_zoom(pct: u32) {
    let pct = pct.clamp(logic::ZOOM_MIN, logic::ZOOM_MAX);
    unsafe {
        if pct == 100 { send(app().edit, EM_SETZOOM, 0, 0); } else { send(app().edit, EM_SETZOOM, pct as usize, 100); }
    }
    update_status(true);
}

// ---------------------------------------------------------------- edit control

/// Hand a message to the stock edit control, counting the nesting so that
/// messages the control sends itself meanwhile are not taken for keystrokes.
unsafe fn edit_call(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let a = app();
    a.edit_depth += 1;
    let r = CallWindowProcW(a.edit_proc, h, m, w, l);
    app().edit_depth -= 1;
    r
}

unsafe extern "system" fn edit_subclass(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let a = app();
    // The control undoes typing by sending itself WM_CHAR backspaces, so only
    // messages from outside the control are Vim keys.
    if a.vim.is_some() && a.edit_depth == 0 {
        if let Some(r) = vim_message(h, m, w, l) { return r; }
    }
    match m {
        // Ctrl+Backspace arrives as WM_CHAR 0x7F; delete the previous word instead of inserting a box.
        WM_CHAR if w == 0x7F => { delete_prev_word(); return 0; }
        WM_MOUSEWHEEL if GetKeyState(VK_CONTROL) < 0 => {
            let r = edit_call(h, m, w, l);
            update_status(true);
            if a.vim.is_some() { vim_caret(); }
            return r;
        }
        _ => {}
    }
    edit_call(h, m, w, l)
}

// ---------------------------------------------------------------- vim mode

/// Edit-control messages that Vim mode handles. Some(result) means handled.
unsafe fn vim_message(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let a = app();
    let v = a.vim.as_mut()?;
    match m {
        WM_CHAR => if vim_key(w as u16) { Some(0) } else { None },
        WM_KEYDOWN => {
            let typing = v.mode == vim::Mode::Insert && v.cmdline.is_none();
            if typing { return None; }
            if v.cmdline.is_some() { return Some(0); } // the WM_CHAR that follows carries the key
            if GetKeyState(VK_SHIFT) < 0 || GetKeyState(VK_CONTROL) < 0 { return None; }
            let k = match w as i32 {
                VK_LEFT => vim::K_LEFT, VK_RIGHT => vim::K_RIGHT, VK_UP => vim::K_UP, VK_DOWN => vim::K_DOWN,
                VK_HOME => vim::K_HOME, VK_END => vim::K_END, VK_DELETE => b'x' as u16,
                _ => return None,
            };
            vim_key(k);
            Some(0)
        }
        WM_LBUTTONDOWN => {
            v.mouse_click();
            let r = edit_call(h, m, w, l);
            vim_refresh(None);
            Some(r)
        }
        WM_LBUTTONUP => {
            let r = edit_call(h, m, w, l);
            let (s, e) = get_sel();
            if s != e {
                let caret = send(h, EM_GETCARETINDEX, 0, 0) as usize;
                let before = v.mode;
                v.mouse_select(if caret == s { e } else { s }, caret);
                vim_refresh(Some(before));
            }
            Some(r)
        }
        // The control recreates its caret on these; put the block caret back.
        WM_SETFOCUS | WM_SETFONT | EM_SETZOOM => {
            let r = edit_call(h, m, w, l);
            vim_caret();
            Some(r)
        }
        _ => None,
    }
}

fn eol_str() -> &'static [u16] {
    match app().eol { EC_ENDOFLINE_LF => &[10], EC_ENDOFLINE_CR => &[13], _ => &[13, 10] }
}

/// Run one key through the Vim engine. Returns true if it was consumed;
/// false means the edit control should handle it (typing in Insert mode).
fn vim_key(k: u16) -> bool {
    let a = app();
    let Some(v) = a.vim.as_mut() else { return false };
    let before = v.mode;
    let mut rc = RECT::default();
    unsafe { GetClientRect(a.edit, &mut rc) };
    let page = (rc.bottom / a.cell.1.max(1)).max(1) as usize;
    let caret = unsafe { send(a.edit, EM_GETCARETINDEX, 0, 0) } as usize;
    fn ctx(t: &[u16], caret: usize, page: usize) -> vim::Ctx<'_> { vim::Ctx { t, caret, nl: eol_str(), page } }
    let out = if before == vim::Mode::Insert && k != vim::ESC && v.cmdline.is_none() {
        // Typing: the engine only records the key, so don't read the text.
        v.feed(k, &ctx(&[], caret, page))
    } else {
        with_text(|t| v.feed(k, &ctx(t, caret, page)))
    };
    for e in out.effects { vim_apply(e); }
    vim_refresh(Some(before));
    !out.pass
}

fn vim_apply(e: vim::Effect) {
    use vim::Effect::*;
    let a = app();
    unsafe {
        match e {
            Edit(s, e, t) => { send(a.edit, EM_SETSEL, s, e as isize); replace_sel(&t); }
            Select(anchor, caret) => set_sel(anchor, caret),
            Undo => {
                // The edit control's undo is one level that toggles, so u then
                // Ctrl+R (or u again) redoes. Collapse what it selects.
                send(a.edit, WM_UNDO, 0, 0);
                let (s, _) = get_sel();
                let p = with_text(|t| vim::clamp(t, s));
                set_sel(p, p);
            }
            Save => { save(false); }
            Quit(force) => {
                if force { send(a.edit, EM_SETMODIFY, 0, 0); }
                PostMessageW(a.hwnd, WM_CLOSE, 0, 0);
            }
            SaveQuit => { if save(false) { PostMessageW(a.hwnd, WM_CLOSE, 0, 0); } }
            Scroll(s) => {
                let caret = send(a.edit, EM_GETCARETINDEX, 0, 0) as usize;
                let line = send(a.edit, EM_LINEFROMCHAR, caret, 0);
                let first = send(a.edit, EM_GETFIRSTVISIBLELINE, 0, 0);
                let mut rc = RECT::default();
                GetClientRect(a.edit, &mut rc);
                let page = (rc.bottom / a.cell.1.max(1)).max(1) as isize;
                let delta = match s {
                    vim::Scroll::Lines(n) => n,
                    vim::Scroll::Center => line - first - page / 2,
                    vim::Scroll::Top => line - first,
                    vim::Scroll::Bottom => line - first - (page - 1),
                };
                send(a.edit, EM_LINESCROLL, 0, delta);
                send(a.edit, EM_SCROLLCARET, 0, 0);
            }
            Replay(keys) => {
                if let Some(v) = app().vim.as_mut() { v.replaying = true; }
                for k in keys {
                    if !vim_key(k) { edit_call(app().edit, WM_CHAR, k as usize, 0); }
                }
                if let Some(v) = app().vim.as_mut() { v.replaying = false; }
            }
            Wrap(on) => if a.s.wrap != on { toggle_wrap() },
        }
    }
}

/// Show the mode or command line, and switch caret shape if the mode changed.
fn vim_refresh(before: Option<vim::Mode>) {
    let a = app();
    let (text, typing_cmd, mode) = match a.vim.as_ref() {
        Some(v) => (v.status(), v.cmdline.is_some(), Some(v.mode)),
        None => (String::new(), false, None),
    };
    if a.status != 0 && a.s.status_bar {
        set_part(0, &format!(" {}", text));
    } else if typing_cmd {
        // No status bar to type into: borrow the title bar.
        let t = wide(&text);
        unsafe { SetWindowTextW(a.hwnd, t.as_ptr()) };
        a.vim_title = true;
    }
    if a.vim_title && !typing_cmd { a.vim_title = false; update_title(); }
    if before.is_none() || before != mode { vim_caret(); }
}

/// Block caret in Normal mode, the usual thin one otherwise.
fn vim_caret() {
    let a = app();
    unsafe {
        if a.edit == 0 || GetFocus() != a.edit { return; }
        // Measure a character cell at the current font and zoom.
        let dc = GetDC(a.edit);
        let old = SelectObject(dc, a.font);
        let mut tm: TEXTMETRICW = core::mem::zeroed();
        GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        ReleaseDC(a.edit, dc);
        let z = zoom_percent() as i32;
        a.cell = ((tm.tmAveCharWidth * z / 100).max(2), (tm.tmHeight * z / 100).max(4));
        let block = matches!(a.vim.as_ref().map(|v| v.mode), Some(vim::Mode::Normal));
        let w = if block { a.cell.0 } else {
            let mut cw: u32 = 1;
            SystemParametersInfoW(SPI_GETCARETWIDTH, 0, (&mut cw as *mut u32).cast(), 0);
            cw.max(1) as i32
        };
        CreateCaret(a.edit, 0, w, a.cell.1);
        // Put it where the control's own caret was.
        let caret = send(a.edit, EM_GETCARETINDEX, 0, 0) as usize;
        let p = send(a.edit, EM_POSFROMCHAR, caret, 0);
        if p != -1 {
            SetCaretPos(loword(p as usize) as i16 as i32, hiword(p as usize) as i16 as i32);
        } else {
            let (s, e) = get_sel();
            if caret == s { send(a.edit, EM_SETSEL, e, s as isize); } else { send(a.edit, EM_SETSEL, s, e as isize); }
        }
        ShowCaret(a.edit);
    }
}

/// Turn Vim mode on or off (from the About dialog). Starts in Normal mode.
fn set_vim(on: bool) {
    let a = app();
    a.s.vim = on;
    if on {
        if a.vim.is_none() { a.vim = Some(Box::default()); }
    } else {
        a.vim = None;
    }
    vim_refresh(None);
}

fn delete_prev_word() {
    let (s, e) = get_sel();
    if s != e { replace_sel(&[]); return; }
    if s == 0 { return; }
    let start = with_text(|t| logic::prev_word_start(t, s));
    unsafe { send(app().edit, EM_SETSEL, start, s as isize) };
    replace_sel(&[]);
}

fn create_edit() -> HWND {
    let a = app();
    let mut style = WS_CHILD | WS_VISIBLE | WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL;
    if !a.s.wrap { style |= WS_HSCROLL | ES_AUTOHSCROLL; }
    unsafe {
        let e = CreateWindowExW(0, wz!("Edit"), wz!(""), style, 0, 0, 0, 0, a.hwnd, ID_EDIT, a.hinst, null_mut());
        send(e, EM_LIMITTEXT, 0, 0);
        send(e, EM_SETEXTENDEDSTYLE, ES_EX_ALLOWEOL_ALL, ES_EX_ALLOWEOL_ALL as isize);
        send(e, EM_SETEXTENDEDSTYLE, ES_EX_CONVERT_EOL_ON_PASTE, ES_EX_CONVERT_EOL_ON_PASTE as isize);
        send(e, EM_SETEXTENDEDSTYLE, ES_EX_ZOOMABLE, ES_EX_ZOOMABLE as isize);
        if a.font != 0 { send(e, WM_SETFONT, a.font as usize, 0); }
        a.edit_proc = SetWindowLongPtrW(e, GWLP_WNDPROC, edit_subclass as *const () as isize) as usize;
        e
    }
}

/// Word wrap needs different window styles, so the edit control is rebuilt
/// with its text, selection, zoom, line-ending mode and dirty flag carried over.
fn toggle_wrap() {
    let a = app();
    a.s.wrap = !a.s.wrap;
    let old = a.edit;
    let (s, e) = get_sel();
    let modified = unsafe { send(old, EM_GETMODIFY, 0, 0) };
    let zoom = zoom_percent();
    let buf = with_text(|t| { let mut v = Vec::with_capacity(t.len() + 1); v.extend_from_slice(t); v.push(0); v });
    a.edit = create_edit();
    unsafe {
        send(a.edit, EM_SETENDOFLINE, a.eol, 0);
        send(a.edit, WM_SETTEXT, 0, buf.as_ptr() as isize);
        drop(buf);
        send(a.edit, EM_SETMODIFY, modified as usize, 0);
        if zoom != 100 { send(a.edit, EM_SETZOOM, zoom as usize, 100); }
        DestroyWindow(old);
        layout();
        set_sel(s, e);
        SetFocus(a.edit);
    }
    update_status(true);
}

// ---------------------------------------------------------------- status bar

unsafe extern "system" fn caret_event(_h: isize, _ev: u32, hwnd: HWND, obj: i32, _child: i32, _t: u32, _time: u32) {
    if obj == OBJID_CARET && hwnd == app().edit { update_status(false); }
}

fn show_status(show: bool) {
    let a = app();
    a.s.status_bar = show;
    unsafe {
        if show {
            if a.status == 0 {
                let icc = INITCOMMONCONTROLSEX { dwSize: 8, dwICC: ICC_BAR_CLASSES };
                InitCommonControlsEx(&icc);
                a.status = CreateWindowExW(0, wz!("msctls_statusbar32"), wz!(""), WS_CHILD | SBARS_SIZEGRIP,
                                           0, 0, 0, 0, a.hwnd, ID_STATUS, a.hinst, null_mut());
            }
            ShowWindow(a.status, SW_SHOW);
            if a.caret_hook == 0 {
                a.caret_hook = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, 0,
                                               caret_event, GetCurrentProcessId(), 0, WINEVENT_OUTOFCONTEXT);
            }
        } else if a.status != 0 {
            ShowWindow(a.status, SW_HIDE);
            if a.caret_hook != 0 { UnhookWinEvent(a.caret_hook); a.caret_hook = 0; }
        }
    }
    layout();
    update_status(true);
}

fn set_status_parts() {
    let a = app();
    if a.status == 0 { return; }
    let mut rc = RECT::default();
    unsafe { GetClientRect(a.hwnd, &mut rc) };
    let k = |v: i32| v * dpi() as i32 / 96;
    let w = rc.right;
    let parts = [w - k(150 + 50 + 120 + 120), w - k(50 + 120 + 120), w - k(120 + 120), w - k(120), -1];
    unsafe { send(a.status, SB_SETPARTS, parts.len(), parts.as_ptr() as isize) };
}

fn set_part(i: usize, s: &str) {
    let t = wide(s);
    unsafe { send(app().status, SB_SETTEXTW, i, t.as_ptr() as isize) };
}

fn update_status(force: bool) {
    let a = app();
    if a.status == 0 || !a.s.status_bar { return; }
    unsafe {
        let caret = send(a.edit, EM_GETCARETINDEX, 0, 0);
        let line = send(a.edit, EM_FILELINEFROMCHAR, caret as usize, 0);
        let col = caret - send(a.edit, EM_FILELINEINDEX, line as usize, 0) + 1;
        let zoom = zoom_percent();
        let cur = (line, col, zoom);
        if !force && cur == a.last_status { return; }
        if force || (cur.0, cur.1) != (a.last_status.0, a.last_status.1) {
            set_part(1, &format!(" Ln {}, Col {}", line + 1, col));
        }
        if force || zoom != a.last_status.2 { set_part(2, &format!(" {}%", zoom)); }
        if force {
            if let Some(v) = a.vim.as_ref() { set_part(0, &format!(" {}", v.status())); }
            set_part(3, match a.eol { EC_ENDOFLINE_LF => " Unix (LF)", EC_ENDOFLINE_CR => " Macintosh (CR)", _ => " Windows (CRLF)" });
            set_part(4, &format!(" {}", a.encoding.label()));
        }
        a.last_status = cur;
    }
}

fn layout() {
    let a = app();
    let mut rc = RECT::default();
    unsafe {
        GetClientRect(a.hwnd, &mut rc);
        let mut sb_h = 0;
        if a.status != 0 && a.s.status_bar {
            send(a.status, WM_SIZE, 0, 0);
            let mut r = RECT::default();
            GetWindowRect(a.status, &mut r);
            sb_h = r.bottom - r.top;
            set_status_parts();
        }
        MoveWindow(a.edit, 0, 0, rc.right, (rc.bottom - sb_h).max(0), 1);
    }
}

// ---------------------------------------------------------------- files

fn set_document(text: &[u16], enc: Encoding, path: Vec<u16>) {
    let a = app();
    unsafe {
        send(a.edit, EM_SETENDOFLINE, EC_ENDOFLINE_DETECTFROMCONTENT, 0);
        send(a.edit, WM_SETTEXT, 0, text.as_ptr() as isize);
        let mut eol = send(a.edit, EM_GETENDOFLINE, 0, 0) as usize;
        if eol == EC_ENDOFLINE_DETECTFROMCONTENT { eol = EC_ENDOFLINE_CRLF; }
        send(a.edit, EM_SETENDOFLINE, eol, 0);
        a.eol = eol;
        send(a.edit, EM_SETMODIFY, 0, 0);
        send(a.edit, EM_EMPTYUNDOBUFFER, 0, 0);
        send(a.edit, EM_SETSEL, 0, 0);
        send(a.edit, EM_SCROLLCARET, 0, 0);
    }
    a.encoding = enc;
    a.path = path;
    if let Some(v) = a.vim.as_mut() { v.reset(); }
    update_title();
    update_status(true);
    if a.vim.is_some() { vim_refresh(None); }
}

fn new_document() {
    set_document(&[0], Encoding::Utf8, Vec::new());
}

use logic::fmt_name;

/// Returns false if the load failed (an error has been shown).
fn load_file(path: Vec<u16>) -> bool {
    let mut z = path.clone();
    z.push(0);
    let name = String::from_utf16_lossy(&path);
    match text::read_file(&z) {
        Ok(bytes) => {
            let enc = text::detect(&bytes);
            let wide_text = text::decode(&bytes, enc);
            drop(bytes);
            set_document(&wide_text, enc, path);
            true
        }
        Err(e) => {
            let msg = match e {
                text::LoadError::NotFound => fmt_name("Cannot find the %% file.", &name),
                text::LoadError::AccessDenied => fmt_name("%%\nYou do not have permission to open this file.  See the owner of the file or an administrator to obtain permission.", &name),
                text::LoadError::TooLarge => fmt_name("The %% file is too large for Notepad.\n\nUse another editor to edit the file.", &name),
                text::LoadError::Other => fmt_name("Cannot open the %% file.", &name),
            };
            msgbox(app().hwnd, &msg, MB_OK | MB_ICONERROR);
            false
        }
    }
}

/// Ask to save unsaved changes. Returns false if the user cancelled.
fn check_save() -> bool {
    let a = app();
    if unsafe { send(a.edit, EM_GETMODIFY, 0, 0) } == 0 { return true; }
    let msg = if a.path.is_empty() {
        "Do you want to save changes to Untitled?".to_string()
    } else {
        format!("Do you want to save changes to {}?", String::from_utf16_lossy(&a.path))
    };
    match msgbox(a.hwnd, &msg, MB_YESNOCANCEL | MB_ICONWARNING) {
        IDYES => save(false),
        IDNO => true,
        _ => false,
    }
}

fn write_to(path: &[u16]) -> bool {
    let a = app();
    let mut enc = a.encoding;
    let encode_failed = || {
        msgbox(app().hwnd, "Not enough memory available to complete this operation.", MB_OK | MB_ICONERROR);
        false
    };
    let Some((mut data, lost)) = with_text(|t| text::encode(t, enc)) else { return encode_failed() };
    if lost {
        let r = msgbox(a.hwnd, "This file contains characters that can't be saved in the ANSI encoding and would be lost.\n\nSave as UTF-8 instead?\n\nYes = save as UTF-8\nNo = save as ANSI anyway\nCancel = don't save",
                       MB_YESNOCANCEL | MB_ICONWARNING);
        match r {
            IDYES => {
                enc = Encoding::Utf8;
                let Some((d, _)) = with_text(|t| text::encode(t, enc)) else { return encode_failed() };
                data = d;
            }
            IDNO => {}
            _ => return false,
        }
    }
    let mut z = path.to_vec();
    z.push(0);
    match text::write_file(&z, &data) {
        Ok(()) => {
            a.encoding = enc;
            a.path = path.to_vec();
            unsafe { send(a.edit, EM_SETMODIFY, 0, 0) };
            update_title();
            update_status(true);
            true
        }
        Err(_) => {
            msgbox(a.hwnd, &fmt_name("Cannot create the %% file.\n\nMake sure that the path and file name are correct.", &String::from_utf16_lossy(path)), MB_OK | MB_ICONERROR);
            false
        }
    }
}

fn file_filter() -> Vec<u16> {
    let mut v: Vec<u16> = "Text Documents (*.txt)\0*.txt\0All Files (*.*)\0*.*\0\0".encode_utf16().collect();
    v.push(0);
    v
}

fn save(force_dialog: bool) -> bool {
    let a = app();
    if !force_dialog && !a.path.is_empty() {
        let p = a.path.clone();
        return write_to(&p);
    }
    let mut buf = vec![0u16; 32768];
    let initial: Vec<u16> = if a.path.is_empty() { "*.txt".encode_utf16().collect() } else { a.path.clone() };
    buf[..initial.len().min(32767)].copy_from_slice(&initial[..initial.len().min(32767)]);
    let filter = file_filter();
    let mut ofn: OPENFILENAMEW = unsafe { core::mem::zeroed() };
    ofn.lStructSize = core::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = a.hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrDefExt = wz!("txt");
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_EXPLORER | OFN_ENABLESIZING;
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 { return false; }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let p = buf[..n].to_vec();
    write_to(&p)
}

fn open_dialog() {
    if !check_save() { return; }
    let a = app();
    let mut buf = vec![0u16; 32768];
    let filter = file_filter();
    let mut ofn: OPENFILENAMEW = unsafe { core::mem::zeroed() };
    ofn.lStructSize = core::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = a.hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrDefExt = wz!("txt");
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_EXPLORER | OFN_ENABLESIZING;
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 { return; }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    load_file(buf[..n].to_vec());
}

// ---------------------------------------------------------------- find / replace

fn pattern() -> Vec<u16> {
    logic::until_nul(&app().find_buf).to_vec()
}

fn fold(case: bool) -> Option<&'static [u16]> { if case { None } else { Some(logic::fold_table()) } }

fn search(down: bool) -> bool {
    let a = app();
    let p = pattern();
    if p.is_empty() { open_find(false); return false; }
    let case = a.fr.Flags & FR_MATCHCASE != 0;
    let (s, e) = get_sel();
    let found = with_text(|t| logic::find_in(t, &p, if down { e } else { s }, down, fold(case)));
    match found {
        Some(i) => { set_sel(i, i + p.len()); true }
        None => {
            let owner = if a.find_dlg != 0 { a.find_dlg } else { a.hwnd };
            msgbox(owner, &format!("Cannot find \"{}\"", String::from_utf16_lossy(&p)), MB_OK | MB_ICONINFORMATION);
            false
        }
    }
}

fn open_find(replace: bool) {
    let a = app();
    unsafe {
        if a.find_dlg != 0 {
            if a.find_is_replace == replace { SetFocus(a.find_dlg); return; }
            DestroyWindow(a.find_dlg);
            a.find_dlg = 0;
        }
        // Seed with a short single-line selection, like the original.
        let (s, e) = get_sel();
        if e > s {
            let sel = with_text(|t| logic::find_seed(&t[s.min(t.len())..e.min(t.len())]).map(|x| x.to_vec()));
            if let Some(sel) = sel {
                a.find_buf = [0; 256];
                a.find_buf[..sel.len()].copy_from_slice(&sel);
            }
        }
        a.fr = core::mem::zeroed();
        a.fr.lStructSize = core::mem::size_of::<FINDREPLACEW>() as u32;
        a.fr.hwndOwner = a.hwnd;
        a.fr.Flags = FR_DOWN | FR_HIDEWHOLEWORD | (a.fr.Flags & FR_MATCHCASE);
        a.fr.lpstrFindWhat = a.find_buf.as_mut_ptr();
        a.fr.wFindWhatLen = a.find_buf.len() as u16;
        a.fr.lpstrReplaceWith = a.repl_buf.as_mut_ptr();
        a.fr.wReplaceWithLen = a.repl_buf.len() as u16;
        a.find_is_replace = replace;
        a.find_dlg = if replace { ReplaceTextW(&mut a.fr) } else { FindTextW(&mut a.fr) };
    }
}

fn on_find_msg() {
    let a = app();
    let f = a.fr.Flags;
    if f & FR_DIALOGTERM != 0 { a.find_dlg = 0; return; }
    let down = f & FR_DOWN != 0;
    let case = f & FR_MATCHCASE != 0;
    if f & FR_FINDNEXT != 0 { search(down); return; }
    let p = pattern();
    let r = logic::until_nul(&a.repl_buf).to_vec();
    if f & FR_REPLACE != 0 {
        let (s, e) = get_sel();
        let selected_matches = e - s == p.len() && with_text(|t| logic::matches_at(t, s, &p, fold(case)));
        if selected_matches { replace_sel(&r); }
        search(true);
    } else if f & FR_REPLACEALL != 0 {
        if p.is_empty() { return; }
        let out = with_text(|t| logic::replace_all(t, &p, &r, fold(case)));
        match out {
            Some((o, _)) => unsafe {
                // One EM_REPLACESEL keeps Replace All as a single undo step and avoids O(n^2) edits.
                send(a.edit, EM_SETSEL, 0, -1);
                replace_sel(&o);
                set_sel(0, 0);
            },
            None => { msgbox(a.find_dlg, &format!("Cannot find \"{}\"", String::from_utf16_lossy(&p)), MB_OK | MB_ICONINFORMATION); }
        }
    }
}

// ---------------------------------------------------------------- Go To dialog

fn goto_template() -> Vec<u32> {
    let mut v: Vec<u16> = Vec::new();
    let push32 = |v: &mut Vec<u16>, x: u32| { v.push(x as u16); v.push((x >> 16) as u16); };
    let push_str = |v: &mut Vec<u16>, s: &str| { v.extend(s.encode_utf16()); v.push(0); };
    push32(&mut v, WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_SETFONT | DS_CENTER);
    push32(&mut v, 0);
    v.extend_from_slice(&[4, 0, 0, 180, 62]); // cdit, x, y, cx, cy
    v.extend_from_slice(&[0, 0]); // no menu, default class
    push_str(&mut v, "Go To Line");
    v.push(9);
    push_str(&mut v, "Segoe UI");
    let item = |v: &mut Vec<u16>, style: u32, x: u16, y: u16, cx: u16, cy: u16, id: u16, class: u16, text: &str| {
        if v.len() % 2 == 1 { v.push(0); }
        push32(v, style | WS_CHILD | WS_VISIBLE);
        push32(v, 0);
        v.extend_from_slice(&[x, y, cx, cy, id, 0xFFFF, class]);
        push_str(v, text);
        v.push(0);
    };
    item(&mut v, 0, 7, 7, 166, 9, 0xFFFF, 0x82, "&Line number:");
    item(&mut v, WS_BORDER | WS_TABSTOP | ES_NUMBER | ES_AUTOHSCROLL, 7, 18, 166, 13, 100, 0x81, "");
    item(&mut v, WS_TABSTOP | BS_DEFPUSHBUTTON, 69, 40, 50, 14, IDOK as u16, 0x80, "Go To");
    item(&mut v, WS_TABSTOP, 123, 40, 50, 14, IDCANCEL as u16, 0x80, "Cancel");
    if v.len() % 2 == 1 { v.push(0); }
    v.chunks(2).map(|c| c[0] as u32 | (c[1] as u32) << 16).collect()
}

unsafe extern "system" fn goto_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> isize {
    match m {
        WM_INITDIALOG => {
            SetDlgItemInt(h, 100, l as u32, 0);
            send(GetDlgItem(h, 100), EM_SETSEL, 0, -1);
            1
        }
        WM_COMMAND => match loword(w) as i32 {
            IDOK => {
                let mut ok = 0;
                let n = GetDlgItemInt(h, 100, &mut ok, 0);
                let max = send(app().edit, EM_GETFILELINECOUNT, 0, 0) as u32;
                if ok == 0 || n == 0 || n > max {
                    let t = wide("The line number is beyond the total number of lines");
                    MessageBoxW(h, t.as_ptr(), wz!("Notepad - Goto Line"), MB_OK);
                    send(GetDlgItem(h, 100), EM_SETSEL, 0, -1);
                    SetFocus(GetDlgItem(h, 100));
                } else {
                    EndDialog(h, n as isize);
                }
                1
            }
            IDCANCEL => { EndDialog(h, 0); 1 }
            _ => 0,
        },
        _ => 0,
    }
}

fn goto_line() {
    let a = app();
    let cur = unsafe { send(a.edit, EM_FILELINEFROMCHAR, send(a.edit, EM_GETCARETINDEX, 0, 0) as usize, 0) } + 1;
    let t = goto_template();
    let r = unsafe { DialogBoxIndirectParamW(a.hinst, t.as_ptr().cast(), a.hwnd, goto_proc, cur) };
    if r > 0 {
        let pos = unsafe { send(a.edit, EM_FILELINEINDEX, (r - 1) as usize, 0) };
        if pos >= 0 { set_sel(pos as usize, pos as usize); }
    }
}

// ---------------------------------------------------------------- misc commands

fn insert_time_date() {
    let mut t = [0u16; 128];
    let mut d = [0u16; 128];
    unsafe {
        let nt = GetTimeFormatEx(null(), TIME_NOSECONDS, null(), null(), t.as_mut_ptr(), 128).max(1) as usize - 1;
        let nd = GetDateFormatEx(null(), DATE_SHORTDATE, null(), null(), d.as_mut_ptr(), 128, null()).max(1) as usize - 1;
        let mut s: Vec<u16> = t[..nt].to_vec();
        s.push(b' ' as u16);
        s.extend_from_slice(&d[..nd]);
        replace_sel(&s);
    }
}

fn open_url(url: &str) {
    let u = wide(url);
    unsafe { ShellExecuteW(app().hwnd, wz!("open"), u.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

fn search_web() {
    let (s, e) = get_sel();
    if s == e { return; }
    let sel = with_text(|t| String::from_utf16_lossy(&t[s.min(t.len())..e.min(t.len()).min(s + 2048)]));
    open_url(&format!("https://www.bing.com/search?q={}", logic::url_query(&sel)));
}

fn choose_font() {
    let a = app();
    let h = -((a.s.point10 * dpi() as i32 + 360) / 720);
    let mut lf = logfont(h);
    let mut cf: CHOOSEFONTW = unsafe { core::mem::zeroed() };
    cf.lStructSize = core::mem::size_of::<CHOOSEFONTW>() as u32;
    cf.hwndOwner = a.hwnd;
    cf.lpLogFont = &mut lf;
    cf.Flags = CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_NOVERTFONTS;
    if unsafe { ChooseFontW(&mut cf) } == 0 { return; }
    a.s.face = lf.lfFaceName;
    a.s.point10 = cf.iPointSize.max(10);
    a.s.weight = lf.lfWeight;
    a.s.italic = lf.lfItalic;
    a.s.charset = lf.lfCharSet;
    a.s.pitch = lf.lfPitchAndFamily;
    apply_font();
}

fn new_window() {
    let mut buf = [0u16; 32768];
    let n = unsafe { GetModuleFileNameW(0, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let exe = String::from_utf16_lossy(&buf[..n]);
    let _ = std::process::Command::new(exe).spawn();
}

const ID_ABOUT_ICON: u16 = 100;
const ID_ABOUT_VIM: u16 = 101;

/// In-memory dialog template, built like the Go To one. Each item is
/// (style, x, y, cx, cy, id, class atom, text) in dialog units.
fn about_template() -> Vec<u32> {
    let mut v: Vec<u16> = Vec::new();
    let push32 = |v: &mut Vec<u16>, x: u32| { v.push(x as u16); v.push((x >> 16) as u16); };
    let push_str = |v: &mut Vec<u16>, s: &str| { v.extend(s.encode_utf16()); v.push(0); };
    let text = format!("{} (Rust rewrite)\nVersion {}\n\nA fast, dependency-free plain text editor.", APP_NAME, env!("APP_VERSION"));
    let items: [(u32, u16, u16, u16, u16, u16, u16, &str); 5] = [
        (SS_ICON, 10, 10, 21, 20, ID_ABOUT_ICON, 0x82, ""),
        (0, 42, 10, 170, 40, 0xFFFF, 0x82, &text),
        (BS_AUTOCHECKBOX | WS_TABSTOP, 42, 58, 170, 10, ID_ABOUT_VIM, 0x80, "&Vim keys"),
        (0, 54, 69, 158, 18, 0xFFFF, 0x82, "Modal editing: Esc for Normal mode, i to type, :w to save, :q to close."),
        (WS_TABSTOP | BS_DEFPUSHBUTTON, 162, 96, 50, 14, IDOK as u16, 0x80, "OK"),
    ];
    push32(&mut v, WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_SETFONT | DS_CENTER);
    push32(&mut v, 0);
    v.extend_from_slice(&[items.len() as u16, 0, 0, 222, 118]); // cdit, x, y, cx, cy
    v.extend_from_slice(&[0, 0]); // no menu, default class
    push_str(&mut v, &format!("About {}", APP_NAME));
    v.push(9);
    push_str(&mut v, "Segoe UI");
    for (style, x, y, cx, cy, id, class, text) in items {
        if v.len() % 2 == 1 { v.push(0); }
        push32(&mut v, style | WS_CHILD | WS_VISIBLE);
        push32(&mut v, 0);
        v.extend_from_slice(&[x, y, cx, cy, id, 0xFFFF, class]);
        push_str(&mut v, text);
        v.push(0);
    }
    if v.len() % 2 == 1 { v.push(0); }
    v.chunks(2).map(|c| c[0] as u32 | (c[1] as u32) << 16).collect()
}

unsafe extern "system" fn about_proc(h: HWND, m: u32, w: WPARAM, _l: LPARAM) -> isize {
    match m {
        WM_INITDIALOG => {
            send(GetDlgItem(h, ID_ABOUT_ICON as i32), STM_SETICON, LoadIconW(app().hinst, 1 as *const u16) as usize, 0);
            send(GetDlgItem(h, ID_ABOUT_VIM as i32), BM_SETCHECK, app().s.vim as usize, 0);
            1
        }
        WM_COMMAND => match (loword(w), hiword(w)) {
            (ID_ABOUT_VIM, BN_CLICKED) => {
                set_vim(send(GetDlgItem(h, ID_ABOUT_VIM as i32), BM_GETCHECK, 0, 0) == 1);
                1
            }
            (x, _) if x as i32 == IDOK || x as i32 == IDCANCEL => { EndDialog(h, 0); 1 }
            _ => 0,
        },
        _ => 0,
    }
}

fn about() {
    let a = app();
    let t = about_template();
    unsafe { DialogBoxIndirectParamW(a.hinst, t.as_ptr().cast(), a.hwnd, about_proc, 0) };
}

fn init_menu() {
    let a = app();
    let m = a.menu;
    unsafe {
        let (s, e) = get_sel();
        let has_sel = s != e;
        let has_text = GetWindowTextLengthW(a.edit) > 0;
        let en = |id: u16, on: bool| { EnableMenuItem(m, id as u32, if on { MF_ENABLED } else { MF_GRAYED }); };
        en(IDM_UNDO, send(a.edit, EM_CANUNDO, 0, 0) != 0);
        en(IDM_CUT, has_sel);
        en(IDM_COPY, has_sel);
        en(IDM_DELETE, has_sel);
        en(IDM_SEARCHWEB, has_sel);
        en(IDM_PASTE, IsClipboardFormatAvailable(CF_UNICODETEXT) != 0);
        en(IDM_FIND, has_text);
        en(IDM_FINDNEXT, has_text);
        en(IDM_FINDPREV, has_text);
        en(IDM_REPLACE, has_text);
        CheckMenuItem(m, IDM_WRAP as u32, if a.s.wrap { MF_CHECKED } else { MF_UNCHECKED });
        CheckMenuItem(m, IDM_STATUSBAR as u32, if a.s.status_bar { MF_CHECKED } else { MF_UNCHECKED });
    }
}

fn command(id: u16) {
    let a = app();
    unsafe {
        match id {
            IDM_NEW => if check_save() { new_document() },
            IDM_NEWWINDOW => new_window(),
            IDM_OPEN => open_dialog(),
            IDM_SAVE => { save(false); }
            IDM_SAVEAS => { save(true); }
            IDM_PAGESETUP => print::page_setup(),
            IDM_PRINT => print::print(true),
            IDM_EXIT => { PostMessageW(a.hwnd, WM_CLOSE, 0, 0); }
            IDM_UNDO => { send(a.edit, WM_UNDO, 0, 0); }
            IDM_CUT => { send(a.edit, WM_CUT, 0, 0); }
            IDM_COPY => { send(a.edit, WM_COPY, 0, 0); }
            IDM_PASTE => { send(a.edit, WM_PASTE, 0, 0); }
            IDM_DELETE => { send(a.edit, WM_CLEAR, 0, 0); }
            IDM_SEARCHWEB => search_web(),
            IDM_FIND => open_find(false),
            IDM_REPLACE => open_find(true),
            IDM_FINDNEXT => { search(true); }
            IDM_FINDPREV => { search(false); }
            IDM_GOTO => goto_line(),
            IDM_SELECTALL => { send(a.edit, EM_SETSEL, 0, -1); }
            IDM_TIMEDATE => insert_time_date(),
            IDM_WRAP => toggle_wrap(),
            IDM_FONT => choose_font(),
            IDM_STATUSBAR => show_status(!a.s.status_bar),
            IDM_ZOOMIN => set_zoom(logic::zoom_in(zoom_percent())),
            IDM_ZOOMOUT => set_zoom(logic::zoom_out(zoom_percent())),
            IDM_ZOOMRESET => set_zoom(100),
            IDM_HELP => open_url("https://www.bing.com/search?q=get+help+with+notepad+in+windows"),
            IDM_ABOUT => about(),
            _ => {}
        }
        if a.edit != 0 && id != IDM_EXIT && id != IDM_FIND && id != IDM_REPLACE { SetFocus(a.edit); }
    }
}

// ---------------------------------------------------------------- window

fn build_menu() -> HMENU {
    unsafe {
        let bar = CreateMenu();
        let add = |m: HMENU, id: u16, s: &str| { let w = wide(s); AppendMenuW(m, MF_STRING, id as usize, w.as_ptr()); };
        let sep = |m: HMENU| { AppendMenuW(m, MF_SEPARATOR, 0, null()); };
        let pop = |parent: HMENU, child: HMENU, s: &str| { let w = wide(s); AppendMenuW(parent, MF_POPUP, child as usize, w.as_ptr()); };

        let f = CreatePopupMenu();
        add(f, IDM_NEW, "&New\tCtrl+N");
        add(f, IDM_NEWWINDOW, "New &Window\tCtrl+Shift+N");
        add(f, IDM_OPEN, "&Open...\tCtrl+O");
        add(f, IDM_SAVE, "&Save\tCtrl+S");
        add(f, IDM_SAVEAS, "Save &As...\tCtrl+Shift+S");
        sep(f);
        add(f, IDM_PAGESETUP, "Page Set&up...");
        add(f, IDM_PRINT, "&Print...\tCtrl+P");
        sep(f);
        add(f, IDM_EXIT, "E&xit");
        pop(bar, f, "&File");

        let e = CreatePopupMenu();
        add(e, IDM_UNDO, "&Undo\tCtrl+Z");
        sep(e);
        add(e, IDM_CUT, "Cu&t\tCtrl+X");
        add(e, IDM_COPY, "&Copy\tCtrl+C");
        add(e, IDM_PASTE, "&Paste\tCtrl+V");
        add(e, IDM_DELETE, "De&lete\tDel");
        sep(e);
        add(e, IDM_SEARCHWEB, "&Search with Bing...\tCtrl+E");
        add(e, IDM_FIND, "&Find...\tCtrl+F");
        add(e, IDM_FINDNEXT, "Find &Next\tF3");
        add(e, IDM_FINDPREV, "Find Pre&vious\tShift+F3");
        add(e, IDM_REPLACE, "&Replace...\tCtrl+H");
        add(e, IDM_GOTO, "&Go To...\tCtrl+G");
        sep(e);
        add(e, IDM_SELECTALL, "Select &All\tCtrl+A");
        add(e, IDM_TIMEDATE, "Time/&Date\tF5");
        pop(bar, e, "&Edit");

        let o = CreatePopupMenu();
        add(o, IDM_WRAP, "&Word Wrap");
        add(o, IDM_FONT, "&Font...");
        pop(bar, o, "F&ormat");

        let v = CreatePopupMenu();
        let z = CreatePopupMenu();
        add(z, IDM_ZOOMIN, "Zoom &In\tCtrl+Plus");
        add(z, IDM_ZOOMOUT, "Zoom &Out\tCtrl+Minus");
        add(z, IDM_ZOOMRESET, "&Restore Default Zoom\tCtrl+0");
        pop(v, z, "&Zoom");
        add(v, IDM_STATUSBAR, "&Status Bar");
        pop(bar, v, "&View");

        let h = CreatePopupMenu();
        add(h, IDM_HELP, "View &Help");
        sep(h);
        add(h, IDM_ABOUT, "&About Notepad");
        pop(bar, h, "&Help");
        bar
    }
}

fn build_accel() -> HACCEL {
    let c = FVIRTKEY | FCONTROL;
    let cs = FVIRTKEY | FCONTROL | FSHIFT;
    let v = FVIRTKEY;
    let t = [
        ACCEL { fVirt: c, key: b'N' as u16, cmd: IDM_NEW },
        ACCEL { fVirt: cs, key: b'N' as u16, cmd: IDM_NEWWINDOW },
        ACCEL { fVirt: c, key: b'O' as u16, cmd: IDM_OPEN },
        ACCEL { fVirt: c, key: b'S' as u16, cmd: IDM_SAVE },
        ACCEL { fVirt: cs, key: b'S' as u16, cmd: IDM_SAVEAS },
        ACCEL { fVirt: c, key: b'P' as u16, cmd: IDM_PRINT },
        ACCEL { fVirt: c, key: b'E' as u16, cmd: IDM_SEARCHWEB },
        ACCEL { fVirt: c, key: b'F' as u16, cmd: IDM_FIND },
        ACCEL { fVirt: v, key: VK_F3, cmd: IDM_FINDNEXT },
        ACCEL { fVirt: FVIRTKEY | FSHIFT, key: VK_F3, cmd: IDM_FINDPREV },
        ACCEL { fVirt: c, key: b'H' as u16, cmd: IDM_REPLACE },
        ACCEL { fVirt: c, key: b'G' as u16, cmd: IDM_GOTO },
        ACCEL { fVirt: c, key: b'A' as u16, cmd: IDM_SELECTALL },
        ACCEL { fVirt: v, key: VK_F5, cmd: IDM_TIMEDATE },
        ACCEL { fVirt: c, key: VK_OEM_PLUS, cmd: IDM_ZOOMIN },
        ACCEL { fVirt: c, key: VK_ADD, cmd: IDM_ZOOMIN },
        ACCEL { fVirt: c, key: VK_OEM_MINUS, cmd: IDM_ZOOMOUT },
        ACCEL { fVirt: c, key: VK_SUBTRACT, cmd: IDM_ZOOMOUT },
        ACCEL { fVirt: c, key: b'0' as u16, cmd: IDM_ZOOMRESET },
        ACCEL { fVirt: c, key: VK_NUMPAD0, cmd: IDM_ZOOMRESET },
    ];
    unsafe { CreateAcceleratorTableW(t.as_ptr(), t.len() as i32) }
}

fn remember_placement() {
    let a = app();
    let mut wp: WINDOWPLACEMENT = unsafe { core::mem::zeroed() };
    wp.length = core::mem::size_of::<WINDOWPLACEMENT>() as u32;
    if unsafe { GetWindowPlacement(a.hwnd, &mut wp) } != 0 {
        let r = wp.rcNormalPosition;
        a.s.x = r.left; a.s.y = r.top; a.s.w = r.right - r.left; a.s.h = r.bottom - r.top;
        a.s.maximized = wp.showCmd == SW_SHOWMAXIMIZED as u32;
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let a = app();
    if m == a.fr_msg && a.fr_msg != 0 { on_find_msg(); return 0; }
    match m {
        WM_SIZE => { if a.edit != 0 { layout(); } 0 }
        WM_SETFOCUS => { if a.edit != 0 { SetFocus(a.edit); } 0 }
        WM_INITMENUPOPUP => { init_menu(); 0 }
        WM_COMMAND => {
            if l != 0 && l == a.edit {
                match hiword(w) {
                    EN_CHANGE => {
                        let modified = send(a.edit, EM_GETMODIFY, 0, 0) != 0;
                        if modified != a.title_dirty { update_title(); }
                    }
                    EN_ERRSPACE | EN_MAXTEXT => {
                        msgbox(h, "Not enough memory available to complete this operation.", MB_OK | MB_ICONERROR);
                    }
                    _ => {}
                }
                return 0;
            }
            command(loword(w));
            0
        }
        WM_DROPFILES => {
            let hdrop = w as HANDLE;
            let mut buf = vec![0u16; 32768];
            let n = DragQueryFileW(hdrop, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
            DragFinish(hdrop);
            SetForegroundWindow(h);
            if n > 0 && check_save() { load_file(buf[..n].to_vec()); }
            0
        }
        WM_DPICHANGED => {
            let r = &*(l as *const RECT);
            SetWindowPos(h, 0, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            apply_font();
            layout();
            0
        }
        WM_QUERYENDSESSION => check_save() as isize,
        WM_CLOSE => {
            if check_save() {
                remember_placement();
                settings::save(&a.s);
                DestroyWindow(h);
            }
            0
        }
        WM_DESTROY => {
            if a.caret_hook != 0 { UnhookWinEvent(a.caret_hook); a.caret_hook = 0; }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(h, m, w, l),
    }
}

/// Mimic the original's command line: everything after the exe is one path
/// (quotes stripped); a leading /p or /P prints it to the default printer.
fn parse_cmdline() -> (bool, Option<Vec<u16>>) {
    let raw = unsafe {
        let p = GetCommandLineW();
        if p.is_null() { return (false, None); }
        let mut n = 0;
        while *p.add(n) != 0 { n += 1; }
        core::slice::from_raw_parts(p, n)
    };
    let (print, path) = logic::split_cmdline(raw);
    // OsString keeps unpaired surrogates, which are legal in NTFS names.
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let path = path.map(|p| match std::path::absolute(std::ffi::OsString::from_wide(&p)) {
        Ok(abs) => abs.as_os_str().encode_wide().collect(),
        Err(_) => p,
    });
    (print, path)
}

fn exists(p: &[u16]) -> bool {
    let mut z = p.to_vec();
    z.push(0);
    unsafe { GetFileAttributesW(z.as_ptr()) != INVALID_FILE_ATTRIBUTES }
}

fn main() {
    unsafe {
        let hinst = GetModuleHandleW(null());
        *APP.0.get() = Some(App {
            hinst, hwnd: 0, edit: 0, status: 0, menu: 0, accel: 0, find_dlg: 0, find_is_replace: false,
            fr_msg: 0, fr: core::mem::zeroed(), find_buf: [0; 256], repl_buf: [0; 256], font: 0,
            s: settings::load(), path: Vec::new(), encoding: Encoding::Utf8, eol: EC_ENDOFLINE_CRLF,
            title_dirty: false, last_status: (-1, -1, 0), edit_proc: 0, caret_hook: 0, dev_mode: 0, dev_names: 0,
            vim: None, vim_title: false, cell: (8, 16), edit_depth: 0,
        });
        let a = app();
        a.fr.Flags = FR_DOWN;

        // Icon group 1 is embedded by build.rs. With hIconSm = 0, Windows picks the
        // small (title bar) size from the same group.
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32, style: 0, lpfnWndProc: wndproc,
            cbClsExtra: 0, cbWndExtra: 0, hInstance: hinst, hIcon: LoadIconW(hinst, 1 as *const u16),
            hCursor: LoadCursorW(0, IDC_ARROW), hbrBackground: 6 /* COLOR_WINDOW+1 */,
            lpszMenuName: null(), lpszClassName: wz!("NotepadRs"), hIconSm: 0,
        };
        RegisterClassExW(&wc);
        a.menu = build_menu();
        a.accel = build_accel();
        // A saved position on a monitor that has since gone away would open
        // the window off-screen; let Windows place it instead.
        if a.s.x != CW_USEDEFAULT {
            let r = RECT { left: a.s.x, top: a.s.y, right: a.s.x.saturating_add(a.s.w), bottom: a.s.y.saturating_add(a.s.h) };
            if MonitorFromRect(&r, 0 /* MONITOR_DEFAULTTONULL */) == 0 { a.s.forget_position(); }
        }
        let s = &a.s;
        // WS_EX_ACCEPTFILES instead of DragAcceptFiles: keeps shell32 off the startup path.
        a.hwnd = CreateWindowExW(WS_EX_ACCEPTFILES, wz!("NotepadRs"), wz!(""), WS_OVERLAPPEDWINDOW,
                                 s.x, s.y, s.w, s.h, 0, a.menu, hinst, null_mut());
        if a.hwnd == 0 { return; }
        a.edit = create_edit();
        apply_font();
        if a.s.vim { a.vim = Some(Box::default()); }
        a.fr_msg = RegisterWindowMessageW(wz!("commdlg_FindReplace"));

        let (print_mode, file) = parse_cmdline();
        new_document();
        if let Some(mut p) = file {
            if !exists(&p) {
                // Like the original: "foo" falls back to "foo.txt" if that exists.
                let mut with_txt = p.clone();
                with_txt.extend(".txt".encode_utf16());
                let has_ext = { let s = String::from_utf16_lossy(&p); std::path::Path::new(&s).extension().is_some() };
                if !has_ext && exists(&with_txt) { p = with_txt; }
            }
            if exists(&p) {
                load_file(p);
            } else if !print_mode {
                let name = String::from_utf16_lossy(&p);
                match msgbox(a.hwnd, &fmt_name("Cannot find the %% file.\n\nDo you want to create a new file?", &name), MB_YESNOCANCEL | MB_ICONWARNING) {
                    IDYES => {
                        let mut z = p.clone(); z.push(0);
                        if text::write_file(&z, &[]).is_ok() { a.path = p; update_title(); }
                        else { msgbox(a.hwnd, &fmt_name("Cannot create the %% file.\n\nMake sure that the path and file name are correct.", &name), MB_OK | MB_ICONERROR); }
                    }
                    IDNO => {}
                    _ => return,
                }
            }
            if print_mode {
                print::print(false);
                return;
            }
        }

        if a.s.status_bar { show_status(true); }
        ShowWindow(a.hwnd, if a.s.maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        layout();
        SetFocus(a.edit);

        let mut msg: MSG = core::mem::zeroed();
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            let a = app();
            if a.find_dlg != 0 && IsDialogMessageW(a.find_dlg, &msg) != 0 { continue; }
            if TranslateAcceleratorW(a.hwnd, a.accel, &msg) != 0 { continue; }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

// Used by print.rs
pub fn app_hwnd() -> HWND { app().hwnd }
pub fn app_title() -> String { display_name() }
pub fn app_margins() -> &'static mut RECT { &mut app().s.margins }
pub fn app_devices() -> (&'static mut HANDLE, &'static mut HANDLE) { let a = app(); (&mut a.dev_mode, &mut a.dev_names) }
pub fn app_text_for_print(selection_only: bool) -> Vec<u16> {
    let (s, e) = get_sel();
    with_text(|t| if selection_only { t[s.min(t.len())..e.min(t.len())].to_vec() } else { t.to_vec() })
}
pub fn app_has_selection() -> bool { let (s, e) = get_sel(); s != e }
pub fn app_msgbox(t: &str) { msgbox(app().hwnd, t, MB_OK | MB_ICONERROR); }
