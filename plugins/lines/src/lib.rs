//! Line numbers for n7e pad: `plugins\lines.dll`.
//!
//! The numbers go in a strip of the edit control's non-client area, left of
//! its text (`WM_NCCALCSIZE`), so the host's layout stays as it is and the
//! control can't paint over them: it draws the line being typed without a
//! `WM_PAINT`, and that would wipe a number kept in its own margin. The plugin
//! subclasses the control to see every message, including those sent inside
//! its own modal loops (a scroll-bar drag), which `on_message` never gets.
//! After each one it redraws the numbers if what they show has changed
//! (`Key`). Questions go straight to the Edit class's own window procedure
//! (`q`), skipping the host and the other plugins.
//!
//! Another plugin (Vim keys' `:set number`, `:set relativenumber`) chooses
//! the numbering with the `msg::LINE_NUMBERS_MSG` window message.

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::ptr::null;
use n7e_plugin_api::msg::{LINE_NUMBERS_MSG, NUMBERS_ON, NUMBERS_RELATIVE};
use n7e_plugin_api::*;

/// HWND, HDC, HFONT and other handles.
type H = isize;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }

/// LOGFONTW: lfHeight, then 88 bytes passed through unchanged.
#[repr(C)]
struct LogFont { height: i32, rest: [u8; 88] }

#[link(name = "user32")]
extern "system" {
    fn SetWindowLongPtrW(h: H, index: i32, v: isize) -> isize;
    fn GetWindowLongPtrW(h: H, index: i32) -> isize;
    fn GetWindowLongW(h: H, index: i32) -> i32;
    fn GetClassLongPtrW(h: H, index: i32) -> usize;
    fn CallWindowProcW(f: isize, h: H, m: u32, w: usize, l: isize) -> isize;
    fn SetWindowPos(h: H, after: H, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn GetWindowRect(h: H, r: *mut Rect) -> i32;
    fn GetClientRect(h: H, r: *mut Rect) -> i32;
    fn GetWindowDC(h: H) -> H;
    fn ReleaseDC(h: H, dc: H) -> i32;
    fn FillRect(dc: H, r: *const Rect, brush: H) -> i32;
    fn GetSysColorBrush(i: i32) -> H;
    fn GetSysColor(i: i32) -> u32;
    fn RegisterWindowMessageA(name: *const u8) -> u32;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateFontIndirectW(lf: *const LogFont) -> H;
    fn GetObjectW(h: H, n: i32, out: *mut c_void) -> i32;
    fn DeleteObject(h: H) -> i32;
    fn SelectObject(dc: H, h: H) -> H;
    /// TEXTMETRICW is 60 bytes; tmHeight comes first.
    fn GetTextMetricsW(dc: H, tm: *mut [i32; 15]) -> i32;
    fn GetTextExtentPoint32W(dc: H, s: *const u16, n: i32, size: *mut [i32; 2]) -> i32;
    fn CreateCompatibleDC(dc: H) -> H;
    fn CreateCompatibleBitmap(dc: H, w: i32, h: i32) -> H;
    fn BitBlt(dst: H, x: i32, y: i32, w: i32, h: i32, src: H, sx: i32, sy: i32, rop: u32) -> i32;
    fn DeleteDC(dc: H) -> i32;
    fn IntersectClipRect(dc: H, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    fn SetBkMode(dc: H, mode: i32) -> i32;
    fn SetTextColor(dc: H, c: u32) -> u32;
    fn SetTextAlign(dc: H, align: u32) -> u32;
    fn TextOutW(dc: H, x: i32, y: i32, s: *const u16, n: i32) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalLock(h: H) -> *const u16;
    fn LocalUnlock(h: H) -> i32;
}

const WM_SETTEXT: u32 = 0x000C;
const WM_GETTEXTLENGTH: u32 = 0x000E;
const WM_GETFONT: u32 = 0x0031;
const WM_NCDESTROY: u32 = 0x0082;
const WM_NCCALCSIZE: u32 = 0x0083;
const WM_NCPAINT: u32 = 0x0085;
const EM_GETRECT: u32 = 0x00B2;
const EM_GETLINECOUNT: u32 = 0x00BA;
const EM_LINEINDEX: u32 = 0x00BB;
const EM_GETHANDLE: u32 = 0x00BD;
const EM_LINEFROMCHAR: u32 = 0x00C9;
const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
const EM_POSFROMCHAR: u32 = 0x00D6;
const EM_GETZOOM: u32 = 0x04E0;
const EM_GETCARETINDEX: u32 = 0x1512;
const EM_FILELINEFROMCHAR: u32 = 0x1513;
const EM_GETFILELINECOUNT: u32 = 0x1517;
const GWLP_WNDPROC: i32 = -4;
const GWL_STYLE: i32 = -16;
const GCLP_WNDPROC: i32 = -24;
const ES_AUTOHSCROLL: u32 = 0x80;
const SWP_NOSIZE: u32 = 0x01;
const SWP_NOMOVE: u32 = 0x02;
const SWP_NOZORDER: u32 = 0x04;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_FRAMECHANGED: u32 = 0x20;
const COLOR_BTNFACE: i32 = 15;
const COLOR_3DLIGHT: i32 = 22;
const COLOR_GRAYTEXT: i32 = 17;
const TRANSPARENT: i32 = 1;
const TA_LEFT: u32 = 0;
const TA_RIGHT: u32 = 2;
const SRCCOPY: u32 = 0x00CC_0020;

/// What the numbers on screen depend on: the first line in view, the number
/// of lines (with Word Wrap, lines on screen), the zoom and the font; with
/// relative numbers also the caret's line (of the file), else -1. In a large
/// file the control holds a section: the lines before it (usize::MAX: still
/// being counted) and the lines of the whole file, as `HostApi::first_line`
/// gives them; both 0 otherwise.
#[derive(Clone, Copy, PartialEq)]
struct Key { top: isize, lines: isize, zoom: (i32, i32), font: H, caret: isize, before: usize, all: usize }

/// Matches no real state, so the next `sync` redraws.
const STALE: Key = Key { top: -1, lines: -1, zoom: (-1, -1), font: -1, caret: -2, before: 0, all: 0 };

struct State {
    host: &'static HostApi,
    /// The control subclassed (0: none), its procedure before that, and the
    /// Edit class's own.
    edit: H,
    prev: isize,
    stock: isize,
    wrap: bool,
    /// The strip's width, and what the numbers in it show.
    width: i32,
    key: Key,
    /// The numbers' font: the text font at the control's zoom, made for `font_for`.
    font: H,
    font_for: (H, (i32, i32)),
    digit_w: i32,
    line_h: i32,
    /// Messages the subclass is inside of; the strip is resized only outside them all.
    depth: u32,
    /// In `sync`: what it sends the control comes back through the subclass.
    busy: bool,
    /// `NUMBERS_*` flags, and the registered message that sets them.
    mode: usize,
    mode_msg: u32,
}

struct Global(UnsafeCell<Option<State>>);
unsafe impl Sync for Global {}
static STATE: Global = Global(UnsafeCell::new(None));

/// Everything runs on the UI thread.
fn st() -> &'static mut State { unsafe { (*STATE.0.get()).as_mut().unwrap_unchecked() } }

static PLUGIN: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Line numbers"),
    on_message,
    on_document_loaded,
    shutdown,
    on_command: None,
    on_menu: None,
    on_closing: None,
    find_label: Utf8::EMPTY,
    find: None,
};

/// # Safety
/// `host` must be null or point to a `HostApi` that outlives the plugin.
#[no_mangle]
pub unsafe extern "C" fn n7e_plugin_init(host: *const HostApi, api_version: u32) -> *const PluginApi {
    if host.is_null() || api_version != API_VERSION { return null(); }
    let host = &*host;
    // Needs edit_window, the last field before the undo history's.
    if host.version != API_VERSION || (host.size as usize) < core::mem::offset_of!(HostApi, redo) { return null(); }
    *STATE.0.get() = Some(State {
        host, edit: 0, prev: 0, stock: 0, wrap: false, width: 0, key: STALE,
        font: 0, font_for: (0, (0, 0)), digit_w: 1, line_h: 1, depth: 0, busy: false,
        mode: NUMBERS_ON, mode_msg: RegisterWindowMessageA(LINE_NUMBERS_MSG.as_ptr()),
    });
    &PLUGIN
}

// Both only look for a new control (at startup, and after Word Wrap replaces
// it); messages are left to the other plugins and the control.
extern "C" fn on_message(_: u32, _: usize, _: isize, _: *mut isize) -> bool { attach(); false }
extern "C" fn on_document_loaded() { attach(); }
extern "C" fn shutdown() {}

/// Subclass the edit control if it is new, and number it.
fn attach() {
    let s = st();
    let h = (s.host.edit_window)(s.host.ctx) as H;
    if h == 0 || h == s.edit { return; }
    unsafe {
        // A document shown again has its control subclassed already; `prev`
        // (the host's procedure) is the same for every control.
        let ours = subclass as *const () as isize;
        if GetWindowLongPtrW(h, GWLP_WNDPROC) != ours { s.prev = SetWindowLongPtrW(h, GWLP_WNDPROC, ours); }
        s.stock = GetClassLongPtrW(h, GCLP_WNDPROC) as isize;
        s.wrap = GetWindowLongW(h, GWL_STYLE) as u32 & ES_AUTOHSCROLL == 0;
    }
    s.edit = h;
    s.width = 0;
    s.key = STALE;
    sync();
}

unsafe extern "system" fn subclass(h: H, m: u32, w: usize, l: isize) -> isize {
    let s = st();
    // Word Wrap subclasses the new control before the old one goes; both had
    // the host's procedure before ours.
    let prev = s.prev;
    if h != s.edit { return CallWindowProcW(prev, h, m, w, l); }
    match m {
        WM_NCCALCSIZE => {
            let r = CallWindowProcW(prev, h, m, w, l);
            // The client rectangle comes back in the first RECT, whatever `w` says.
            let c = &mut *(l as *mut Rect);
            c.left = (c.left + st().width).min(c.right);
            r
        }
        WM_NCPAINT => {
            let r = CallWindowProcW(prev, h, m, w, l);
            paint(key());
            r
        }
        WM_NCDESTROY => {
            s.edit = 0;
            CallWindowProcW(prev, h, m, w, l)
        }
        _ if m == s.mode_msg && m != 0 => {
            s.mode = w;
            s.key = STALE;
            sync();
            1
        }
        _ => {
            if m == WM_SETTEXT && s.wrap && l != 0 { make_room(l as *const u16); }
            st().depth += 1;
            let r = CallWindowProcW(prev, h, m, w, l);
            st().depth -= 1;
            sync();
            r
        }
    }
}

/// Ask the stock control something, past the host and the plugins.
fn q(m: u32, w: usize, l: isize) -> isize {
    let s = st();
    unsafe { CallWindowProcW(s.stock, s.edit, m, w, l) }
}

fn key() -> Key {
    let (mut n, mut d) = (0i32, 0i32);
    q(EM_GETZOOM, &mut n as *mut i32 as usize, &mut d as *mut i32 as isize);
    let caret = if st().mode & NUMBERS_RELATIVE == 0 { -1 } else {
        q(if st().wrap { EM_FILELINEFROMCHAR } else { EM_LINEFROMCHAR }, q(EM_GETCARETINDEX, 0, 0) as usize, 0)
    };
    let host = st().host;
    let mut all = 0;
    // An older host has no large files.
    let before = if (host.size as usize) <= core::mem::offset_of!(HostApi, first_line) { 0 } else { (host.first_line)(host.ctx, &mut all) };
    Key { top: q(EM_GETFIRSTVISIBLELINE, 0, 0), lines: q(EM_GETLINECOUNT, 0, 0), zoom: (n, d), font: q(WM_GETFONT, 0, 0), caret, before, all }
}

/// After a message: widen or narrow the strip and redraw, if the numbers changed.
fn sync() {
    let s = st();
    if s.edit == 0 || s.busy { return; }
    let (k, old) = (key(), s.key);
    if k == old { return; }
    if (k.lines, k.zoom, k.font, k.all) != (old.lines, old.zoom, old.font, old.all) {
        // Lines of the file, not on screen: the numbers go no higher, and
        // `make_room` counts the same way.
        let w = width(k.all.max(q(EM_GETFILELINECOUNT, 0, 0).max(0) as usize), k.zoom);
        if w != st().width {
            // Not while the control is inside a message: it may be midway through
            // a change. Left stale, the key brings us back after the outermost one.
            if st().depth > 0 { return; }
            st().busy = true;
            set_width(w);
            st().busy = false;
        }
    }
    // A new width wraps the text again.
    let k = key();
    st().key = k;
    paint(k);
}

/// With Word Wrap, a new width lays all the text out again, which takes
/// seconds in a big file. So the strip grows for a document before it goes in
/// rather than after (narrowing waits until after: the old text is laid out
/// again either way, and is likelier to be the big one then).
fn make_room(text: *const u16) {
    let t = unsafe { until_nul(text) };
    let w = width(count_lines(t), key().zoom);
    if w > st().width { set_width(w); }
}

/// The strip for `lines` lines: their digits, one digit's space before them
/// and one after; none with numbering off.
fn width(lines: usize, zoom: (i32, i32)) -> i32 {
    if st().mode & (NUMBERS_ON | NUMBERS_RELATIVE) == 0 { return 0; }
    font(zoom);
    (number_digits(lines) as i32 + 2).saturating_mul(st().digit_w)
}

/// Through the host, which then sees whether the scroll bars changed.
fn set_width(w: i32) {
    st().width = w;
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
    unsafe { SetWindowPos(st().edit, 0, 0, 0, 0, 0, flags) };
}

/// The text font at the control's zoom (numerator, denominator; 0 for none),
/// made again only when either changes.
fn font(zoom: (i32, i32)) -> H {
    let base = q(WM_GETFONT, 0, 0);
    let s = st();
    if s.font != 0 && s.font_for == (base, zoom) { return s.font; }
    unsafe {
        let mut lf: LogFont = core::mem::zeroed();
        GetObjectW(base, core::mem::size_of::<LogFont>() as i32, &mut lf as *mut LogFont as *mut c_void);
        if zoom.0 > 0 && zoom.1 > 0 { lf.height = (lf.height as i64 * zoom.0 as i64 / zoom.1 as i64) as i32; }
        lf.height = lf.height.min(-1);
        let f = CreateFontIndirectW(&lf);
        let dc = GetWindowDC(s.edit);
        let old = SelectObject(dc, f);
        let mut size = [0i32; 2];
        GetTextExtentPoint32W(dc, [b'0' as u16].as_ptr(), 1, &mut size);
        let mut tm = [0i32; 15];
        GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        ReleaseDC(s.edit, dc);
        if s.font != 0 { DeleteObject(s.font); }
        s.font = f;
        s.font_for = (base, zoom);
        s.digit_w = size[0].max(1);
        s.line_h = tm[0].max(1);
        f
    }
}

/// Draw the strip through a bitmap, so scrolling doesn't flicker. The control
/// has no border, so the strip starts at the window's top left and client y
/// is window y.
fn paint(k: Key) {
    let (e, gw) = (st().edit, st().width);
    let (mut win, mut client) = (Rect::default(), Rect::default());
    unsafe {
        GetWindowRect(e, &mut win);
        GetClientRect(e, &mut client);
    }
    let h = win.bottom - win.top;
    if gw <= 0 || h <= 0 { return; }
    let font = font(k.zoom);
    let digit_w = st().digit_w;
    unsafe {
        let dc = GetWindowDC(e);
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, gw, h);
        let old_bmp = SelectObject(mem, bmp);
        // Shaded like the window's other chrome, with a line down its edge,
        // so the numbers read as apart from the text.
        FillRect(mem, &Rect { left: 0, top: 0, right: gw, bottom: h }, GetSysColorBrush(COLOR_BTNFACE));
        FillRect(mem, &Rect { left: gw - 1, top: 0, right: gw, bottom: h }, GetSysColorBrush(COLOR_3DLIGHT));
        // Beside the horizontal scroll bar, below the text: no numbers.
        IntersectClipRect(mem, 0, 0, gw, client.bottom);
        let old_font = SelectObject(mem, font);
        SetBkMode(mem, TRANSPARENT);
        SetTextColor(mem, GetSysColor(COLOR_GRAYTEXT));
        draw_numbers(mem, k, gw - digit_w, client.bottom);
        SelectObject(mem, old_font);
        BitBlt(dc, 0, 0, gw, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old_bmp);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(e, dc);
    }
}

/// Number the lines in view, right-aligned at `x`. Only lines on screen are
/// looked at, so the cost doesn't grow with the document. With Word Wrap only
/// the first part of each line of the file gets a number.
unsafe fn draw_numbers(dc: H, k: Key, x: i32, h: i32) {
    if k.lines <= 0 || k.top < 0 { return; }
    let len = q(WM_GETTEXTLENGTH, 0, 0).max(0) as usize;
    let line_start = |line: isize| q(EM_LINEINDEX, line as usize, 0);
    // Where a line is on screen; None for the empty line after a final line break.
    let y_of = |line: isize| -> Option<i32> {
        let i = line_start(line);
        if i < 0 || i as usize >= len { return None; }
        let p = q(EM_POSFROMCHAR, i as usize, 0);
        if p == -1 { None } else { Some((p as usize >> 16) as u16 as i16 as i32) }
    };
    // Lines are all the same height: measure it from the top two.
    let y0 = y_of(k.top).unwrap_or_else(|| {
        let mut r = Rect::default();
        q(EM_GETRECT, 0, &mut r as *mut Rect as isize);
        r.top
    });
    let lh = match if k.top + 1 < k.lines { y_of(k.top + 1) } else { None } {
        Some(y1) if y1 > y0 => y1 - y0,
        _ => st().line_h,
    };
    let rows = ((h - y0).max(0) + lh - 1) / lh;
    let rows = (rows as isize).min(k.lines - k.top);
    let mut buf = [0u16; 20];
    let (number, left_x) = (st().mode & NUMBERS_ON != 0, st().digit_w);
    // `line` counts from 0.
    let mut draw = |row: isize, line: usize| {
        let (n, left) = label(line, k.caret, number);
        // Its own number, not its distance from the caret: the file's, once known.
        let own = k.caret < 0 || left;
        if own && k.before == usize::MAX { return; }
        let n = if own { n + k.before } else { n };
        let s = number_text(n, &mut buf);
        SetTextAlign(dc, if left { TA_LEFT } else { TA_RIGHT });
        TextOutW(dc, if left { left_x } else { x }, y0 + row as i32 * lh, s.as_ptr(), s.len() as i32);
    };
    if !st().wrap {
        for row in 0..rows { draw(row, (k.top + row) as usize); }
        return;
    }
    // The file line the top row belongs to (0-based); it may carry on from above.
    let mut line = q(EM_FILELINEFROMCHAR, line_start(k.top).max(0) as usize, 0).max(0) as usize;
    let hbuf = q(EM_GETHANDLE, 0, 0);
    let p = LocalLock(hbuf);
    let t: &[u16] = if p.is_null() { &[] } else { core::slice::from_raw_parts(p, len) };
    for row in 0..rows {
        let i = line_start(k.top + row);
        if i < 0 { break; }
        if starts_line(t, i as usize) {
            if row > 0 { line += 1; }
            draw(row, line);
        }
    }
    LocalUnlock(hbuf);
}

// ---------------------------------------------------------------- pure helpers

const CR: u16 = 13;
const LF: u16 = 10;

/// # Safety
/// `p` must point to NUL-terminated text that outlives the slice.
unsafe fn until_nul<'a>(p: *const u16) -> &'a [u16] {
    let mut n = 0;
    while *p.add(n) != 0 { n += 1; }
    core::slice::from_raw_parts(p, n)
}

/// Digits to make room for, given the line count: at least two, so the
/// strip doesn't widen at the tenth line.
fn number_digits(lines: usize) -> u32 {
    let (mut d, mut n) = (1, lines);
    while n >= 10 { n /= 10; d += 1; }
    d.max(2)
}

/// Lines in a document: one more than its line breaks, CRLF counting once.
fn count_lines(t: &[u16]) -> usize {
    let mut n = 1;
    for (i, &c) in t.iter().enumerate() {
        if c == LF || (c == CR && t.get(i + 1) != Some(&LF)) { n += 1; }
    }
    n
}

/// Whether a line on screen that starts at `i` starts a line of the file,
/// rather than carrying on one that Word Wrap broke. Every line ending the
/// control accepts (CRLF, LF, CR) ends in CR or LF.
fn starts_line(t: &[u16], i: usize) -> bool {
    i == 0 || !matches!(t.get(i - 1), Some(&c) if c != LF && c != CR)
}

/// What line `line` (from 0) shows when the caret is on line `caret` (-1: not
/// relative): (number, left-aligned). Relative numbers count from the caret's
/// line, which shows 0, or its own number, left-aligned, with 'number' on too.
fn label(line: usize, caret: isize, number: bool) -> (usize, bool) {
    if caret < 0 { return (line + 1, false); }
    let d = (line as isize - caret).unsigned_abs();
    if d == 0 && number { (line + 1, true) } else { (d, false) }
}

/// `n` in decimal, without allocating: every visible number is drawn on each repaint.
fn number_text(mut n: usize, buf: &mut [u16; 20]) -> &[u16] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' as u16 + (n % 10) as u16;
        n /= 10;
        if n == 0 { break; }
    }
    &buf[i..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }

    #[test]
    fn digits() {
        assert_eq!([0, 1, 9, 10, 99, 100, 999, 1000, usize::MAX].map(number_digits), [2, 2, 2, 2, 2, 3, 3, 4, 20]);
    }

    #[test]
    fn lines() {
        for (s, n) in [("", 1), ("a", 1), ("a\n", 2), ("a\r\nb", 2), ("a\rb\nc", 3), ("\r\r\n\n", 4)] {
            assert_eq!(count_lines(&w(s)), n, "{s:?}");
        }
        let z = w("a\nb\0");
        assert_eq!(count_lines(unsafe { until_nul(z.as_ptr()) }), 2);
    }

    #[test]
    fn line_starts() {
        let t = w("ab\r\ncd\re\nf");
        let starts: Vec<usize> = (0..=t.len()).filter(|&i| starts_line(&t, i)).collect();
        assert_eq!(starts, [0, 3, 4, 7, 9]);
    }

    /// Vim's table under `:help number_relativenumber`, caret on the third line.
    #[test]
    fn labels() {
        let col = |caret, number| (0..4).map(|l| label(l, caret, number)).collect::<Vec<_>>();
        assert_eq!(col(-1, true), [(1, false), (2, false), (3, false), (4, false)]);
        assert_eq!(col(2, false), [(2, false), (1, false), (0, false), (1, false)]);
        assert_eq!(col(2, true), [(2, false), (1, false), (3, true), (1, false)]);
    }

    #[test]
    fn numbers() {
        let mut buf = [0; 20];
        for n in [0, 7, 1234, usize::MAX] {
            assert_eq!(String::from_utf16(number_text(n, &mut buf)).unwrap(), n.to_string());
        }
    }
}
