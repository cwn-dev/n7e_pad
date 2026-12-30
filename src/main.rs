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
mod columns;
mod document;
mod filedlg;
mod large;
mod logic;
mod pieces;
mod sections;
mod settings;
mod text;
mod plugins;
mod replace;
mod undo;
mod watch;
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
// n7e pad's own commands (v2), numbered clear of the original's.
const IDM_OUTDENT: u16 = n7e_plugin_api::CMD_OUTDENT as u16; // Shift+Tab
const IDM_REDO: u16 = 1002; // Edit > Redo
const IDM_CLOSE: u16 = n7e_plugin_api::CMD_CLOSE as u16; // File > Close, Ctrl+F4
const IDM_LASTDOC: u16 = n7e_plugin_api::CMD_LAST_DOC as u16; // Ctrl+Tab
const IDM_CLOSE_LAST: u16 = 1005; // Ctrl+W: Close, or the window on the last document
const IDM_PREFERENCES: u16 = 1006; // Edit > Preferences: open the config file
use n7e_plugin_api::{CARET_BAR, CARET_BLOCK, CARET_UNDERLINE};

/// n7e pad's own messages to the edit control, which the control itself
/// doesn't know: redo, and whether there is anything to redo. The numbers are
/// RichEdit's `EM_REDO` and `EM_CANREDO`, so the end-to-end tests and other
/// programs can use them as they would there (`WM_UNDO`, `EM_UNDO` and
/// `EM_CANUNDO` keep their usual meaning, answered from n7e pad's history).
pub const EM_REDO: u32 = WM_USER + 84;
pub const EM_CANREDO: u32 = WM_USER + 85;

const ID_EDIT: isize = 15; // same control id as the original (0xf)
const ID_STATUS: isize = 16;
/// The check box a plugin's search mode adds to the Find dialogs, clear of comdlg32's ids.
const ID_FIND_MODE: i32 = 0x7E00;

/// Posted by the watcher, or once what put a check off is over: has another
/// program changed the file?
const WM_CHECK_FILE: u32 = WM_APP + 1;
/// Posted to itself once another process's file is taken (`App.forwarded`): open it.
const WM_OPEN_FORWARDED: u32 = WM_APP + 2;
/// `WM_COPYDATA`'s `dwData` for a file handed over by another n7e pad (issue 45).
const COPYDATA_OPEN: usize = 0x6E37_0045;
/// Files go to the window already open only where this plugin is (and has loaded).
const SESSIONS_DLL: &str = "sessions.dll";
/// Retries `WM_OPEN_FORWARDED` while the window is busy.
const TIMER_FORWARDED: usize = 0x45;
/// Posted by a large file's scan (large.rs): it has counted more lines, or all.
const WM_SCANNED: u32 = WM_APP + 3;
/// Retries `WM_SCANNED` while a plugin callback runs.
const TIMER_SCANNED: usize = 0x46;
/// Goes on with a search through a large file.
const TIMER_SEARCH: usize = 0x47;

const APP_NAME: &str = "n7e_pad";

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
    /// The settings as last read from or written to the config file, so
    /// saving writes only what changed (`settings::save` updates it).
    s_saved: settings::Settings,
    path: Vec<u16>, // full path without NUL; empty == Untitled
    encoding: Encoding,
    eol: usize,
    title_dirty: bool,
    last_status: (isize, isize, u32),
    edit_proc: usize,
    caret_hook: isize,
    /// Nesting of calls into the stock edit control's window procedure.
    edit_depth: u32,
    /// Loaded plugins, in load order (plugins.rs).
    plugins: Vec<&'static n7e_plugin_api::PluginApi>,
    /// Every DLL found in the plugins folder, loaded or not (for About).
    plugin_files: Vec<plugins::PluginFile>,
    /// A plugin callback is running; don't call plugins again.
    in_plugin: bool,
    /// The edit buffer while a plugin has it borrowed (`HostApi::text`).
    text_lock: HANDLE,
    text_ptr: *const u16,
    text_len: usize,
    /// Background documents' buffers a plugin has borrowed (`HostApi::doc_text`).
    doc_locks: Vec<HANDLE>,
    /// The same for texts a control has only a section of.
    doc_texts: Vec<Vec<u16>>,
    /// What plugins last put in status-bar part 0.
    plugin_status: String,
    /// The title bar is showing a plugin's prompt (status bar hidden).
    status_title: bool,
    /// The caret shape a plugin asked for (`CARET_*`).
    caret: u32,
    /// An underline caret's bitmap, deleted once the next caret replaces it.
    caret_bmp: HANDLE,
    /// The scroll bars `layout()` last kept in view: (vertical, horizontal).
    bars: (bool, bool),
    /// The text changed since `edit_call` last looked (EN_CHANGE).
    changed: bool,
    /// A line last found wider than the view (only a hint), for `fit_hbar`:
    /// its number, and its start's distance from the end of the text.
    wide_line: (usize, usize),
    /// `fit_hbar` laid the text out and the bar stayed: wait for `layout()`.
    hbar_stuck: bool,
    /// The file's `text::stamp` as last loaded, saved or asked about.
    disk: Option<text::Stamp>,
    /// Watches the file for other programs' changes while n7e pad is in front.
    watcher: Option<watch::Watcher>,
    /// n7e pad is the active app (WM_ACTIVATEAPP).
    active: bool,
    /// The window is minimized (last WM_SIZE).
    minimized: bool,
    /// A check was put off (modal dialog, minimized): do it when that ends.
    recheck: bool,
    /// A document was loaded during a plugin callback: tell the plugins after it.
    loaded_in_plugin: bool,
    /// Files other n7e pad processes handed over (issue 45), opened at `WM_OPEN_FORWARDED`.
    forwarded: Vec<Vec<u16>>,
    /// Undo and redo (undo.rs). The control's own one-level undo isn't used.
    undo: undo::History,
    /// The text is being changed in a way `undo` already accounts for (a
    /// change being recorded, an undo or redo, Word Wrap's copy), so a change
    /// notification is expected.
    undo_busy: bool,
    /// The document's selection (`large::user_sel`) to give back when the next change
    /// recorded is undone, if not the one the change replaced: a plugin's
    /// edit (`h_replace`) and Tab on lines select their range first.
    sel_before: Option<(usize, usize)>,
    /// The last thing done was a recorded change (cleared by undo and redo, and
    /// as a plugin callback starts and ends): a plugin's `set_selection` now
    /// is the selection redo gives back.
    sel_follows: bool,
    /// Every open document, in the order opened. The current one's state is
    /// in the fields above (`edit`, `path`, ...); `docs[cur]` is an empty slot.
    docs: Vec<Doc>,
    cur: usize,
    /// The document shown before this one, for Ctrl+Tab (usize::MAX: none).
    last_doc: usize,
    /// Menus plugins added (`HostApi::add_menu`): the popup and the plugin's index.
    /// Command ids `PLUGIN_IDS + 256 * k ..` belong to the k-th.
    plugin_menus: Vec<(HMENU, usize)>,
    /// The plugin whose callback is running (plugins.rs `each`).
    calling: usize,
    /// The last double click in the text: its time, point and the caret it
    /// found, for telling a triple click.
    dbl: (u32, i32, i32, usize),
    /// While the button is held after a double or triple click: the word or
    /// line it selected (true: a line), which dragging extends by words or lines.
    drag: Option<(u64, u64, bool)>,
    /// The document is too large for the control (large.rs), which holds only
    /// a section of it.
    large: Option<large::Large>,
    /// The whole file's scroll bar, over the control's own while `large`; made when first needed.
    vbar: HWND,
    /// A search through a large file is under way.
    search: Option<large::Search>,
    /// `note` has put something in status-bar part 0, there until the next key or click.
    noted: bool,
    /// What `note` was given during a plugin's callback, to show after it.
    note_later: Option<String>,
}

/// A document in the background. A new per-document field of `App` goes here
/// and in `swap_doc` too.
struct Doc {
    edit: HWND,
    path: Vec<u16>,
    encoding: Encoding,
    eol: usize,
    bars: (bool, bool),
    disk: Option<text::Stamp>,
    undo: undo::History,
    large: Option<large::Large>,
    /// Set until it is first shown: only its path and `disk` are above, and it
    /// has no edit control. Not swapped: the document shown is always loaded.
    later: Option<Later>,
}

/// A document a session has only listed (`HostApi::list_doc`): how it was
/// left, for `load_doc` to bring back when it is first shown.
struct Later {
    /// Its text (NUL-terminated); None: the file's, still to be read.
    text: Option<Vec<u16>>,
    /// None: to be detected.
    enc: Option<Encoding>,
    modified: bool,
    /// The selection (anchor, caret) and the first line in view.
    sel: (usize, usize),
    top: usize,
    /// Word Wrap as it was: `top` counts rows laid out that way.
    wrap: bool,
}

impl Doc {
    fn empty() -> Doc {
        Doc { edit: 0, path: Vec::new(), encoding: Encoding::Utf8, eol: EC_ENDOFLINE_CRLF, bars: (true, true), disk: None, undo: undo::History::default(), large: None, later: None }
    }
}

struct Global(UnsafeCell<Option<App>>);
unsafe impl Sync for Global {}
static APP: Global = Global(UnsafeCell::new(None));

/// The UI is single-threaded; all access happens on the window thread.
/// Re-entrant window messages mean two of these references can be live at
/// once, which Rust's aliasing rules don't allow: this is sound in practice
/// only because no `&mut App` is ever passed as a function argument and
/// fields are re-read after calls that may re-enter (CLAUDE.md §4).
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
/// In a large document that is only a section of the text: see `whole_text`.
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

/// `f` with all of the text, also when the control holds only a section of
/// it. None if it is a file too large for memory, or memory runs out.
fn whole_text<R>(f: impl FnOnce(&[u16]) -> R) -> Option<R> {
    match &app().large {
        None => Some(with_text(f)),
        Some(l) if l.is_held() => l.doc.text().map(|t| f(&t)),
        Some(_) => None,
    }
}

fn get_sel() -> (usize, usize) {
    let (mut s, mut e) = (0u32, 0u32);
    unsafe { send(app().edit, EM_GETSEL, &mut s as *mut u32 as usize, &mut e as *mut u32 as isize) };
    (s as usize, e as usize)
}

/// `h`'s selection as (anchor, caret), and its first row in view.
fn selection_top(h: HWND) -> (usize, usize, usize) {
    let (mut s, mut e) = (0u32, 0u32);
    let (at, top) = unsafe {
        ask(h, EM_GETSEL, &mut s as *mut u32 as usize, &mut e as *mut u32 as isize);
        (ask(h, EM_GETCARETINDEX, 0, 0) as usize, ask(h, EM_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize)
    };
    // The caret is at one end; the anchor is the other.
    let (s, e) = (s as usize, e as usize);
    if at == s { (e, s, top) } else { (s, e, top) }
}

fn set_sel(s: usize, e: usize) {
    unsafe {
        send(app().edit, EM_SETSEL, s, e as isize);
        send(app().edit, EM_SCROLLCARET, 0, 0);
    }
}

/// Replace the selection with `t`, undoably (through `edit_subclass`, which
/// records it). Takes the buffer to add the NUL in place: Replace All hands
/// over the whole new document. wParam 0: the control needn't keep its own
/// copy of the old text for an undo it will never be asked for.
fn replace_sel(mut t: Vec<u16>) {
    t.push(0);
    unsafe { send(app().edit, EM_REPLACESEL, 0, t.as_ptr() as isize) };
}

/// The original's out-of-memory message, for the edit control's EN_ERRSPACE
/// and for a document-sized copy that failed. Make such copies with
/// `try_reserve_exact`: a failed allocation would abort, losing the document.
fn out_of_memory() {
    msgbox(app().hwnd, "Not enough memory available to complete this operation.", MB_OK | MB_ICONERROR);
}

// ---------------------------------------------------------------- fonts / zoom

fn dpi() -> u32 { unsafe { GetDpiForWindow(app().hwnd).max(96) } }

fn logfont(height: i32) -> LOGFONTW {
    let s = &app().s;
    LOGFONTW {
        lfHeight: height, lfWidth: 0, lfEscapement: 0, lfOrientation: 0, lfWeight: s.weight,
        lfItalic: s.italic, lfUnderline: 0, lfStrikeOut: 0, lfCharSet: s.charset, lfOutPrecision: 0,
        lfClipPrecision: 0, lfQuality: 0, lfPitchAndFamily: s.pitch, lfFaceName: s.face,
    }
}

fn apply_font() {
    let a = app();
    let h = -((a.s.point10 * dpi() as i32 + 360) / 720);
    let lf = logfont(h);
    unsafe {
        let f = CreateFontIndirectW(&lf);
        send(a.edit, WM_SETFONT, f as usize, 1);
        // The documents in the background too: the old font is about to go.
        for i in 0..app().docs.len() {
            let e = app().docs[i].edit;
            if e != 0 { send(e, WM_SETFONT, f as usize, 0); }
        }
        let a = app();
        if a.font != 0 { DeleteObject(a.font); }
        a.font = f;
    }
}

/// Tab stops every `TAB_WIDTH` characters (the original keeps the control's
/// default of 8). The control works them out in pixels from the font and zoom
/// it has at the time, so this follows every change to either.
unsafe fn set_tab_stops(e: HWND) {
    let dlu = (logic::TAB_WIDTH * 4) as u32; // 4 dialog units to a character
    send(e, EM_SETTABSTOPS, 1, &dlu as *const u32 as isize);
    InvalidateRect(e, null(), 1); // EM_SETTABSTOPS doesn't redraw
    if let Some(l) = &mut app().large { l.look_again(); }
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
    let a = app();
    a.edit_depth -= 1;
    // After WM_NCDESTROY the control is gone.
    if a.edit_depth == 0 && h == a.edit && m != WM_NCDESTROY {
        // WM_SETTEXT lays the text out afresh, range included.
        if m == WM_SETTEXT { a.hbar_stuck = false; }
        if core::mem::take(&mut a.changed) && a.bars.1 && !a.hbar_stuck && m != WM_SETTEXT { fit_hbar(); }
        large::selected(m, w);
        large::follow();
        if scroll_needed() != app().bars { layout(); }
    }
    r
}

/// The control widens its horizontal range for a long line but never narrows
/// it, so the bar would stay once the lines got shorter. After a change with
/// the bar in view: if no line is as wide as the view any more, scroll to the
/// left edge and have the control lay the text out again, which narrows the
/// range and lets `layout()` take the bar away. A line known to be wide
/// (`wide_line`, else the caret's) usually settles it; otherwise the text is
/// looked through, and the control measures only the lines that may be wide.
unsafe fn fit_hbar() {
    let a = app();
    let mut si = SCROLLINFO { cbSize: core::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_PAGE, ..Default::default() };
    if GetScrollInfo(a.edit, SB_HORZ, &mut si) == 0 { return; }
    let (page, maxw) = (si.nPage, cell_size().2.max(1) as u32);
    let total = GetWindowTextLengthW(a.edit).max(0) as usize;
    let wide = |s: usize, n: usize| line_wider(s, n, s + n == total, page, maxw);
    let line_of = |c: usize| edit_query(EM_LINEFROMCHAR, c, 0) as usize;
    let caret = line_of(edit_query(EM_GETCARETINDEX, 0, 0) as usize);
    // The wide line by its number (kept by edits after it) and by its
    // distance from the end (kept by edits before it, Enter above it say).
    let (n, d) = a.wide_line;
    for i in [n, line_of(total.saturating_sub(d)), caret] {
        let s = edit_query(EM_LINEINDEX, i, 0);
        if s >= 0 && wide(s as usize, edit_query(EM_LINELENGTH, s as usize, 0) as usize) {
            app().wide_line = (i, total - s as usize);
            return;
        }
    }
    let found = with_text(|t| {
        let mut from = 0;
        while let Some((s, n)) = logic::maybe_wide_line(t, from, page as u64, maxw as u64, (logic::TAB_WIDTH as u32 * maxw) as u64) {
            if wide(s, n) { return Some(s); }
            from = s + n;
        }
        None
    });
    match found {
        Some(s) => app().wide_line = (line_of(s), total - s),
        None => {
            edit_query(WM_HSCROLL, SB_LEFT, 0);
            set_tab_stops(a.edit); // the same stops, but a fresh layout
            // The control still finds a line too wide where measuring didn't
            // (a glyph wider than the bound allows): don't try again on every
            // key, but only once `layout()` has run (resize, another document).
            app().hbar_stuck = scroll_needed().1;
        }
    }
}

/// Whether the line at `start`, `len` characters long, is at least `page`
/// pixels wide. EM_POSFROMCHAR's x is 16 bits, so it is measured in pieces.
unsafe fn line_wider(start: usize, len: usize, last: bool, page: u32, maxw: u32) -> bool {
    let x = |k: usize| edit_query(EM_POSFROMCHAR, start + k, 0) as u16;
    // There is no position past the end of the text: the last line is
    // measured to its last character, which is taken to be the widest there is.
    let end = if last { len.saturating_sub(1) } else { len };
    let (mut w, mut k, mut px) = (if last && len > 0 { maxw } else { 0 }, 0, x(0));
    while k < end && w < page {
        // 64 characters stay under 64K pixels even at 500% zoom with a big font.
        let next = (k + 64).min(end);
        let nx = x(next);
        w += nx.wrapping_sub(px) as u32;
        (k, px) = (next, nx);
    }
    w >= page
}

/// A button press within the double-click time and distance of the last
/// double click (Windows reports the third click of three as a plain press).
unsafe fn is_triple_click(l: LPARAM) -> bool {
    let (t, x, y, _) = app().dbl;
    (GetMessageTime() as u32).wrapping_sub(t) <= GetDoubleClickTime()
        && ((l as i16 as i32) - x).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) / 2
        && (((l >> 16) as i16 as i32) - y).abs() <= GetSystemMetrics(SM_CYDOUBLECLK) / 2
}

/// Select the word (`logic::word_at`) or file line (`logic::line_at`) at `p`
/// instead of the stock control's word and trailing blanks, and hold the
/// mouse so that dragging extends the selection by words or lines.
unsafe fn click_select(h: HWND, p: usize, line: bool) -> LRESULT {
    let (s, e) = with_text(|t| if line { logic::line_at(t, p) } else { logic::word_at(t, p) });
    SetCapture(h);
    app().drag = Some((large::spot(s), large::spot(e), line));
    send(h, EM_SETSEL, s, e as isize);
    0
}

/// Dragging after a double or triple click: from the first word or line to
/// the one under the pointer, whichever way.
unsafe fn drag_select(h: HWND, l: LPARAM) {
    let Some((s0, e0, line)) = app().drag else { return };
    let mut r = RECT::default();
    GetClientRect(h, &mut r);
    let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
    // shortcut: scrolls a line per mouse move outside the text, not on a timer
    // while the mouse rests there as the stock control does; add one if missed.
    if y < 0 || y >= r.bottom { edit_query(EM_LINESCROLL, 0, if y < 0 { -1 } else { 1 }); }
    let (x, y) = (x.clamp(0, (r.right - 1).max(0)), y.clamp(0, (r.bottom - 1).max(0)));
    let q = char_from_pos(x, y);
    let (s, e) = with_text(|t| if line { logic::line_at(t, q) } else { logic::word_at(t, q) });
    let (s, e) = (large::spot(s), large::spot(e));
    let (anchor, caret) = if s < s0 { (e0, s) } else { (s0, e.max(e0)) };
    if app().large.is_some() { return large::select(anchor, caret); }
    send(h, EM_SETSEL, anchor as usize, caret as isize);
    send(h, EM_SCROLLCARET, 0, 0);
}

/// The position nearest a point in the control. EM_CHARFROMPOS gives the
/// position and its row in 16 bits each; the rows on screen and the row's
/// start settle the high bits.
unsafe fn char_from_pos(x: i32, y: i32) -> usize {
    let v = edit_query(EM_CHARFROMPOS, 0, ((y as u32) << 16 | x as u32 & 0xFFFF) as LPARAM) as u32;
    let top = edit_query(EM_GETFIRSTVISIBLELINE, 0, 0) as usize;
    let row = top + ((v >> 16).wrapping_sub(top as u32) & 0xFFFF) as usize;
    let start = edit_query(EM_LINEINDEX, row, 0).max(0) as usize;
    // shortcut: wrong past 65,535 characters into one row (an unwrapped huge
    // line); compare with the row's on-screen start if that ever matters.
    start + ((v & 0xFFFF).wrapping_sub(start as u32) & 0xFFFF) as usize
}

/// Which scroll bars have something to scroll: (vertical, horizontal).
fn scroll_needed() -> (bool, bool) {
    let a = app();
    let needed = |bar| unsafe {
        let mut si = SCROLLINFO { cbSize: core::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE, ..Default::default() };
        GetScrollInfo(a.edit, bar, &mut si) != 0 && si.nMax - si.nMin >= si.nPage as i32
    };
    // A large file's own bar lies over the control's.
    (a.large.is_some() || needed(SB_VERT), !a.s.wrap && needed(SB_HORZ))
}

unsafe extern "system" fn edit_subclass(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let a = app();
    // A document in the background (or Word Wrap's old control): no plugins,
    // no history, only the tab stops a new font needs.
    if h != a.edit {
        let r = CallWindowProcW(a.edit_proc, h, m, w, l);
        if m == WM_SETFONT { set_tab_stops(h); }
        return r;
    }
    if a.edit_depth == 0 && matches!(m, WM_KEYDOWN | WM_LBUTTONDOWN) {
        if core::mem::take(&mut a.noted) { find_status(&format!(" {}", a.plugin_status)); }
        if m == WM_KEYDOWN && w == VK_ESCAPE { large::stop_search(); }
    }
    if a.edit_depth == 0 && matches!(m, WM_KEYDOWN | WM_SYSKEYDOWN | WM_CHAR) { large::recentre(m, w); }
    // The control sends itself messages (WM_PASTE for Ctrl+V, say), so only
    // messages from outside the control go to plugins.
    if a.edit_depth == 0 && !a.plugins.is_empty() {
        if let Some(r) = plugins::dispatch(m, w, l) {
            // DefWindowProc must still see a key a plugin took with Alt (Alt+Down),
            // or it takes Alt's release for a tap of Alt and opens the menu bar
            // (#66). It does nothing else with one, but closes the window on F4.
            if m == WM_SYSKEYDOWN && w != VK_MENU && w != VK_F4 as usize { DefWindowProcW(h, m, w, l); }
            return r;
        }
    }
    edit_message(h, m, w, l)
}

/// A message for the shown document's control, past the plugins.
unsafe fn edit_message(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let a = app();
    if a.large.is_some() {
        if matches!(m, WM_SETTEXT | EM_SETHANDLE) { large::refuse(large::PART); return 0; }
        // Select All, from a menu of ours or the control's own, or its own Ctrl+A.
        if m == EM_SETSEL && w == 0 && l as i32 == -1 || m == WM_CHAR && w == 1 { large::select_all(); return 0; }
        // Whoever asks, and however deep in the control's own doing (its context menu's Paste).
        if !a.undo_busy && (change_kind(m, w).is_some() || m == WM_CHAR && w == 0x7F) && !large::may_change() { return 0; }
        if a.edit_depth == 0 {
            match if m == WM_CHAR { large::half(w as u16) } else { None } {
                Some(None) => { large::settle(); return 0; }
                Some(Some(c)) => {
                    let mut typed = || recorded(h, EM_REPLACESEL, 0, c.as_ptr() as LPARAM, undo::Kind::Typing);
                    return large::over(m, w, l, &mut typed).unwrap_or_else(typed);
                }
                None => {}
            }
        }
        if !a.undo_busy { if let Some(r) = large::over(m, w, l, || edit_message(h, m, w, l)) { return r; } }
        if a.edit_depth == 0 { if let Some(r) = large::message(h, m, w, l) { return r; } }
    }
    match m {
        // Ctrl+Backspace arrives as WM_CHAR 0x7F; delete the previous word instead of inserting a box.
        WM_CHAR if w == 0x7F => { delete_prev_word(); large::settle(); return 0; }
        // Tab indents the selected lines rather than replacing the selection.
        WM_CHAR if w == 9 && app_has_selection() => { shift_lines(true); large::settle(); return 0; }
        // With tabs_to_spaces, spaces up to the next tab stop: typing, for undo, as a tab is.
        WM_CHAR if w == 9 && a.s.tabs_to_spaces => {
            let p = get_sel().0;
            let n = with_text(|t| logic::spaces_to_tab_stop(t, p));
            let mut sp = [b' ' as u16; logic::TAB_WIDTH + 1];
            sp[n] = 0;
            return recorded(h, EM_REPLACESEL, 0, sp.as_ptr() as LPARAM, undo::Kind::Typing);
        }
        // Undo is n7e pad's own (undo.rs), however it is asked for: Ctrl+Z,
        // Alt+Backspace, the control's context menu, the Edit menu, a plugin.
        WM_CHAR if w == 0x1A => { undo_redo(false); return 0; }
        WM_SYSKEYDOWN if w == VK_BACK && l & (1 << 29) != 0 => { undo_redo(false); return 0; }
        WM_UNDO | EM_UNDO => return undo_redo(false) as LRESULT,
        EM_REDO => return undo_redo(true) as LRESULT,
        EM_CANUNDO => return a.undo.can_undo() as LRESULT,
        EM_CANREDO => return a.undo.can_redo() as LRESULT,
        EM_EMPTYUNDOBUFFER => forget_undo(),
        // New text from outside (Word Wrap's copy is expected): nothing to undo.
        WM_SETTEXT if !a.undo_busy => {
            let r = edit_call(h, m, w, l);
            forget_undo();
            return r;
        }
        // A double click selects the word, a triple click the line (`click_select`).
        // The caret is where the first click put it.
        WM_LBUTTONDBLCLK => {
            let p = edit_query(EM_GETCARETINDEX, 0, 0) as usize;
            a.dbl = (GetMessageTime() as u32, l as i16 as i32, (l >> 16) as i16 as i32, p);
            return click_select(h, p, false);
        }
        WM_LBUTTONDOWN if a.edit_depth == 0 && is_triple_click(l) => return click_select(h, a.dbl.3, true),
        WM_MOUSEMOVE if a.drag.is_some() => { drag_select(h, l); return 0; }
        WM_LBUTTONUP if a.drag.is_some() => { a.drag = None; ReleaseCapture(); return 0; }
        WM_CAPTURECHANGED => a.drag = None,
        // Moving the caret ends a run of typing: what is typed next is a new step.
        WM_LBUTTONDOWN | EM_SETSEL if a.edit_depth == 0 => a.undo.seal(),
        WM_KEYDOWN if a.edit_depth == 0 && (VK_PRIOR..=VK_DOWN).contains(&w) => a.undo.seal(),
        // The control's context menu: see `menu_shown`.
        WM_CONTEXTMENU => {
            let hook = SetWinEventHook(EVENT_SYSTEM_MENUPOPUPSTART, EVENT_SYSTEM_MENUPOPUPSTART, 0, menu_shown,
                                       GetCurrentProcessId(), GetCurrentThreadId(), WINEVENT_OUTOFCONTEXT);
            let r = edit_call(h, m, w, l);
            if hook != 0 { UnhookWinEvent(hook); }
            return r;
        }
        WM_MOUSEWHEEL if GetKeyState(VK_CONTROL) < 0 => {
            let r = edit_call(h, m, w, l);
            set_tab_stops(h);
            update_status(true);
            if app().caret != CARET_BAR { apply_caret(); }
            return r;
        }
        // The control recreates its caret on these, and works tab stops out
        // from the font and zoom at the time: put both back.
        WM_SETFONT | EM_SETZOOM => {
            let r = edit_call(h, m, w, l);
            set_tab_stops(h);
            if app().caret != CARET_BAR { apply_caret(); }
            return r;
        }
        WM_SETFOCUS if a.caret != CARET_BAR => {
            let r = edit_call(h, m, w, l);
            apply_caret();
            return r;
        }
        _ => {}
    }
    match change_kind(m, w) {
        Some(kind) => recorded(h, m, w, l, kind),
        None => edit_call(h, m, w, l),
    }
}

// ---------------------------------------------------------------- undo
//
// The history is undo.rs's. Every message that can change the text goes
// through `recorded`, which notes the text around the selection, lets the
// control handle the message and adds what changed. A change made any other
// way (`EN_CHANGE` while `undo_busy` is off) can't be undone, and makes the
// history start again from there rather than undo the wrong text.

/// Ask the stock edit control directly, skipping plugins and `edit_call`'s
/// after-message checks. For messages that change no text.
unsafe fn edit_query(m: u32, w: WPARAM, l: LPARAM) -> LRESULT { ask(app().edit, m, w, l) }

/// The same for any document's control.
unsafe fn ask(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT { CallWindowProcW(app().edit_proc, h, m, w, l) }

/// What kind of change a message to the control can make, for the history;
/// None for messages that change no text.
fn change_kind(m: u32, w: WPARAM) -> Option<undo::Kind> {
    use undo::Kind::*;
    let down = |vk: i32| unsafe { GetKeyState(vk) } < 0;
    Some(match m {
        WM_CHAR => match w {
            0x08 => Backspace,
            0x16 | 0x18 => Other, // Ctrl+V, Ctrl+X
            0x09 | 0x0A | 0x0D => Typing,
            c if c >= 0x20 && c != 0x7F => Typing,
            _ => return None, // other control keys change nothing (Ctrl+C copies)
        },
        // Shift+Delete cuts, Ctrl+Delete deletes to the end of the line.
        WM_KEYDOWN if w == VK_DELETE => if down(VK_SHIFT) || down(VK_CONTROL) { Other } else { Delete },
        // Shift+Insert pastes (Ctrl+Insert copies).
        WM_KEYDOWN if w == VK_INSERT && down(VK_SHIFT) && !down(VK_CONTROL) => Other,
        WM_PASTE | WM_CUT | WM_CLEAR | EM_REPLACESEL => Other,
        WM_IME_CHAR | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => Typing,
        _ => return None,
    })
}

/// Hand the control a message that may change the text, and add what it
/// changed to the history. Only the text near the selection is copied: the
/// control changes nothing further away, which `undo::observe` checks.
unsafe fn recorded(h: HWND, m: u32, w: WPARAM, l: LPARAM, kind: undo::Kind) -> LRESULT {
    let a = app();
    // A message the control sends itself meanwhile (Ctrl+V's WM_PASTE) is
    // part of the outer one.
    if a.undo_busy || h != a.edit { return edit_call(h, m, w, l); }
    // Until the document has the change too: any message, even one that only
    // asks for the selection, may otherwise have `follow` move the section.
    a.undo_busy = true;
    let len0 = GetWindowTextLengthW(h).max(0) as usize;
    let (s, e) = get_sel();
    let (s, e) = (s.min(len0), e.min(len0).max(s.min(len0)));
    let mut end = e;
    if m == WM_KEYDOWN && w == VK_DELETE && GetKeyState(VK_CONTROL) < 0 {
        // Ctrl+Delete reaches the end of the line.
        end = with_text(|t| t.get(e..).and_then(|r| r.iter().position(|&c| c == 10 || c == 13)).map_or(t.len(), |i| e + i));
    }
    let (wa, wb) = (s.saturating_sub(undo::SLACK), (end + undo::SLACK).min(len0));
    let (from, to) = (wa.saturating_sub(undo::GUARD), (wb + undo::GUARD).min(len0));
    // As big as the selection (Select All, then a key): don't abort if memory is short.
    let old = with_text(|t| {
        let src = t.get(from..to)?;
        let mut v = Vec::new();
        v.try_reserve_exact(src.len()).ok()?;
        v.extend_from_slice(src);
        Some(v)
    });
    let r = edit_call(h, m, w, l);
    let seen = match old {
        Some(old) => with_text(|t| undo::observe(&old, from, wa, wb, len0, t, s, kind == undo::Kind::Backspace && s == e)),
        None => Err(()),
    };
    match seen {
        Ok(None) => {}
        Ok(Some(edit)) => {
            let after = get_sel();
            let before = app().sel_before.take().unwrap_or_else(|| large::global((s, e)));
            // The control keeps a copy of what it deleted for its own undo; drop it.
            edit_query(EM_EMPTYUNDOBUFFER, 0, 0);
            let change = if app().large.is_some() { large::edited(edit, before, after) } else { Some((edit, after)) };
            if let Some((edit, after)) = change {
                app().undo.record(edit, kind, before, after);
                app().sel_follows = true;
            }
            // Once whoever made the change is done with positions in the control's text.
            if app().large.is_none() && large::is_too_long(len0.max(GetWindowTextLengthW(h).max(0) as usize)) { PostMessageW(app().hwnd, WM_SCANNED, 0, 0); }
        }
        Err(()) => forget_undo(),
    }
    app().undo_busy = false;
    large::settle();
    large::follow();
    r
}

/// The edit control's context menu greys Undo out from the control's own undo
/// buffer, which `recorded` keeps empty, and sends no WM_INITMENUPOPUP
/// (TPM_NONOTIFY). So once the menu is up, set Undo from n7e pad's history;
/// choosing it sends the control WM_UNDO, which `edit_subclass` answers.
unsafe extern "system" fn menu_shown(_h: isize, _ev: u32, menu_wnd: HWND, _obj: i32, _child: i32, _t: u32, _time: u32) {
    let m = send(menu_wnd, MN_GETHMENU, 0, 0) as HMENU;
    if m == 0 { return; }
    EnableMenuItem(m, WM_UNDO, if app().undo.can_undo() { MF_ENABLED } else { MF_GRAYED });
    InvalidateRect(menu_wnd, null(), 1);
}

/// The history no longer matches the text, or there is a new document:
/// start again from the text as it is.
fn forget_undo() {
    large::resync();
    let a = app();
    let saved = unsafe { edit_query(EM_GETMODIFY, 0, 0) } == 0;
    a.undo.clear(saved);
}

/// Undo (or redo) one step. False if there was none, or the text no longer
/// matched the history, which is then forgotten.
fn undo_redo(redo: bool) -> bool {
    let a = app();
    if a.undo_busy { return false; }
    a.sel_follows = false;
    if !(if redo { a.undo.can_redo() } else { a.undo.can_undo() }) || !large::may_change() { return false; }
    let a = app();
    let Some(i) = (if redo { a.undo.redo() } else { a.undo.undo() }) else { return false };
    if a.large.is_some() {
        let done = large::undo_redo(redo, i);
        update_title();
        return done;
    }
    // A text that the control has all of keeps no other kind.
    let edits: Vec<&undo::Edit> = a.undo.step(i).edits.iter().filter_map(undo::Change::text).collect();
    // Undo goes through the edits last to first. Each swaps the text it left
    // (`cut`) for what it replaced (`put`); redo the other way round.
    let order = |k: usize| { let e = edits[if redo { k } else { edits.len() - 1 - k }]; if redo { (e.pos, &e.removed, &e.inserted) } else { (e.pos, &e.inserted, &e.removed) } };
    // NUL-terminated copies of every `put`, made before anything changes, so
    // running out of memory can't leave half a step done.
    let mut puts: Vec<Vec<u16>> = Vec::new();
    let copied = puts.try_reserve_exact(edits.len()).is_ok() && (0..edits.len()).all(|k| {
        let put = order(k).2;
        let mut z = Vec::new();
        if z.try_reserve_exact(put.len() + 1).is_err() { return false; }
        z.extend_from_slice(put);
        z.push(0);
        puts.push(z);
        true
    });
    if !copied {
        app().undo.cancel(!redo);
        out_of_memory();
        return false;
    }
    a.undo_busy = true;
    let mut ok = true;
    for (k, z) in puts.iter().enumerate() {
        let (pos, cut, _) = order(k);
        // The text the edit left must still be there.
        if !with_text(|t| t.get(pos..pos + cut.len()) == Some(&cut[..])) { ok = false; break; }
        unsafe {
            edit_call(app().edit, EM_SETSEL, pos, (pos + cut.len()) as isize);
            edit_call(app().edit, EM_REPLACESEL, 0, z.as_ptr() as isize);
        }
    }
    let a = app();
    a.undo_busy = false;
    if !ok {
        forget_undo();
        unsafe { MessageBeep(0) };
        return false;
    }
    let st = a.undo.step(i);
    let (s, e) = if redo { st.sel_after } else { st.sel_before };
    let modified = !a.undo.at_saved();
    unsafe {
        edit_call(a.edit, EM_SETSEL, s, e as isize);
        edit_call(a.edit, EM_SCROLLCARET, 0, 0);
        edit_call(a.edit, EM_EMPTYUNDOBUFFER, 0, 0);
        edit_call(a.edit, EM_SETMODIFY, modified as usize, 0);
    }
    update_title();
    true
}

fn eol_str() -> &'static [u16] {
    match app().eol { EC_ENDOFLINE_LF => &[10], EC_ENDOFLINE_CR => &[13], _ => &[13, 10] }
}

/// Character cell (width, height, widest character) at the current font and zoom.
fn cell_size() -> (i32, i32, i32) {
    let a = app();
    unsafe {
        let dc = GetDC(a.edit);
        let old = SelectObject(dc, a.font);
        let mut tm: TEXTMETRICW = core::mem::zeroed();
        GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        ReleaseDC(a.edit, dc);
        let z = zoom_percent() as i32;
        ((tm.tmAveCharWidth * z / 100).max(2), (tm.tmHeight * z / 100).max(4), tm.tmMaxCharWidth * z / 100 + 1)
    }
}

/// The caret shape plugins asked for: a block one cell wide, an underline
/// under the next character, or the usual thin one.
fn apply_caret() {
    let a = app();
    unsafe {
        if a.edit == 0 || GetFocus() != a.edit { return; }
        let (cw, ch, _) = cell_size();
        let old_bmp = a.caret_bmp;
        a.caret_bmp = 0;
        match a.caret {
            CARET_BLOCK => { CreateCaret(a.edit, 0, cw, ch); }
            CARET_UNDERLINE => {
                // A whole cell with only its bottom rows set, so the underline stays
                // at the line's foot wherever the control moves the caret.
                let stride = (cw as usize).div_ceil(16); // rows are WORD-aligned
                let rows = (ch / 5).max(2) as usize; // Vim's hor20; cell_size gives ch >= 4
                let mut bits = vec![0u16; stride * ch as usize];
                for w in &mut bits[stride * (ch as usize - rows)..] { *w = 0xFFFF; }
                a.caret_bmp = CreateBitmap(cw, ch, 1, 1, bits.as_ptr().cast());
                // Sizes are ignored with a bitmap; without one (CreateBitmap failed) a thin bar.
                CreateCaret(a.edit, a.caret_bmp, 1, ch);
            }
            _ => {
                let mut w: u32 = 1;
                SystemParametersInfoW(SPI_GETCARETWIDTH, 0, (&mut w as *mut u32).cast(), 0);
                CreateCaret(a.edit, 0, w.max(1) as i32, ch);
            }
        }
        // CreateCaret destroyed the old caret, so its bitmap is free.
        if old_bmp != 0 { DeleteObject(old_bmp); }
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

fn delete_prev_word() {
    let (s, e) = get_sel();
    if s != e { replace_sel(Vec::new()); return; }
    if s == 0 { return; }
    let start = with_text(|t| logic::prev_word_start(t, s));
    unsafe { send(app().edit, EM_SETSEL, start, s as isize) };
    replace_sel(Vec::new());
}

/// Tab (`indent`) or Shift+Tab on the selected lines, as one undo step,
/// keeping the caret at its end of the selection.
fn shift_lines(indent: bool) {
    if large::is_wide() || large::starts_mid_line() { return large::indent_lines(indent); }
    let (s, e) = get_sel();
    let caret = unsafe { send(app().edit, EM_GETCARETINDEX, 0, 0) } as usize;
    let (anchor, caret) = if caret == s && s != e { (e, s) } else { (s, e) };
    let spaces = app().s.tabs_to_spaces;
    let Some(o) = with_text(|t| logic::shift(t, anchor, caret, indent, spaces)) else { return };
    // Select All makes this a copy of the whole document. +1: room for the NUL.
    let mut new = Vec::new();
    if new.try_reserve_exact(o.len + 1).is_err() { out_of_memory(); return; }
    with_text(|t| logic::shift_text(t, &o, indent, spaces, &mut new));
    if !large::may_change() { return; }
    // Undo gives back the user's selection, redo the one Tab leaves.
    app().sel_before = Some(large::user_sel());
    app().sel_follows = false;
    unsafe { send(app().edit, EM_SETSEL, o.from, o.to as isize) };
    replace_sel(new);
    app().sel_before = None;
    if core::mem::take(&mut app().sel_follows) { app().undo.set_sel_after(large::global(o.sel)); }
    set_sel(o.sel.0, o.sel.1);
}

fn create_edit() -> HWND {
    let a = app();
    let mut style = WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL;
    if !a.s.wrap { style |= WS_HSCROLL | ES_AUTOHSCROLL; }
    unsafe {
        let e = CreateWindowExW(0, wz!("Edit"), wz!(""), style, 0, 0, 0, 0, a.hwnd, ID_EDIT, a.hinst, null_mut());
        send(e, EM_LIMITTEXT, 0, 0);
        send(e, EM_SETEXTENDEDSTYLE, ES_EX_ALLOWEOL_ALL, ES_EX_ALLOWEOL_ALL as isize);
        send(e, EM_SETEXTENDEDSTYLE, ES_EX_CONVERT_EOL_ON_PASTE, ES_EX_CONVERT_EOL_ON_PASTE as isize);
        send(e, EM_SETEXTENDEDSTYLE, ES_EX_ZOOMABLE, ES_EX_ZOOMABLE as isize);
        // Not subclassed yet, so edit_subclass won't set the tab stops.
        if a.font != 0 {
            send(e, WM_SETFONT, a.font as usize, 0);
            set_tab_stops(e);
        }
        a.edit_proc = SetWindowLongPtrW(e, GWLP_WNDPROC, edit_subclass as *const () as isize) as usize;
        e
    }
}

fn toggle_wrap() {
    let a = app();
    a.s.wrap = !a.s.wrap;
    if !rewrap() { app().s.wrap = !app().s.wrap; }
}

/// Word wrap needs different window styles, so the current edit control is
/// rebuilt for `s.wrap`, with its text, selection, zoom, line-ending mode and
/// dirty flag carried over. The undo history is n7e pad's own, so it carries
/// on too. False if memory ran out (the old control stays).
fn rewrap() -> bool {
    let a = app();
    let old = a.edit;
    let (s, e) = get_sel();
    // A large document's section is loaded anew.
    let place = large::place(a.cur);
    let modified = unsafe { send(old, EM_GETMODIFY, 0, 0) };
    let zoom = zoom_percent();
    // +1 for the NUL.
    let buf = if place.is_some() { Some(vec![0]) } else {
        with_text(|t| {
            let mut v = Vec::new();
            v.try_reserve_exact(t.len() + 1).ok()?;
            v.extend_from_slice(t);
            v.push(0);
            Some(v)
        })
    };
    let Some(buf) = buf else { out_of_memory(); return false };
    a.edit = create_edit();
    unsafe {
        send(a.edit, EM_SETENDOFLINE, a.eol, 0);
        // As in the original: if the new control can't take the text (out of
        // memory), keep the old one, or the document would be lost.
        a.undo_busy = true;
        let took = place.is_some() || send(a.edit, WM_SETTEXT, 0, buf.as_ptr() as isize) != 0;
        app().undo_busy = false;
        if !took {
            DestroyWindow(a.edit);
            a.edit = old;
            return false;
        }
        drop(buf);
        send(a.edit, EM_SETMODIFY, modified as usize, 0);
        if let Some(l) = &mut app().large { l.busy = true; } // until `restore` puts a section in it
        if zoom != 100 { send(a.edit, EM_SETZOOM, zoom as usize, 100); }
        DestroyWindow(old);
        layout();
        match place { Some(p) => large::restore(p), None => set_sel(s, e) }
        SetFocus(app().edit);
    }
    update_status(true);
    true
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
        let (line, col) = large::far_caret().unwrap_or_else(|| {
            let caret = send(a.edit, EM_GETCARETINDEX, 0, 0);
            let line = send(a.edit, EM_FILELINEFROMCHAR, caret as usize, 0);
            // shortcut: in a line so long that the section starts inside it, columns count from there.
            let col = caret - send(a.edit, EM_FILELINEINDEX, line as usize, 0) + 1;
            // In a large file, -1 until the lines before the section have been counted.
            (if app().large.is_none() { line } else { large::first_line().map_or(-1, |n| n as isize + line) }, col)
        });
        let zoom = zoom_percent();
        let cur = (line, col, zoom);
        if !force && cur == a.last_status { return; }
        if force || (cur.0, cur.1) != (a.last_status.0, a.last_status.1) {
            let known = |n: isize| if n > 0 { n.to_string() } else { "\u{2026}".into() };
            set_part(1, &format!(" Ln {}, Col {}", known(line + 1), known(col)));
        }
        if force || zoom != a.last_status.2 { set_part(2, &format!(" {}%", zoom)); }
        if force {
            if !a.plugins.is_empty() && !a.noted { set_part(0, &format!(" {}", a.plugin_status)); }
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
        // The control can only grey out a scroll bar with nothing to scroll, and
        // stops updating one that is hidden, so such a bar goes past the edge.
        a.bars = scroll_needed();
        a.hbar_stuck = false;
        let dpi = GetDpiForWindow(a.edit);
        let w = rc.right + if a.bars.0 { 0 } else { GetSystemMetricsForDpi(SM_CXVSCROLL, dpi) };
        let h = (rc.bottom - sb_h).max(0) + if a.bars.1 || a.s.wrap { 0 } else { GetSystemMetricsForDpi(SM_CYHSCROLL, dpi) };
        // Under the status bar, which then covers the horizontal one.
        SetWindowPos(a.edit, HWND_BOTTOM, 0, 0, w, h, SWP_NOACTIVATE);
        if a.large.is_some() {
            if a.vbar == 0 {
                a.vbar = CreateWindowExW(0, wz!("ScrollBar"), null(), WS_CHILD | SBS_VERT, 0, 0, 0, 0, a.hwnd, 0, a.hinst, null_mut());
            }
            let cx = GetSystemMetricsForDpi(SM_CXVSCROLL, dpi);
            let below = if a.bars.1 { GetSystemMetricsForDpi(SM_CYHSCROLL, dpi) } else { 0 };
            SetWindowPos(a.vbar, HWND_TOP, rc.right - cx, 0, cx, rc.bottom - sb_h - below, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            large::bar();
        } else if a.vbar != 0 { ShowWindow(a.vbar, SW_HIDE); }
    }
}

/// Say something in status-bar part 0 until the next key or click. During a
/// plugin's callback it waits for the end: the plugin may set its own status.
fn note(s: &str) {
    let a = app();
    if a.in_plugin { a.note_later = Some(s.into()); return; }
    if a.status == 0 || !a.s.status_bar { unsafe { MessageBeep(0) }; return; }
    find_status(&format!(" {s}"));
    a.noted = true;
}

// ---------------------------------------------------------------- files

/// Show `text` (NUL-terminated), loaded from `path` (empty: Untitled), stamped
/// `disk`, or instead of it the start of `large`. False if the edit control
/// ran out of memory.
fn set_document(mut text: Vec<u16>, enc: Encoding, path: Vec<u16>, disk: Option<text::Stamp>, mut large: Option<large::Large>) -> bool {
    large::stop_search();
    if large.is_none() && large::is_too_long(text.len()) {
        text.pop();
        large = Some(large::Large::held(core::mem::take(&mut text)));
    }
    if let Some(l) = &large { text = l.text(); }
    let a = app();
    let was_large = a.large.take().is_some();
    unsafe {
        send(a.edit, EM_SETENDOFLINE, EC_ENDOFLINE_DETECTFROMCONTENT, 0);
        if send(a.edit, WM_SETTEXT, 0, text.as_ptr() as isize) == 0 { return false; }
        let mut eol = send(a.edit, EM_GETENDOFLINE, 0, 0) as usize;
        if eol == EC_ENDOFLINE_DETECTFROMCONTENT { eol = EC_ENDOFLINE_CRLF; }
        send(a.edit, EM_SETENDOFLINE, eol, 0);
        a.eol = eol;
        send(a.edit, EM_SETMODIFY, 0, 0);
        send(a.edit, EM_EMPTYUNDOBUFFER, 0, 0);
        a.undo.clear(true);
        send(a.edit, EM_SETSEL, 0, 0);
        send(a.edit, EM_SCROLLCARET, 0, 0);
    }
    a.encoding = enc;
    a.large = large;
    set_file(path, disk);
    if a.large.is_some() || was_large { layout(); }
    update_title();
    update_status(true);
    plugins::document_loaded();
    true
}

fn new_document() {
    set_document(vec![0], Encoding::Utf8, Vec::new(), None, None);
}

/// The document is now `path`'s (empty: Untitled), whose file was stamped
/// `disk` when loaded or saved. Another path gets its own watcher.
fn set_file(path: Vec<u16>, disk: Option<text::Stamp>) {
    let a = app();
    a.disk = disk;
    if a.path != path {
        a.path = path;
        watch();
    }
}

/// Watch the open file while n7e pad is in front (watch.rs); stop otherwise.
fn watch() {
    let a = app();
    a.watcher = None; // stops the old one
    if a.active && !a.path.is_empty() {
        a.watcher = watch::Watcher::start(a.hwnd, WM_CHECK_FILE, &a.path, a.disk);
    }
}

use logic::fmt_name;

/// Returns false if the load failed (an error has been shown).
fn load_file(path: Vec<u16>) -> bool { load_file_as(path, None) }

/// `forced`: the encoding picked in the Open dialog; `None` detects it.
fn load_file_as(path: Vec<u16>, forced: Option<Encoding>) -> bool {
    let name = String::from_utf16_lossy(&path);
    let Err(err) = read_document(path, forced) else { return true };
    msgbox(app().hwnd, &load_error(err, &name), MB_OK | MB_ICONERROR);
    false
}

fn load_error(err: text::LoadError, name: &str) -> String {
    match err {
        text::LoadError::NotFound => fmt_name("Cannot find the %% file.", name),
        text::LoadError::AccessDenied => fmt_name("%%\nYou do not have permission to open this file.  See the owner of the file or an administrator to obtain permission.", name),
        text::LoadError::TooLarge => fmt_name("The %% file is too large for n7e_pad.\n\nUse another editor to edit the file.", name),
        text::LoadError::InUse | text::LoadError::Other => fmt_name("Cannot open the %% file.", name),
    }
}

/// Load `path` into the current document, showing no message.
fn read_document(path: Vec<u16>, forced: Option<Encoding>) -> Result<(), text::LoadError> {
    let (text, enc, disk, large) = read_file(&path, forced)?;
    if set_document(text, enc, path, disk, large) { return Ok(()); }
    // The edit control has dropped the old text. Don't leave the file's
    // name on an empty document: Save would then empty the file.
    new_document();
    Err(text::LoadError::TooLarge)
}

/// What `set_document` needs to show a file: its text, encoding and stamp, and what
/// stands in for the text of a large one.
type Loaded = (Vec<u16>, Encoding, Option<text::Stamp>, Option<large::Large>);

/// Read `path`, changing nothing on the screen.
fn read_file(path: &[u16], forced: Option<Encoding>) -> Result<Loaded, text::LoadError> {
    let mut z = path.to_vec();
    z.push(0);
    // Before reading, so a change made while reading still counts.
    let disk = text::stamp(&z);
    let f = text::File::open(&z)?;
    if f.size > large::limit() {
        let l = large::open(f, &z, forced, disk)?;
        return Ok((Vec::new(), l.encoding(), disk, Some(l)));
    }
    let bytes = f.read(0, f.size as usize)?;
    drop(f);
    let enc = forced.unwrap_or_else(|| text::detect(&bytes));
    Ok((text::decode(&bytes, enc), enc, disk, None))
}

/// The encoding to read `path` in as a session left it: `enc`, if the file is
/// still as stamped `disk`, else None, to detect it.
fn kept_encoding(path: &[u16], enc: Option<Encoding>, disk: Option<text::Stamp>) -> Option<Encoding> {
    let mut z = path.to_vec();
    z.push(0);
    enc.filter(|_| disk.is_some() && text::stamp(&z) == disk)
}

/// Document `i` has unsaved changes, which the user hasn't said to drop.
fn unsaved(i: usize) -> bool {
    if let Some(l) = doc_later(i) { return l.modified; }
    unsafe { send(doc_edit(i), EM_GETMODIFY, 0, 0) != 0 && !doc_large(i).is_some_and(|l| l.discard) }
}

/// Ask to save unsaved changes. Returns false if the user cancelled.
fn check_save() -> bool {
    let a = app();
    if !unsaved(a.cur) { return true; }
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

/// If another program has changed the open file since it was loaded, saved
/// or last asked about, ask whether to reload it. Yes reloads it, keeping the
/// selection and top line; No keeps this text, marked unsaved. `saving`: a
/// save waits on the answer, and goes ahead on No. False if the user chose
/// to reload, even if that failed.
fn ask_reload(saving: bool) -> bool {
    let a = app();
    if a.path.is_empty() { return true; }
    let mut z = a.path.clone();
    z.push(0);
    let now = text::stamp(&z);
    // A file that can't be read now (deleted, or mid-save by another editor) hasn't changed yet.
    if now.is_none() || now == a.disk { return true; }
    a.disk = now;
    // Locked still, so only its time can have been set.
    if a.large.as_mut().is_some_and(|l| l.doc.restamp(now)) { return true; }
    let modified = unsafe { send(a.edit, EM_GETMODIFY, 0, 0) } != 0;
    let on_disk = a.large.as_ref().is_some_and(|l| !l.is_held());
    // A save of ours stopped partway, and the file has been out of reach since.
    let cut_off = on_disk && a.large.as_ref().is_some_and(|l| l.doc.stamp().is_none());
    let msg = format!("{}\n\n{}\nDo you want to reload it{}?{}",
                      String::from_utf16_lossy(&a.path),
                      if cut_off { "The last save of this file stopped partway, and another program may have changed it since." } else { "This file has been changed by another program." },
                      if modified { " and lose your changes" } else { "" },
                      if cut_off { "\n\nNo keeps your text, to be saved again. Choose that only if nothing else has changed the file: the start of the text is still read from it." }
                      else if on_disk && modified { "\n\nIf you choose No, your changes stay on the screen but can't be saved any more, not even as another file: the rest of the text was only in the file as it was." }
                      else if saving && !on_disk { "\n\nNo saves your version over it." } else { "" });
    let default_no = if modified { MB_DEFBUTTON2 } else { 0 };
    let reload = msgbox(a.hwnd, &msg, MB_YESNO | MB_ICONWARNING | default_no) == IDYES;
    if reload {
        let (s, e) = get_sel();
        let top = unsafe { send(app().edit, EM_GETFIRSTVISIBLELINE, 0, 0) };
        let place = large::place(app().cur);
        if load_file(app().path.clone()) {
            // The same selection and top line as before (the load scrolled to the start).
            match (place, app().large.is_some()) {
                (Some(p), true) => large::restore(p),
                (None, false) => unsafe { send(app().edit, EM_SETSEL, s, e as isize); send(app().edit, EM_LINESCROLL, 0, top); },
                // It has grown or shrunk past the size limit: stay at the start.
                _ => {}
            }
            return false;
        }
        // An error has been shown. One too big for the edit control leaves an
        // empty Untitled, with nothing to mark.
        if app().path.is_empty() { return false; }
    }
    // The rest of a file that isn't in memory is gone, so it can't be kept:
    // it takes no edits, and none can be saved, until it is loaded again.
    if let Some(l) = app().large.as_mut().filter(|l| !l.is_held()) {
        if cut_off && !reload { l.doc.accept(now); }
        return !reload;
    }
    // Kept, or the reload failed: this text isn't what's on disk, and nor is
    // any text undo can get back to.
    unsafe { send(app().edit, EM_SETMODIFY, 1, 0) };
    app().undo.forget_saved();
    update_title();
    !reload
}

/// The watcher saw the file change, or what put a check off is over.
fn check_file() {
    let a = app();
    // Not over another program: coming back starts a watcher, whose first look finds it.
    if !a.active { return; }
    // Not over a modal dialog or a minimized window: WM_ACTIVATE or WM_SIZE asks again once it's gone.
    if a.minimized || a.in_plugin || unsafe { IsWindowEnabled(a.hwnd) } == 0 {
        a.recheck = true;
        return;
    }
    ask_reload(false);
}

/// Saving as ANSI would lose characters: the encoding to save in, or None not to.
fn ask_lossy() -> Option<Encoding> {
    match msgbox(app().hwnd, "This file contains characters that can't be saved in the ANSI encoding and would be lost.\n\nSave as UTF-8 instead?\n\nYes = save as UTF-8\nNo = save as ANSI anyway\nCancel = don't save",
                 MB_YESNOCANCEL | MB_ICONWARNING) {
        IDYES => Some(Encoding::Utf8),
        IDNO => Some(Encoding::Ansi),
        _ => None,
    }
}

/// `write_to` for a file that isn't in memory (large.rs). `same`: `path` is its own.
fn write_on_disk(path: &[u16], same: bool, enc: Encoding) -> bool {
    use document::Failed;
    let name = String::from_utf16_lossy(path);
    let say = |why: &str| {
        let kept = if unsaved(app().cur) { "\n\nYour changes are still here, unsaved." } else { "" };
        msgbox(app().hwnd, &fmt_name(&format!("Cannot save the %% file: {why}.{kept}"), &name), MB_OK | MB_ICONERROR);
        false
    };
    let Some(mut enc) = large::confirm(enc) else { return say("the file can't be read, or there isn't enough memory") };
    let mut loses = match app().large.as_ref().map(|l| l.doc.loses(enc)) { Some(Ok(l)) => l, Some(Err(e)) => return say(&e.to_string()), None => return false };
    if loses {
        let Some(e) = ask_lossy() else { return false };
        (enc, loses) = (e, e == Encoding::Ansi);
    }
    let saved = large::save((!same).then_some(path), enc, loses);
    let a = app();
    let disk = a.large.as_ref().and_then(|l| l.doc.stamp());
    match saved {
        Ok(()) => {
            set_file(path.to_vec(), disk);
            let a = app();
            a.encoding = enc;
            unsafe { send(a.edit, EM_SETMODIFY, 0, 0) };
            a.undo.mark_saved();
            update_title();
            update_status(true);
            true
        }
        Err(Failed::Untouched(why)) => { if same { a.disk = disk; } say(&why) }
        Err(Failed::Partway { why, temp, from }) => {
            // Our own doing, not another program's, and no longer the text undo would call saved.
            a.disk = disk;
            a.undo.forget_saved();
            unsafe { send(a.edit, EM_SETMODIFY, 1, 0) };
            update_title();
            update_status(true);
            msgbox(a.hwnd, &fmt_name(&format!("Saving the %% file stopped partway: {why}.\n\nThe file is incomplete now, but all of your text is still here. Save it again, or save it as another file.\n\n\
                Until then, don't delete this file. It has the text from byte {from} on:\n{}", temp.display()), &name), MB_OK | MB_ICONERROR);
            false
        }
    }
}

fn write_to(path: &[u16], mut enc: Encoding) -> bool {
    let found = find_doc(path);
    // The open file's own, however its case is spelt (`c:` typed, `C:` from the dialog).
    let same = found == Some(app().cur);
    // Another document here holds that file: two documents for one file
    // would overwrite each other (and a session would keep only one).
    if found.is_some() && !same {
        msgbox(app().hwnd, &fmt_name("%% is open in another document in this window.\n\nClose it first, or choose another name.",
                                     &String::from_utf16_lossy(path)), MB_OK | MB_ICONWARNING);
        return false;
    }
    // Over a change another program made: ask first, as Yes reloads instead.
    if same && !ask_reload(true) { return false; }
    if app().large.as_ref().is_some_and(|l| !l.is_held()) { return write_on_disk(path, same, enc); }
    let a = app();
    let encode_failed = || { out_of_memory(); false };
    let encode = |enc| whole_text(|t| text::encode(t, enc)).flatten();
    let Some((mut data, lost)) = encode(enc) else { return encode_failed() };
    if lost {
        match ask_lossy() {
            Some(Encoding::Utf8) => {
                enc = Encoding::Utf8;
                let Some((d, _)) = encode(enc) else { return encode_failed() };
                data = d;
            }
            Some(_) => {}
            None => return false,
        }
    }
    let mut z = path.to_vec();
    z.push(0);
    match text::write_file(&z, &data) {
        Ok(()) => {
            set_file(path.to_vec(), text::stamp(&z));
            let a = app();
            a.encoding = enc;
            unsafe { send(a.edit, EM_SETMODIFY, 0, 0) };
            // Undo and redo back to this point clear the modified flag again.
            a.undo.mark_saved();
            update_title();
            update_status(true);
            true
        }
        Err(_) => {
            // One that failed partway has still changed the file: not another
            // program's change, and no longer the text undo would call saved.
            if same { a.disk = text::stamp(&z); a.undo.forget_saved(); }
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
        return write_to(&p, a.encoding);
    }
    let (hwnd, enc, cur) = (a.hwnd, a.encoding, a.path.clone());
    match filedlg::save_as(hwnd, &cur, enc) {
        filedlg::Outcome::Chosen((p, e)) => return write_to(&text::long_path(p), e),
        filedlg::Outcome::Cancelled => return false,
        filedlg::Outcome::Unavailable => {}
    }
    // Plain dialog without an encoding picker: keep the current encoding.
    let a = app();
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
    let p = text::long_path(buf[..n].to_vec());
    write_to(&p, enc)
}

fn open_dialog() {
    match filedlg::open(app().hwnd) {
        filedlg::Outcome::Chosen((p, e)) => { open_path(p, e); return; }
        filedlg::Outcome::Cancelled => return,
        filedlg::Outcome::Unavailable => {}
    }
    // Plain dialog without an encoding picker: detect the encoding.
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
    open_path(buf[..n].to_vec(), None);
}

// ---------------------------------------------------------------- documents
//
// A window holds several documents and shows one. The shown one's state is in
// `App`'s own fields, so the rest of n7e pad needn't know about the others;
// they wait in `App.docs`, each with its own hidden edit control, which keeps
// its text, selection, scroll position, zoom and modified flag.

/// Exchange the current document's state with `docs[i]`'s.
fn swap_doc(i: usize) {
    use core::mem::swap;
    let a = app();
    let d = &mut a.docs[i];
    swap(&mut a.edit, &mut d.edit);
    swap(&mut a.path, &mut d.path);
    swap(&mut a.encoding, &mut d.encoding);
    swap(&mut a.eol, &mut d.eol);
    swap(&mut a.bars, &mut d.bars);
    swap(&mut a.disk, &mut d.disk);
    swap(&mut a.undo, &mut d.undo);
    swap(&mut a.large, &mut d.large);
}

/// Document `i`'s edit control and path.
fn doc_edit(i: usize) -> HWND { let a = app(); if i == a.cur { a.edit } else { a.docs[i].edit } }
fn doc_path(i: usize) -> &'static [u16] { let a = app(); if i == a.cur { &a.path } else { &a.docs[i].path } }
fn doc_large(i: usize) -> Option<&'static large::Large> {
    let a = app();
    if i == a.cur { a.large.as_ref() } else { a.docs.get(i)?.large.as_ref() }
}
/// How document `i` was left, if it is listed but not loaded yet.
fn doc_later(i: usize) -> Option<&'static Later> {
    let a = app();
    if i == a.cur { None } else { a.docs.get(i)?.later.as_ref() }
}

/// Put the current document away, hidden, leaving its slot's empty state in `App`.
fn stash_current() {
    plugins::unlock_text();
    large::stop_search();
    let a = app();
    a.undo.end_group();
    a.undo.seal(); // typing on coming back is a new step
    a.watcher = None;
    a.dbl.0 = a.dbl.0.wrapping_sub(u32::MAX / 2); // a click on the next document is no triple click
    unsafe {
        ShowWindow(a.edit, SW_HIDE);
        // Only the shown control has the original's id, for GetDlgItem and UI Automation.
        SetWindowLongPtrW(a.edit, GWLP_ID, 0);
    }
    swap_doc(a.cur);
}

/// Show document `i` in place of the current one. False if it had yet to be
/// loaded and couldn't be: the user has been told, the current one is still
/// shown, and `i` may be off the list.
fn switch_doc(i: usize) -> bool {
    let a = app();
    if i == a.cur || i >= a.docs.len() { return i == a.cur; }
    if a.docs[i].later.is_some() { return load_doc(i); }
    let from = a.cur;
    stash_current();
    swap_doc(i);
    let a = app();
    a.cur = i;
    a.last_doc = from;
    unsafe { SetWindowLongPtrW(a.edit, GWLP_ID, ID_EDIT) };
    // Word Wrap was turned on or off while it was in the background.
    let wrapped = unsafe { GetWindowLongPtrW(a.edit, GWL_STYLE) } as u32 & ES_AUTOHSCROLL == 0;
    if wrapped != a.s.wrap { rewrap(); }
    unsafe { ShowWindow(app().edit, SW_SHOW) };
    layout();
    // Its first look asks about a change made on disk meanwhile.
    watch();
    update_title();
    update_status(true);
    large::scanned();
    unsafe { SetFocus(app().edit) };
    plugins::document_loaded();
    true
}

/// `switch_doc` to a document listed but not loaded. Everything that can fail
/// comes first or can be taken back, so no text a session kept is ever lost.
fn load_doc(i: usize) -> bool {
    let d = &mut app().docs[i];
    let Some(l) = &d.later else { return false };
    let read = if let Some(t) = &l.text {
        // A copy: the kept one goes only once the edit control has the text.
        let mut v = Vec::new();
        if v.try_reserve_exact(t.len()).is_err() { out_of_memory(); return false; }
        v.extend_from_slice(t);
        Ok((v, l.enc.unwrap_or(Encoding::Utf8), d.disk, None))
    } else {
        // Looked for while this one has no path, so what is found is another.
        let path = text::long_path(core::mem::take(&mut d.path));
        let other = find_doc(&path);
        d.path = path;
        // Named twice by an odd session: one document for a file, or they'd overwrite each other.
        if let Some(j) = other {
            remove_doc(i);
            return switch_doc(if j > i { j - 1 } else { j });
        }
        // shortcut: on this thread, so a share that doesn't answer holds up the
        // window, as File > Open does; load on a thread if that gets in the way.
        read_file(&d.path, kept_encoding(&d.path, l.enc, d.disk))
    };
    let path = d.path.clone();
    let (text, enc, disk, large) = match read {
        Ok(r) => r,
        Err(e) => {
            let msg = format!("{}\n\nDo you want to take it off the list of open documents?", load_error(e, &String::from_utf16_lossy(&path)));
            let yes = msgbox(app().hwnd, &msg, MB_YESNO | MB_ICONERROR | MB_DEFBUTTON2) == IDYES;
            // Asked with messages still coming in: only if it is where it was.
            if yes && doc_later(i).is_some() && doc_path(i) == path { remove_doc(i); }
            return false;
        }
    };
    let (from, last) = (app().cur, app().last_doc);
    stash_current();
    swap_doc(i);
    let a = app();
    a.cur = i;
    a.last_doc = from;
    a.edit = create_edit();
    layout();
    if !set_document(text, enc, path, disk, large) {
        // Not enough memory: back to the one shown before, and this one as it was.
        switch_doc(from);
        let a = app();
        a.last_doc = last;
        unsafe { DestroyWindow(core::mem::take(&mut a.docs[i].edit)) };
        out_of_memory();
        return false;
    }
    if let Some(l) = app().docs[i].later.take() { arrange(&l); }
    // As in `switch_doc`: its first look asks about a change made on disk meanwhile.
    watch();
    unsafe { SetFocus(app().edit) };
    true
}

/// Leave the document shown, just loaded, as a session kept it: unsaved or
/// not, with its selection and top line.
fn arrange(l: &Later) {
    let a = app();
    unsafe {
        if l.modified {
            send(a.edit, EM_SETMODIFY, 1, 0);
            // No step of the history holds the saved text.
            a.undo.clear(false);
            update_title();
        }
        let (sel, top) = (l.sel, l.top);
        if let Some(l) = &a.large {
            // Places in the file, as `h_doc_selection_top` gave them.
            let by = if l.is_held() { 2 } else { 1 };
            large::restore((sel.0 as u64 * by, sel.1 as u64 * by, top as u64 * by));
            return;
        }
        let n = GetWindowTextLengthW(a.edit).max(0) as usize;
        // The caret goes to the second end, as stored.
        send(a.edit, EM_SETSEL, sel.0.min(n), sel.1.min(n) as isize);
        // The control reads the count as an int. With Word Wrap switched since,
        // the row is another one: have the caret in view, as `rewrap` does.
        // shortcut: some rows off too if the window was resized since with Word
        // Wrap on; keep the top row's position in the text if that matters.
        if l.wrap == a.s.wrap { send(a.edit, EM_LINESCROLL, 0, top.min(i32::MAX as usize) as isize); }
        else { send(a.edit, EM_SCROLLCARET, 0, 0); }
    }
    update_status(true);
}

/// A new, empty document beside the others, made current; the caller fills it.
fn add_doc() {
    let from = app().cur;
    stash_current();
    let a = app();
    a.docs.push(Doc::empty());
    a.cur = a.docs.len() - 1;
    a.last_doc = from;
    a.edit = create_edit();
    layout();
}

/// The current document is an empty, unchanged Untitled: open into it, not beside it.
fn reusable() -> bool {
    let a = app();
    a.path.is_empty() && unsafe { GetWindowTextLengthW(a.edit) == 0 && send(a.edit, EM_GETMODIFY, 0, 0) == 0 }
}

/// The open document with this path, case ignored. Paths from outside go
/// through `text::long_path` first, so a short 8.3 spelling still matches.
fn find_doc(path: &[u16]) -> Option<usize> {
    // The case table costs a few milliseconds to build: not at startup.
    if (0..app().docs.len()).all(|i| doc_path(i).is_empty()) { return None; }
    let f = logic::fold_table();
    let same = |p: &[u16], q: &[u16]| p.len() == q.len() && p.iter().zip(q).all(|(&x, &y)| f[x as usize] == f[y as usize]);
    // An old session may have left a document a short path. It is looked up only if
    // it is `path`'s up to the first short name: on an offline share it would block.
    let long = |p: &[u16]| {
        let n = p[..p.iter().position(|&c| c == b'~' as u16)?].iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)? + 1;
        same(&p[..n], path.get(..n)?).then(|| text::long_path(p.to_vec()))
    };
    (0..app().docs.len()).find(|&i| {
        let p = doc_path(i);
        !p.is_empty() && (same(p, path) || long(p).is_some_and(|p| same(&p, path)))
    })
}

/// Open `path` beside the open documents, or show it if it is open already;
/// `forced` (an encoding picked in the Open dialog) then reloads it in that one.
fn open_path(path: Vec<u16>, forced: Option<Encoding>) {
    let path = text::long_path(path);
    if let Some(i) = find_doc(&path) {
        if switch_doc(i) && forced.is_some() && check_save() { load_file_as(path, forced); }
        return;
    }
    let fresh = !reusable();
    if fresh { add_doc(); }
    // An error has been shown: don't leave an empty document behind.
    if !load_file_as(path, forced) && fresh && reusable() { close_doc(false); }
}

/// Edit > Preferences: open the config file this window reads and writes.
/// One not there yet is written first with every setting's current value
/// (and its folder made), so the user sees the names to edit.
fn open_preferences() {
    let Some(p) = settings::path() else { return };
    let p = p[..p.len() - 1].to_vec();
    if !exists(&p) { save_settings(); }
    open_path(p, None);
}

/// File > Close: close the current document (asking to save it, if `ask`) and
/// show the last one shown, or a neighbour. The last one left is emptied
/// instead, and so is this one if the other can't be loaded.
fn close_doc(ask: bool) {
    if ask && !check_save() { return; }
    let a = app();
    let n = a.docs.len();
    if n == 1 { new_document(); return; }
    let (gone, edit) = (a.cur, a.edit);
    let next = if a.last_doc < n && a.last_doc != gone { a.last_doc } else if gone + 1 < n { gone + 1 } else { gone - 1 };
    switch_doc(next);
    // Found anew: loading the other may have taken it off the list.
    match app().docs.iter().position(|d| d.edit == edit) {
        Some(gone) => remove_doc(gone),
        None => new_document(),
    }
}

/// Drop document `i`, not the one shown.
fn remove_doc(i: usize) {
    let a = app();
    let d = a.docs.remove(i);
    if a.cur > i { a.cur -= 1; }
    a.last_doc = usize::MAX;
    if d.edit != 0 { unsafe { DestroyWindow(d.edit) }; }
}

/// Ctrl+Tab: back to the document shown before this one, or else the next.
fn last_doc() {
    let a = app();
    let n = a.docs.len();
    if n < 2 { return; }
    switch_doc(if a.last_doc < n && a.last_doc != a.cur { a.last_doc } else { (a.cur + 1) % n });
}

/// Closing the window: ask about each document with unsaved changes, showing
/// it first. False if the user cancelled.
fn check_save_all() -> bool {
    if !check_save() { return false; }
    for i in 0..app().docs.len() {
        if i != app().cur && unsaved(i) {
            if !switch_doc(i) || !check_save() { return false; }
        }
    }
    true
}

/// The window may close: sessions.dll has kept the unsaved changes, or the
/// user has been asked. It can't keep those to a file that isn't in memory:
/// the user is asked about them first, and on No it keeps the file as it was.
fn may_close() -> bool {
    let mut ok = true;
    for i in 0..app().docs.len() {
        if !unsaved(i) || doc_large(i).is_none_or(|l| l.is_held()) { continue; }
        switch_doc(i);
        ok = check_save();
        if !ok { break; }
        discard(i, true);
    }
    let ok = ok && (plugins::closing() || check_save_all());
    if !ok { for i in 0..app().docs.len() { discard(i, false); } }
    ok
}

/// The edits to document `i`, if to a file that isn't in memory, needn't be asked about.
fn discard(i: usize, yes: bool) {
    let a = app();
    let l = if i == a.cur { &mut a.large } else { &mut a.docs[i].large };
    if let Some(l) = l.as_mut().filter(|l| !l.is_held()) { l.discard = yes; }
}

/// `HostApi::open_doc`: a document beside the others, made current, with `l.text`,
/// or loaded from `path`, in `l.enc` if the file is still as stamped `disk`, else
/// detected. None, with nothing new shown, if it couldn't be opened; no
/// message is shown. A path to load that is already open is shown as it is;
/// text given always gets a document of its own, so none is ever dropped.
fn open_doc(path: Vec<u16>, disk: Option<text::Stamp>, mut l: Later) -> Option<usize> {
    let text = l.text.take();
    // A session written before paths were made long may hold a short one.
    // Only a file about to be read: one kept as text may be on an offline share.
    let path = if text.is_none() { text::long_path(path) } else { path };
    if text.is_none() {
        if let Some(i) = find_doc(&path) { return switch_doc(i).then(|| app().cur); }
    }
    let fresh = !reusable();
    if fresh { add_doc(); }
    let ok = match text {
        None => { let enc = kept_encoding(&path, l.enc, disk); read_document(path, enc).is_ok() }
        Some(t) => set_document(t, l.enc.unwrap_or(Encoding::Utf8), path, disk, None),
    };
    if !ok {
        if fresh && reusable() { close_doc(false); }
        return None;
    }
    arrange(&l);
    Some(app().cur)
}

/// `HostApi::list_doc`: a document put at `at` in the list, not loaded until it is shown.
fn list_doc(at: usize, path: Vec<u16>, disk: Option<text::Stamp>, l: Later) -> bool {
    let a = app();
    if at > a.docs.len() { return false; }
    a.docs.insert(at, Doc { path, disk, later: Some(l), ..Doc::empty() });
    if a.cur >= at { a.cur += 1; }
    a.last_doc = usize::MAX;
    true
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
    if a.large.is_some() { large::search(p, down, search_mode()); return false; }
    let (case, wrap) = (a.s.match_case, a.s.wrap_around);
    let (s, e) = get_sel();
    let found = match search_mode() {
        Some(m) => match with_text(|t| mode_find_next(m, t, &p, s, e, down, wrap, case)) {
            Ok(f) => f,
            Err(why) => { bad_pattern(&why); return false; }
        },
        None => with_text(|t| logic::find_next(t, &p, s, e, down, wrap, fold(case))).map(|(i, w)| (i, i + p.len(), w)),
    };
    match found {
        Some((i, j, wrapped)) => {
            set_sel(i, j);
            found_status(wrapped, down);
            true
        }
        None => { not_found(&p); false }
    }
}

fn found_status(wrapped: bool, down: bool) {
    find_status(match (wrapped, down) {
        (false, _) => "",
        (true, true) => " Found next from the top",
        (true, false) => " Found next from the bottom",
    });
}

fn not_found(p: &[u16]) {
    let a = app();
    let owner = if a.find_dlg != 0 { a.find_dlg } else { a.hwnd };
    msgbox(owner, &format!("Cannot find \"{}\"", String::from_utf16_lossy(p)), MB_OK | MB_ICONINFORMATION);
}

/// The plugin whose search mode Find and Replace use: one offers it and its
/// box is ticked.
fn search_mode() -> Option<usize> {
    if app().s.find_mode { plugins::find_mode().map(|(i, _)| i) } else { None }
}

/// Find Next / Find Previous in plugin `m`'s search mode, as
/// `logic::find_next` but giving the match's end too, or the plugin's
/// complaint about the pattern. Down never stops on an empty match at the
/// caret, so Find Next always moves on.
fn mode_find_next(m: usize, t: &[u16], p: &[u16], s: usize, e: usize, down: bool, wrap: bool, case: bool)
    -> Result<Option<(usize, usize, bool)>, String> {
    use n7e_plugin_api::{FIND_DOWN, FIND_MATCH_CASE, FIND_NOT_EMPTY};
    let flags = if down { FIND_DOWN } else { 0 } | if case { FIND_MATCH_CASE } else { 0 };
    let tries = [(if down { e } else { s }, flags | if down { FIND_NOT_EMPTY } else { 0 }), (if down { 0 } else { t.len() + 1 }, flags)]; // + 1: a match at the very end counts
    for (n, &(from, f)) in tries.iter().enumerate().take(if wrap { 2 } else { 1 }) {
        match plugins::find(m, t, p, &[], from, f) {
            plugins::Found::At(i, j, _) => return Ok(Some((i, j, n == 1))),
            plugins::Found::Bad(why) => return Err(why),
            _ => {}
        }
    }
    Ok(None)
}

fn bad_pattern(why: &str) {
    let a = app();
    msgbox(if a.find_dlg != 0 { a.find_dlg } else { a.hwnd }, why, MB_OK | MB_ICONWARNING);
}

/// The Find dialogs' hook, set only when a plugin offers a search mode: adds
/// its check box and keeps `find_mode` as the box is ticked.
unsafe extern "system" fn find_hook(dlg: HWND, m: u32, w: WPARAM, _: LPARAM) -> usize {
    match m {
        WM_INITDIALOG => {
            if let Some((_, label)) = plugins::find_mode() { add_mode_box(dlg, label, app().s.find_mode); }
            1
        }
        WM_COMMAND if w & 0xFFFF == ID_FIND_MODE as usize => {
            app().s.find_mode = send(GetDlgItem(dlg, ID_FIND_MODE), BM_GETCHECK, 0, 0) == 1;
            0
        }
        _ => 0,
    }
}

/// Put a check box labelled `label` (UTF-8, `&` marking its access key) under
/// the dialog's lowest check box, as far below it as that one is below the
/// one before, and after it in the Tab order; the dialog grows to fit.
unsafe fn add_mode_box(dlg: HWND, label: &[u8], checked: bool) {
    // Visible by style: the dialog itself isn't shown yet.
    let (mut boxes, mut bottom) = (Vec::new(), 0);
    let mut c = GetWindow(dlg, GW_CHILD);
    while c != 0 {
        let style = GetWindowLongPtrW(c, GWL_STYLE) as u32;
        if style & WS_VISIBLE != 0 {
            let mut r: RECT = core::mem::zeroed();
            GetWindowRect(c, &mut r);
            MapWindowPoints(0, dlg, &mut r as *mut RECT as *mut POINT, 2);
            bottom = bottom.max(r.bottom);
            let check = matches!(style & 0xF, 2 | BS_AUTOCHECKBOX); // BS_CHECKBOX, BS_AUTOCHECKBOX
            if check && send(c, WM_GETDLGCODE, 0, 0) & DLGC_BUTTON != 0 { boxes.push((r, c)); }
        }
        c = GetWindow(c, GW_HWNDNEXT);
    }
    boxes.sort_by_key(|b| b.0.top);
    let Some(&(last, after)) = boxes.last() else { return };
    let height = last.bottom - last.top;
    let step = if boxes.len() > 1 { last.top - boxes[boxes.len() - 2].0.top } else { height * 3 / 2 };
    let width = boxes.iter().map(|b| b.0.right - b.0.left).max().unwrap_or(0);
    let text = wide(&String::from_utf8_lossy(label));
    let b = CreateWindowExW(0, wz!("Button"), text.as_ptr(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX,
                            last.left, last.top + step, width, height, dlg, ID_FIND_MODE as HMENU, app().hinst, null_mut());
    if b == 0 { return; }
    // shortcut: the font is the dialog's at creation; a DPI change while it is open may leave this box's text a different size.
    send(b, WM_SETFONT, send(dlg, WM_GETFONT, 0, 0) as usize, 0);
    send(b, BM_SETCHECK, checked as usize, 0);
    SetWindowPos(b, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    let grow = (last.bottom + step - bottom).max(0);
    let mut r: RECT = core::mem::zeroed();
    GetWindowRect(dlg, &mut r);
    SetWindowPos(dlg, 0, 0, 0, r.right - r.left, r.bottom - r.top + grow, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
}

/// The status bar's first part says when Find wrapped, as in the original.
fn find_status(s: &str) {
    if app().status != 0 { set_part(0, s); }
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
        // shortcut: in Regex mode the seed isn't escaped, so `a.b` selected finds `a.b` and `axb`; escape it if users trip on it.
        let (s, e) = get_sel();
        if e > s && large::wide_sel().is_none() {
            let sel = with_text(|t| logic::find_seed(&t[s.min(t.len())..e.min(t.len())]).map(|x| x.to_vec()));
            if let Some(sel) = sel {
                a.find_buf = [0; 256];
                a.find_buf[..sel.len()].copy_from_slice(&sel);
            }
        }
        a.fr = core::mem::zeroed();
        a.fr.lStructSize = core::mem::size_of::<FINDREPLACEW>() as u32;
        a.fr.hwndOwner = a.hwnd;
        a.s.find_used = true;
        // Replace has no direction buttons and always searches down.
        let down = if replace || !a.s.reverse { FR_DOWN } else { 0 };
        a.fr.Flags = down | FR_HIDEWHOLEWORD | FR_SHOWWRAPAROUND
            | if a.s.wrap_around { FR_WRAPAROUND } else { 0 }
            | if a.s.match_case { FR_MATCHCASE } else { 0 };
        // A plugin's search mode adds its box from the hook; without one the dialog is the original's.
        if plugins::find_mode().is_some() {
            a.fr.Flags |= FR_ENABLEHOOK;
            a.fr.lpfnHook = find_hook as *const () as usize;
        }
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
    let down = f & FR_DOWN != 0;
    let case = f & FR_MATCHCASE != 0;
    // Every message carries the dialog's current options; keep them.
    a.s.reverse = !down;
    a.s.match_case = case;
    a.s.wrap_around = f & FR_WRAPAROUND != 0;
    if f & FR_DIALOGTERM != 0 { a.find_dlg = 0; find_status(""); large::stop_search(); return; }
    if f & FR_FINDNEXT != 0 { search(down); return; }
    let p = pattern();
    let r = logic::until_nul(&a.repl_buf).to_vec();
    if f & FR_REPLACEALL != 0 && a.large.as_ref().is_some_and(|l| !l.is_held()) { return large::replace_all(p, r, search_mode()); }
    // A selection that isn't all loaded is no match: on to the next one.
    if f & FR_REPLACE != 0 && large::wide_sel().is_some() { search(true); return; }
    if let Some(m) = search_mode().filter(|_| f & (FR_REPLACE | FR_REPLACEALL) != 0) {
        return mode_replace(m, &p, &r, f & FR_REPLACEALL != 0, case);
    }
    if f & FR_REPLACE != 0 {
        let (s, e) = get_sel();
        let selected_matches = e - s == p.len() && with_text(|t| logic::matches_at(t, s, &p, fold(case)));
        if selected_matches {
            if !large::may_change() { return; }
            replace_sel(r);
        }
        search(true);
    } else if f & FR_REPLACEALL != 0 {
        if p.is_empty() { return; }
        let Some(out) = whole_text(|t| logic::replace_all(t, &p, &r, fold(case))) else { return out_of_memory() };
        match out {
            Some((o, _)) => replace_whole(o),
            None => { msgbox(a.find_dlg, &format!("Cannot find \"{}\"", String::from_utf16_lossy(&p)), MB_OK | MB_ICONINFORMATION); }
        }
    }
}

/// Replace All's new text: one change, so a single undo step, and no O(n^2) edits.
fn replace_whole(new: Vec<u16>) {
    if app().large.is_some() {
        match app().large.as_ref().and_then(|l| l.doc.text()) { Some(old) => large::replace_held(&old, &new), None => out_of_memory() }
        return;
    }
    unsafe { send(app().edit, EM_SETSEL, 0, -1) };
    replace_sel(new);
    set_sel(0, 0);
}

/// Replace (`all` false) or Replace All in plugin `m`'s search mode, as the
/// plain-text versions above: Replace swaps the selection only if it is the
/// match that starts there, then finds the next.
fn mode_replace(m: usize, p: &[u16], r: &[u16], all: bool, case: bool) {
    use n7e_plugin_api::{FIND_DOWN, FIND_MATCH_CASE, FIND_NOT_EMPTY, FIND_REPLACE};
    use plugins::Found;
    let flags = FIND_DOWN | FIND_REPLACE | if case { FIND_MATCH_CASE } else { 0 };
    if !all {
        let (s, e) = get_sel();
        match with_text(|t| plugins::find(m, t, p, r, s, flags)) {
            Found::At(i, j, new) if (i, j) == (s, e) => {
                if !large::may_change() { return; }
                replace_sel(new);
            }
            Found::Bad(why) => return bad_pattern(&why),
            _ => {}
        }
        search(true);
        return;
    }
    if p.is_empty() { return; }
    let mut bad = None;
    let out = whole_text(|t| logic::replace_matches(t, |from, not_empty| {
        match plugins::find(m, t, p, r, from, flags | if not_empty { FIND_NOT_EMPTY } else { 0 }) {
            Found::At(i, j, new) => Some((i, j, new)),
            Found::Bad(why) => { bad = Some(why); None }
            _ => None,
        }
    }));
    match (out, bad) {
        (_, Some(why)) => bad_pattern(&why),
        (None, _) => out_of_memory(),
        (Some(Some((o, _))), None) => replace_whole(o),
        (Some(None), None) => { msgbox(app().find_dlg, &format!("Cannot find \"{}\"", String::from_utf16_lossy(p)), MB_OK | MB_ICONINFORMATION); }
    }
}

// ---------------------------------------------------------------- Go To dialog

/// A dialog item: (style, x, y, cx, cy, id, class atom, text), in dialog
/// units. Class atoms: 0x80 button, 0x81 edit, 0x82 static.
type DlgItem<'a> = (u32, u16, u16, u16, u16, u16, u16, &'a str);

/// An in-memory modal dialog template (DLGTEMPLATE plus items) in 9 pt
/// Segoe UI, for DialogBoxIndirectParamW. As u32s, so it is DWORD-aligned.
fn dialog_template(title: &str, cx: u16, cy: u16, items: &[DlgItem]) -> Vec<u32> {
    let mut v: Vec<u16> = Vec::new();
    let push32 = |v: &mut Vec<u16>, x: u32| { v.push(x as u16); v.push((x >> 16) as u16); };
    let push_str = |v: &mut Vec<u16>, s: &str| { v.extend(s.encode_utf16()); v.push(0); };
    push32(&mut v, WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_SETFONT | DS_CENTER);
    push32(&mut v, 0);
    v.extend_from_slice(&[items.len() as u16, 0, 0, cx, cy]); // cdit, x, y, cx, cy
    v.extend_from_slice(&[0, 0]); // no menu, default class
    push_str(&mut v, title);
    v.push(9);
    push_str(&mut v, "Segoe UI");
    for &(style, x, y, cx, cy, id, class, text) in items {
        if v.len() % 2 == 1 { v.push(0); } // each item starts on a DWORD
        push32(&mut v, style | WS_CHILD | WS_VISIBLE);
        push32(&mut v, 0);
        v.extend_from_slice(&[x, y, cx, cy, id, 0xFFFF, class]);
        push_str(&mut v, text);
        v.push(0); // no creation data
    }
    if v.len() % 2 == 1 { v.push(0); }
    v.chunks(2).map(|c| c[0] as u32 | (c[1] as u32) << 16).collect()
}

fn goto_template() -> Vec<u32> {
    dialog_template("Go To Line", 180, 62, &[
        (0, 7, 7, 166, 9, 0xFFFF, 0x82, "&Line number:"),
        (WS_BORDER | WS_TABSTOP | ES_NUMBER | ES_AUTOHSCROLL, 7, 18, 166, 13, 100, 0x81, ""),
        (WS_TABSTOP | BS_DEFPUSHBUTTON, 69, 40, 50, 14, IDOK as u16, 0x80, "Go To"),
        (WS_TABSTOP, 123, 40, 50, 14, IDCANCEL as u16, 0x80, "Cancel"),
    ])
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
                // A large file's lines are still being counted for a while (`false`).
                let (max, all) = large::lines().unwrap_or_else(|| (send(app().edit, EM_GETFILELINECOUNT, 0, 0) as u64, true));
                if ok == 0 || n == 0 || n as u64 > max {
                    let t = if ok == 0 || n == 0 || all { wide("The line number is beyond the total number of lines") }
                            else { wide(&large::counting(max)) };
                    MessageBoxW(h, t.as_ptr(), wz!("n7e_pad - Goto Line"), MB_OK);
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
    let cur = if a.large.is_some() { cur + large::first_line().unwrap_or(0) as isize } else { cur };
    let t = goto_template();
    let r = unsafe { DialogBoxIndirectParamW(a.hinst, t.as_ptr().cast(), a.hwnd, goto_proc, cur) };
    if r > 0 && a.large.is_some() { large::go_to(r as u64 - 1); }
    else if r > 0 {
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
        replace_sel(s);
    }
}

fn open_url(url: &str) {
    let u = wide(url);
    unsafe { ShellExecuteW(app().hwnd, wz!("open"), u.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

fn choose_font() {
    let a = app();
    // The dialog reads lfHeight with the screen DC's DPI (the system DPI), as
    // the original assumes; the window's DPI differs on a monitor with other
    // scaling, and the dialog would show (and OK would keep) the wrong size.
    let sys_dpi = unsafe {
        let dc = GetDC(0);
        let d = GetDeviceCaps(dc, LOGPIXELSY);
        ReleaseDC(0, dc);
        d.max(96)
    };
    let h = -((a.s.point10 * sys_dpi + 360) / 720);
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
    if let Ok(exe) = std::env::current_exe() { let _ = std::process::Command::new(exe).spawn(); }
}

const ID_ABOUT_ICON: u16 = 100;
const ID_ABOUT_PLUGINS: u16 = 101;

/// The About box; `plugins` is the text from `logic::plugin_list`.
fn about_template(plugins: &str) -> Vec<u32> {
    let text = format!("{} (Rust rewrite)\nVersion {}\n\nA fast, dependency-free plain text editor.", APP_NAME, env!("APP_VERSION"));
    // The "none" text wraps onto two lines; a list has one line per DLL.
    let lines = plugins.lines().count().clamp(2, 40) as u16;
    let ok_y = 58 + 9 * lines + 10;
    dialog_template(&format!("About {}", APP_NAME), 222, ok_y + 22, &[
        (SS_ICON, 10, 10, 21, 20, ID_ABOUT_ICON, 0x82, ""),
        (0, 42, 10, 170, 40, 0xFFFF, 0x82, &text),
        (SS_NOPREFIX, 42, 58, 170, 9 * lines, ID_ABOUT_PLUGINS, 0x82, plugins),
        (WS_TABSTOP | BS_DEFPUSHBUTTON, 162, ok_y, 50, 14, IDOK as u16, 0x80, "OK"),
    ])
}

unsafe extern "system" fn about_proc(h: HWND, m: u32, w: WPARAM, _l: LPARAM) -> isize {
    match m {
        WM_INITDIALOG => {
            send(GetDlgItem(h, ID_ABOUT_ICON as i32), STM_SETICON, LoadIconW(app().hinst, 1 as *const u16) as usize, 0);
            1
        }
        WM_COMMAND => match loword(w) as i32 {
            IDOK | IDCANCEL => { EndDialog(h, 0); 1 }
            _ => 0,
        },
        _ => 0,
    }
}

fn about() {
    let a = app();
    let list = logic::plugin_list(a.plugin_files.iter().map(|f| (f.file.as_str(), f.name.as_deref())));
    let t = about_template(&list);
    unsafe { DialogBoxIndirectParamW(a.hinst, t.as_ptr().cast(), a.hwnd, about_proc, 0) };
}

fn init_menu() {
    let a = app();
    let m = a.menu;
    unsafe {
        let has_sel = app_has_selection();
        let has_text = GetWindowTextLengthW(a.edit) > 0;
        let en = |id: u16, on: bool| { EnableMenuItem(m, id as u32, if on { MF_ENABLED } else { MF_GRAYED }); };
        en(IDM_UNDO, a.undo.can_undo());
        en(IDM_REDO, a.undo.can_redo());
        en(IDM_CUT, has_sel);
        en(IDM_COPY, has_sel);
        en(IDM_DELETE, has_sel);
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
    match id {
        IDM_NEW => { if !reusable() { add_doc(); } new_document(); }
        IDM_CLOSE => close_doc(true),
        // Emptied first, so the window then closes without asking again and
        // sessions.dll doesn't keep the closed document.
        IDM_CLOSE_LAST => if a.docs.len() > 1 { close_doc(true) } else if check_save() {
            new_document();
            unsafe { PostMessageW(app().hwnd, WM_CLOSE, 0, 0); }
        },
        IDM_LASTDOC => last_doc(),
        IDM_NEWWINDOW => new_window(),
        IDM_OPEN => open_dialog(),
        IDM_SAVE => { save(false); }
        IDM_SAVEAS => { save(true); }
        IDM_EXIT => unsafe { PostMessageW(a.hwnd, WM_CLOSE, 0, 0); }
        IDM_UNDO => unsafe { send(a.edit, WM_UNDO, 0, 0); }
        IDM_REDO => unsafe { send(a.edit, EM_REDO, 0, 0); }
        IDM_CUT => unsafe { send(a.edit, WM_CUT, 0, 0); }
        IDM_COPY => unsafe { send(a.edit, WM_COPY, 0, 0); }
        IDM_PASTE => unsafe { send(a.edit, WM_PASTE, 0, 0); }
        IDM_DELETE => unsafe { send(a.edit, WM_CLEAR, 0, 0); }
        IDM_FIND => open_find(false),
        IDM_REPLACE => open_find(true),
        IDM_FINDNEXT => { search(true); }
        IDM_FINDPREV => { search(false); }
        IDM_GOTO => goto_line(),
        IDM_SELECTALL => {
            unsafe { send(a.edit, EM_SETSEL, 0, -1) };
        }
        IDM_TIMEDATE => insert_time_date(),
        IDM_PREFERENCES => open_preferences(),
        // Offered to the plugins first: Vim keys refuse it in Visual mode (#87).
        IDM_OUTDENT => if plugins::dispatch(WM_COMMAND, IDM_OUTDENT as usize, 0).is_none() { shift_lines(false) },
        IDM_WRAP => toggle_wrap(),
        IDM_FONT => choose_font(),
        IDM_STATUSBAR => show_status(!a.s.status_bar),
        IDM_ZOOMIN => set_zoom(logic::zoom_in(zoom_percent())),
        IDM_ZOOMOUT => set_zoom(logic::zoom_out(zoom_percent())),
        IDM_ZOOMRESET => set_zoom(100),
        IDM_HELP => open_url("https://github.com/cwn-dev/n7e_pad"),
        IDM_ABOUT => about(),
        _ => plugins::command(id),
    }
    let a = app();
    if a.edit != 0 && id != IDM_EXIT && id != IDM_FIND && id != IDM_REPLACE { unsafe { SetFocus(a.edit) }; }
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
        add(f, IDM_CLOSE, "&Close\tCtrl+F4");
        sep(f);
        add(f, IDM_EXIT, "E&xit");
        pop(bar, f, "&File");

        let e = CreatePopupMenu();
        add(e, IDM_UNDO, "&Undo\tCtrl+Z");
        add(e, IDM_REDO, "&Redo\tCtrl+Y");
        sep(e);
        add(e, IDM_CUT, "Cu&t\tCtrl+X");
        add(e, IDM_COPY, "&Copy\tCtrl+C");
        add(e, IDM_PASTE, "&Paste\tCtrl+V");
        add(e, IDM_DELETE, "De&lete\tDel");
        sep(e);
        add(e, IDM_FIND, "&Find...\tCtrl+F");
        add(e, IDM_FINDNEXT, "Find &Next\tF3");
        add(e, IDM_FINDPREV, "Find Pre&vious\tShift+F3");
        add(e, IDM_REPLACE, "&Replace...\tCtrl+H");
        add(e, IDM_GOTO, "&Go To...\tCtrl+G");
        sep(e);
        add(e, IDM_SELECTALL, "Select &All\tCtrl+A");
        add(e, IDM_TIMEDATE, "Time/&Date\tF5");
        sep(e);
        add(e, IDM_PREFERENCES, "Pr&eferences");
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
        add(h, IDM_ABOUT, "&About n7e_pad");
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
        ACCEL { fVirt: c, key: b'F' as u16, cmd: IDM_FIND },
        ACCEL { fVirt: v, key: VK_F3, cmd: IDM_FINDNEXT },
        ACCEL { fVirt: FVIRTKEY | FSHIFT, key: VK_F3, cmd: IDM_FINDPREV },
        ACCEL { fVirt: c, key: b'H' as u16, cmd: IDM_REPLACE },
        ACCEL { fVirt: c, key: b'G' as u16, cmd: IDM_GOTO },
        ACCEL { fVirt: c, key: b'A' as u16, cmd: IDM_SELECTALL },
        // Ctrl+Z is the edit control's own (WM_CHAR 0x1A), handled in edit_subclass.
        ACCEL { fVirt: c, key: b'Y' as u16, cmd: IDM_REDO },
        ACCEL { fVirt: cs, key: b'Z' as u16, cmd: IDM_REDO },
        ACCEL { fVirt: v, key: VK_F5, cmd: IDM_TIMEDATE },
        ACCEL { fVirt: c, key: VK_OEM_PLUS, cmd: IDM_ZOOMIN },
        ACCEL { fVirt: c, key: VK_ADD, cmd: IDM_ZOOMIN },
        ACCEL { fVirt: c, key: VK_OEM_MINUS, cmd: IDM_ZOOMOUT },
        ACCEL { fVirt: c, key: VK_SUBTRACT, cmd: IDM_ZOOMOUT },
        ACCEL { fVirt: c, key: b'0' as u16, cmd: IDM_ZOOMRESET },
        ACCEL { fVirt: c, key: VK_NUMPAD0, cmd: IDM_ZOOMRESET },
        // Not the original's: there Shift+Tab types a tab, like Tab.
        ACCEL { fVirt: FVIRTKEY | FSHIFT, key: VK_TAB, cmd: IDM_OUTDENT },
        ACCEL { fVirt: c, key: VK_TAB, cmd: IDM_LASTDOC },
        ACCEL { fVirt: c, key: VK_F4, cmd: IDM_CLOSE },
        ACCEL { fVirt: c, key: b'W' as u16, cmd: IDM_CLOSE_LAST },
    ];
    unsafe { CreateAcceleratorTableW(t.as_ptr(), t.len() as i32) }
}

/// Save the preferences, with the window's normal position and size.
fn save_settings() {
    let a = app();
    let mut wp: WINDOWPLACEMENT = unsafe { core::mem::zeroed() };
    wp.length = core::mem::size_of::<WINDOWPLACEMENT>() as u32;
    if unsafe { GetWindowPlacement(a.hwnd, &mut wp) } != 0 {
        let r = wp.rcNormalPosition;
        a.s.x = r.left; a.s.y = r.top; a.s.w = r.right - r.left; a.s.h = r.bottom - r.top;
        a.s.maximized = wp.showCmd == SW_SHOWMAXIMIZED as u32;
    }
    settings::save(&a.s, &mut a.s_saved);
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let a = app();
    if m == a.fr_msg && a.fr_msg != 0 { on_find_msg(); return 0; }
    match m {
        WM_SIZE => {
            if a.edit != 0 { layout(); }
            a.minimized = w == SIZE_MINIMIZED;
            // Restored: a check put off while minimized (posted, as below).
            if !a.minimized && core::mem::take(&mut a.recheck) { PostMessageW(h, WM_CHECK_FILE, 0, 0); }
            0
        }
        // In front: watch the file, starting with a look for changes made while away.
        WM_ACTIVATEAPP => { a.active = w != 0; watch(); 0 }
        WM_ACTIVATE => {
            // A check a modal dialog put off: closing it activates the window.
            // Posted: no message box in the middle of activation.
            if loword(w) != WA_INACTIVE && hiword(w) == 0 && core::mem::take(&mut a.recheck) {
                PostMessageW(h, WM_CHECK_FILE, 0, 0);
            }
            DefWindowProcW(h, m, w, l)
        }
        WM_CHECK_FILE => { check_file(); 0 }
        WM_SETFOCUS => { if a.edit != 0 { SetFocus(a.edit); } 0 }
        WM_INITMENUPOPUP => { init_menu(); plugins::menu_opening(w as HMENU); 0 }
        WM_COMMAND => {
            if l != 0 && l == a.edit {
                match hiword(w) {
                    EN_CHANGE => {
                        a.changed = true;
                        // A change the history didn't see: what it holds no longer fits the text.
                        if !a.undo_busy { forget_undo(); }
                        let a = app();
                        let modified = send(a.edit, EM_GETMODIFY, 0, 0) != 0;
                        if modified != a.title_dirty { update_title(); }
                    }
                    EN_ERRSPACE | EN_MAXTEXT => out_of_memory(),
                    _ => {}
                }
                return 0;
            }
            // Another control's notification (the old edit control's, while Word
            // Wrap destroys it) is not a menu or accelerator command.
            if l == 0 { command(loword(w)); }
            0
        }
        WM_DROPFILES => {
            let hdrop = w as HANDLE;
            let mut buf = vec![0u16; 32768];
            let n = DragQueryFileW(hdrop, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
            DragFinish(hdrop);
            SetForegroundWindow(h);
            if n > 0 { open_path(buf[..n].to_vec(), None); }
            0
        }
        // Another n7e pad started with a file hands it over (issue 45). 1 takes it;
        // 0 (busy, another config, bad data) makes the sender open a window of its own.
        WM_COPYDATA => {
            let cds = &*(l as *const COPYDATASTRUCT);
            if !plugins::loaded(SESSIONS_DLL) || busy() || IsWindowVisible(h) == 0 || cds.dwData != COPYDATA_OPEN || cds.lpData.is_null() { return 0; }
            let data = core::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
            let Some(path) = settings::path().and_then(|c| logic::forwarded_path(data, &c[..c.len() - 1])) else { return 0 };
            // Last, as it can't be undone: wParam is the sender's process id.
            if !take_claim(w as u32) { return 0; }
            a.forwarded.push(path);
            // Opened from the queue, so the sender isn't kept waiting on a load or a prompt.
            PostMessageW(h, WM_OPEN_FORWARDED, 0, 0);
            if IsIconic(h) != 0 { ShowWindow(h, SW_RESTORE); }
            // The sender called AllowSetForegroundWindow for this process.
            SetForegroundWindow(h);
            1
        }
        WM_OPEN_FORWARDED => {
            // A dialog, menu or plugin callback started since the file was taken: try again later.
            if busy() { SetTimer(h, TIMER_FORWARDED, 250, null()); return 0; }
            // A cancelled "Cannot find ... create?" just leaves the window as it was.
            for p in core::mem::take(&mut app().forwarded) { open_from_cmdline(p); }
            0
        }
        WM_SCANNED => { large::scanned(); 0 }
        WM_TIMER if w == TIMER_SCANNED => { KillTimer(h, TIMER_SCANNED); large::scanned(); 0 }
        WM_TIMER if w == TIMER_SEARCH => { large::search_on(); 0 }
        WM_VSCROLL if l != 0 && l == a.vbar => { large::on_scroll(loword(w) as usize); 0 }
        // Over the large file's scroll bar. Not one the control passed up itself.
        WM_MOUSEWHEEL if a.large.is_some() && a.edit_depth == 0 => send(a.edit, m, w, l),
        WM_TIMER if w == TIMER_FORWARDED => {
            KillTimer(h, TIMER_FORWARDED);
            PostMessageW(h, WM_OPEN_FORWARDED, 0, 0);
            0
        }
        WM_DPICHANGED => {
            let r = &*(l as *const RECT);
            SetWindowPos(h, 0, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            apply_font();
            layout();
            0
        }
        // A plugin that has kept every unsaved change (in a session) spares the questions.
        WM_QUERYENDSESSION => may_close() as isize,
        // Logoff or shutdown ends the process without a WM_CLOSE.
        WM_ENDSESSION => {
            // What a session can't keep, unanswered or not, mustn't cost it the other
            // documents' text. Called off: ask again next time.
            for i in 0..a.docs.len() { discard(i, w != 0); }
            if w != 0 { save_settings(); plugins::shutdown(); }
            0
        }
        WM_CLOSE => {
            if may_close() {
                save_settings();
                DestroyWindow(h);
            }
            0
        }
        WM_DESTROY => {
            plugins::shutdown();
            if a.caret_hook != 0 { UnhookWinEvent(a.caret_hook); a.caret_hook = 0; }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(h, m, w, l),
    }
}

/// Mimic the original's command line: everything after the exe is one path
/// (quotes stripped).
fn parse_cmdline() -> Option<Vec<u16>> {
    let raw = unsafe {
        let p = GetCommandLineW();
        if p.is_null() { return None; }
        let mut n = 0;
        while *p.add(n) != 0 { n += 1; }
        core::slice::from_raw_parts(p, n)
    };
    // OsString keeps unpaired surrogates, which are legal in NTFS names.
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    logic::split_cmdline(raw).map(|p| match std::path::absolute(std::ffi::OsString::from_wide(&p)) {
        Ok(abs) => text::long_path(abs.as_os_str().encode_wide().collect()),
        Err(_) => p,
    })
}

fn exists(p: &[u16]) -> bool {
    let mut z = p.to_vec();
    z.push(0);
    unsafe { GetFileAttributesW(z.as_ptr()) != INVALID_FILE_ATTRIBUTES }
}

/// Open a file named on the command line, this process's or one another
/// n7e pad handed over. False if the user cancelled the question about a
/// missing file.
fn open_from_cmdline(mut p: Vec<u16>) -> bool {
    if !exists(&p) {
        // Like the original: "foo" falls back to "foo.txt" if that exists.
        let mut with_txt = p.clone();
        with_txt.extend(".txt".encode_utf16());
        let has_ext = { let s = String::from_utf16_lossy(&p); std::path::Path::new(&s).extension().is_some() };
        if !has_ext && exists(&with_txt) { p = with_txt; }
    }
    if exists(&p) {
        // Beside the session's documents, if sessions.dll restored any.
        open_path(p, None);
    } else if let Some(i) = find_doc(&p).filter(|&i| doc_later(i).is_none_or(|l| l.text.is_some())) {
        // Gone from disk, but in the session with its text.
        switch_doc(i);
    } else {
        let name = String::from_utf16_lossy(&p);
        let hwnd = app().hwnd;
        match msgbox(hwnd, &fmt_name("Cannot find the %% file.\n\nDo you want to create a new file?", &name), MB_YESNOCANCEL | MB_ICONWARNING) {
            IDYES => {
                let mut z = p.clone(); z.push(0);
                if text::write_file(&z, &[]).is_ok() { open_path(p, None); }
                else { msgbox(hwnd, &fmt_name("Cannot create the %% file.\n\nMake sure that the path and file name are correct.", &name), MB_OK | MB_ICONERROR); }
            }
            IDNO => {}
            _ => return false,
        }
    }
    true
}

/// Hand `path` to an n7e pad window already open with the same config file
/// (issue 45), the most recently active first; true if one took it.
fn forward(path: &[u16]) -> bool {
    let Some(config) = settings::path() else { return false };
    let msg = logic::forward_message(&config[..config.len() - 1], path);
    let cds = COPYDATASTRUCT { dwData: COPYDATA_OPEN, cbData: (msg.len() * 2) as u32, lpData: msg.as_ptr().cast() };
    let me = unsafe { GetCurrentProcessId() };
    // The file, as a count of one: a window takes it before saying yes, and this
    // process takes it back before giving up. A message that times out may still
    // be handled; the window then finds it gone, so the file never opens twice.
    let mut claim = 0;
    let mut tried = Vec::new();
    // A pass ends early when the window it counts from closes meanwhile (even one
    // closing, not yet gone), so pass again until a pass finds no window not yet asked.
    'passes: loop {
        let mut h = 0;
        let mut asked = false;
        loop {
            // Top-level windows in z-order; this process has none yet.
            h = unsafe { FindWindowExW(0, h, wz!("n7e_pad"), null()) };
            if h == 0 { break; }
            // One still starting, or closing, can't answer yet.
            if tried.contains(&h) || unsafe { IsWindowVisible(h) } == 0 { continue; }
            tried.push(h);
            asked = true;
            if claim == 0 {
                claim = unsafe { CreateSemaphoreW(null_mut(), 1, 1, claim_name(me).as_ptr()) };
                if claim == 0 { return false; }
            }
            let mut pid = 0;
            let mut took = 0;
            unsafe {
                GetWindowThreadProcessId(h, &mut pid);
                // It can't take the foreground itself; this process, just started, may give it.
                AllowSetForegroundWindow(pid);
                // A hung window answers 0 at once; a busy one gets two seconds.
                SendMessageTimeoutW(h, WM_COPYDATA, me as WPARAM, &cds as *const _ as LPARAM, SMTO_ABORTIFHUNG | SMTO_BLOCK, 2000, &mut took);
            }
            if took == 1 { break 'passes; }
        }
        if !asked { break; }
    }
    if claim == 0 { return false; }
    // Still there (no window took it, even too late to answer): it is this process's to open.
    let mine = unsafe { WaitForSingleObject(claim, 0) } == 0;
    unsafe { CloseHandle(claim) };
    !mine
}

/// The name of the claim `forward` makes on the file it hands over.
fn claim_name(pid: u32) -> Vec<u16> { format!("Local\\n7e_pad_open_{pid}\0").encode_utf16().collect() }

/// Take the claim of process `pid` on the file it is handing over: false if
/// it gave up meanwhile (or there is none).
fn take_claim(pid: u32) -> bool {
    let s = unsafe { OpenSemaphoreW(SYNCHRONIZE, 0, claim_name(pid).as_ptr()) };
    if s == 0 { return false; }
    let taken = unsafe { WaitForSingleObject(s, 0) } == 0;
    unsafe { CloseHandle(s) };
    taken
}

/// Not the moment to open a document: a plugin callback, a modal dialog (the
/// window is disabled) or a menu is running.
fn busy() -> bool {
    let mut gui: GUITHREADINFO = unsafe { core::mem::zeroed() };
    gui.cbSize = core::mem::size_of::<GUITHREADINFO>() as u32;
    let in_menu = unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut gui) } != 0 && gui.flags & GUI_INMENUMODE != 0;
    app().in_plugin || unsafe { IsWindowEnabled(app().hwnd) } == 0 || in_menu
}

fn main() {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let prefs = settings::load();
        let file = parse_cmdline();
        // Only with sessions.dll, which lists the documents (the user's decision on PR 78).
        if prefs.open_in_existing_window && file.is_some() && plugins::present(SESSIONS_DLL) && file.as_deref().is_some_and(forward) { return; }
        *APP.0.get() = Some(App {
            hinst, hwnd: 0, edit: 0, status: 0, menu: 0, accel: 0, find_dlg: 0, find_is_replace: false,
            fr_msg: 0, fr: core::mem::zeroed(), find_buf: [0; 256], repl_buf: [0; 256], font: 0,
            s: prefs.clone(), s_saved: prefs, path: Vec::new(), encoding: Encoding::Utf8, eol: EC_ENDOFLINE_CRLF,
            title_dirty: false, last_status: (-1, -1, 0), edit_proc: 0, caret_hook: 0,
            edit_depth: 0, plugins: Vec::new(), plugin_files: Vec::new(), in_plugin: false,
            text_lock: 0, text_ptr: null(), text_len: 0, doc_locks: Vec::new(), doc_texts: Vec::new(), plugin_status: String::new(), status_title: false,
            caret: CARET_BAR, caret_bmp: 0, bars: (true, true), changed: false, wide_line: (0, 0), hbar_stuck: false, disk: None, watcher: None, active: false,
            minimized: false, recheck: false, loaded_in_plugin: false, forwarded: Vec::new(),
            undo: undo::History::default(), undo_busy: false, sel_before: None, sel_follows: false,
            docs: vec![Doc::empty()], cur: 0, last_doc: usize::MAX, plugin_menus: Vec::new(), calling: 0, dbl: (0, 0, 0, 0), drag: None,
            large: None, vbar: 0, search: None, noted: false, note_later: None,
        });
        let a = app();

        // Icon group 1 is embedded by build.rs. With hIconSm = 0, Windows picks the
        // small (title bar) size from the same group.
        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32, style: 0, lpfnWndProc: wndproc,
            cbClsExtra: 0, cbWndExtra: 0, hInstance: hinst, hIcon: LoadIconW(hinst, 1 as *const u16),
            hCursor: LoadCursorW(0, IDC_ARROW), hbrBackground: 6 /* COLOR_WINDOW+1 */,
            lpszMenuName: null(), lpszClassName: wz!("n7e_pad"), hIconSm: 0,
        };
        RegisterClassExW(&wc);
        a.menu = build_menu();
        a.accel = build_accel();
        // A saved position on a monitor that has since gone away would open
        // the window off-screen; let Windows place it instead.
        let saved = RECT { left: a.s.x, top: a.s.y, right: a.s.x.saturating_add(a.s.w), bottom: a.s.y.saturating_add(a.s.h) };
        if a.s.x != CW_USEDEFAULT && MonitorFromRect(&saved, 0 /* MONITOR_DEFAULTTONULL */) == 0 { a.s.forget_position(); }
        let s = &a.s;
        // WS_EX_ACCEPTFILES instead of DragAcceptFiles: keeps shell32 off the startup path.
        a.hwnd = CreateWindowExW(WS_EX_ACCEPTFILES, wz!("n7e_pad"), wz!(""), WS_OVERLAPPEDWINDOW,
                                 s.x, s.y, s.w, s.h, 0, a.menu, hinst, null_mut());
        if a.hwnd == 0 { return; }
        if s.x != CW_USEDEFAULT {
            // The position was saved by GetWindowPlacement in workspace coordinates,
            // which CreateWindowExW (screen coordinates) misreads when the taskbar is
            // at the top or left: the window would creep on every run. Put it back
            // with the matching SetWindowPlacement, hidden until it is shown below.
            let mut wp: WINDOWPLACEMENT = core::mem::zeroed();
            wp.length = core::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(a.hwnd, &mut wp) != 0 {
                wp.showCmd = SW_HIDE as u32;
                wp.rcNormalPosition = saved;
                SetWindowPlacement(a.hwnd, &wp);
            }
        }
        a.edit = create_edit();
        apply_font();
        plugins::load();
        a.fr_msg = RegisterWindowMessageW(wz!("commdlg_FindReplace"));

        // sessions.dll brings its session back here, at the first document.
        new_document();
        if let Some(p) = file { if !open_from_cmdline(p) { return; } }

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

fn app_has_selection() -> bool { let (s, e) = get_sel(); s != e || large::wide_sel().is_some() }
