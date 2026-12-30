//! Vim keys for n7e pad: `plugins\vim.dll`.
//!
//! `engine.rs` is the editor-independent Vim state machine. This file adapts
//! it to the host API: it turns edit-control messages into keys, feeds them to
//! the engine and carries out the `Effect`s it returns. In a large file, of
//! which the host has only a part loaded, `far.rs` is between the two.

mod engine;
mod far;

use core::cell::UnsafeCell;
use core::ffi::c_void;
use engine::{Ctx, Effect, Mode, Scroll, Vim};
use far::{Doc, Far, Hit};
use n7e_plugin_api::msg::*;
use n7e_plugin_api::*;

#[link(name = "user32")]
extern "system" {
    fn GetKeyState(vk: i32) -> i16;
    fn GetFocus() -> *mut c_void;
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
    fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
    fn RegisterWindowMessageA(name: *const u8) -> u32;
    fn SendMessageW(h: *mut c_void, m: u32, w: usize, l: isize) -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalLock(mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(mem: *mut c_void) -> i32;
    fn GlobalSize(mem: *mut c_void) -> usize;
    fn GlobalFree(mem: *mut c_void) -> *mut c_void;
}
const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 2;

struct State {
    host: &'static HostApi,
    vim: Vim,
    far: Far,
    /// The status last sent (text, prompt), so an unchanged one isn't resent.
    shown: (String, bool),
    /// What the vimrc asks of the host, for the first document: host
    /// functions can't be called before then. At startup that is the empty
    /// one, before a file's text goes in, so a big wrapped file isn't laid out
    /// again when the numbers come or go.
    vimrc: Vec<Effect>,
}

struct Global(UnsafeCell<Option<State>>);
unsafe impl Sync for Global {}
static STATE: Global = Global(UnsafeCell::new(None));

/// The host calls plugins on its UI thread only, never re-entrantly.
fn st() -> &'static mut State { unsafe { (*STATE.0.get()).as_mut().unwrap_unchecked() } }

static PLUGIN: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Vim keys"),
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
    if host.is_null() || api_version != API_VERSION { return core::ptr::null(); }
    let host = &*host;
    if host.version != API_VERSION || (host.size as usize) < core::mem::size_of::<HostApi>() { return core::ptr::null(); }
    let mut vim = Vim::new();
    let vimrc = vim.source(&vimrc().unwrap_or_default());
    *STATE.0.get() = Some(State { host, vim, far: Far::default(), shown: (String::new(), false), vimrc });
    &PLUGIN
}

/// The user's vimrc, where Vim for Windows looks (`_vimrc`, then
/// `vimfiles\vimrc`) or else where Vim elsewhere does (`.vimrc`), in `%HOME%`,
/// or `%USERPROFILE%` if that isn't set.
fn vimrc() -> Option<String> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?);
    let bytes = ["_vimrc", "vimfiles\\vimrc", ".vimrc"].iter().find_map(|f| std::fs::read(home.join(f)).ok())?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

// ---------------------------------------------------------------- host calls

fn ctx() -> *mut c_void { st().host.ctx }
fn caret() -> usize { (st().host.caret)(ctx()) }
fn selection() -> (usize, usize) {
    let (mut s, mut e) = (0, 0);
    (st().host.selection)(ctx(), &mut s, &mut e);
    (s, e)
}
fn set_selection(anchor: usize, caret: usize) { (st().host.set_selection)(ctx(), anchor, caret) }
fn call_edit(m: u32, w: usize, l: isize) -> isize { (st().host.call_edit)(ctx(), m, w, l) }
/// The document; valid until the text changes or the callback returns.
fn text<'a>() -> &'a [u16] { unsafe { (st().host.text)(ctx()).as_slice() } }

/// A large document, shown a part at a time: where its text and selection are.
fn places() -> Option<Places> {
    let mut p = Places { size: core::mem::size_of::<Places>() as u32, ..Default::default() };
    (st().host.places)(ctx(), &mut p).then_some(p)
}

/// `far.rs`'s document: the host's.
struct Large;

impl Doc for Large {
    fn text(&self) -> &[u16] { text() }
    fn places(&self) -> Places { places().unwrap_or_default() }
    fn reach(&mut self, from: u64, to: u64) -> bool { (st().host.reach)(ctx(), from, to) }
    fn place_at(&self, i: usize) -> u64 { (st().host.place_at)(ctx(), i) }
    fn index_at(&self, place: u64) -> usize { (st().host.index_at)(ctx(), place) }
    fn select(&mut self, anchor: u64, caret: u64) { (st().host.select_places)(ctx(), anchor, caret) }
    fn line_at(&self, place: u64) -> Option<usize> { Some((st().host.line_at)(ctx(), place)).filter(|&n| n != usize::MAX) }
    fn line_place(&self, line: usize) -> Option<u64> { Some((st().host.line_place)(ctx(), line)).filter(|&p| p != u64::MAX) }
    fn searching(&mut self, percent: u32) -> bool { (st().host.searching)(ctx(), percent) }
    fn replace_all(&mut self, from: u64, to: u64, find: &mut dyn FnMut(&[u16], usize, bool) -> Hit) -> Option<(u64, u64)> {
        /// `find`, and its last text, for the host's calls: only while `replace_all` runs.
        static mut FIND: Option<(*mut dyn FnMut(&[u16], usize, bool) -> Hit, Vec<u16>)> = None;
        extern "C" fn ask(q: *const FindQuery, r: *mut FindResult) -> u32 {
            let (q, r) = unsafe { (&*q, &mut *r) };
            let Some((find, with)) = (unsafe { &mut *(&raw mut FIND) }) else { return FIND_NONE };
            match unsafe { (**find)(q.text.as_slice(), q.from, q.flags & FIND_PARTIAL != 0) } {
                Hit::At(s, e, new) => {
                    *with = new;
                    (r.start, r.end, r.text) = (s, e, Utf16::new(with));
                    FIND_FOUND
                }
                Hit::More(s) => { r.start = s; FIND_MORE }
                Hit::No => FIND_NONE,
            }
        }
        let (mut last, mut refused) = (0, false);
        // Its lifetime is this call's.
        let find: *mut dyn FnMut(&[u16], usize, bool) -> Hit = unsafe { core::mem::transmute(find) };
        unsafe { *(&raw mut FIND) = Some((find, Vec::new())) };
        let n = (st().host.replace_all)(ctx(), from, to, ask, &mut last, &mut refused);
        unsafe { *(&raw mut FIND) = None };
        (!refused).then_some((n, last))
    }
}

// ---------------------------------------------------------------- clipboard (`"+`, `"*`)

/// The clipboard's text; empty if it holds none or another program has it open.
fn clipboard() -> Vec<u16> {
    let mut v = Vec::new();
    unsafe {
        if OpenClipboard(GetFocus()) == 0 { return v; }
        let h = GetClipboardData(CF_UNICODETEXT);
        let p = if h.is_null() { core::ptr::null() } else { GlobalLock(h) as *const u16 };
        if !p.is_null() {
            // Up to the NUL, but never past the end of the block.
            let s = core::slice::from_raw_parts(p, GlobalSize(h) / 2);
            let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
            // Another program's text may be too big to copy: then paste nothing rather than abort.
            if v.try_reserve_exact(n).is_ok() { v.extend_from_slice(&s[..n]); }
            GlobalUnlock(h);
        }
        CloseClipboard();
    }
    v
}

fn set_clipboard(t: &[u16]) {
    unsafe {
        if OpenClipboard(GetFocus()) == 0 { return; }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, (t.len() + 1) * 2);
        let p = if h.is_null() { core::ptr::null_mut() } else { GlobalLock(h) as *mut u16 };
        if !p.is_null() {
            core::ptr::copy_nonoverlapping(t.as_ptr(), p, t.len());
            *p.add(t.len()) = 0;
            GlobalUnlock(h);
            // On success the clipboard owns the memory.
            if SetClipboardData(CF_UNICODETEXT, h).is_null() { GlobalFree(h); }
        } else if !h.is_null() {
            GlobalFree(h);
        }
        CloseClipboard();
    }
}

// ---------------------------------------------------------------- callbacks

extern "C" fn on_message(m: u32, w: usize, l: isize, result: *mut isize) -> bool {
    let r = match message(m, w, l) { Some(r) => r, None => return false };
    unsafe { *result = r };
    true
}

/// Edit-control messages that Vim handles. Some(result) means handled.
fn message(m: u32, w: usize, l: isize) -> Option<isize> {
    let v = &mut st().vim;
    match m {
        WM_CHAR => if key(w as u16) { Some(0) } else { None },
        WM_KEYDOWN => {
            let typing = matches!(v.mode, Mode::Insert | Mode::Replace) && v.cmdline.is_none();
            if typing { return None; }
            if v.cmdline.is_some() { return Some(0); } // the WM_CHAR that follows carries the key
            if unsafe { GetKeyState(VK_SHIFT) < 0 || GetKeyState(VK_CONTROL) < 0 } { return None; }
            let k = match w as i32 {
                VK_LEFT => engine::K_LEFT, VK_RIGHT => engine::K_RIGHT, VK_UP => engine::K_UP, VK_DOWN => engine::K_DOWN,
                VK_HOME => engine::K_HOME, VK_END => engine::K_END, VK_DELETE => b'x' as u16,
                _ => return None,
            };
            key(k);
            Some(0)
        }
        // Shift+Tab: in Visual mode only `<` outdents, as only `>` indents (#87).
        WM_COMMAND if w as u32 == CMD_OUTDENT => matches!(v.mode, Mode::Visual | Mode::VisualLine).then_some(0),
        WM_LBUTTONDOWN => {
            v.mouse_click();
            let r = call_edit(m, w, l);
            refresh(None);
            Some(r)
        }
        WM_LBUTTONUP => {
            let r = call_edit(m, w, l);
            let ((s, e), mut c) = (selection(), caret());
            let mut anchor = if c == s { e } else { s };
            // Its ends may be in other parts: `Far` then goes by the places.
            if let Some(p) = places() { (anchor, c) = (p.anchor as usize, p.caret as usize); }
            if anchor != c {
                let v = &mut st().vim;
                let before = v.mode;
                v.mouse_select(anchor, c);
                refresh(Some(before));
            }
            Some(r)
        }
        _ => None,
    }
}

extern "C" fn on_document_loaded() {
    st().vim.reset();
    for e in core::mem::take(&mut st().vimrc) { apply(e); }
    refresh(None);
}

extern "C" fn shutdown() {}

// ---------------------------------------------------------------- keys and effects

/// Run one key through the engine. Returns true if it was consumed; false
/// means the edit control should handle it (typing in Insert mode).
fn key(k: u16) -> bool {
    let h = st().host;
    let before = st().vim.mode;
    // `.` feeds its keys through here again: they belong to its group.
    let outer = !st().vim.replaying;
    let out = if before == Mode::Insert && k != engine::ESC && st().vim.cmdline.is_none() {
        // Typing: the engine only records the key, so ask the host for nothing.
        st().vim.feed(k, &Ctx { t: (&[][..]).into(), caret: 0, nl: &[], page: 1, clip: &clipboard })
    } else {
        st().vim.expandtab = (h.tabs_to_spaces)(h.ctx);
        let nl = unsafe { (h.line_ending)(h.ctx).as_slice() };
        let page = (h.visible_lines)(h.ctx).max(1);
        if places().is_some() {
            st().far.feed(&mut st().vim, &mut Large, k, nl, page, &clipboard)
        } else {
            let (t, c, (s, e)) = (text().into(), caret(), selection());
            st().vim.follow_selection(t, if c == s { e } else { s }, c);
            st().vim.feed(k, &Ctx { t, caret: c, nl, page, clip: &clipboard })
        }
    };
    // One command, one undo step; an insert or a replace keeps its group open until Esc.
    let typing = |m| matches!(m, Mode::Insert | Mode::Replace);
    let group = outer && !typing(before) && !out.effects.is_empty();
    if group { (h.undo_group)(h.ctx, true); }
    for e in out.effects {
        // Refused, nothing was done: don't move the caret, nor say "3 fewer lines".
        if !apply(e) { st().vim.msg.clear(); break; }
    }
    if outer && !typing(st().vim.mode) && (group || typing(before)) { (h.undo_group)(h.ctx, false); }
    refresh(Some(before));
    !out.pass
}

/// False if it was an edit that the host refused: a large file that another
/// program has open, say, or there wasn't the memory for it.
fn apply(e: Effect) -> bool {
    let h = st().host;
    let c = h.ctx;
    let Some(e) = st().far.apply(&mut st().vim, &mut Large, e) else { return true };
    match e {
        Effect::Edit(s, e, t) => {
            let n = text().len();
            (h.replace)(c, s, e, Utf16::new(&t));
            let now = text();
            return now.len() + (e - s) == n + t.len() && now.get(s..s + t.len()) == Some(&t[..]);
        }
        Effect::Select(anchor, caret) => set_selection(anchor, caret),
        // As Ctrl+Z and Ctrl+Y: the host gives back the selection, kept highlighted (PR 83).
        Effect::Undo => (h.undo)(c),
        Effect::Redo => (h.redo)(c),
        Effect::Save => { (h.save)(c); }
        Effect::Quit(force) => (h.close)(c, force),
        Effect::SaveQuit => if (h.save)(c) { (h.close)(c, false) },
        Effect::Scroll(s) => match s {
            Scroll::Lines(n) => (h.scroll)(c, SCROLL_LINES, n),
            Scroll::Center => (h.scroll)(c, SCROLL_CENTER, 0),
            Scroll::Top => (h.scroll)(c, SCROLL_TOP, 0),
            Scroll::Bottom => (h.scroll)(c, SCROLL_BOTTOM, 0),
        },
        Effect::Replay(keys) => {
            st().vim.replaying = true;
            for k in keys {
                if !key(k) { call_edit(WM_CHAR, k as usize, 0); }
            }
            st().vim.replaying = false;
        }
        Effect::Wrap(on) => (h.set_wrap)(c, on),
        Effect::Numbers(nu, rnu) => {
            let flags = if nu { NUMBERS_ON } else { 0 } | if rnu { NUMBERS_RELATIVE } else { 0 };
            let shown = unsafe { SendMessageW((h.edit_window)(c), RegisterWindowMessageA(LINE_NUMBERS_MSG.as_ptr()), flags, 0) };
            if shown == 0 && flags != 0 { st().vim.msg = "Line numbers need plugins\\lines.dll".into(); }
        }
        Effect::Clip(t) => set_clipboard(&t),
        // `Far` did these.
        Effect::Line(_) | Effect::Find(_) | Effect::Show | Effect::Swap | Effect::Substitute { .. } => {}
    }
    true
}

/// Show the mode or command line, and switch caret shape if the mode changed.
fn refresh(before: Option<Mode>) {
    let s = st();
    let status = (s.vim.status(), s.vim.cmdline.is_some());
    // Most keys change neither (typing in Insert mode): skip the host call.
    if status != s.shown {
        let text: Vec<u16> = status.0.encode_utf16().collect();
        (s.host.set_status)(s.host.ctx, Utf16::new(&text), if status.1 { STATUS_PROMPT } else { 0 });
        s.shown = status;
    }
    if before != Some(s.vim.mode) {
        let shape = match s.vim.mode { Mode::Normal => CARET_BLOCK, Mode::Replace => CARET_UNDERLINE, _ => CARET_BAR };
        (s.host.set_caret)(s.host.ctx, shape);
    }
}
