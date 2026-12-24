//! Files over `large_file_mb` (v2, issue 4), for viewing only. The edit
//! control holds a section of the file, about 1 MB, and what comes into view
//! next is loaded as the view nears its end, so the file's size costs neither
//! time nor memory. `sections.rs` has the part with no window state.
//!
//! What the control holds is not the document. Nothing may save it, keep it
//! in a session or take its positions for the file's: `App.large` says so,
//! `view_only` refuses what can't be done, and `place` gives file positions.
//!
//! No handle is kept on the file: each read opens it afresh. An open handle,
//! however it shares, stops another program from saving by renaming a new
//! file over this one, and a USB drive from being ejected.

use super::*;
use crate::sections::{self, Hunt, Index, Shape, Step, LINE};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SECTION: usize = 1 << 20;
/// With Word Wrap the control takes well over a second per MB.
const WRAPPED: usize = 64 * 1024;
/// How much the scan reads at a time, and how far apart its marks are.
const STEP: usize = 1 << 20;
/// How much is looked at to detect the encoding.
const HEAD: usize = 64 * 1024;
/// A search works this long before it lets the window handle its messages.
const TURN: Duration = Duration::from_millis(40);

const CUT: &str = "The selection was cut to the part of the file that is loaded";
const UNREADABLE: &str = "Cannot read the file: it has changed or can't be reached";

/// The open file, if it is a large one (`App.large`).
pub struct Large {
    path: Vec<u16>, // NUL-terminated
    s: Shape,
    /// The section in the control: where it starts in the file, and its bytes.
    from: u64,
    bytes: Vec<u8>,
    /// The line breaks before `from`, once the scan has got there.
    line: Option<u64>,
    /// The encoding is a guess the scan has yet to confirm.
    check: bool,
    scan: Arc<Scan>,
    /// The view (`view`) when `follow` last looked.
    seen: (isize, i32),
    /// The control doesn't hold the section: it is being replaced.
    pub busy: bool,
    /// The scroll bar's thumb is being dragged.
    dragging: bool,
}

struct Scan { index: Mutex<Index>, stop: AtomicBool }

impl Drop for Large {
    // The thread isn't waited for: it may be in a slow read from a network share.
    fn drop(&mut self) { self.scan.stop.store(true, Ordering::Relaxed); }
}

impl Large {
    pub fn encoding(&self) -> Encoding { self.s.enc }
    /// The encoding may still turn out to be another.
    pub fn unsure(&self) -> bool {
        let i = self.scan.index.lock().unwrap();
        self.check && (i.total.is_none() || i.bad_utf8)
    }
    /// Have `follow` look again: the view shows more or fewer rows than before.
    pub fn look_again(&mut self) { self.seen = (-1, -1); }
    fn to(&self) -> u64 { self.from + self.bytes.len() as u64 }
    fn read(&self) -> impl Fn(u64, usize) -> Option<Vec<u8>> + '_ { reader(&self.path) }
    /// Where byte `at` of the file, or the nearest one loaded, is in the control's text.
    fn unit(&self, at: u64) -> usize {
        sections::units(&self.bytes[..(at.clamp(self.from, self.to()) - self.from) as usize], self.s.enc)
    }
    fn byte(&self, unit: usize) -> u64 { self.from + sections::byte_at(&self.bytes, unit, self.s.enc) as u64 }
}

fn reader(path: &[u16]) -> impl Fn(u64, usize) -> Option<Vec<u8>> + '_ {
    |at, n| text::File::open(path).and_then(|f| f.read(at, n)).ok()
}

/// The size a file is opened a section at a time from, in bytes.
pub fn limit() -> i64 { ((app().s.large_file_mb as i64) << 20).min(text::MAX_FILE_SIZE) }

fn cur() -> Option<&'static mut Large> { app().large.as_mut() }

fn section_size() -> usize {
    if !app().s.wrap { return SECTION; }
    // Some screens' worth, in a very large window with a small font.
    let ((cw, ch, _), mut r) = (cell_size(), RECT::default());
    unsafe { GetClientRect(app().edit, &mut r) };
    WRAPPED.max((r.right / cw * (r.bottom / ch)) as usize * 4)
}

/// Open `f`, the file at `path` (NUL-terminated): its first section's text,
/// NUL-terminated, and what `App.large` holds. `forced` as in `read_document`.
pub fn open(f: text::File, path: &[u16], forced: Option<Encoding>) -> Result<(Vec<u16>, Large), text::LoadError> {
    let head = f.read(0, HEAD)?;
    let enc = forced.unwrap_or_else(|| sections::detect(&head));
    let mut len = f.size as u64;
    drop(f);
    if matches!(enc, Encoding::Utf16Le | Encoding::Utf16Be) { len &= !1; }
    let s = Shape { enc, body: text::bom_len(&head, enc) as u64, len };
    let path = path.to_vec();
    let (from, bytes) = sections::section(&reader(&path), s, s.body, section_size(), LINE).ok_or(text::LoadError::Other)?;
    let mut t = text::decode_part(&bytes, enc);
    t.push(0);
    let check = forced.is_none() && enc == Encoding::Utf8;
    let scan = start_scan(path.clone(), s, check);
    Ok((t, Large { path, s, from, bytes, line: None, check, scan, seen: (-1, -1), busy: false, dragging: false }))
}

/// Count the file's lines, and check its encoding, on a thread that never
/// touches `App`. It posts `WM_SCANNED` as it goes.
fn start_scan(path: Vec<u16>, s: Shape, check: bool) -> Arc<Scan> {
    let scan = Arc::new(Scan { index: Mutex::new(Index::new(STEP)), stop: AtomicBool::new(false) });
    let (theirs, hwnd) = (scan.clone(), app().hwnd);
    // With no thread there are only no line numbers.
    let _ = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
        // No "There is no disk in the drive" box at every try.
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, null_mut()) };
        // A file that can't be read just now (another program has it locked, its
        // share has dropped) only holds up the count. One that has become shorter
        // gives fewer bytes, which ends it.
        let read = |at, n| loop {
            match text::File::open(&path).and_then(|f| f.read(at, n)) {
                Ok(b) => return Some(b),
                Err(_) if theirs.stop.load(Ordering::Relaxed) => return None,
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        };
        let mut told = Instant::now();
        sections::scan(&read, s, check, &theirs.index, &mut || {
            if told.elapsed().as_millis() >= 100 || theirs.index.lock().unwrap().total.is_some() {
                unsafe { PostMessageW(hwnd, WM_SCANNED, 0, 0) };
                told = Instant::now();
            }
            !theirs.stop.load(Ordering::Relaxed)
        });
    });
    scan
}

/// The scan has got further (`WM_SCANNED`), or another document is shown.
pub fn scanned() {
    let a = app();
    let Some(l) = &mut a.large else { return };
    // A plugin may be holding the text: later.
    if a.in_plugin { unsafe { SetTimer(a.hwnd, TIMER_SCANNED, 100, null()) }; return; }
    if l.check && l.scan.index.lock().unwrap().bad_utf8 {
        // Detection reads all of a small file, and finds the same.
        let Some((anchor, caret, top)) = place(a.cur) else { return };
        l.check = false;
        l.s.enc = Encoding::Ansi;
        a.encoding = Encoding::Ansi;
        put(top, (anchor, caret));
        update_status(true);
    }
    update_status(false);
    nudge();
}

/// For `lines.dll`, which looks after every message to the control.
fn nudge() { unsafe { send(app().edit, WM_NULL, 0, 0) }; }

/// The line breaks before the control's text, once counted.
pub fn first_line() -> Option<u64> {
    let l = cur()?;
    let line = l.line.or_else(|| l.scan.index.lock().unwrap().line_of(&l.read(), l.s, l.from));
    l.line = line;
    line
}

/// The lines counted so far, and whether that is all of them.
pub fn lines() -> Option<(u64, bool)> {
    let i = cur()?.scan.index.lock().unwrap();
    Some((i.lines(), i.total.is_some()))
}

/// Where document `i`, if a large file, is looked at: the bytes its
/// selection's anchor and caret and the first row in view are at.
pub fn place(i: usize) -> Option<(u64, u64, u64)> {
    let l = doc_large(i)?;
    let (anchor, caret, top) = selection_top(doc_edit(i));
    let top = unsafe { ask(doc_edit(i), EM_LINEINDEX, top, 0) }.max(0) as usize;
    Some((l.byte(anchor), l.byte(caret), l.byte(top)))
}

/// Go back to a `place`.
pub fn restore((anchor, caret, top): (u64, u64, u64)) {
    load(top);
    put(top, (anchor, caret));
}

/// Take the section around byte `at` for the control (`put` puts it there).
/// False if it is the one there already, or can't be read.
fn load(at: u64) -> bool {
    let Some(l) = cur() else { return false };
    let size = section_size();
    let mut got = sections::section(&l.read(), l.s, at.clamp(l.s.body, l.s.len), size, LINE);
    if got.is_none() {
        note(UNREADABLE);
        // Word Wrap's new control: a part of what was loaded, as all of it takes too long.
        if l.bytes.len() / 2 > size {
            let had = Shape { enc: l.s.enc, body: l.from, len: l.to() };
            let kept = |at: u64, n: usize| Some(l.bytes[(at - l.from) as usize..][..n].to_vec());
            got = sections::section(&kept, had, at.clamp(had.body, had.len), size, LINE);
        }
    }
    match got {
        None => false,
        Some((from, b)) if from == l.from && b.len() == l.bytes.len() => false,
        Some((from, b)) => { (l.from, l.bytes, l.line) = (from, b, None); true }
    }
}

/// Put the section in the control, with byte `top`'s row first in view and
/// the selection (anchor, caret) `sel`, cut to the section. If none of it is
/// loaded, the caret comes along to that row.
fn put(top: u64, sel: (u64, u64)) {
    let a = app();
    let Some(l) = &mut a.large else { return };
    let (from, to) = (l.from, l.to());
    let gone = sel.0.max(sel.1) < from || sel.0.min(sel.1) > to;
    let cut = (sel.0.clamp(from, to), sel.1.clamp(from, to));
    let (anchor, caret, first) = (l.unit(cut.0), l.unit(cut.1), l.unit(top));
    let mut t = text::decode_part(&l.bytes, l.s.enc);
    t.push(0);
    l.busy = true;
    a.undo_busy = true;
    unsafe {
        let mut x = SCROLLINFO { cbSize: core::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_POS, ..Default::default() };
        GetScrollInfo(a.edit, SB_HORZ, &mut x);
        edit_query(WM_SETREDRAW, 0, 0);
        // Straight to the control: from outside, the text can't be set.
        if edit_query(WM_SETTEXT, 0, t.as_ptr() as LPARAM) == 0 { note("Not enough memory to show this part of the file"); }
        edit_query(EM_SETMODIFY, 0, 0);
        let row = edit_query(EM_LINEFROMCHAR, first, 0);
        let start = edit_query(EM_LINEINDEX, row as usize, 0);
        edit_query(EM_SETSEL, if gone { start as usize } else { anchor }, if gone { start } else { caret as LPARAM });
        edit_query(EM_LINESCROLL, 0, row - edit_query(EM_GETFIRSTVISIBLELINE, 0, 0));
        if x.nPos > 0 { edit_query(WM_HSCROLL, SB_THUMBPOSITION | (x.nPos.min(0xFFFF) as usize) << 16, 0); }
        edit_query(WM_SETREDRAW, 1, 0);
        InvalidateRect(a.edit, null(), 1);
    }
    let a = app();
    a.undo_busy = false;
    a.changed = false;
    a.hbar_stuck = false;
    if let Some(l) = &mut a.large { l.busy = false; l.seen = view(); }
    if sel.0 != sel.1 && cut != sel { note(CUT); }
    if scroll_needed() != a.bars { layout(); }
    bar();
    nudge();
    // The caret may be where it was on the screen, in another line of the file.
    update_status(false);
}

/// The first row in view, and the view's height.
fn view() -> (isize, i32) {
    let mut r = RECT::default();
    unsafe { GetClientRect(app().edit, &mut r); (edit_query(EM_GETFIRSTVISIBLELINE, 0, 0), r.bottom) }
}

fn rows(height: i32) -> isize { (height / cell_size().1).max(1) as isize }

/// After a message to the control, or a plugin's callback: if the view has
/// come within two screens of the section's end and the file goes on, load
/// the section around the view instead.
pub fn follow() {
    let a = app();
    let Some(l) = &mut a.large else { return };
    // Not while a plugin holds positions in the text, nor while the mouse is
    // selecting. shortcut: a drag stops at the section's end; load on from the
    // drag's own scrolling if that is ever missed.
    if l.busy || a.in_plugin || a.edit_depth > 0 || unsafe { GetCapture() } == a.edit { return; }
    let v = view();
    if v == l.seen { return; }
    l.seen = v;
    let rows = rows(v.1);
    let last = v.0 + rows;
    if l.from > l.s.body && v.0 < 2 * rows || l.to() < l.s.len && last + 2 * rows >= unsafe { edit_query(EM_GETLINECOUNT, 0, 0) } {
        let Some((anchor, caret, top)) = place(a.cur) else { return };
        if load(top) { return put(top, (anchor, caret)); }
    }
    bar();
}

/// A message for the control that the section's ends mustn't stop: Some if
/// it has been handled.
pub unsafe fn message(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    let down = match m {
        WM_KEYDOWN => match w {
            // The control then moves the caret there.
            VK_HOME | VK_END if GetKeyState(VK_CONTROL) < 0 => { edge(w == VK_END); return None; }
            VK_DOWN | VK_NEXT | VK_RIGHT => true,
            VK_UP | VK_PRIOR | VK_LEFT => false,
            _ => return None,
        },
        WM_MOUSEWHEEL if GetKeyState(VK_CONTROL) >= 0 => hiword(w) as i16 <= 0,
        EM_SCROLL => w == SB_LINEDOWN || w == SB_PAGEDOWN,
        _ => return None,
    };
    let state = || (cur().map(|l| l.from), view().0, edit_query(EM_GETCARETINDEX, 0, 0));
    let was = state();
    let r = edit_call(h, m, w, l);
    if state() == was { push(down, m == WM_KEYDOWN); }
    Some(r)
}

/// Nothing moved: if that is because the section ends here (its lines are so
/// long that it holds less than a few screens), go on past its end.
fn push(down: bool, caret: bool) {
    let Some(l) = cur() else { return };
    let (top, height) = view();
    let at = if down { l.to() } else { l.from };
    let stuck = if down { at < l.s.len && top + rows(height) >= unsafe { edit_query(EM_GETLINECOUNT, 0, 0) } } else { at > l.s.body && top == 0 };
    let Some((anchor, now, _)) = place(app().cur) else { return };
    if !stuck || !load(at) { return; }
    // A key takes the caret there, with Shift the selection's end; the wheel leaves it.
    put(at, if !caret { (anchor, now) } else if unsafe { GetKeyState(VK_SHIFT) } < 0 { (anchor, at) } else { (at, at) });
}

/// Have the end (or the start) of the file loaded, for Ctrl+End and Ctrl+Home.
fn edge(end: bool) {
    let Some(l) = cur() else { return };
    let at = if end { l.s.len } else { l.s.body };
    if at >= l.from && at <= l.to() { return; }
    let Some((anchor, ..)) = place(app().cur) else { return };
    if !load(at) { return; }
    // With Shift the selection runs from its anchor, as far as that is loaded.
    let Some(l) = cur() else { return };
    let from = if unsafe { GetKeyState(VK_SHIFT) } < 0 { anchor.clamp(l.from, l.to()) } else { at };
    let cut = from != at && from != anchor;
    put(at, (from, from));
    if cut { note(CUT); }
}

// ---------------------------------------------------------------- scroll bar
//
// The control's own scroll bar covers only the section. One of n7e pad's own
// lies over it (`layout`), for the whole file: its positions are bytes,
// scaled to fit an i32.

fn scale(len: u64) -> u32 { (len >> 30).checked_ilog2().map_or(0, |n| n + 1) }

/// Show where the view is.
pub fn bar() {
    let a = app();
    let Some(l) = &a.large else { return };
    if a.vbar == 0 || l.dragging { return; }
    let ((top, height), by) = (view(), scale(l.s.len));
    let (rows, count) = (rows(height), unsafe { edit_query(EM_GETLINECOUNT, 0, 0) }.max(1));
    let max = (l.s.len >> by) as i32;
    let page = (l.bytes.len() as u64 * rows as u64 / count as u64 >> by).clamp(1, max.max(1) as u64) as i32;
    let at_end = l.to() == l.s.len && top + rows >= count;
    let first = l.byte(unsafe { edit_query(EM_LINEINDEX, top as usize, 0) }.max(0) as usize);
    let pos = if at_end { max } else { ((first >> by) as i32).min(max - page) };
    let si = SCROLLINFO { cbSize: core::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                          nMin: 0, nMax: max, nPage: page as u32, nPos: pos, nTrackPos: 0 };
    unsafe { SetScrollInfo(a.vbar, SB_CTL, &si, 1) };
}

/// The scroll bar's `WM_VSCROLL`.
pub fn on_scroll(code: usize) {
    let a = app();
    let Some(l) = &mut a.large else { return };
    match code {
        SB_THUMBTRACK | SB_THUMBPOSITION => {
            let mut si = SCROLLINFO { cbSize: core::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_TRACKPOS, ..Default::default() };
            unsafe { GetScrollInfo(a.vbar, SB_CTL, &mut si) };
            l.dragging = code == SB_THUMBTRACK;
            let end = si.nTrackPos > si.nMax - si.nPage as i32;
            look_at(if end { l.s.len } else { (si.nTrackPos.max(0) as u64) << scale(l.s.len) });
        }
        SB_TOP => look_at(l.s.body),
        SB_BOTTOM => look_at(l.s.len),
        SB_ENDSCROLL => { l.dragging = false; bar(); }
        // A line or a page: the control's own, which `message` sees.
        _ => { unsafe { send(a.edit, EM_SCROLL, code, 0) }; }
    }
}

/// Scroll byte `at`'s row to the top of the view, or the file's end to its bottom.
fn look_at(at: u64) {
    let Some(l) = cur() else { return };
    if at < l.from || at > l.to() || at == l.to() && at < l.s.len {
        let Some((anchor, caret, _)) = place(app().cur) else { return };
        if load(at) { put(at, (anchor, caret)); }
    }
    let Some(l) = cur() else { return };
    unsafe {
        if at == l.s.len { edit_query(WM_VSCROLL, SB_BOTTOM, 0); } else {
            let row = edit_query(EM_LINEFROMCHAR, l.unit(at), 0);
            edit_query(EM_LINESCROLL, 0, row - edit_query(EM_GETFIRSTVISIBLELINE, 0, 0));
        }
    }
    follow();
    nudge();
}

// ---------------------------------------------------------------- Go To, Find

/// Go to the start of line `n` (from 0).
pub fn go_to(n: u64) {
    let Some(l) = cur() else { return };
    let at = l.scan.index.lock().unwrap().line_start(&l.read(), l.s, n);
    match at { Some(at) => select(at, at), None => note(UNREADABLE) }
}

/// Have line `n` (from 0; past the last, the last) loaded, for a plugin: where
/// it starts in the control's text. If the section had to change, the caret is
/// there, and with `extend` the selection runs from its anchor, as far as that is loaded.
pub fn load_line(n: u64, extend: bool) -> Option<usize> {
    let l = cur()?;
    let i = l.scan.index.lock().unwrap();
    let (total, counted) = (i.total, i.lines());
    let mut at = i.line_start(&l.read(), l.s, n.min(total.unwrap_or(u64::MAX)));
    drop(i);
    // The last line, before it is known where it starts: the plugin sees that in the text.
    if n >= total.unwrap_or(usize::MAX as u64) { at = at.or(Some(l.s.len)); }
    let Some(at) = at else {
        note(&if total.is_some() { UNREADABLE.into() } else { counting(counted) });
        return None;
    };
    if at < l.from || at > l.to() || at == l.to() && at < l.s.len {
        let (anchor, ..) = place(app().cur)?;
        if !load(at) { return None; }
        put(at, (if extend { anchor } else { at }, at));
    }
    Some(cur()?.unit(at))
}

/// Why a line can't be gone to yet.
pub fn counting(lines: u64) -> String { format!("The lines are still being counted, up to line {lines} so far. Try again in a moment.") }

/// Select these bytes and scroll to them.
fn select(from: u64, to: u64) {
    let Some(l) = cur() else { return };
    if (from < l.from || to > l.to()) && load(from) { put(from, (from, to)); }
    let Some(l) = cur() else { return };
    set_sel(l.unit(from), l.unit(to));
}

/// A search under way (`App.search`): plain, or in plugin `mode`'s search mode.
pub struct Search { hunt: Hunt, p: Vec<u16>, case: bool, mode: Option<usize> }

/// Find Next or Find Previous over the whole file. What isn't found within
/// `TURN` goes on from a timer.
pub fn search(p: Vec<u16>, down: bool, mode: Option<usize>) {
    let a = app();
    let Some((anchor, caret, _)) = place(a.cur) else { return };
    let from = if down { anchor.max(caret) } else { anchor.min(caret) };
    // Find Next pressed again meanwhile: go on with the search there is.
    if a.search.as_ref().is_some_and(|q| q.p == p && q.hunt.down == down && q.hunt.origin == from && q.case == a.s.match_case && q.mode == mode) { return; }
    a.search = Some(Search { hunt: Hunt::new(down, a.s.wrap_around, from), p, case: a.s.match_case, mode });
    unsafe { SetTimer(a.hwnd, TIMER_SEARCH, 10, null()) };
    search_on();
}

/// Search for another `TURN`.
pub fn search_on() {
    use plugins::Found;
    use n7e_plugin_api::{FIND_DOWN, FIND_MATCH_CASE, FIND_NOT_EMPTY};
    // The search mode's plugin can't be asked during a callback: next time.
    if app().in_plugin { return; }
    let Some(Search { mut hunt, p, case, mode }) = app().search.take() else { return };
    let Some(l) = cur() else { return end_search() };
    let (s, down, began) = (l.s, hunt.down, Instant::now());
    let flags = if down { FIND_DOWN } else { 0 } | if case { FIND_MATCH_CASE } else { 0 };
    // A plain pattern has at most 255 characters, of up to 3 bytes.
    let (size, more) = if mode.is_some() { (256 * 1024, 32 * 1024) } else { (1 << 20, 1024) };
    let mut bad = None;
    let end = loop {
        let step = hunt.step(&l.read(), s, size, more, &mut |t, from, fresh| match mode {
            None => logic::find_in(t, &p, from, down, fold(case)).map(|i| (i, i + p.len())),
            // As `mode_find_next`: Find Next doesn't stop on an empty match at the caret.
            Some(m) => match plugins::find(m, t, &p, &[], from, flags | if down && fresh { FIND_NOT_EMPTY } else { 0 }) {
                Found::At(i, j, _) => Some((i, j)),
                Found::Bad(why) => { bad = Some(why); None }
                Found::No => None,
            },
        });
        if bad.is_some() || step != Step::More { break step; }
        if began.elapsed() > TURN {
            find_status(&format!(" Searching, {}% (Esc stops)", hunt.percent(s)));
            app().search = Some(Search { hunt, p, case, mode });
            return;
        }
    };
    end_search();
    if let Some(why) = bad { return bad_pattern(&why); }
    match end {
        Step::Found(from, to, wrapped) => { select(from, to); found_status(wrapped, down); }
        Step::Unreadable => note(UNREADABLE),
        _ => not_found(&p),
    }
}

/// Drop the search under way, if there is one.
pub fn stop_search() { if app().search.take().is_some() { end_search(); } }

fn end_search() {
    unsafe { KillTimer(app().hwnd, TIMER_SEARCH) };
    find_status("");
}
