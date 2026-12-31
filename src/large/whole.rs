//! Commands on more of a large document than the control has: what a
//! selection reaching past it does (Delete, typing, Copy, Tab, ...), Replace
//! All, and what plugins ask for beyond the text loaded.
//!
//! They work on the document and have the control show the result. What must
//! have its text in memory (Copy, Tab, a plugin's command) takes up to
//! `most()` of it, as much as a file that is loaded whole can have.

use super::*;
use crate::logic;
use crate::replace::{plain, All, Hit, Went};
use crate::undo::Kind;
use n7e_plugin_api::{Places, FIND_DOWN, FIND_MATCH_CASE, FIND_NOT_EMPTY, FIND_PARTIAL, FIND_REPLACE};
use plugins::Found;

const TOO_LONG: &str = "This is too much text to do that with at once. Nothing was changed.";

/// The text a change can take out and still have it kept in the undo history
/// as it is, in elements; above that the history keeps the pieces the
/// document was made of (`Change::Whole`).
fn kept() -> usize { (limit() as usize).min(8 << 20) }

// ---------------------------------------------------------------- the selection

/// The document's selection where the control's is only the loaded part of it.
#[derive(Clone, Copy)]
pub struct Wide {
    /// Anchor and caret.
    pub sel: (u64, u64),
    /// The same in the control. Once it has another, that is the selection.
    pub shown: (usize, usize),
}

impl Large {
    /// The selection of the document that control `h` has a part of: anchor and caret.
    pub fn selection(&self, h: HWND) -> (u64, u64) {
        let (anchor, caret, _) = selection_top(h);
        match self.wide { Some(w) if w.shown == (anchor, caret) => w.sel, _ => (self.byte(anchor), self.byte(caret)) }
    }

    /// Select from `sel.0` to `sel.1`: in the control, what it has of that.
    pub fn show(&mut self, sel: (u64, u64)) {
        let shown = (self.unit(sel.0), self.unit(sel.1));
        unsafe { edit_query(EM_SETSEL, shown.0, shown.1 as LPARAM) };
        self.wide = (!self.has(sel.0) || !self.has(sel.1)).then_some(Wide { sel, shown });
    }
}

/// Whether an end of the selection, or the caret, isn't loaded.
pub fn is_wide() -> bool { cur().is_some_and(|l| l.wide.is_some_and(|w| w.sel == l.selection(app().edit))) }

/// The selection (anchor and caret), if the control has only a part of it.
pub fn wide_sel() -> Option<(u64, u64)> { cur()?.wide.map(|w| w.sel).filter(|s| s.0 != s.1 && is_wide()) }

/// The document's selection as the undo history has it, whatever the control has of it.
pub fn user_sel() -> (usize, usize) {
    match cur() {
        Some(l) => { let (w, s) = (width(l.doc.s.enc), l.selection(app().edit)); (s.0 as usize / w, s.1 as usize / w) }
        None => { let s = selection_top(app().edit); (s.0, s.1) }
    }
}

/// Have the caret loaded, wherever the view is. False if it can't be: then
/// where the control has it isn't its place.
pub fn bring() -> bool {
    let Some(l) = cur() else { return true };
    let sel = l.selection(app().edit);
    if !l.has(sel.1) && load(sel.1) { put(sel.1, sel); }
    cur().is_some_and(|l| l.has(sel.1))
}

/// The control has handled message `m`: if that moved the caret of a selection
/// whose anchor isn't loaded, it still runs from there.
pub fn selected(m: u32, w: WPARAM) {
    let Some(l) = cur() else { return };
    let Some(was) = l.wide.filter(|_| !l.busy) else { return };
    let (anchor, caret, _) = selection_top(app().edit);
    let extends = match m {
        // Even at the very place where the control had it.
        WM_LBUTTONDOWN => w & MK_SHIFT != 0,
        EM_SETSEL => false,
        // Its menu's Select All, however it did that.
        WM_CONTEXTMENU if (anchor, caret) != was.shown => false,
        _ if (anchor, caret) == was.shown => return,
        WM_KEYDOWN => unsafe { GetKeyState(VK_SHIFT) < 0 },
        // The mouse is selecting: a move, or the control's own timer for scrolling.
        _ => unsafe { GetCapture() == app().edit },
    };
    l.wide = (extends && anchor == was.shown.0).then(|| Wide { sel: (was.sel.0, l.byte(caret)), shown: (anchor, caret) });
}

/// Select everything, from the start to the end, leaving the view where it is.
pub fn select_all() {
    let Some(l) = cur() else { return };
    l.show((l.doc.s.body, l.doc.s.len));
    app().undo.seal();
    update_status(false);
}

/// Where a position in the control's text is: a place in a large document, the position itself in another.
pub fn spot(i: usize) -> u64 { cur().map_or(i as u64, |l| l.byte(i)) }

/// The line (from 0) and column (from 1) of a caret that isn't loaded, -1
/// where that isn't known; None if it is loaded.
pub fn far_caret() -> Option<(isize, isize)> {
    let l = cur()?;
    let caret = l.wide?.sel.1;
    if caret >= l.from && caret <= l.to() || l.selection(app().edit).1 != caret { return None; }
    if let Some((_, line, col)) = l.far.filter(|f| f.0 == caret) { return Some((line, col)); }
    let i = l.scan.index.lock().unwrap();
    let Some(line) = l.doc.line_of(&i, caret) else { return Some((-1, -1)) };
    let from = l.doc.line_start(&i, line).unwrap_or(0);
    drop(i);
    // shortcut: no column in a line longer than 1 MB; read all of it if that is ever missed.
    // (A file another program is changing can give a line start past the caret.)
    let text = caret.checked_sub(from).filter(|&n| n <= 1 << 20).and_then(|n| l.doc.read()(from, n as usize));
    let col = text.map_or(-1, |b| sections::units(&b, l.doc.s.enc) as isize + 1);
    l.far = Some((caret, line as isize, col));
    Some((line as isize, col))
}

// ---------------------------------------------------------------- changes

/// The document has changed: have the control show it, with selection `sel`,
/// where it was if that is about there (`top`).
pub fn after_change(top: u64, sel: (u64, u64)) {
    let a = app();
    let Some(l) = &mut a.large else { return };
    // What it had isn't there any more.
    (l.from, l.bytes, l.wide, l.far) = (l.doc.s.body, Vec::new(), None, None);
    unsafe { edit_query(EM_SETMODIFY, !a.undo.at_saved() as usize, 0) };
    load(top);
    let here = cur().is_some_and(|l| l.has(sel.0) && l.has(sel.1));
    if !here { load(sel.1); }
    put(if here { top } else { sel.1 }, sel);
    unsafe { edit_query(EM_SCROLLCARET, 0, 0) };
    settle();
    follow();
    update_title();
}

/// Put `new` in place of the document's bytes `at..end`, loaded or not, and the
/// caret after it. False, with nothing changed and the reason given, if it can't be.
pub fn change(at: u64, end: u64, new: &[u16], kind: Kind) -> bool {
    stop_search();
    if !may_change() { return false; }
    let a = app();
    let Some((anchor, caret, top)) = place(a.cur) else { return false };
    let Some(l) = &mut a.large else { return false };
    let w = width(l.doc.s.enc) as u64;
    let done = l.doc.pieces.encode(new).and_then(|e| {
        let n = e.len() as u64 * w;
        Some((l.doc.change(&l.scan.index.lock().unwrap(), at, end - at, e, kept())?, at + n))
    });
    let Some((c, after)) = done else { settle(); refuse(FAILED); return false };
    let unit = |x: u64| (x / w) as usize;
    a.undo.record_change(c, kind, (unit(anchor), unit(caret)), (unit(after), unit(after)));
    a.sel_follows = true;
    after_change(if top > at { at.max(top.saturating_sub(end - at) + (after - at)) } else { top }, (after, after));
    true
}

/// What a message to the control does with a selection.
#[derive(PartialEq)]
enum Does { Copy, Cut, Delete, Indent, Paste, Write }

unsafe fn does(m: u32, w: WPARAM) -> Option<Does> {
    let down = |k: i32| GetKeyState(k) < 0;
    Some(match m {
        WM_COPY => Does::Copy,
        WM_CUT => Does::Cut,
        WM_PASTE => Does::Paste,
        WM_CLEAR => Does::Delete,
        WM_CHAR if w == 3 => Does::Copy,
        WM_CHAR if w == 0x18 => Does::Cut,
        WM_CHAR if w == 0x16 => Does::Paste,
        WM_CHAR if w == 8 || w == 0x7F => Does::Delete,
        WM_CHAR if w == 9 => Does::Indent,
        WM_KEYDOWN if w == VK_INSERT => if down(VK_CONTROL) { Does::Copy } else if down(VK_SHIFT) { Does::Paste } else { return None },
        WM_KEYDOWN if w == VK_DELETE => if down(VK_SHIFT) { Does::Cut } else { Does::Delete },
        // It types nothing.
        WM_IME_ENDCOMPOSITION => return None,
        _ => { change_kind(m, w)?; Does::Write }
    })
}

/// A message for the control that does something with the selection, or at the
/// caret, while that isn't loaded: Some if it has been done. What writes over
/// a selection finds it gone.
pub unsafe fn over(m: u32, w: WPARAM, l: LPARAM, handle: impl FnOnce() -> LRESULT) -> Option<LRESULT> {
    if let Some(t) = long_paste(m, w) {
        let (anchor, caret) = cur()?.selection(app().edit);
        change(anchor.min(caret), anchor.max(caret), &t, Kind::Other);
        settle();
        return Some(0);
    }
    if !is_wide() { return None; }
    let does = does(m, w)?;
    let Some((anchor, caret)) = wide_sel() else {
        if does == Does::Copy || bring() { return None; }
        refuse(UNREADABLE);
        return Some(0);
    };
    if m == WM_IME_COMPOSITION && l & GCS_RESULTSTR == 0 {
        // Nothing to write yet, and Esc may end it. The control may show it in
        // place of what it has of the selection: have Windows show it.
        settle();
        return Some(DefWindowProcW(app().edit, m, w, l));
    }
    let (at, end) = (anchor.min(caret), anchor.max(caret));
    let kind = if matches!(does, Does::Write) && m != EM_REPLACESEL { Kind::Typing } else { Kind::Other };
    match does {
        Does::Copy => { copy(at, end); }
        Does::Cut => if copy(at, end) { change(at, end, &[], kind); },
        Does::Delete => { change(at, end, &[], kind); }
        Does::Indent => indent_lines(true),
        // The control would leave it alone too.
        Does::Paste if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 => {}
        // Or the selection would go and nothing come in its place.
        Does::Paste if clipboard_busy() => refuse("Nothing was pasted: another program is using the clipboard"),
        Does::Paste | Does::Write => {
            // One step, and in typing's the next characters join.
            let grouped = app().undo.in_group();
            if !grouped { app().undo.begin_group(); }
            let r = if change(at, end, &[], kind) { handle() } else { 0 };
            if !grouped {
                app().undo.end_group();
                if kind == Kind::Typing { app().undo.reopen(); }
            }
            return Some(r);
        }
    }
    settle();
    Some(0)
}

/// The document's text from byte `from` on, for a command that needs it as such.
pub struct Text { pub from: u64, bytes: Vec<u8>, pub text: Vec<u16>, enc: Encoding }

impl Text {
    fn read(l: &Large, from: u64, to: u64) -> Option<Text> {
        let n = (to - from) as usize;
        let bytes = l.doc.read()(from, n).filter(|b| b.len() == n)?;
        // decode_part can't say that there isn't the memory for its result.
        Vec::<u16>::new().try_reserve_exact(n + 1).ok()?;
        let text = l.doc.pieces.text(from, &bytes);
        Some(Text { from, bytes, text, enc: l.doc.s.enc })
    }

    pub fn to(&self) -> u64 { self.from + self.bytes.len() as u64 }
    pub fn byte(&self, unit: usize) -> u64 { self.from + sections::byte_at(&self.bytes, unit, self.enc) as u64 }
    /// Where the byte, or the nearest one it has, is in `text`.
    pub fn unit(&self, at: u64) -> usize { sections::units(&self.bytes[..(at.clamp(self.from, self.to()) - self.from) as usize], self.enc) }
}

/// The most text to take into memory for a command, in bytes: what a file that is loaded whole can have.
pub fn most() -> u64 { (limit() as u64).max(4 << 20) }

/// More than that, unless it is there already.
fn too_long(l: &Large, bytes: u64) -> bool { !l.is_held() && bytes > most() }

/// `at`, or where the character (or CR LF pair) it is inside of starts. None if that can't be read.
fn snap(l: &Large, at: u64) -> Option<u64> {
    let (s, at) = (l.doc.s, at.clamp(l.doc.s.body, l.doc.s.len));
    let lo = at.saturating_sub(8).max(s.body);
    // An even number of bytes from the start, in UTF-16.
    let lo = sections::boundary(&l.doc.read(), s, lo - (lo - s.body) % width(s.enc) as u64)?;
    Some(lo + sections::char_start(&l.doc.read()(lo, (s.len - lo).min(16) as usize)?, (at - lo) as usize, s.enc) as u64)
}

/// The document's bytes `at..end` as text, whole characters, with the whole
/// of the lines at its ends if they aren't too long for that. None if it is itself.
fn part(at: u64, end: u64) -> Option<Text> {
    let l = cur()?;
    let (s, w, most) = (l.doc.s, width(l.doc.s.enc) as u64, if l.is_held() { u64::MAX } else { most() });
    let whole = |at: u64| snap(l, at);
    let (at, last) = (whole(at)?, whole(end)?);
    let end = if last < end.min(s.len) { (last + 1..=last + 8).find_map(|x| whole(x).filter(|&x| x > last)).unwrap_or(s.len) } else { last };
    if end - at > most { return None; }
    const STEP: usize = 64 * 1024;
    let find = |b: &[u8], back: bool| {
        let is = |k: &usize| matches!(sections::unit(b, k * w as usize, s.enc), Some(10 | 13));
        let n = b.len() / w as usize;
        if back { (0..n).rev().find(is) } else { (0..n).find(is) }.map(|k| (k as u64 + 1) * w)
    };
    let (mut from, mut found) = (at, false);
    while !found && from > s.body && end - from < most {
        let lo = from.saturating_sub(STEP as u64).max(s.body);
        let i = find(&l.doc.read()(lo, (from - lo) as usize)?, true);
        found = i.is_some();
        from = lo + i.unwrap_or(0);
    }
    if !found && from > s.body { from = at; }
    let (mut to, mut found) = (end, false);
    while !found && to < s.len && to - from < most {
        let b = l.doc.read()(to, STEP.min((s.len - to) as usize))?;
        let i = find(&b, false);
        found = i.is_some();
        to += i.unwrap_or(b.len() as u64);
        // With the LF after its CR.
        if found && splits(l, to) { to += w; }
    }
    if !found && to < s.len { to = end; }
    Text::read(l, from, to)
}

/// Whether `at` is between a CR and its LF.
fn splits(l: &Large, at: u64) -> bool {
    let (s, w) = (l.doc.s, width(l.doc.s.enc));
    at > s.body && at < s.len && l.doc.read()(at - w as u64, 2 * w)
        .is_some_and(|b| b.len() == 2 * w && sections::unit(&b, 0, s.enc) == Some(13) && sections::unit(&b, w, s.enc) == Some(10))
}

/// Tab (`indent`) or Shift+Tab on lines that aren't all loaded.
pub fn indent_lines(indent: bool) {
    let spaces = app().s.tabs_to_spaces;
    let Some(l) = cur() else { return };
    let enc = l.doc.s.enc;
    let (anchor, caret) = l.selection(app().edit);
    let Some(p) = part(anchor.min(caret), anchor.max(caret)) else { return refuse(TOO_LONG) };
    // Its first line is cut: indenting there would be inside it.
    let w = width(enc);
    let starts = p.from == l.doc.s.body || l.doc.read()(p.from - w as u64, w).is_some_and(|b| matches!(sections::unit(&b, 0, enc), Some(10 | 13)));
    if !starts { return refuse(TOO_LONG); }
    let Some(o) = logic::shift(&p.text, p.unit(anchor), p.unit(caret), indent, spaces) else { return };
    let mut new = Vec::new();
    if new.try_reserve_exact(o.len).is_err() { return out_of_memory(); }
    logic::shift_text(&p.text, &o, indent, spaces, &mut new);
    let was = l.doc.s.len;
    if !change(p.byte(o.from), p.byte(o.to), &new, Kind::Other) { return; }
    let Some(l) = cur() else { return };
    let Some(p) = Text::read(l, p.from, (p.to() + l.doc.s.len).saturating_sub(was)) else { return };
    let sel = (p.byte(o.sel.0), p.byte(o.sel.1));
    app().undo.set_sel_after((sel.0 as usize / w, sel.1 as usize / w));
    select(sel.0, sel.1);
}

/// Put the document's bytes `at..end` on the clipboard as text. False, having said why, if it can't be.
fn copy(at: u64, end: u64) -> bool {
    let Some(l) = cur() else { return false };
    if too_long(l, end - at) {
        refuse(&format!("The selection is too long to copy: more than {} MB. Nothing was copied.", most() >> 20));
        return false;
    }
    let done = Text::read(l, at, end).is_some_and(|p| unsafe { set_clipboard(&p.text) });
    if !done { refuse("The selection couldn't be copied: there isn't enough memory, the file can't be read, or another program is using the clipboard"); }
    done
}

/// What a message for the control would paste, if that is long: the control
/// would lay out all of it, for a section of it to be kept. None also if it
/// can't be had, or starts or ends with half a character: the control sees to those.
unsafe fn long_paste(m: u32, w: WPARAM) -> Option<Vec<u16>> {
    if cur().is_none() || does(m, w) != Some(Does::Paste) || OpenClipboard(app().hwnd) == 0 { return None; }
    let h = GetClipboardData(CF_UNICODETEXT);
    let n = if h.is_null() { 0 } else { GlobalSize(h) / 2 };
    let p = if n > LINE { GlobalLock(h) as *const u16 } else { null() };
    let mut v = None;
    if !p.is_null() {
        let t = core::slice::from_raw_parts(p, n);
        let t = &t[..t.iter().position(|&c| c == 0).unwrap_or(n)];
        let half = |c: Option<&u16>, of: u16| c.is_some_and(|c| c & 0xFC00 == of);
        if t.len() > LINE && !half(t.first(), 0xDC00) && !half(t.last(), 0xD800) { v = logic::with_eol(t, eol_str()); }
        GlobalUnlock(h);
    }
    CloseClipboard();
    v
}

/// Another program has the clipboard open.
unsafe fn clipboard_busy() -> bool { OpenClipboard(app().hwnd) == 0 || { CloseClipboard(); false } }

unsafe fn set_clipboard(t: &[u16]) -> bool {
    let h = GlobalAlloc(GMEM_MOVEABLE, (t.len() + 1) * 2);
    let p = if h.is_null() { null_mut() } else { GlobalLock(h) as *mut u16 };
    if p.is_null() { return false; }
    core::ptr::copy_nonoverlapping(t.as_ptr(), p, t.len());
    *p.add(t.len()) = 0;
    GlobalUnlock(h);
    if OpenClipboard(app().hwnd) != 0 {
        // Then it is the clipboard's.
        let took = EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, h).is_null();
        CloseClipboard();
        if took { return true; }
    }
    GlobalFree(h);
    false
}

// ---------------------------------------------------------------- Replace All

/// Replace All through a file on disk, from Search's timer.
pub struct Replacing { all: Option<All>, with: Vec<u16> }

pub fn replace_all(p: Vec<u16>, with: Vec<u16>, mode: Option<usize>) {
    if p.is_empty() { return; }
    stop_search();
    let case = app().s.match_case;
    // Said now, not halfway; and a plugin that doesn't know of texts in parts would miss matches.
    if let Some(m) = mode {
        match plugins::find(m, &[], &p, &with, 0, flags(case) | FIND_PARTIAL) {
            Found::More(_) => {}
            Found::Bad(why) => return bad_pattern(&why),
            _ => { tell("This Regex mode can't replace in a file of which only a part is loaded: its regex.dll is older than n7e_pad.exe.", MB_ICONWARNING); return; }
        }
    }
    if !may_change() { return; }
    let a = app();
    a.search = Some(Search { what: What::Replace(Replacing { all: None, with }), p, case, mode });
    unsafe { SetTimer(a.hwnd, TIMER_SEARCH, 10, null()) };
    search_on();
}

fn flags(case: bool) -> u32 { FIND_DOWN | FIND_REPLACE | if case { FIND_MATCH_CASE } else { 0 } }

/// `find` of `All::step` for a search mode. `bad`: what is wrong with the pattern.
fn by_plugin<'a>(m: usize, p: &'a [u16], with: &'a [u16], case: bool, bad: &'a mut Option<String>) -> impl FnMut(&[u16], usize, bool, bool) -> Hit + 'a {
    move |t, from, not_empty, end| {
        let f = flags(case) | if not_empty { FIND_NOT_EMPTY } else { 0 } | if end { 0 } else { FIND_PARTIAL };
        match plugins::find(m, t, p, with, from, f) {
            Found::At(s, e, new) => Hit::At(s, e, new),
            Found::More(s) => Hit::More(s),
            Found::Bad(why) => { *bad = Some(why); Hit::No }
            Found::No if end => Hit::No,
            Found::No => Hit::More(t.len()),
        }
    }
}

/// How much is searched at a time, in elements.
pub fn stretch(mode: Option<usize>) -> usize { if mode.is_some() { 256 * 1024 } else { 1 << 20 } }

fn tell(why: &str, icon: u32) {
    let a = app();
    msgbox(if a.find_dlg != 0 { a.find_dlg } else { a.hwnd }, why, MB_OK | icon);
}

/// Go on for another `TURN`.
pub fn replace_on(mut r: Replacing, p: Vec<u16>, case: bool, mode: Option<usize>) {
    let Some(l) = cur() else { return end_search() };
    // What to look for, and what to put there, depend on the encoding.
    if r.all.is_none() && l.unsure() {
        find_status(" Waiting until all of the file has been looked at (Esc stops)");
        app().search = Some(Search { what: What::Replace(r), p, case, mode });
        return;
    }
    let (s, began, mut bad) = (l.doc.s, Instant::now(), None);
    let mut all = match r.all.take().or_else(|| All::new(&l.doc, s.body, s.len, stretch(mode))) {
        Some(all) => all,
        None => { end_search(); return out_of_memory(); }
    };
    let went = {
        let mut find: Box<dyn FnMut(&[u16], usize, bool, bool) -> Hit> = match mode {
            None => Box::new(plain(&p, &r.with, fold(case))),
            Some(m) => Box::new(by_plugin(m, &p, &r.with, case, &mut bad)),
        };
        loop {
            let went = all.step(&mut l.doc, &mut find);
            if went != Went::On || began.elapsed() > TURN { break went; }
        }
    };
    if went == Went::On && bad.is_none() {
        find_status(&format!(" Replacing, {}% (Esc stops)", all.percent()));
        r.all = Some(all);
        app().search = Some(Search { what: What::Replace(r), p, case, mode });
        return;
    }
    end_search();
    if let Some(why) = bad { settle(); return bad_pattern(&why); }
    let why = match went {
        Went::Done if all.count == 0 => { settle(); return not_found(&p); }
        Went::Done => { finish(all, None); return; }
        why => why.why(),
    };
    settle();
    tell(why, MB_ICONWARNING);
}

/// Make the document what `all` has made of it, as one undo step, with the caret at `caret` or the start.
fn finish(all: All, caret: Option<u64>) -> bool {
    let a = app();
    let Some((anchor, was, _)) = place(a.cur) else { return false };
    // The lock may have ended meanwhile, and the file have changed.
    if !may_change() { return false; }
    let Some(l) = &mut a.large else { return false };
    let w = width(l.doc.s.enc) as u64;
    let Some(c) = l.doc.finish(all, kept()) else { settle(); refuse(FAILED); return false };
    let caret = caret.unwrap_or(l.doc.s.body);
    let unit = |x: u64| (x / w) as usize;
    a.undo.record_change(c, Kind::Other, (unit(anchor), unit(was)), (unit(caret), unit(caret)));
    after_change(caret, (caret, caret));
    true
}

// ---------------------------------------------------------------- for plugins

/// The one called minds that the document goes on past its text.
pub fn minded() -> bool { cur().is_some_and(|l| l.minds) }

/// What it has in place of the section.
pub fn reached() -> Option<&'static Text> { cur()?.part.as_ref() }

/// The selection (anchor and caret) in that.
pub fn reached_sel() -> Option<(usize, usize)> {
    let sel = cur()?.selection(app().edit);
    reached().map(|p| (p.unit(sel.0), p.unit(sel.1)))
}

/// Back to the section.
pub fn unreach() { if let Some(l) = cur() { l.part = None; } }

/// A plugin's callback has returned.
pub fn called() {
    let Some(l) = cur() else { return };
    (l.part, l.minds) = (None, false);
    if core::mem::take(&mut l.told) { find_status(&format!(" {}", app().plugin_status)); }
}

pub fn places() -> Option<Places> {
    let l = cur()?;
    l.minds = true;
    let (from, to) = l.part.as_ref().map_or((l.from, l.to()), |p| (p.from, p.to()));
    let (anchor, caret) = l.selection(app().edit);
    Some(Places { size: core::mem::size_of::<Places>() as u32, from, to, start: l.doc.s.body, end: l.doc.s.len, anchor, caret })
}

pub fn reach(from: u64, to: u64) -> bool {
    let Some(l) = cur() else { return false };
    let p = part(from.min(to), from.max(to));
    if p.is_none() {
        refuse(&if too_long(l, from.abs_diff(to)) { format!("This takes more than {} MB of the text at once. Nothing was done.", most() >> 20) } else { FAILED.into() });
        return false;
    }
    l.part = p;
    true
}

/// `replace` there: like the section, what the plugin has is then the changed text.
pub fn replace_reached(s: usize, e: usize, new: &[u16]) {
    // Nothing changes (Vim's `<<` with no indentation): nor would the control's text.
    if reached().is_some_and(|p| p.text.get(s..e) == Some(new)) { return; }
    let Some(p) = cur().and_then(|l| l.part.take()) else { return };
    let was = cur().map_or(0, |l| l.doc.s.len);
    change(p.byte(s), p.byte(e), new, Kind::Other);
    let Some(l) = cur() else { return };
    l.part = Text::read(l, p.from, (p.to() + l.doc.s.len).saturating_sub(was));
}

pub fn index_at(at: u64) -> usize { reached().map_or_else(|| cur().map_or(at as usize, |l| l.unit(at)), |p| p.unit(at)) }

pub fn select_places(anchor: u64, caret: u64) {
    let Some(l) = cur() else { return };
    let (Some(anchor), Some(caret)) = (snap(l, anchor), snap(l, caret)) else { return note(UNREADABLE) };
    let a = app();
    let w = width(l.doc.s.enc);
    // Right after the plugin's own edit: redo gives this selection back.
    if a.sel_follows { a.undo.set_sel_after((anchor as usize / w, caret as usize / w)); }
    select(anchor, caret);
}

pub fn line_at(at: u64) -> Option<u64> {
    let l = cur()?;
    let at = snap(l, at)?;
    let i = l.scan.index.lock().unwrap();
    l.doc.line_of(&i, at)
}

pub fn line_place(n: u64) -> Option<u64> {
    let l = cur()?;
    let i = l.scan.index.lock().unwrap();
    let last = if i.total.is_some() { l.doc.pieces.lines(&i) - 1 } else { u64::MAX };
    l.doc.line_start(&i, n.min(last))
}

/// In a plugin's work that takes a while: say how far it is, and take a
/// look at the messages, so that Windows doesn't take the window for hung.
/// False if one of them is Esc.
/// shortcut: an Esc typed after another key isn't seen until that has been handled; look through the queue if that is ever missed.
pub fn go_on(what: &str, percent: u64) -> bool {
    let a = app();
    find_status(&format!(" {what}, {percent}% (Esc stops)"));
    if let Some(l) = cur() { l.told = true; }
    unsafe {
        if a.status != 0 { UpdateWindow(a.status); }
        let mut m = core::mem::zeroed::<MSG>();
        let stop = PeekMessageW(&mut m, a.hwnd, WM_KEYDOWN, WM_KEYDOWN, 0) != 0 && m.wParam == VK_ESCAPE;
        if stop { PeekMessageW(&mut m, a.hwnd, WM_KEYDOWN, WM_KEYDOWN, 1); }
        !stop
    }
}

/// Replace what `find(text, from, flags)` finds between two places, at once.
/// How many there were, and the end of the last one's replacement; None,
/// with nothing changed, if it was stopped or refused.
pub fn replace_between(from: u64, to: u64, find: impl Fn(&[u16], usize, u32) -> Found) -> Option<(u64, u64)> {
    let l = cur()?;
    // What to look for, and what to put there, depend on the encoding.
    if l.unsure() { refuse("The file is still being looked at. Try again in a moment."); return None; }
    if !may_change() { return None; }
    let (Some(from), Some(to)) = (snap(l, from), snap(l, to)) else { settle(); refuse(UNREADABLE); return None };
    let Some(mut all) = All::new(&l.doc, from, to.max(from), stretch(None)) else { settle(); refuse(FAILED); return None };
    let mut find = |t: &[u16], from: usize, not_empty: bool, end: bool| {
        let f = FIND_DOWN | FIND_REPLACE | FIND_MATCH_CASE | if not_empty { FIND_NOT_EMPTY } else { 0 } | if end { 0 } else { FIND_PARTIAL };
        match find(t, from, f) {
            Found::At(s, e, new) => Hit::At(s, e, new),
            Found::More(s) => Hit::More(s),
            _ if end => Hit::No,
            _ => Hit::More(t.len()),
        }
    };
    let mut began = Instant::now();
    // Another program's message may be handled meanwhile, and change the document: `step` sees that.
    while let Some(l) = cur() {
        match all.step(&mut l.doc, &mut find) {
            Went::On => if began.elapsed() > TURN {
                if !go_on("Replacing", all.percent()) { settle(); refuse("Stopped: nothing was replaced"); return None; }
                began = Instant::now();
            },
            Went::Done if all.count == 0 => { settle(); return Some((0, from)); }
            Went::Done => {
                let (count, last, was) = (all.count, all.span.1, l.doc.s.len);
                l.part = None;
                if !finish(all, Some(from)) { return None; }
                app().sel_follows = true;
                return Some((count, (last + cur()?.doc.s.len).saturating_sub(was)));
            }
            why => { settle(); refuse(why.why()); return None; }
        }
    }
    None
}
