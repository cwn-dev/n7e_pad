//! Vim keys for n7e pad: `plugins\vim.dll`.
//!
//! `engine.rs` is the editor-independent Vim state machine. This file adapts
//! it to the host API: it turns edit-control messages into keys, feeds them to
//! the engine and carries out the `Effect`s it returns.

mod engine;

use core::cell::UnsafeCell;
use core::ffi::c_void;
use engine::{Ctx, Effect, Mode, Scroll, Vim};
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
    *STATE.0.get() = Some(State { host, vim, shown: (String::new(), false), vimrc });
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
            let typing = v.mode == Mode::Insert && v.cmdline.is_none();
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
        WM_LBUTTONDOWN => {
            v.mouse_click();
            let r = call_edit(m, w, l);
            refresh(None);
            Some(r)
        }
        WM_LBUTTONUP => {
            let r = call_edit(m, w, l);
            let (s, e) = selection();
            if s != e {
                let c = caret();
                let v = &mut st().vim;
                let before = v.mode;
                v.mouse_select(if c == s { e } else { s }, c);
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
        st().vim.feed(k, &Ctx { t: &[], caret: 0, nl: &[], page: 1, clip: &clipboard })
    } else {
        st().vim.expandtab = (h.tabs_to_spaces)(h.ctx);
        let nl = unsafe { (h.line_ending)(h.ctx).as_slice() };
        let ctx = Ctx { t: text(), caret: caret(), nl, page: (h.visible_lines)(h.ctx).max(1), clip: &clipboard };
        st().vim.feed(k, &ctx)
    };
    // One command, one undo step; an insert keeps its group open until Esc.
    let group = outer && before != Mode::Insert && !out.effects.is_empty();
    if group { (h.undo_group)(h.ctx, true); }
    for e in out.effects { apply(e); }
    if outer && st().vim.mode != Mode::Insert && (group || before == Mode::Insert) { (h.undo_group)(h.ctx, false); }
    refresh(Some(before));
    !out.pass
}

fn apply(e: Effect) {
    let h = st().host;
    let c = h.ctx;
    match e {
        Effect::Edit(s, e, t) => (h.replace)(c, s, e, Utf16::new(&t)),
        Effect::Select(anchor, caret) => set_selection(anchor, caret),
        Effect::Undo | Effect::Redo => {
            if matches!(e, Effect::Undo) { (h.undo)(c) } else { (h.redo)(c) }
            // The caret goes where the change was: collapse what the host selects.
            let (s, _) = selection();
            let p = engine::clamp(text(), s);
            set_selection(p, p);
        }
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
    }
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
        (s.host.set_caret)(s.host.ctx, if s.vim.mode == Mode::Normal { CARET_BLOCK } else { CARET_BAR });
    }
}
