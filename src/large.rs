//! Documents too large for the edit control to hold (v2, issue 4). It has a
//! section of the text, about 1 MB, and what comes into view next is loaded
//! as the view nears its end, so the size costs neither time nor memory.
//! There are two kinds:
//!
//! - a file over `large_file_mb`, on disk: only its edits are in memory, and
//!   it is read again as needed;
//! - with Word Wrap, a text over `WRAP_LIMIT`, held in memory: the control
//!   would take seconds to lay it out. Without Word Wrap it has all of it.
//!
//! `document.rs` (reading, saving), `pieces.rs` (the edits) and `sections.rs`
//! have the parts with no window state.
//!
//! What the control holds is not the document. Nothing may save it, keep it
//! in a session or take its positions for the document's: `App.large` says
//! so. `place` gives positions in the document. What the control does to its
//! text, `recorded` hands on to `edited`, which does it to the document. The
//! undo history then has the document's positions, not the control's, and
//! undo and redo go the other way: the document first, then the control.
//!
//! No handle is kept on a file with no unsaved edits: each read opens it
//! afresh. An open handle, however it shares, stops another program from
//! saving by renaming a new file over this one, and a USB drive from being
//! ejected. With unsaved edits it is locked against both (`may_change`).

mod whole;
pub use whole::*;

use super::*;
use crate::document::{read_parts, Document, Failed, Part, Refused};
use crate::sections::{self, width, Hunt, Index, Shape, Step, LINE};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Setting this much takes about 20 ms.
const SECTION: usize = 256 * 1024;
/// With Word Wrap the control takes well over a second per MB. For both, twice as many in UTF-16.
const WRAPPED: usize = 64 * 1024;
/// With Word Wrap, a text longer than this (in code units) is shown a section
/// at a time. Laying this much out takes about 0.3 s, and twice as much twice as long.
const WRAP_LIMIT: usize = 256 * 1024;
/// How much the scan reads at a time, and how far apart its marks are.
const STEP: usize = 1 << 20;
/// How much is looked at to detect the encoding.
const HEAD: usize = 64 * 1024;
/// A search works this long before it lets the window handle its messages.
const TURN: Duration = Duration::from_millis(40);

const UNREADABLE: &str = "Cannot read the file: it has changed or can't be reached";
const FAILED: &str = "This can't be done: there isn't enough memory, or the file can't be read";
/// Refusing what needs all of the text in the control.
pub const PART: &str = "Only part of the file is loaded: this works in files that are loaded whole";

/// The document, if it is a large one (`App.large`).
pub struct Large {
    pub doc: Document,
    /// The section in the control: where it starts in the document, and its bytes.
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
    /// The window is closing, and the user has said not to save the edits.
    pub discard: bool,
    /// The first half of a character being typed, until the second comes: the file can't have half of one.
    half: u16,
    /// The selection, if it isn't all loaded.
    wide: Option<Wide>,
    /// A caret that isn't loaded, its line and column (`far_caret`).
    far: Option<(u64, isize, isize)>,
    /// What a plugin has in place of the section (`reach`), until its callback returns.
    part: Option<Text>,
    /// The plugin being called minds that the document goes on past its text.
    minds: bool,
    /// It has said in the status bar how far it is (`go_on`).
    told: bool,
}

struct Scan { index: Mutex<Index>, stop: AtomicBool }

impl Drop for Large {
    // The thread isn't waited for: it may be in a slow read from a network share.
    fn drop(&mut self) { self.scan.stop.store(true, Ordering::Relaxed); }
}

impl Large {
    fn new(doc: Document, (from, bytes): (u64, Vec<u8>), check: bool) -> Large {
        let scan = start_scan(&doc, check, Index::new(STEP));
        Large { doc, from, bytes, line: None, check, scan, seen: (-1, -1), busy: false, dragging: false, discard: false, half: 0, wide: None, far: None, part: None, minds: false, told: false }
    }

    /// `text`, held in memory, and its first section.
    pub fn held(text: Vec<u16>) -> Large {
        let doc = Document::held(text);
        let part = sections::section(&doc.read(), doc.s, 0, section_size(doc.s.enc), LINE).unwrap_or_default();
        Large::new(doc, part, false)
    }

    /// The section's text, NUL-terminated.
    pub fn text(&self) -> Vec<u16> {
        let mut t = self.doc.pieces.text(self.from, &self.bytes);
        t.push(0);
        t
    }

    pub fn encoding(&self) -> Encoding { self.doc.s.enc }
    /// Its text is in memory, and `Document::text` gives it.
    pub fn is_held(&self) -> bool { !self.doc.is_on_disk() }
    /// The encoding may still turn out to be another.
    pub fn unsure(&self) -> bool {
        let i = self.scan.index.lock().unwrap();
        self.check && (i.total.is_none() || i.bad_utf8)
    }
    /// Have `follow` look again: the view shows more or fewer rows than before.
    pub fn look_again(&mut self) { self.seen = (-1, -1); }
    fn to(&self) -> u64 { self.from + self.bytes.len() as u64 }
    fn has(&self, at: u64) -> bool { at >= self.from && at <= self.to() }
    /// Where byte `at` of the document, or the nearest one loaded, is in the control's text.
    fn unit(&self, at: u64) -> usize {
        sections::units(&self.bytes[..(at.clamp(self.from, self.to()) - self.from) as usize], self.doc.s.enc)
    }
    fn byte(&self, unit: usize) -> u64 { self.from + sections::byte_at(&self.bytes, unit, self.doc.s.enc) as u64 }
    /// A position in the control's text as the undo history has it: in elements, from the start of the document.
    fn global(&self, unit: usize) -> usize { self.byte(unit) as usize / width(self.doc.s.enc) }

    /// `Document::replace`, and the section with it: what is left of it.
    fn replace(&mut self, at: u64, cut: u64, new: &[u16]) -> Option<()> {
        let mut b = Vec::new();
        b.try_reserve_exact(new.len() * width(self.doc.s.enc)).ok()?;
        self.doc.pieces.bytes(new, &mut b);
        self.bytes.try_reserve(b.len()).ok()?;
        self.doc.replace(&self.scan.index.lock().unwrap(), at, cut, new)?;
        let (from, to, end) = (self.from, self.to(), at + cut);
        if at >= from && end <= to {
            self.bytes.splice((at - from) as usize..(end - from) as usize, b);
        } else if at < to && end > from {
            // It reaches outside: the part of the section on either side of it stays, the later if there is one.
            if end < to { self.bytes.drain(..(end - from) as usize); self.from = at + b.len() as u64; }
            else { self.bytes.truncate(at.saturating_sub(from) as usize); self.from = from.min(at); }
        } else if end <= from { self.from = from - cut + b.len() as u64; }
        Some(())
    }
}

/// The size a file is opened a section at a time from, in bytes.
pub fn limit() -> i64 { ((app().s.large_file_mb as i64) << 20).min(text::MAX_FILE_SIZE) }

fn cur() -> Option<&'static mut Large> { app().large.as_mut() }

/// The document is held in memory if its text is `n` code units long.
pub fn is_too_long(n: usize) -> bool { app().s.wrap && n > WRAP_LIMIT }

fn section_size(enc: Encoding) -> usize {
    // Each step of a scroll bar being dragged loads one, and only some lines of it (`load`).
    let dragging = cur().is_some_and(|l| l.dragging);
    if !app().s.wrap { return (if dragging { WRAPPED } else { SECTION }) * width(enc); }
    // Some screens' worth, in a very large window with a small font.
    let ((cw, ch, _), mut r) = (cell_size(), RECT::default());
    unsafe { GetClientRect(app().edit, &mut r) };
    let screens = (r.right / cw * (r.bottom / ch)) as usize * 4;
    screens.max(if dragging { LINE } else { WRAPPED }) * width(enc)
}

/// Open `f`, the file at `path` (NUL-terminated), stamped `stamp`, with its
/// first section. `forced` as in `read_document`.
pub fn open(f: text::File, path: &[u16], forced: Option<Encoding>, stamp: Option<text::Stamp>) -> Result<Large, text::LoadError> {
    let head = f.read(0, HEAD)?;
    let enc = forced.unwrap_or_else(|| sections::detect(&head));
    let mut len = f.size as u64;
    drop(f);
    if matches!(enc, Encoding::Utf16Le | Encoding::Utf16Be) { len &= !1; }
    let s = Shape { enc, body: text::bom_len(&head, enc) as u64, len };
    let doc = Document::on_disk(path.to_vec(), s, stamp);
    let part = sections::section(&doc.read(), s, s.body, section_size(enc), LINE).ok_or(text::LoadError::Other)?;
    Ok(Large::new(doc, part, forced.is_none() && enc == Encoding::Utf8))
}

/// Count the lines of `doc` without its edits, past what `index` has, and
/// check its encoding, on a thread that never touches `App`. It posts
/// `WM_SCANNED` as it goes.
fn start_scan(doc: &Document, check: bool, index: Index) -> Arc<Scan> {
    let scan = Arc::new(Scan { index: Mutex::new(index), stop: AtomicBool::new(false) });
    let (theirs, hwnd, s) = (scan.clone(), app().hwnd, doc.base());
    let parts: Vec<Part> = doc.parts().to_vec();
    // With no thread there are only no line numbers.
    let _ = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
        // No "There is no disk in the drive" box at every try.
        unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, null_mut()) };
        // A file that can't be read just now (another program has it locked, its
        // share has dropped) only holds up the count. One that has become shorter
        // gives fewer bytes, which ends it.
        let read = |at, n| loop {
            match read_parts(&parts, at, n) {
                Some(b) => return Some(b),
                None if theirs.stop.load(Ordering::Relaxed) => return None,
                None => std::thread::sleep(Duration::from_millis(500)),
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
    if l.check && l.scan.index.lock().unwrap().bad_utf8 { now_ansi(); }
    update_status(false);
    nudge();
}

/// The file isn't UTF-8 after all. Detection reads all of a small file, and
/// finds the same. What was typed meanwhile is put in ANSI, and can't be
/// undone. False if there isn't the memory: `check` still says so, and the
/// next save, or this document shown again, tries once more.
fn now_ansi() -> bool {
    let a = app();
    let Some((anchor, caret, top)) = place(a.cur) else { return false };
    let Some(l) = &mut a.large else { return false };
    let edited = !l.doc.unedited();
    // What was undone is in UTF-8 in the history too.
    let undone = a.undo.can_undo() || a.undo.can_redo();
    if l.doc.is_ansi().is_none() { return false; }
    l.check = false;
    a.encoding = Encoding::Ansi;
    if edited {
        // The edits are of another length now, so the section is elsewhere (and the caret a little off).
        (l.from, l.bytes) = (l.doc.s.body, Vec::new());
        load(top);
    }
    if edited || undone { restart_undo(); }
    put(top, (anchor, caret));
    update_status(true);
    true
}

/// Start the undo history again: the document is right, but not what it holds.
fn restart_undo() {
    let a = app();
    a.undo.clear(unsafe { edit_query(EM_GETMODIFY, 0, 0) } == 0);
}

/// For `lines.dll`, which looks after every message to the control.
fn nudge() { unsafe { send(app().edit, WM_NULL, 0, 0) }; }

/// The line breaks before the control's text, once counted.
pub fn first_line() -> Option<u64> {
    let l = cur()?;
    let line = l.line.or_else(|| l.doc.line_of(&l.scan.index.lock().unwrap(), l.from));
    l.line = line;
    line
}

/// The lines counted so far, and whether that is all of them.
pub fn lines() -> Option<(u64, bool)> {
    let l = cur()?;
    let i = l.scan.index.lock().unwrap();
    Some((l.doc.pieces.lines(&i), i.total.is_some()))
}

/// Where document `i`, if a large one, is looked at: the bytes its
/// selection's anchor and caret and the first row in view are at.
pub fn place(i: usize) -> Option<(u64, u64, u64)> {
    let l = doc_large(i)?;
    let (anchor, caret) = l.selection(doc_edit(i));
    let top = unsafe { ask(doc_edit(i), EM_LINEINDEX, selection_top(doc_edit(i)).2, 0) }.max(0) as usize;
    Some((anchor, caret, l.byte(top)))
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
    let s = l.doc.s;
    let size = section_size(s.enc);
    let section = |l: &Large| sections::section(&l.doc.read(), s, at.clamp(s.body, s.len), size, LINE);
    let mut got = section(l);
    // A lock that has ended (a share that dropped, say) may be had again.
    if got.is_none() && l.doc.locked() && l.doc.hold().is_ok() { got = section(l); }
    if got.is_none() {
        note(UNREADABLE);
        // Word Wrap's new control: a part of what was loaded, as all of it takes too long.
        if l.bytes.len() / 2 > size {
            let had = Shape { enc: s.enc, body: l.from, len: l.to() };
            let kept = |at: u64, n: usize| Some(l.bytes[(at - l.from) as usize..][..n].to_vec());
            got = sections::section(&kept, had, at.clamp(had.body, had.len), size, LINE);
        }
    }
    if l.dragging {
        // The control takes some 14 us for each of the first thousand lines. No
        // less than this, or `follow` loads again.
        let rows = rows(view().1) as usize;
        got = got.map(|g| sections::trim(g, at.clamp(s.body, s.len), 2 * rows, 3 * rows + 1, s.enc));
    }
    match got {
        None => false,
        Some((from, b)) if from == l.from && b == l.bytes => false,
        Some((from, b)) => { (l.from, l.bytes, l.line) = (from, b, None); true }
    }
}

/// Put the section in the control, with byte `top`'s row first in view and
/// the selection (anchor, caret) `sel`, as much of it as is loaded (`Large::show`).
fn put(top: u64, sel: (u64, u64)) {
    let a = app();
    let Some(l) = &mut a.large else { return };
    let first = l.unit(top);
    let t = l.text();
    l.busy = true;
    a.undo_busy = true;
    unsafe {
        let mut x = SCROLLINFO { cbSize: core::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_POS, ..Default::default() };
        GetScrollInfo(a.edit, SB_HORZ, &mut x);
        let modified = edit_query(EM_GETMODIFY, 0, 0);
        edit_query(WM_SETREDRAW, 0, 0);
        // Straight to the control: from outside, the text can't be set.
        if edit_query(WM_SETTEXT, 0, t.as_ptr() as LPARAM) == 0 { note("Not enough memory to show this part of the file"); }
        edit_query(EM_SETMODIFY, modified as usize, 0);
        let row = edit_query(EM_LINEFROMCHAR, first, 0);
        l.show(sel);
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
    // Not before `edited` has a change, nor while a plugin holds positions in the text.
    if l.busy || a.undo_busy || a.in_plugin || a.edit_depth > 0 { return; }
    let v = view();
    if v == l.seen { return; }
    l.seen = v;
    let rows = rows(v.1);
    let last = v.0 + rows;
    let s = l.doc.s;
    if l.from > s.body && v.0 < 2 * rows || l.to() < s.len && last + 2 * rows >= unsafe { edit_query(EM_GETLINECOUNT, 0, 0) }
        // A lot has been pasted.
        || l.bytes.len() > 2 * WRAPPED && l.bytes.len() > 2 * section_size(s.enc) {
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
            // To the selection's end, as the control would.
            VK_LEFT | VK_RIGHT if GetKeyState(VK_SHIFT) >= 0 && GetKeyState(VK_CONTROL) >= 0 && wide_sel().is_some() => {
                let (anchor, caret) = wide_sel()?;
                let to = if w == VK_LEFT { anchor.min(caret) } else { anchor.max(caret) };
                select(to, to);
                return Some(0);
            }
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
    let stuck = if down { at < l.doc.s.len && top + rows(height) >= unsafe { edit_query(EM_GETLINECOUNT, 0, 0) } } else { at > l.doc.s.body && top == 0 };
    let Some((anchor, now, _)) = place(app().cur) else { return };
    if !stuck || !load(at) { return; }
    // A key takes the caret there, with Shift the selection's end; the wheel leaves it.
    put(at, if !caret { (anchor, now) } else if unsafe { GetKeyState(VK_SHIFT) } < 0 { (anchor, at) } else { (at, at) });
}

/// Have the end (or the start) of the file loaded, for Ctrl+End and Ctrl+Home.
fn edge(end: bool) {
    let Some(l) = cur() else { return };
    let at = if end { l.doc.s.len } else { l.doc.s.body };
    if l.has(at) { return; }
    let Some((anchor, ..)) = place(app().cur) else { return };
    if load(at) { put(at, (if unsafe { GetKeyState(VK_SHIFT) } < 0 { anchor } else { at }, at)); }
}

// ---------------------------------------------------------------- edits

/// Before anything changes the text: lock a file on disk for its unsaved
/// edits. False, having said why, if it can't be: another program has it open
/// for writing, or has changed it since (then it may be reloaded instead).
pub fn may_change() -> bool {
    // Before the lock is had: it lets go of it.
    stop_search();
    let a = app();
    let Some(l) = &mut a.large else { return true };
    let Err(why) = l.doc.hold() else { return true };
    if why == Refused::Changed && !a.in_plugin {
        // Asked about before, maybe: this edit asks again.
        let was = l.doc.stamp();
        a.disk = was;
        ask_reload(false);
        // Reloaded.
        if cur().is_none_or(|l| l.doc.stamp() != was) { return false; }
    }
    refuse(&format!("This can't be changed: {}", why.why()));
    false
}

/// Say why something isn't done, where that can't go unseen.
pub fn refuse(why: &str) {
    let a = app();
    if a.in_plugin || a.status != 0 && a.s.status_bar { note(why); } else { msgbox(a.hwnd, why, MB_OK | MB_ICONWARNING); }
}

/// Before a key: if the caret isn't loaded or is near an end of the section,
/// load on around it. Else Backspace, say, or a plugin's command for whole
/// lines, would stop there. Where it isn't loaded, only a key that uses it
/// brings it back: not Ctrl+C, say.
pub fn recentre(m: u32, w: WPARAM) {
    let a = app();
    let Some(l) = &a.large else { return };
    if l.busy || a.undo_busy || a.in_plugin { return; }
    let Some((anchor, caret, top)) = place(a.cur) else { return };
    if !l.has(caret) {
        if if m == WM_CHAR { w != 3 } else { (VK_PRIOR..=VK_DELETE).contains(&w) && !(w == VK_INSERT && unsafe { GetKeyState(VK_CONTROL) } < 0) } { bring(); }
        return;
    }
    let n = unsafe { GetWindowTextLengthW(a.edit) }.max(0) as usize;
    let at = l.unit(caret);
    // Of a section's 64K characters, 16K are the least after the place it is loaded for.
    let near = n / 8;
    if !(l.from > l.doc.s.body && at < near || l.to() < l.doc.s.len && n - at < near) { return; }
    if load(caret) { put(top, (anchor, caret)); }
}

/// Whether the control's text may go on past `s..e`, which a plugin is about
/// to replace: it takes that for lines cut short, or for the end of the file.
pub fn reaches_out(s: usize, e: usize) -> bool {
    let Some(l) = cur() else { return false };
    let n = unsafe { GetWindowTextLengthW(app().edit) }.max(0) as usize;
    // A new line above or below one goes where that starts or ends.
    if s == e { return s == 0 && l.is_cut(false) || e >= n && l.is_cut(true); }
    s == 0 && l.from > l.doc.s.body || e >= n && l.to() < l.doc.s.len
}

/// Whether the control's text starts inside a line, one too long to load whole.
pub fn starts_mid_line() -> bool { cur().is_some_and(|l| l.is_cut(false)) }

/// A character is typed (`WM_CHAR`): Some, with both its halves, if this is
/// the second of them; Some(None) if it is the first, which waits here.
pub fn half(c: u16) -> Option<Option<[u16; 3]>> {
    let l = cur()?;
    let first = core::mem::take(&mut l.half);
    match c {
        0xD800..=0xDBFF => { l.half = c; Some(None) }
        0xDC00..=0xDFFF if first != 0 => Some(Some([first, c, 0])),
        _ => None,
    }
}

/// The control's text has changed: `e`, in its positions, as is the selection
/// `after` it (`before` is the document's). Change the document the same way.
/// Gives the change and the selection after as the undo history has them; None
/// if it can't be done, and the control has been given its old text again.
pub fn edited(e: undo::Edit, before: (usize, usize), after: (usize, usize)) -> Option<(undo::Edit, (usize, usize))> {
    let a = app();
    let l = a.large.as_mut()?;
    let undo::Edit { mut pos, mut removed, mut inserted } = e;
    // Not half a character: UTF-8 has one code for both.
    let (prev, next) = with_text(|t| (pos.checked_sub(1).map(|i| t[i]), t.get(pos + inserted.len()).copied()));
    let (high, low) = (|c: Option<&u16>| c.is_some_and(|c| c & 0xFC00 == 0xD800), |c: Option<&u16>| c.is_some_and(|c| c & 0xFC00 == 0xDC00));
    if let Some(c) = prev.filter(|c| high(Some(c)) && (low(removed.first()) || low(inserted.first()))) {
        pos -= 1;
        removed.insert(0, c);
        inserted.insert(0, c);
    }
    if let Some(c) = next.filter(|c| low(Some(c)) && (high(removed.last()) || high(inserted.last()))) {
        removed.push(c);
        inserted.push(c);
    }
    let (at, end) = (l.byte(pos), l.byte(pos + removed.len()));
    let done = l.doc.elements(at, end - at).and_then(|removed| {
        let inserted = l.doc.pieces.encode(&inserted)?;
        l.replace(at, end - at, &inserted)?;
        Some(undo::Edit { pos: at as usize / width(l.doc.s.enc), removed, inserted })
    });
    let Some(e) = done else {
        // The section is as it was, and the control must be too.
        let w = width(l.doc.s.enc) as u64;
        unsafe { edit_query(EM_SETMODIFY, !a.undo.at_saved() as usize, 0) };
        put(at, (before.0 as u64 * w, before.1 as u64 * w));
        refuse(FAILED);
        return None;
    };
    let after = (l.global(after.0), l.global(after.1));
    l.look_again();
    if l.is_apart() { reload(); }
    Some((e, after))
}

impl Large {
    /// Whether the line at the section's start, or (`end`) the one at its end, goes on outside it.
    fn is_cut(&self, end: bool) -> bool {
        let (s, w) = (self.doc.s, width(self.doc.s.enc));
        let at = if end { self.to() } else { self.from };
        at > s.body && at < s.len && !self.doc.read()(at - w as u64, w).is_some_and(|b| matches!(sections::unit(&b, 0, s.enc), Some(10 | 13)))
    }

    /// The control's text isn't what the section would be loaded as. Taking
    /// out what was between them can make one character of bytes that weren't
    /// text, or one line break of a CR and an LF, one of them not loaded.
    fn is_apart(&self) -> bool {
        let (s, w) = (self.doc.s, width(self.doc.s.enc));
        let split = |at: u64| at > s.body && at < s.len
            && self.doc.read()(at - w as u64, 2 * w).is_some_and(|b| b.len() == 2 * w && sections::unit(&b, 0, s.enc) == Some(13) && sections::unit(&b, w, s.enc) == Some(10));
        sections::units(&self.bytes, s.enc) != unsafe { GetWindowTextLengthW(app().edit) }.max(0) as usize
            || sections::unit(&self.bytes, 0, s.enc) == Some(10) && split(self.from)
            || self.bytes.len() >= w && sections::unit(&self.bytes, self.bytes.len() - w, s.enc) == Some(13) && split(self.to())
    }
}

/// Put the section in the control afresh, around what is in view.
fn reload() {
    let Some((anchor, caret, top)) = place(app().cur) else { return };
    load(top);
    put(top, (anchor, caret));
}

/// The control's text may have changed without `edited` hearing of it: compare.
pub fn resync() {
    let a = app();
    let Some(l) = &a.large else { return };
    if l.busy { return; }
    let old = l.doc.pieces.text(l.from, &l.bytes);
    let e = with_text(|t| {
        let (p, oe, ne) = undo::diff(&old, t, old.len(), false);
        (p != oe || p != ne).then(|| undo::Edit { pos: p, removed: old[p..oe].to_vec(), inserted: t[p..ne].to_vec() })
    });
    let Some(e) = e else { return };
    let sel = get_sel();
    if may_change() { edited(e, global(sel), sel); settle(); } else { reload(); }
}

/// A selection in the control as the undo history has it.
pub fn global(sel: (usize, usize)) -> (usize, usize) { cur().map_or(sel, |l| (l.global(sel.0), l.global(sel.1))) }

/// Nothing is left to save (all is undone, say): let go of the file.
pub fn settle() { if let Some(l) = cur() { l.doc.release(); } }

/// Undo, or `redo`, step `i` of the history, and show where that was. False
/// if it can't be: with nothing changed, or the history forgotten.
pub fn undo_redo(redo: bool, i: usize) -> bool {
    let a = app();
    let Some((_, _, mut top)) = place(a.cur) else { return false };
    let Some(l) = &mut a.large else { return false };
    let (n, w) = (a.undo.step(i).edits.len(), width(l.doc.s.enc) as u64);
    let (mut done, mut there) = (0, true);
    while done < n && there {
        let k = if redo { done } else { n - 1 - done };
        let undo::Change::Text(e) = &a.undo.step(i).edits[k] else {
            there = a.undo.exchange(i, k, |s| l.doc.take(s));
            // Where the section is now, nobody knows: it is loaded afresh below.
            if there { (l.from, l.bytes) = (l.doc.s.body, Vec::new()); done += 1; }
            continue;
        };
        let (cut, new) = if redo { (&e.removed, &e.inserted) } else { (&e.inserted, &e.removed) };
        let (at, len) = (e.pos as u64 * w, cut.len() as u64 * w);
        let was = l.doc.elements(at, len);
        there = was.as_ref().is_none_or(|was| was == cut);
        if was.is_none() || !there || l.replace(at, len, new).is_none() { break; }
        if top > at { top = at.max(top.saturating_sub(len) + new.len() as u64 * w); }
        done += 1;
    }
    let step = a.undo.step(i);
    let sel = if redo { step.sel_after } else { step.sel_before };
    let sel = (sel.0 as u64 * w, sel.1 as u64 * w);
    if done < n {
        if done == 0 && there { a.undo.cancel(!redo); } else { restart_undo(); }
        if done > 0 { reload(); }
        settle();
        refuse(FAILED);
        return false;
    }
    after_change(top, sel);
    true
}

/// Put `new` in place of `old`, all of a text held in memory (Replace All), as one undo step.
pub fn replace_held(old: &[u16], new: &[u16]) {
    let sel = global(get_sel());
    let Some(l) = cur() else { return };
    let (p, oe, ne) = undo::diff(old, new, old.len(), false);
    let copy = |t: &[u16]| { let mut v = Vec::new(); v.try_reserve_exact(t.len()).ok()?; v.extend_from_slice(t); Some(v) };
    let done = copy(&old[p..oe]).zip(copy(&new[p..ne])).filter(|x| l.replace(p as u64 * 2, (oe - p) as u64 * 2, &x.1).is_some());
    let Some((removed, inserted)) = done else { return out_of_memory() };
    app().undo.record(undo::Edit { pos: p, removed, inserted }, undo::Kind::Other, sel, (0, 0));
    unsafe { edit_query(EM_SETMODIFY, 1, 0) };
    load(0);
    put(0, (0, 0));
    update_title();
}

// ---------------------------------------------------------------- saving

/// Make sure of the encoding before a save in `enc` that depends on it. None
/// if the file can't be read; else the encoding to save in, which is ANSI if
/// `enc` was only a wrong guess.
pub fn confirm(enc: Encoding) -> Option<Encoding> {
    let l = cur()?;
    if !l.unsure() || enc == l.doc.s.enc && !l.doc.pieces.depends() { return Some(enc); }
    let index = Mutex::new(Index::new(STEP));
    sections::scan(&|at, n| read_parts(l.doc.parts(), at, n), l.doc.base(), true, &index, &mut || true);
    let bad = index.lock().unwrap().bad_utf8;
    index.lock().unwrap().total?;
    l.scan.stop.store(true, Ordering::Relaxed);
    l.scan = Arc::new(Scan { index, stop: AtomicBool::new(false) });
    if !bad { l.check = false; return Some(enc); }
    now_ansi().then_some(if enc == Encoding::Utf8 { Encoding::Ansi } else { enc })
}

/// Write a file on disk to `path`, or if None over itself, in `enc`. `loses`:
/// some characters become `?`.
pub fn save(path: Option<&[u16]>, enc: Encoding, loses: bool) -> Result<(), Failed> {
    let stopped = stop_search();
    let a = app();
    let Some((anchor, caret, top)) = place(a.cur) else { return Ok(()) };
    let mut places = [anchor, caret, top];
    let Some(l) = &mut a.large else { return Ok(()) };
    let (kept, base) = (a.undo.carry(|s| l.doc.carry(s, most() as usize)), l.doc.pieces.id());
    let (recoded, unedited, began) = (enc != l.doc.s.enc || loses, l.doc.unedited(), Instant::now());
    // It isn't hung: don't have Windows say so over a file that is half written.
    unsafe { DisableProcessWindowsGhosting() };
    let mut told = 0;
    let told = &mut |n| if n != told && began.elapsed().as_millis() > 300 && a.status != 0 {
        told = n;
        set_part(0, &format!(" Saving, {n}%"));
        unsafe { UpdateWindow(a.status) };
    };
    let r = match path { None => l.doc.save(enc, &mut places, told), Some(p) => l.doc.save_as(p, enc, &mut places, told) };
    if a.status != 0 { set_part(0, &format!(" {}", a.plugin_status)); }
    if l.doc.pieces.id() != base && a.undo.rebase(kept) && !recoded { note("What was replaced or deleted before the save is too much to keep: undo stops there"); }
    // "Saving" has taken its place.
    if stopped { note(STOPPED); }
    let first = match &r { Ok(first) => *first, Err(Failed::Partway { from, .. }) => *from, Err(_) => return r.map(|_| ()) };
    if !unedited || recoded {
        // Count the lines again, from where the file has changed.
        l.scan.stop.store(true, Ordering::Relaxed);
        l.check = l.check && !recoded && l.unsure();
        let index = if l.check || recoded { Index::new(STEP) } else { l.scan.index.lock().unwrap().up_to(first) };
        l.scan = start_scan(&l.doc, l.check, index);
    }
    if recoded {
        // Every place in it has moved, or what was lost is gone from the screen too.
        a.undo.clear(true);
        a.encoding = enc;
        (l.from, l.bytes) = (l.doc.s.body, Vec::new());
        let [anchor, caret, top] = places;
        load(top);
        put(top, (anchor, caret));
    }
    r.map(|_| ())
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
    let (len, (top, height)) = (l.doc.s.len, view());
    let by = scale(len);
    let (rows, count) = (rows(height), unsafe { edit_query(EM_GETLINECOUNT, 0, 0) }.max(1));
    let max = (len >> by) as i32;
    let page = (l.bytes.len() as u64 * rows as u64 / count as u64 >> by).clamp(1, max.max(1) as u64) as i32;
    let at_end = l.to() == len && top + rows >= count;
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
    let dragged = l.dragging;
    match code {
        SB_THUMBTRACK | SB_THUMBPOSITION => {
            let mut si = SCROLLINFO { cbSize: core::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_TRACKPOS, ..Default::default() };
            unsafe { GetScrollInfo(a.vbar, SB_CTL, &mut si) };
            l.dragging = code == SB_THUMBTRACK;
            let end = si.nTrackPos > si.nMax - si.nPage as i32;
            look_at(if end { l.doc.s.len } else { (si.nTrackPos.max(0) as u64) << scale(l.doc.s.len) });
            // Or it waits until the mouse rests.
            unsafe { UpdateWindow(a.edit) };
        }
        SB_TOP => look_at(l.doc.s.body),
        SB_BOTTOM => look_at(l.doc.s.len),
        SB_ENDSCROLL => { l.dragging = false; bar(); }
        // A line or a page: the control's own, which `message` sees.
        _ => { unsafe { send(a.edit, EM_SCROLL, code, 0) }; }
    }
    // As much as usual again (`section_size`).
    if dragged && cur().is_some_and(|l| !l.dragging) { reload(); }
}

/// Scroll byte `at`'s row to the top of the view, or the file's end to its bottom.
fn look_at(at: u64) {
    let Some(l) = cur() else { return };
    let row = |l: &Large| unsafe { edit_query(EM_LINEFROMCHAR, l.unit(at), 0) };
    // Less than a screen before the section's end the control can't scroll to it.
    let short = |l: &Large| l.to() < l.doc.s.len && row(l) + rows(view().1) >= unsafe { edit_query(EM_GETLINECOUNT, 0, 0) };
    if !l.has(at) || short(l) {
        let Some((anchor, caret, _)) = place(app().cur) else { return };
        if load(at) { put(at, (anchor, caret)); }
    }
    let Some(l) = cur() else { return };
    unsafe {
        if at == l.doc.s.len { edit_query(WM_VSCROLL, SB_BOTTOM, 0); } else {
            edit_query(EM_LINESCROLL, 0, row(l) - edit_query(EM_GETFIRSTVISIBLELINE, 0, 0));
        }
    }
    follow();
    nudge();
}

// ---------------------------------------------------------------- Go To, Find

/// Go to the start of line `n` (from 0).
pub fn go_to(n: u64) {
    let Some(l) = cur() else { return };
    let at = l.doc.line_start(&l.scan.index.lock().unwrap(), n);
    match at { Some(at) => select(at, at), None => note(UNREADABLE) }
}

/// Have line `n` (from 0; past the last, the last) loaded, for a plugin: where
/// it starts in the control's text. If the section had to change, the caret is
/// there, and with `extend` the selection runs from its anchor.
pub fn load_line(n: u64, extend: bool) -> Option<usize> {
    let l = cur()?;
    let i = l.scan.index.lock().unwrap();
    let (counted, all) = (l.doc.pieces.lines(&i), i.total.is_some());
    let last = if all { counted - 1 } else { usize::MAX as u64 };
    let mut at = l.doc.line_start(&i, n.min(last));
    drop(i);
    // The last line, before it is known where it starts: the plugin sees that in the text.
    if n >= last { at = at.or(Some(l.doc.s.len)); }
    let Some(at) = at else {
        note(&if all { UNREADABLE.into() } else { counting(counted) });
        return None;
    };
    if !l.has(at) || at == l.to() && at < l.doc.s.len {
        let (anchor, ..) = place(app().cur)?;
        if !load(at) { return None; }
        put(at, (if extend { anchor } else { at }, at));
    }
    Some(cur()?.unit(at))
}

/// Why a line can't be gone to yet.
pub fn counting(lines: u64) -> String { format!("The lines are still being counted, up to line {lines} so far. Try again in a moment.") }

/// Select from `anchor` to `caret` and scroll there, with both loaded unless
/// they are far apart.
pub fn select(anchor: u64, caret: u64) {
    let Some(l) = cur() else { return };
    let near = anchor.abs_diff(caret) < section_size(l.doc.s.enc) as u64 / 4;
    if !l.has(caret) || near && !l.has(anchor) {
        if load(caret) { put(if near { anchor.min(caret) } else { caret }, (anchor, caret)); }
    } else { l.show((anchor, caret)); }
    app().undo.seal();
    unsafe { edit_call(app().edit, EM_SCROLLCARET, 0, 0) };
    update_status(false);
}

/// A search under way (`App.search`): plain, or in plugin `mode`'s search mode.
/// Or a Replace All.
pub struct Search { what: What, p: Vec<u16>, case: bool, mode: Option<usize> }

enum What { Find(Hunt), Replace(Replacing) }

/// Find Next or Find Previous over the whole file. What isn't found within
/// `TURN` goes on from a timer.
pub fn search(p: Vec<u16>, down: bool, mode: Option<usize>) {
    let a = app();
    let Some((anchor, caret, _)) = place(a.cur) else { return };
    let from = if down { anchor.max(caret) } else { anchor.min(caret) };
    // Find Next pressed again meanwhile: go on with the search there is.
    if a.search.as_ref().is_some_and(|q| q.p == p && matches!(&q.what, What::Find(h) if h.down == down && h.origin == from) && q.case == a.s.match_case && q.mode == mode) { return; }
    stop_search();
    a.search = Some(Search { what: What::Find(Hunt::new(down, a.s.wrap_around, from)), p, case: a.s.match_case, mode });
    unsafe { SetTimer(a.hwnd, TIMER_SEARCH, 10, null()) };
    search_on();
}

/// Search for another `TURN`.
pub fn search_on() {
    use plugins::Found;
    use n7e_plugin_api::{FIND_DOWN, FIND_MATCH_CASE, FIND_NOT_EMPTY};
    // The search mode's plugin can't be asked during a callback: next time.
    if app().in_plugin { return; }
    let Some(Search { what, p, case, mode }) = app().search.take() else { return };
    let mut hunt = match what { What::Find(h) => h, What::Replace(r) => return replace_on(r, p, case, mode) };
    let Some(l) = cur() else { return end_search() };
    let (s, down, began) = (l.doc.s, hunt.down, Instant::now());
    let flags = if down { FIND_DOWN } else { 0 } | if case { FIND_MATCH_CASE } else { 0 };
    // A plain pattern has at most 255 characters, of up to 3 bytes.
    let (size, more) = if mode.is_some() { (256 * 1024, 32 * 1024) } else { (1 << 20, 1024) };
    let mut bad = None;
    let end = loop {
        let step = hunt.step(&l.doc.read(), &|at, b| l.doc.pieces.text(at, b), s, size, more, &mut |t, from, fresh| match mode {
            None => logic::find_in(t, &p, from, down, fold(case)).map(|i| (i, i + p.len())),
            // As `mode_find_next`: Find Next doesn't stop on an empty match at the caret.
            Some(m) => match plugins::find(m, t, &p, &[], from, flags | if down && fresh { FIND_NOT_EMPTY } else { 0 }) {
                Found::At(i, j, _) => Some((i, j)),
                Found::Bad(why) => { bad = Some(why); None }
                _ => None,
            },
        });
        if bad.is_some() || step != Step::More { break step; }
        if began.elapsed() > TURN {
            find_status(&format!(" Searching, {}% (Esc stops)", hunt.percent(s)));
            app().search = Some(Search { what: What::Find(hunt), p, case, mode });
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

/// Drop the search under way, if there is one. True, having said so, if that was a Replace All.
pub fn stop_search() -> bool {
    let Some(s) = app().search.take() else { return false };
    end_search();
    let replacing = matches!(s.what, What::Replace(_));
    if replacing { settle(); note(STOPPED); }
    replacing
}

const STOPPED: &str = "Replace All was stopped: nothing was replaced";

fn end_search() {
    unsafe { KillTimer(app().hwnd, TIMER_SEARCH) };
    find_status("");
}
