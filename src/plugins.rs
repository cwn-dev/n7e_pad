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
    close_all: h_close_all,
};

/// The first command id of plugin menus; the k-th menu added gets 256 from
/// `PLUGIN_IDS + 256 * k`.
const PLUGIN_IDS: u32 = 0x8000;
const MAX_MENUS: usize = 64;

/// Load `<exe dir>\plugins\*.dll`. With no plugins folder this costs one
/// failed directory lookup.
pub fn load() {
    let mut buf = [0u16; 32768];
    let n = unsafe { GetModuleFileNameW(0, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let Some(slash) = buf[..n].iter().rposition(|&c| c == b'\\' as u16) else { return };
    let mut dir = buf[..=slash].to_vec();
    dir.extend("plugins\\".encode_utf16());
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
    let r = f();
    app().in_plugin = false;
    unlock_text();
    if core::mem::take(&mut app().loaded_in_plugin) { document_loaded(); }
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

/// WM_INITMENUPOPUP: if the menu is a plugin's, or a submenu in one, let the
/// plugin fill it in.
pub fn menu_opening(m: HMENU) {
    let within = |p: HMENU| (0..unsafe { GetMenuItemCount(p) }.max(0)).any(|i| unsafe { GetSubMenu(p, i) } == m);
    let Some(&(_, owner)) = app().plugin_menus.iter().find(|x| x.0 == m || within(x.0)) else { return };
    one(owner, |p| if has(p, core::mem::offset_of!(PluginApi, on_menu)) { if let Some(f) = p.on_menu { f(m as *mut c_void) } });
}

/// Call plugin `i` alone, unless a callback is running.
fn one(i: usize, f: impl FnOnce(&'static PluginApi)) {
    if app().in_plugin { return; }
    let Some(&p) = app().plugins.get(i) else { return };
    app().calling = i;
    guarded(|| f(p));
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
}

extern "C" fn h_text(_: *mut c_void) -> Utf16 {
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

extern "C" fn h_caret(_: *mut c_void) -> usize { unsafe { send(app().edit, EM_GETCARETINDEX, 0, 0) as usize } }

extern "C" fn h_selection(_: *mut c_void, s: *mut usize, e: *mut usize) {
    let (a, b) = get_sel();
    unsafe {
        if !s.is_null() { *s = a; }
        if !e.is_null() { *e = b; }
    }
}

extern "C" fn h_line_ending(_: *mut c_void) -> Utf16 { Utf16::new(eol_str()) }

extern "C" fn h_visible_lines(_: *mut c_void) -> usize {
    let a = app();
    let mut rc = RECT::default();
    unsafe { GetClientRect(a.edit, &mut rc) };
    (rc.bottom / cell_size().1.max(1)).max(1) as usize
}

extern "C" fn h_replace(_: *mut c_void, s: usize, e: usize, t: Utf16) {
    // Copy first, as the new text may point into the buffer being replaced,
    // with room for replace_sel's NUL, and without aborting if memory is short.
    let src = unsafe { t.as_slice() };
    let mut v = Vec::new();
    if v.try_reserve_exact(src.len() + 1).is_err() { return out_of_memory(); }
    v.extend_from_slice(src);
    unlock_text();
    unsafe { send(app().edit, EM_SETSEL, s, e as isize) };
    replace_sel(v);
}

extern "C" fn h_set_selection(_: *mut c_void, anchor: usize, caret: usize) { set_sel(anchor, caret) }

extern "C" fn h_undo(_: *mut c_void) {
    unlock_text();
    undo_redo(false);
}

extern "C" fn h_redo(_: *mut c_void) {
    unlock_text();
    undo_redo(true);
}

extern "C" fn h_undo_group(_: *mut c_void, open: bool) {
    let u = &mut app().undo;
    if open { u.begin_group() } else { u.end_group() }
}

extern "C" fn h_save(_: *mut c_void) -> bool {
    unlock_text();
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
    app().caret_block = shape == CARET_BLOCK;
    apply_caret();
}

extern "C" fn h_call_edit(_: *mut c_void, m: u32, w: usize, l: isize) -> isize {
    unlock_text();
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
    i < app().docs.len() && unsafe { send(doc_edit(i), EM_GETMODIFY, 0, 0) } != 0
}

extern "C" fn h_switch_doc(_: *mut c_void, i: usize) {
    unlock_text();
    switch_doc(i);
}

/// A non-null pointer for an empty text: null means it couldn't be read.
static NO_TEXT: [u16; 1] = [0];

extern "C" fn h_doc_text(ctx: *mut c_void, i: usize) -> Utf16 {
    if i >= app().docs.len() { return Utf16::EMPTY; }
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
    if i < app().docs.len() { filedlg::picker_id(doc_state(i).0) } else { ENCODING_DETECT }
}

extern "C" fn h_doc_stamp(_: *mut c_void, i: usize, out: *mut Stamp) -> bool {
    if i >= app().docs.len() || out.is_null() { return false; }
    let Some((time, size)) = doc_state(i).1 else { return false };
    unsafe { *out = Stamp { time, size } };
    true
}

extern "C" fn h_doc_selection_top(_: *mut c_void, i: usize, anchor: *mut usize, caret: *mut usize, top: *mut usize) {
    if i >= app().docs.len() { return; }
    let h = doc_edit(i);
    let (mut a, mut b) = (0u32, 0u32);
    unsafe { send(h, EM_GETSEL, &mut a as *mut u32 as usize, &mut b as *mut u32 as isize) };
    let at = unsafe { send(h, EM_GETCARETINDEX, 0, 0) } as usize;
    let t = unsafe { send(h, EM_GETFIRSTVISIBLELINE, 0, 0) }.max(0) as usize;
    // The caret is at one end; the anchor is the other.
    let (s, e) = (a as usize, b as usize);
    let (an, ca) = if at == s && s != e { (e, s) } else { (s, e) };
    unsafe {
        if !anchor.is_null() { *anchor = an; }
        if !caret.is_null() { *caret = ca; }
        if !top.is_null() { *top = t; }
    }
}

extern "C" fn h_open_doc(_: *mut c_void, d: *const OpenDoc) -> usize {
    if d.is_null() || unsafe { (*d).size as usize } < core::mem::size_of::<OpenDoc>() { return usize::MAX; }
    let d = unsafe { &*d };
    // Copied before anything changes: the text may be another document's
    // borrowed buffer, and running out of memory must change nothing.
    let path = unsafe { d.path.as_slice() }.to_vec();
    let src = unsafe { d.text.as_slice() };
    let text = if src.is_empty() && !d.modified && !path.is_empty() { None } else {
        let mut v = Vec::new();
        if v.try_reserve_exact(src.len() + 1).is_err() { return usize::MAX; }
        // The edit control would stop at a NUL, as for a file (text::decode).
        v.extend(src.iter().map(|&c| if c == 0 { b' ' as u16 } else { c }));
        v.push(0);
        Some(v)
    };
    unlock_text();
    let disk = d.has_stamp.then_some((d.stamp.time, d.stamp.size));
    open_doc(path, text, filedlg::from_picker_id(d.encoding), disk, d.modified, (d.anchor, d.caret), d.top)
        .unwrap_or(usize::MAX)
}

extern "C" fn h_close_all(_: *mut c_void, discard: bool) -> bool {
    unlock_text();
    close_all(discard)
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
