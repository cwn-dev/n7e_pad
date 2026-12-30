//! Plugin DLLs: loading, message dispatch, and the host side of the plugin
//! API (`n7e_plugin_api`, in `plugin_api/`).
//!
//! At startup every `plugins\*.dll` next to the exe is loaded by full path, in
//! file-name order. A DLL without the `n7e_plugin_init` export, or one that
//! refuses the host or reports a different API version, is unloaded again and
//! listed in Help > About as "not loaded"; no error is shown.
//!
//! Plugins see edit-control messages from outside the control (`edit_depth ==
//! 0`) and are never re-entered: while one of their callbacks runs, messages
//! go straight to the control.

use super::*;
use core::ffi::c_void;
use n7e_plugin_api::*;

/// A DLL found in the plugins folder; `name` is None if it didn't load.
pub struct PluginFile {
    pub file: String,
    pub name: Option<String>,
}

static HOST: HostApi = HostApi {
    size: core::mem::size_of::<HostApi>() as u32,
    version: API_VERSION,
    ctx: null_mut(),
    text: h_text,
    caret: h_caret,
    selection: h_selection,
    line_ending: h_line_ending,
    visible_lines: h_visible_lines,
    replace: h_replace,
    set_selection: h_set_selection,
    undo: h_undo,
    save: h_save,
    close: h_close,
    scroll: h_scroll,
    set_wrap: h_set_wrap,
    set_status: h_set_status,
    set_caret: h_set_caret,
    call_edit: h_call_edit,
    edit_window: h_edit_window,
    redo: h_redo,
    undo_group: h_undo_group,
    doc_count: h_doc_count,
    doc_current: h_doc_current,
    doc_path: h_doc_path,
    doc_modified: h_doc_modified,
    switch_doc: h_switch_doc,
    add_menu: h_add_menu,
    doc_text: h_doc_text,
    doc_encoding: h_doc_encoding,
    doc_stamp: h_doc_stamp,
    doc_selection_top: h_doc_selection_top,
    open_doc: h_open_doc,
    tabs_to_spaces: h_tabs_to_spaces,
    first_line: h_first_line,
    load_line: h_load_line,
    places: h_places,
    reach: h_reach,
    place_at: h_place_at,
    index_at: h_index_at,
    select_places: h_select_places,
    line_at: h_line_at,
    line_place: h_line_place,
    searching: h_searching,
    replace_all: h_replace_all,
    list_doc: h_list_doc,
};

/// The first command id of plugin menus; the k-th menu added gets 256 from
/// `PLUGIN_IDS + 256 * k`.
const PLUGIN_IDS: u32 = 0x8000;
const MAX_MENUS: usize = 64;

/// `<exe dir>\plugins\`.
fn dir() -> Option<Vec<u16>> {
    let mut buf = [0u16; 32768];
    let n = unsafe { GetModuleFileNameW(0, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let slash = buf[..n].iter().rposition(|&c| c == b'\\' as u16)?;
    let mut dir = buf[..=slash].to_vec();
    dir.extend("plugins\\".encode_utf16());
    Some(dir)
}

/// Is `file` in the plugins folder? Doesn't load it.
pub fn present(file: &str) -> bool {
    let Some(mut p) = dir() else { return false };
    p.extend(file.encode_utf16().chain(Some(0)));
    let attr = unsafe { GetFileAttributesW(p.as_ptr()) };
    attr != INVALID_FILE_ATTRIBUTES && attr & FILE_ATTRIBUTE_DIRECTORY == 0
}

/// Did `file`, a name in the plugins folder (ASCII case ignored), load?
pub fn loaded(file: &str) -> bool {
    app().plugin_files.iter().any(|f| f.name.is_some() && f.file.eq_ignore_ascii_case(file))
}

/// Load `<exe dir>\plugins\*.dll`. With no plugins folder this costs one
/// failed directory lookup.
pub fn load() {
    let Some(dir) = dir() else { return };
    let mut pattern = dir.clone();
    pattern.extend("*.dll".encode_utf16());
    pattern.push(0);

    let mut names: Vec<Vec<u16>> = Vec::new();
    unsafe {
        let mut fd: WIN32_FIND_DATAW = core::mem::zeroed();
        let h = FindFirstFileW(pattern.as_ptr(), &mut fd);
        if h == INVALID_HANDLE_VALUE { return; }
        loop {
            // "*.dll" also matches "x.dllfoo" through 8.3 names; keep real .dll files only.
            let name = logic::until_nul(&fd.cFileName);
            let is_dll = name.len() > 4 && lower(&name[name.len() - 4..]).eq(".dll".encode_utf16());
            if fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 && is_dll { names.push(name.to_vec()); }
            if FindNextFileW(h, &mut fd) == 0 { break; }
        }
        FindClose(h);
    }
    // Load order is file-name order (ASCII case ignored), whatever the file system returns.
    names.sort_by(|a, b| lower(a).cmp(lower(b)));

    // A file that isn't a valid DLL must fail quietly, not with a system error box.
    let mut old_mode = 0;
    unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX, &mut old_mode) };
    for name in names {
        let mut path = dir.clone();
        path.extend_from_slice(&name);
        path.push(0);
        let loaded = unsafe { load_one(&path) };
        app().plugin_files.push(PluginFile { file: String::from_utf16_lossy(&name), name: loaded });
    }
    unsafe { SetThreadErrorMode(old_mode, null_mut()) };
}

/// ASCII-lowercased UTF-16, without pulling in Unicode case tables.
fn lower(s: &[u16]) -> impl Iterator<Item = u16> + '_ {
    s.iter().map(|&c| if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c })
}

/// Load one DLL by full path and initialise it. Returns its name if it loaded.
unsafe fn load_one(path: &[u16]) -> Option<String> {
    // Full path plus these flags: the DLL's own dependencies come from its
    // folder or System32, never from the working directory or PATH.
    let m = LoadLibraryExW(path.as_ptr(), 0, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    if m == 0 { return None; }
    let f = GetProcAddress(m, INIT_SYMBOL.as_ptr());
    let api = if f == 0 { None } else {
        let init: InitFn = core::mem::transmute(f);
        let p = guarded(|| init(&HOST, API_VERSION));
        // Check size and version before reading anything else. Fields added
        // later are read only if `size` covers them (`on_command`, `on_menu`).
        (!p.is_null() && (*p).version == API_VERSION && (*p).size as usize >= core::mem::offset_of!(PluginApi, on_command))
            .then(|| &*p)
    };
    match api {
        Some(api) => {
            let name = String::from_utf8_lossy(api.name.as_slice()).into_owned();
            app().plugins.push(api);
            Some(name)
        }
        None => { FreeLibrary(m); None }
    }
}

/// Run a plugin callback: no re-entry while it runs, and no text left locked after.
fn guarded<R>(f: impl FnOnce() -> R) -> R {
    app().in_plugin = true;
    // Only a change made in this callback takes its set_selection.
    app().sel_follows = false;
    let r = f();
    app().in_plugin = false;
    app().sel_follows = false;
    unlock_text();
    large::called();
    let said = app().note_later.take();
    if core::mem::take(&mut app().loaded_in_plugin) { document_loaded(); }
    large::follow();
    if let Some(s) = said { note(&s); }
    r
}

/// Call `f` for each plugin in load order until one returns Some, unless a
/// plugin callback is already running (then nobody is called: no re-entry).
fn each<R>(mut f: impl FnMut(&'static PluginApi) -> Option<R>) -> Option<R> {
    if app().in_plugin { return None; }
    for i in 0..app().plugins.len() {
        let p = app().plugins[i];
        app().calling = i;
        if let Some(r) = guarded(|| f(p)) { return Some(r); }
    }
    None
}

/// A menu command that isn't the host's: an item of a plugin's menu.
pub fn command(id: u16) {
    let Some(k) = (id as u32).checked_sub(PLUGIN_IDS).map(|d| d as usize / 256) else { return };
    let Some(&(_, owner)) = app().plugin_menus.get(k) else { return };
    let rel = (id as u32 - PLUGIN_IDS) % 256;
    one(owner, |p| if has(p, core::mem::offset_of!(PluginApi, on_command)) { if let Some(f) = p.on_command { f(rel) } });
}

/// WM_INITMENUPOPUP: if the menu is a plugin's, let the plugin fill it in.
pub fn menu_opening(m: HMENU) {
    let Some(&(_, owner)) = app().plugin_menus.iter().find(|x| x.0 == m) else { return };
    one(owner, |p| if has(p, core::mem::offset_of!(PluginApi, on_menu)) { if let Some(f) = p.on_menu { f(m as *mut c_void) } });
}

/// Call plugin `i` alone, unless a callback is running (then None).
fn one<R>(i: usize, f: impl FnOnce(&'static PluginApi) -> R) -> Option<R> {
    if app().in_plugin { return None; }
    let p = *app().plugins.get(i)?;
    app().calling = i;
    Some(guarded(|| f(p)))
}

/// `p`'s `PluginApi` is big enough to hold the field at `offset`.
fn has(p: &PluginApi, offset: usize) -> bool { p.size as usize >= offset + core::mem::size_of::<usize>() }

/// Offer an edit-control message to each plugin in turn. Some(result) if one
/// handled it.
pub fn dispatch(m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    each(|p| { let mut r = 0; (p.on_message)(m, w, l, &mut r).then_some(r) })
}

pub fn document_loaded() {
    // Loaded during a callback (a plugin's save reloading the file instead):
    // `guarded` tells them once it returns.
    if app().in_plugin { app().loaded_in_plugin = true; return; }
    each(|p| { (p.on_document_loaded)(); None::<()> });
}

/// The user is closing the window, or the Windows session is ending: true if
/// a plugin has kept every unsaved change (in a session file) and so spares
/// the save questions. Nobody is asked during a callback: then the host asks.
pub fn closing() -> bool {
    each(|p| (has(p, core::mem::offset_of!(PluginApi, on_closing)) && p.on_closing.is_some_and(|f| f())).then_some(()))
        .is_some()
}

/// The plugin offering a search mode for Find and Replace (`PluginApi::find`):
/// its index and its check box's label. The first in load order.
pub fn find_mode() -> Option<(usize, &'static [u8])> {
    app().plugins.iter().enumerate().find_map(|(i, p)| {
        // Fields past `size` aren't the plugin's: check before reading them.
        if !has(p, core::mem::offset_of!(PluginApi, find)) || p.find.is_none() { return None; }
        let label = unsafe { p.find_label.as_slice() };
        (!label.is_empty()).then_some((i, label))
    })
}

/// What a search mode found.
pub enum Found {
    No,
    /// The match `start..end`, and its replacement if one was asked for.
    At(usize, usize, Vec<u16>),
    /// With `FIND_PARTIAL`: none before this place, and there it takes more text to say.
    More(usize),
    /// The pattern is wrong: the plugin's message.
    Bad(String),
}

/// Ask plugin `i`'s search mode for one match in `text` (see `FindQuery`):
/// No if it can't be asked now (a callback is running). A match that breaks
/// the rules (out of the text, on the wrong side of `from`, an empty one at
/// `from` with `FIND_NOT_EMPTY`) counts as none, so a faulty plugin can't make
/// Replace All slice out of range or loop for ever.
pub fn find(i: usize, text: &[u16], pattern: &[u16], replacement: &[u16], from: usize, flags: u32) -> Found {
    // Copied inside the callback: the plugin's text is valid only until its next call.
    one(i, |p| p.find.map_or(Found::No, |f| ask(f, text, pattern, replacement, from, flags))).unwrap_or(Found::No)
}

fn ask(find: FindFn, text: &[u16], pattern: &[u16], replacement: &[u16], from: usize, flags: u32) -> Found {
    let q = FindQuery {
        size: core::mem::size_of::<FindQuery>() as u32, flags, text: Utf16::new(text), pattern: Utf16::new(pattern),
        replacement: Utf16::new(replacement), from,
    };
    let mut r = FindResult { start: 0, end: 0, text: Utf16::EMPTY };
    match find(&q, &mut r) {
        FIND_FOUND => {
            let down = flags & FIND_DOWN != 0;
            let ok = r.start <= r.end && r.end <= text.len() && if down { r.start >= from } else { r.start < from }
                && !(flags & FIND_NOT_EMPTY != 0 && r.start == from && r.end == from);
            if ok { Found::At(r.start, r.end, unsafe { r.text.as_slice() }.to_vec()) } else { Found::No }
        }
        FIND_MORE if flags & FIND_PARTIAL != 0 => Found::More(r.start.max(from).min(text.len())),
        FIND_BAD_PATTERN => Found::Bad(String::from_utf16_lossy(unsafe { r.text.as_slice() })),
        _ => Found::No,
    }
}

/// Tell the plugins the editor is closing (`WM_DESTROY`, or `WM_ENDSESSION`
/// at logoff). Once only: they hear nothing more after it.
pub fn shutdown() {
    each(|p| { (p.shutdown)(); None::<()> });
    if !app().in_plugin { app().plugins.clear(); }
}

// ---------------------------------------------------------------- host services

/// `HostApi::text` locks the edit control's buffer; this releases it. Called
/// before anything that changes the text, and when a callback returns.
pub fn unlock_text() {
    let a = app();
    if a.text_lock != 0 {
        unsafe { LocalUnlock(a.text_lock) };
        a.text_lock = 0;
    }
    for h in a.doc_locks.drain(..) { unsafe { LocalUnlock(h) }; }
    a.doc_texts.clear();
}

extern "C" fn h_text(_: *mut c_void) -> Utf16 {
    if let Some(p) = large::reached() { return Utf16::new(&p.text); }
    let a = app();
    unsafe {
        if a.text_lock == 0 {
            let h = send(a.edit, EM_GETHANDLE, 0, 0);
            let p = LocalLock(h);
            if p.is_null() { return Utf16::EMPTY; }
            a.text_lock = h;
            a.text_ptr = p;
            a.text_len = GetWindowTextLengthW(a.edit).max(0) as usize;
        }
        Utf16 { ptr: a.text_ptr, len: a.text_len }
    }
}

extern "C" fn h_caret(_: *mut c_void) -> usize {
    if let Some((_, caret)) = large::reached_sel() { return caret; }
    unsafe { send(app().edit, EM_GETCARETINDEX, 0, 0) as usize }
}

extern "C" fn h_selection(_: *mut c_void, s: *mut usize, e: *mut usize) {
    let (a, b) = large::reached_sel().map_or_else(get_sel, |(a, b)| (a.min(b), a.max(b)));
    unsafe {
        if !s.is_null() { *s = a; }
        if !e.is_null() { *e = b; }
    }
}

extern "C" fn h_line_ending(_: *mut c_void) -> Utf16 { Utf16::new(eol_str()) }

extern "C" fn h_tabs_to_spaces(_: *mut c_void) -> bool { app().s.tabs_to_spaces }

/// How many lines of the file come before the text, and in all.
extern "C" fn h_first_line(_: *mut c_void, lines: *mut usize) -> usize {
    let (first, all) = match large::lines() {
        None => (Some(0), 0),
        Some((n, _)) => (large::first_line(), n),
    };
    if !lines.is_null() { unsafe { *lines = all as usize }; }
    first.map_or(usize::MAX, |n| n as usize)
}

extern "C" fn h_load_line(_: *mut c_void, line: usize, extend: bool) -> usize {
    unlock_text();
    large::unreach();
    large::load_line(line as u64, extend).unwrap_or(usize::MAX)
}

extern "C" fn h_places(_: *mut c_void, out: *mut Places) -> bool {
    if out.is_null() || unsafe { (*out).size as usize } < core::mem::size_of::<Places>() { return false; }
    let Some(p) = large::places() else { return false };
    unsafe { *out = p };
    true
}

extern "C" fn h_reach(_: *mut c_void, from: u64, to: u64) -> bool {
    unlock_text();
    large::reach(from, to)
}

extern "C" fn h_place_at(_: *mut c_void, i: usize) -> u64 { large::reached().map_or_else(|| large::spot(i), |p| p.byte(i)) }

extern "C" fn h_index_at(_: *mut c_void, place: u64) -> usize { large::index_at(place) }

extern "C" fn h_select_places(_: *mut c_void, anchor: u64, caret: u64) {
    unlock_text();
    large::select_places(anchor, caret)
}

extern "C" fn h_line_at(_: *mut c_void, place: u64) -> usize { large::line_at(place).map_or(usize::MAX, |n| n as usize) }

extern "C" fn h_line_place(_: *mut c_void, line: usize) -> u64 { large::line_place(line as u64).unwrap_or(u64::MAX) }

extern "C" fn h_searching(_: *mut c_void, percent: u32) -> bool { large::go_on("Searching", percent as u64) }

extern "C" fn h_replace_all(_: *mut c_void, from: u64, to: u64, find: FindFn, last: *mut u64, refused: *mut bool) -> u64 {
    unlock_text();
    let done = large::replace_between(from, to, |t, i, f| ask(find, t, &[], &[], i, f));
    unsafe {
        if !refused.is_null() { *refused = done.is_none(); }
        let (count, at) = done.unwrap_or_default();
        if !last.is_null() { *last = at; }
        count
    }
}

extern "C" fn h_visible_lines(_: *mut c_void) -> usize {
    let a = app();
    let mut rc = RECT::default();
    unsafe { GetClientRect(a.edit, &mut rc) };
    (rc.bottom / cell_size().1.max(1)).max(1) as usize
}

extern "C" fn h_replace(_: *mut c_void, s: usize, e: usize, t: Utf16) {
    if !large::minded() && (large::reaches_out(s, e) || large::wide_sel().is_some()) { return note(large::PART); }
    // Copy first, as the new text may point into the buffer being replaced,
    // with room for replace_sel's NUL, and without aborting if memory is short.
    let src = unsafe { t.as_slice() };
    let mut v = Vec::new();
    if v.try_reserve_exact(src.len() + 1).is_err() { return out_of_memory(); }
    v.extend_from_slice(src);
    unlock_text();
    if large::reached().is_some() { return large::replace_reached(s, e, &v); }
    if !large::may_change() { return; }
    // Undo gives back the user's selection, not the range selected here.
    app().sel_before = Some(large::user_sel());
    unsafe { send(app().edit, EM_SETSEL, s, e as isize) };
    replace_sel(v);
    app().sel_before = None;
}

extern "C" fn h_set_selection(_: *mut c_void, anchor: usize, caret: usize) {
    if let Some(p) = large::reached() { return large::select_places(p.byte(anchor), p.byte(caret)); }
    // Right after the plugin's own edit: redo gives this selection back.
    if app().sel_follows { app().undo.set_sel_after(large::global((anchor, caret))); }
    set_sel(anchor, caret)
}

extern "C" fn h_undo(_: *mut c_void) {
    unlock_text();
    large::unreach();
    undo_redo(false);
}

extern "C" fn h_redo(_: *mut c_void) {
    unlock_text();
    large::unreach();
    undo_redo(true);
}

extern "C" fn h_undo_group(_: *mut c_void, open: bool) {
    let u = &mut app().undo;
    if open { u.begin_group() } else { u.end_group() }
}

extern "C" fn h_save(_: *mut c_void) -> bool {
    unlock_text();
    large::unreach();
    save(false)
}

extern "C" fn h_close(_: *mut c_void, discard: bool) {
    let a = app();
    unsafe {
        if discard { send(a.edit, EM_SETMODIFY, 0, 0); }
        PostMessageW(a.hwnd, WM_CLOSE, 0, 0);
    }
}

extern "C" fn h_scroll(_: *mut c_void, kind: u32, lines: isize) {
    let a = app();
    unsafe {
        let caret = send(a.edit, EM_GETCARETINDEX, 0, 0) as usize;
        let line = send(a.edit, EM_LINEFROMCHAR, caret, 0);
        let first = send(a.edit, EM_GETFIRSTVISIBLELINE, 0, 0);
        let page = h_visible_lines(null_mut()) as isize;
        let delta = match kind {
            SCROLL_LINES => lines,
            SCROLL_CENTER => line - first - page / 2,
            SCROLL_TOP => line - first,
            SCROLL_BOTTOM => line - first - (page - 1),
            _ => return,
        };
        send(a.edit, EM_LINESCROLL, 0, delta);
        send(a.edit, EM_SCROLLCARET, 0, 0);
    }
}

extern "C" fn h_set_wrap(_: *mut c_void, on: bool) {
    unlock_text();
    large::unreach();
    if app().s.wrap != on { toggle_wrap(); }
}

extern "C" fn h_set_status(_: *mut c_void, t: Utf16, flags: u32) {
    let text = String::from_utf16_lossy(unsafe { t.as_slice() });
    let prompt = flags & STATUS_PROMPT != 0;
    let a = app();
    if a.status != 0 && a.s.status_bar {
        set_part(0, &format!(" {}", text));
    } else if prompt {
        // No status bar to type into: borrow the title bar.
        let w = wide(&text);
        unsafe { SetWindowTextW(a.hwnd, w.as_ptr()) };
        a.status_title = true;
    }
    a.plugin_status = text;
    if a.status_title && !prompt { a.status_title = false; update_title(); }
}

extern "C" fn h_set_caret(_: *mut c_void, shape: u32) {
    app().caret = shape;
    apply_caret();
}

extern "C" fn h_call_edit(_: *mut c_void, m: u32, w: usize, l: isize) -> isize {
    unlock_text();
    large::unreach();
    // Through edit_subclass, which skips the plugins (one is running) but keeps
    // n7e pad's own handling: a replayed Ctrl+Backspace deletes a word.
    unsafe { send(app().edit, m, w, l) }
}

extern "C" fn h_edit_window(_: *mut c_void) -> *mut c_void { app().edit as *mut c_void }

extern "C" fn h_doc_count(_: *mut c_void) -> usize { app().docs.len() }

extern "C" fn h_doc_current(_: *mut c_void) -> usize { app().cur }

extern "C" fn h_doc_path(_: *mut c_void, i: usize) -> Utf16 {
    if i < app().docs.len() { Utf16::new(doc_path(i)) } else { Utf16::EMPTY }
}

extern "C" fn h_doc_modified(_: *mut c_void, i: usize) -> bool {
    i < app().docs.len() && unsaved(i)
}

extern "C" fn h_switch_doc(_: *mut c_void, i: usize) {
    unlock_text();
    large::unreach();
    switch_doc(i);
}

/// A non-null pointer for an empty text: null means it couldn't be read.
static NO_TEXT: [u16; 1] = [0];

extern "C" fn h_doc_text(ctx: *mut c_void, i: usize) -> Utf16 {
    if i >= app().docs.len() { return Utf16::EMPTY; }
    if let Some(l) = doc_large(i) {
        // The control holds only a section: that must never be kept as the document.
        let Some(t) = Some(l).filter(|l| l.is_held()).and_then(|l| l.doc.text()) else { return Utf16::EMPTY };
        if t.is_empty() { return Utf16 { ptr: NO_TEXT.as_ptr(), len: 0 }; }
        // Moving the Vec leaves its text where it is.
        let r = Utf16::new(&t);
        app().doc_texts.push(t);
        return r;
    }
    if let Some(l) = doc_later(i) {
        return match l.text.as_deref() {
            Some([t @ .., _]) if !t.is_empty() => Utf16::new(t),
            Some(_) => Utf16 { ptr: NO_TEXT.as_ptr(), len: 0 },
            None => Utf16::EMPTY,
        };
    }
    let e = doc_edit(i);
    let len = unsafe { GetWindowTextLengthW(e) }.max(0) as usize;
    if len == 0 { return Utf16 { ptr: NO_TEXT.as_ptr(), len: 0 }; }
    if i == app().cur { return h_text(ctx); }
    let h = unsafe { send(e, EM_GETHANDLE, 0, 0) };
    let p = unsafe { LocalLock(h) };
    if p.is_null() { return Utf16::EMPTY; }
    app().doc_locks.push(h);
    Utf16 { ptr: p, len }
}

/// Document `i`'s encoding and stamp, wherever it is kept.
fn doc_state(i: usize) -> (Encoding, Option<text::Stamp>) {
    let a = app();
    if i == a.cur { (a.encoding, a.disk) } else { (a.docs[i].encoding, a.docs[i].disk) }
}

extern "C" fn h_doc_encoding(_: *mut c_void, i: usize) -> u32 {
    if let Some(l) = doc_later(i) { return l.enc.map_or(ENCODING_DETECT, filedlg::picker_id); }
    if i < app().docs.len() && !doc_large(i).is_some_and(|l| l.unsure()) { filedlg::picker_id(doc_state(i).0) } else { ENCODING_DETECT }
}

extern "C" fn h_doc_stamp(_: *mut c_void, i: usize, out: *mut Stamp) -> bool {
    if i >= app().docs.len() || out.is_null() { return false; }
    let Some((time, size)) = doc_state(i).1 else { return false };
    unsafe { *out = Stamp { time, size } };
    true
}

extern "C" fn h_doc_selection_top(_: *mut c_void, i: usize, anchor: *mut usize, caret: *mut usize, top: *mut usize) {
    if i >= app().docs.len() { return; }
    let (an, ca, t) = match (doc_later(i), large::place(i)) {
        (Some(l), _) => (l.sel.0, l.sel.1, l.top),
        // In a text held in memory, in code units: the session may be restored without Word Wrap.
        (None, Some((an, ca, t))) => {
            let by = if doc_large(i).is_some_and(|l| l.is_held()) { 2 } else { 1 };
            (an as usize / by, ca as usize / by, t as usize / by)
        }
        (None, None) => selection_top(doc_edit(i)),
    };
    unsafe {
        if !anchor.is_null() { *anchor = an; }
        if !caret.is_null() { *caret = ca; }
        if !top.is_null() { *top = t; }
    }
}

/// The host's own copy of `d`: its path, stamp and the rest. None if it isn't a
/// whole `OpenDoc`, or memory runs out. Made before anything changes: the text
/// may be another document's borrowed buffer.
fn copied(d: *const OpenDoc) -> Option<(Vec<u16>, Option<text::Stamp>, Later)> {
    if d.is_null() || unsafe { (*d).size as usize } < core::mem::size_of::<OpenDoc>() { return None; }
    let d = unsafe { &*d };
    let path = unsafe { d.path.as_slice() }.to_vec();
    let src = unsafe { d.text.as_slice() };
    let text = if src.is_empty() && !d.modified && !path.is_empty() { None } else {
        let mut v = Vec::new();
        v.try_reserve_exact(src.len() + 1).ok()?;
        // The edit control would stop at a NUL, as for a file (text::decode).
        v.extend(src.iter().map(|&c| if c == 0 { b' ' as u16 } else { c }));
        v.push(0);
        Some(v)
    };
    let enc = filedlg::from_picker_id(d.encoding);
    Some((path, d.has_stamp.then_some((d.stamp.time, d.stamp.size)),
          Later { text, enc, modified: d.modified, sel: (d.anchor, d.caret), top: d.top, wrap: app().s.wrap }))
}

extern "C" fn h_open_doc(_: *mut c_void, d: *const OpenDoc) -> usize {
    let Some((path, disk, l)) = copied(d) else { return usize::MAX };
    unlock_text();
    large::unreach();
    open_doc(path, disk, l).unwrap_or(usize::MAX)
}

extern "C" fn h_list_doc(_: *mut c_void, at: usize, d: *const OpenDoc) -> bool {
    copied(d).is_some_and(|(path, disk, l)| list_doc(at, path, disk, l))
}

extern "C" fn h_add_menu(_: *mut c_void, title: Utf16, first_id: *mut u32) -> *mut c_void {
    let a = app();
    if a.plugin_menus.len() >= MAX_MENUS { return null_mut(); }
    let mut t = unsafe { title.as_slice() }.to_vec();
    t.push(0);
    unsafe {
        let m = CreatePopupMenu();
        if m == 0 { return null_mut(); }
        // Before Help, the last menu.
        let help = (GetMenuItemCount(a.menu) - 1).max(0) as u32;
        InsertMenuW(a.menu, help, MF_BYPOSITION | MF_POPUP, m as usize, t.as_ptr());
        DrawMenuBar(a.hwnd);
        if !first_id.is_null() { *first_id = PLUGIN_IDS + 256 * a.plugin_menus.len() as u32; }
        a.plugin_menus.push((m, a.calling));
        m as *mut c_void
    }
}
