//! The Files menu for n7e pad: `plugins\files.dll`.
//!
//! The host keeps the open documents (File > Open adds one, File > Close
//! closes one); this plugin lists them in a menu of its own, which it fills
//! in each time it opens, and shows the one chosen. Its first item is the
//! host's own Ctrl+Tab command, which goes back to the last document shown.
//!
//! **Sessions.** The menu's Sessions submenu saves this window's documents
//! as a named session, unsaved text and Untitled documents included, in
//! `~\.n7e_pad\<name>.n7es` (`~` is `%HOME%`, else `%USERPROFILE%`, as for
//! Vim keys' vimrc), and opens one saved earlier in place of the window's
//! documents. Once a window has a session, closing it saves the session and
//! asks nothing (`on_closing`), and so does logging off; Close Session saves
//! it and empties the window. A named mutex keeps a session to one window.
//!
//! The rule that keeps unsaved text safe: the window's documents are closed
//! without asking only after the session file holding their text has been
//! written in full and moved into place (`save`), and a window holds a
//! session only if all of the session's unsaved text was restored into it.
//!
//! shortcut: no periodic autosave, so a crash loses what was typed since the
//! session was last saved (Save Session As, Close Session, closing the window,
//! logging off); and no session comes back by itself at startup.

mod dialog;
mod session;

use core::ffi::c_void;
use core::ptr::{null, null_mut};
use n7e_plugin_api::*;
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// HWND, HMENU, HANDLE.
type H = isize;

#[link(name = "user32")]
extern "system" {
    fn AppendMenuW(m: H, flags: u32, id: usize, s: *const u16) -> i32;
    fn DeleteMenu(m: H, pos: u32, flags: u32) -> i32;
    fn GetMenuItemCount(m: H) -> i32;
    fn CreatePopupMenu() -> H;
    fn GetParent(h: H) -> H;
    fn MessageBoxW(owner: H, text: *const u16, caption: *const u16, flags: u32) -> i32;
    fn CharLowerBuffW(s: *mut u16, n: u32) -> u32;
}
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: H, flags: u32) -> H;
    fn GetProcAddress(m: H, name: *const u8) -> usize;
    fn CreateMutexW(sa: *mut c_void, owner: i32, name: *const u16) -> H;
    fn CloseHandle(h: H) -> i32;
    fn GetLastError() -> u32;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
}
const MF_STRING: u32 = 0;
const MF_GRAYED: u32 = 1;
const MF_CHECKED: u32 = 8;
const MF_POPUP: u32 = 0x10;
const MF_BYPOSITION: u32 = 0x400;
const MF_SEPARATOR: u32 = 0x800;
const MB_OK: u32 = 0;
const MB_ICONERROR: u32 = 0x10;
const MB_ICONWARNING: u32 = 0x30;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_ACCESS_DENIED: u32 = 5;
const MOVEFILE_REPLACE_EXISTING: u32 = 1;
const MOVEFILE_WRITE_THROUGH: u32 = 8;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;

// The 256 ids the host gave the menu, relative to `first`.
/// `i` (below this) shows document `i`.
const DOC_IDS: usize = 200;
const SAVE_AS: u32 = 200;
const CLOSE_SESSION: u32 = 201;
/// `SESSION_IDS + k` opens the k-th session listed.
const SESSION_IDS: u32 = 208;
const MAX_SESSIONS: usize = 256 - SESSION_IDS as usize;

struct State {
    host: *const HostApi,
    first: u32,
    added: bool,
    /// This window's session, and the mutex that keeps it to this window.
    session: Option<(Vec<u16>, Lock)>,
    /// The sessions the Sessions menu listed when it was last filled.
    listed: Vec<Vec<u16>>,
    /// The Sessions submenu as last made (filled in when it opens).
    sessions_popup: H,
    /// Documents of this window's session whose files exist but couldn't be
    /// read when it was opened (locked, say): saved with the session again,
    /// so they aren't dropped from it.
    held: Vec<Held>,
    /// The status bar shows files.dll's report, to be cleared when it's stale.
    status_ours: bool,
    /// `on_closing` has run, and the user has done nothing since: `shutdown`
    /// needn't save the session again (nor save text the user then chose not
    /// to keep, if that save failed).
    closing_seen: bool,
}

// Everything runs on the UI thread, inside the host's callbacks.
static mut STATE: State = State {
    host: null(), first: 0, added: false, session: None, listed: Vec::new(), sessions_popup: 0, held: Vec::new(),
    status_ours: false, closing_seen: false,
};

/// A session record held back (see `State::held`): what `save` writes for it.
struct Held {
    path: Vec<u16>,
    encoding: u32,
    stamp: Option<(u64, u64)>,
    sel: (u64, u64),
    top: u64,
}
fn st() -> &'static mut State { unsafe { &mut *core::ptr::addr_of_mut!(STATE) } }

static PLUGIN: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Files menu"),
    on_message,
    on_document_loaded,
    shutdown,
    on_command: Some(on_command),
    on_menu: Some(on_menu),
    on_closing: Some(on_closing),
};

/// # Safety
/// `host` must be null or point to a `HostApi` that outlives the plugin.
#[no_mangle]
pub unsafe extern "C" fn n7e_plugin_init(host: *const HostApi, api_version: u32) -> *const PluginApi {
    if host.is_null() || api_version != API_VERSION { return null(); }
    // Needs the documents, `add_menu` and the session functions, up to `close_all`.
    let need = core::mem::offset_of!(HostApi, close_all) + core::mem::size_of::<usize>();
    if (*host).version != API_VERSION || ((*host).size as usize) < need { return null(); }
    st().host = host;
    &PLUGIN
}

fn host() -> &'static HostApi { unsafe { &*st().host } }

extern "C" fn on_message(m: u32, _: usize, _: isize, _: *mut isize) -> bool {
    // Anything that can change the text after `on_closing` (keys, clicks, the
    // context menu, the Edit menu's commands, Replace, a reload, IME input):
    // the logoff was called off, and `shutdown` should save what has changed
    // since. None of these reach the control while the window is destroyed.
    const CHANGES: [u32; 17] = [
        0x0100, 0x0102, 0x0201, // WM_KEYDOWN, WM_CHAR, WM_LBUTTONDOWN
        0x007B, 0x000C,         // WM_CONTEXTMENU, WM_SETTEXT
        0x0300, 0x0302, 0x0303, 0x0304, // WM_CUT, WM_PASTE, WM_CLEAR, WM_UNDO
        0x00C2, 0x00C7, 0x0454, // EM_REPLACESEL, EM_UNDO, EM_REDO
        0x0286, 0x010F, 0x010E, // WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION
        0x0104, 0x0106,         // WM_SYSKEYDOWN (Alt+Backspace), WM_SYSCHAR
    ];
    if CHANGES.contains(&m) { st().closing_seen = false; }
    false
}

/// The first document: host functions can't be called from `n7e_plugin_init`.
extern "C" fn on_document_loaded() {
    let s = st();
    if s.added { return; }
    s.added = true;
    let title = wide("F&iles");
    let mut first = 0;
    (host().add_menu)(host().ctx, Utf16::new(&title), &mut first);
    s.first = first;
}

extern "C" fn on_command(id: u32) {
    st().closing_seen = false;
    let h = host();
    match id {
        SAVE_AS => save_as(),
        CLOSE_SESSION => close_session(),
        i if (i as usize) < DOC_IDS => (h.switch_doc)(h.ctx, i as usize),
        i if i >= SESSION_IDS => {
            if let Some(name) = st().listed.get((i - SESSION_IDS) as usize).cloned() { open(name); }
        }
        _ => {}
    }
}

extern "C" fn on_menu(menu: *mut c_void) {
    let h = host();
    let m = menu as H;
    if m == st().sessions_popup { return fill_sessions(m); }
    let n = (h.doc_count)(h.ctx);
    let cur = (h.doc_current)(h.ctx);
    // shortcut: lists the first 200 documents (the ids set aside for them),
    // enough for a menu; a "More..." dialog if anyone opens more.
    let docs: Vec<(Vec<u16>, bool)> = (0..n.min(DOC_IDS))
        .map(|i| (unsafe { (h.doc_path)(h.ctx, i).as_slice() }.to_vec(), (h.doc_modified)(h.ctx, i)))
        .collect();
    let docs: Vec<(&[u16], bool)> = docs.iter().map(|(p, m)| (&p[..], *m)).collect();
    let first = st().first as usize;
    // Deleting the Sessions item destroys its old submenu too.
    while unsafe { GetMenuItemCount(m) > 0 && DeleteMenu(m, 0, MF_BYPOSITION) != 0 } {}
    let last = wide("&Last Document\tCtrl+Tab");
    unsafe { AppendMenuW(m, MF_STRING | if n < 2 { MF_GRAYED } else { 0 }, CMD_LAST_DOC as usize, last.as_ptr()) };
    // Empty until it opens (`fill_sessions`): opening the Files menu to
    // switch documents never waits on the sessions folder (a network HOME).
    let sessions = unsafe { CreatePopupMenu() };
    st().sessions_popup = sessions;
    if sessions != 0 { unsafe { AppendMenuW(m, MF_POPUP, sessions as usize, wide("&Sessions").as_ptr()) }; }
    unsafe { AppendMenuW(m, MF_SEPARATOR, 0, null()) };
    for (i, mut l) in labels(&docs).into_iter().enumerate() {
        l.push(0);
        let flags = MF_STRING | if i == cur { MF_CHECKED } else { 0 };
        unsafe { AppendMenuW(m, flags, first + i, l.as_ptr()) };
    }
}

/// The Sessions submenu, filled in as it opens: Save Session As, Close
/// Session, then the saved sessions, this window's checked.
fn fill_sessions(m: H) {
    let first = st().first as usize;
    let add = |flags: u32, id: usize, text: &[u16]| unsafe { AppendMenuW(m, flags, id, text.as_ptr()) };
    while unsafe { GetMenuItemCount(m) > 0 && DeleteMenu(m, 0, MF_BYPOSITION) != 0 } {}
    let s = st();
    add(MF_STRING, first + SAVE_AS as usize, &wide("Save Session &As..."));
    add(MF_STRING | if s.session.is_none() { MF_GRAYED } else { 0 }, first + CLOSE_SESSION as usize, &wide("&Close Session"));
    unsafe { AppendMenuW(m, MF_SEPARATOR, 0, null()) };
    s.listed = saved_sessions();
    if s.listed.is_empty() { add(MF_STRING | MF_GRAYED, 0, &wide("No saved sessions")); }
    let ours = s.session.as_ref().map(|(n, _)| lower_all(n));
    for (k, name) in s.listed.iter().enumerate() {
        let checked = ours.as_ref() == Some(&lower_all(name));
        add(MF_STRING | if checked { MF_CHECKED } else { 0 }, first + SESSION_IDS as usize + k, &menu_text(name, k));
    }
}

/// A session's menu item: an access key for the first nine, `&` doubled.
fn menu_text(name: &[u16], k: usize) -> Vec<u16> {
    let mut l: Vec<u16> = if k < 9 { format!("&{} ", k + 1) } else { format!("{} ", k + 1) }.encode_utf16().collect();
    for &c in name {
        if c == b'&' as u16 { l.push(c); }
        l.push(c);
    }
    l.push(0);
    l
}

// ---------------------------------------------------------------- closing

/// Closing the window, or logging off: save this window's session, and
/// spare the questions only if that worked.
extern "C" fn on_closing() -> bool {
    st().closing_seen = true;
    let Some(name) = st().session.as_ref().map(|s| s.0.clone()) else { return false };
    match save(&name) {
        Ok(()) => true,
        Err(e) => {
            message(&format!("The {} session couldn't be saved:\n{}\n\nn7e_pad will ask about each unsaved document instead.",
                             String::from_utf16_lossy(&name), e), MB_ICONERROR);
            false
        }
    }
}

/// The window is going without `on_closing` since the user's last action (a
/// logoff that asked, was called off, and then was forced): save the session.
extern "C" fn shutdown() {
    if st().closing_seen { return; }
    if let Some(name) = st().session.as_ref().map(|s| s.0.clone()) { let _ = save(&name); }
}

// ---------------------------------------------------------------- sessions

/// `~\.n7e_pad`, where sessions are kept.
fn folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))?;
    Some(PathBuf::from(home).join(".n7e_pad"))
}

fn file_of(dir: &Path, name: &[u16], ext: &str) -> PathBuf {
    let mut n = OsString::from_wide(name);
    n.push(ext);
    dir.join(n)
}

/// The saved sessions' names, sorted (ASCII case ignored); at most as many as
/// the menu has ids for.
fn saved_sessions() -> Vec<Vec<u16>> {
    let Some(dir) = folder() else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<Vec<u16>> = rd.filter_map(|e| {
        let e = e.ok()?;
        if !e.file_type().ok()?.is_file() { return None; }
        let f: Vec<u16> = e.file_name().encode_wide().collect();
        session::session_name(&f).map(<[u16]>::to_vec)
    }).collect();
    names.sort_by(|a, b| session::lower(a).cmp(session::lower(b)));
    // shortcut: the first 48 in the menu; a dialog if anyone keeps more.
    names.truncate(MAX_SESSIONS);
    names
}

/// Write this window's documents to session `name`: to `<name>.tmp`, flushed
/// to disk, then moved over `<name>.n7es`, so the session file is always
/// whole, the old one or the new one.
fn save(name: &[u16]) -> Result<(), String> {
    let h = host();
    let dir = folder().ok_or("Neither HOME nor USERPROFILE is set.")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    let n = (h.doc_count)(h.ctx);
    let cur = (h.doc_current)(h.ctx);
    let mut docs = Vec::with_capacity(n);
    for i in 0..n {
        let path = unsafe { (h.doc_path)(h.ctx, i).as_slice() };
        let modified = (h.doc_modified)(h.ctx, i);
        let text = if modified || path.is_empty() {
            let t = (h.doc_text)(h.ctx, i);
            // Not to be dropped quietly: a session without it would lose it.
            if t.ptr.is_null() { return Err("A document's text couldn't be read.".into()); }
            Some(unsafe { t.as_slice() })
        } else { None };
        // An empty Untitled holds nothing to keep.
        if path.is_empty() && text.is_some_and(|t| t.is_empty()) { continue; }
        let mut stamp = Stamp::default();
        let has_stamp = (h.doc_stamp)(h.ctx, i, &mut stamp);
        let (mut anchor, mut caret, mut top) = (0, 0, 0);
        (h.doc_selection_top)(h.ctx, i, &mut anchor, &mut caret, &mut top);
        docs.push(session::Rec {
            path, text, encoding: (h.doc_encoding)(h.ctx, i),
            stamp: has_stamp.then_some((stamp.time, stamp.size)),
            sel: (anchor as u64, caret as u64), top: top as u64,
            current: i == cur, modified,
        });
    }
    // Files that couldn't be read when the session was opened stay in it.
    for d in &st().held {
        docs.push(session::Rec {
            path: &d.path, text: None, encoding: d.encoding, stamp: d.stamp, sel: d.sel, top: d.top,
            current: false, modified: false,
        });
    }
    let file = file_of(&dir, name, ".n7es");
    let tmp = file_of(&dir, name, ".tmp");
    let written = (|| -> std::io::Result<()> {
        let mut w = std::io::BufWriter::with_capacity(1 << 16, std::fs::File::create(&tmp)?);
        session::write(&mut w, &docs)?;
        w.flush()?;
        let f = w.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        drop(f);
        let (from, to) = (z(&tmp), z(&file));
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })();
    written.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {}", file.display(), e)
    })
}

/// Files > Sessions > (a session): open it in place of this window's
/// documents. This window's own session is saved and its documents closed
/// without asking; with no session, the usual questions come first.
fn open(name: Vec<u16>) {
    let shown = String::from_utf16_lossy(&name);
    if st().session.as_ref().is_some_and(|s| lower_all(&s.0) == lower_all(&name)) { return; }
    // Read and check it all before anything changes.
    let Some(dir) = folder() else { return };
    let file = file_of(&dir, &name, ".n7es");
    let bytes = match read(&file) {
        Ok(b) => b,
        Err(e) => return message(&format!("The {shown} session couldn't be opened:\n{e}"), MB_ICONERROR),
    };
    let docs = match session::parse(&bytes) {
        Ok(d) => d,
        Err(e) => {
            let why = match e {
                session::Error::NotASession => "It isn't a session file.",
                session::Error::NewerVersion => "It was saved by a later version of n7e_pad.",
                session::Error::Damaged => "The file is damaged.",
            };
            return message(&format!("The {shown} session couldn't be opened:\n{}\n\n{why}", file.display()), MB_ICONERROR);
        }
    };
    let Some(lock) = Lock::take(&name) else {
        return message(&format!("The {shown} session is open in another n7e_pad window."), MB_ICONWARNING);
    };
    if !put_away() { return; }

    let h = host();
    let (mut current, mut kept_all, mut missing, mut held) = (None, true, Vec::new(), Vec::new());
    let mut opened: Vec<usize> = Vec::new();
    for d in &docs {
        let text = match d.text { None => Some(None), Some(t) => session::units(t).map(Some) };
        let (Some(path), Some(text)) = (session::units(d.path), text) else {
            kept_all = false;
            continue;
        };
        let o = OpenDoc {
            size: core::mem::size_of::<OpenDoc>() as u32,
            path: Utf16::new(&path),
            text: text.as_deref().map_or(Utf16::EMPTY, Utf16::new),
            encoding: d.encoding,
            has_stamp: d.stamp.is_some(),
            stamp: d.stamp.map_or(Stamp::default(), |(time, size)| Stamp { time, size }),
            modified: d.modified,
            anchor: d.sel.0.min(usize::MAX as u64) as usize,
            caret: d.sel.1.min(usize::MAX as u64) as usize,
            top: d.top.min(usize::MAX as u64) as usize,
        };
        let i = (h.open_doc)(h.ctx, &o);
        if i == usize::MAX {
            if text.is_some() {
                // Text that couldn't be shown (memory): this window can't keep the session.
                kept_all = false;
            } else if gone(&path) {
                // No unsaved text, and no file: left out, and said so.
                missing.push(path);
            } else {
                // The file is there but can't be read now (locked, say): it
                // stays in the session, and is said so.
                held.push(Held { path, encoding: d.encoding, stamp: d.stamp, sel: d.sel, top: d.top });
            }
            continue;
        }
        // Each stored text must have a document of its own, or it would be
        // lost at the next save (the host gives one; this checks it).
        if text.is_some() && opened.contains(&i) { kept_all = false; }
        opened.push(i);
        if d.current { current = Some(i); }
    }
    if let Some(i) = current { (h.switch_doc)(h.ctx, i); }
    let names = |v: &[Vec<u16>]| v.iter().map(|p| file_name(p).to_vec()).collect::<Vec<_>>();
    let unreadable = names(&held.iter().map(|d| d.path.clone()).collect::<Vec<_>>());
    if kept_all {
        st().session = Some((name, lock));
        st().held = held;
    } else {
        drop(lock);
        message(&format!("Not all of the {shown} session could be opened (not enough memory).\n\n\
                          Its file is left as it was, and this window isn't keeping it: closing the window asks about unsaved changes."),
                MB_ICONERROR);
    }
    show_report(&session::report(&names(&missing), &unreadable));
}

/// No file or folder at `path` (as opposed to one that can't be read now).
fn gone(path: &[u16]) -> bool {
    matches!(std::fs::metadata(PathBuf::from(OsString::from_wide(path))), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Put `report` in the status bar, or clear one of files.dll's own that is
/// now stale; other plugins' status text is left alone.
fn show_report(report: &[u16]) {
    let h = host();
    if !report.is_empty() || st().status_ours {
        (h.set_status)(h.ctx, Utf16::new(report), 0);
        st().status_ours = !report.is_empty();
    }
}

/// Before another session comes in: save this window's session and close its
/// documents without asking, or, with none, close them asking as usual.
/// False if the user cancelled or the session couldn't be saved.
fn put_away() -> bool {
    let h = host();
    match st().session.as_ref().map(|s| s.0.clone()) {
        Some(name) => {
            if let Err(e) = save(&name) {
                message(&format!("The {} session couldn't be saved:\n{}", String::from_utf16_lossy(&name), e), MB_ICONERROR);
                return false;
            }
            (h.close_all)(h.ctx, true);
            st().session = None;
        }
        None => if !(h.close_all)(h.ctx, false) { return false },
    }
    st().held.clear();
    show_report(&[]);
    true
}

/// Files > Sessions > Close Session: save it, then close its documents.
fn close_session() {
    if st().session.is_some() { put_away(); }
}

/// Files > Sessions > Save Session As: name a session in the sessions folder
/// and save this window's documents to it; it is then this window's session.
fn save_as() {
    let Some(dir) = folder() else { return message("Neither HOME nor USERPROFILE is set.", MB_ICONERROR) };
    if let Err(e) = std::fs::create_dir_all(&dir) { return message(&format!("{}: {}", dir.display(), e), MB_ICONERROR); }
    let current = st().session.as_ref().map(|s| s.0.clone()).unwrap_or_default();
    let name = loop {
        let Some(chosen) = save_dialog(&dir, &current) else { return };
        let stem = chosen.file_name().map(|f| f.encode_wide().collect::<Vec<u16>>()).unwrap_or_default();
        let stem = session::session_name(&stem).map(<[u16]>::to_vec).unwrap_or(stem);
        if !stem.is_empty() && chosen.parent().is_some_and(|p| same_dir(p, &dir)) { break stem; }
        message(&format!("Sessions are kept in {}.\n\nChoose a name there.", dir.display()), MB_ICONWARNING);
    };
    let ours = st().session.as_ref().is_some_and(|s| lower_all(&s.0) == lower_all(&name));
    let lock = if ours { None } else {
        match Lock::take(&name) {
            Some(l) => Some(l),
            None => return message(&format!("The {} session is open in another n7e_pad window.", String::from_utf16_lossy(&name)), MB_ICONWARNING),
        }
    };
    if let Err(e) = save(&name) {
        return message(&format!("The {} session couldn't be saved:\n{}", String::from_utf16_lossy(&name), e), MB_ICONERROR);
    }
    // A new name drops the old one's lock; the old file stays as last saved.
    if let Some(l) = lock { st().session = Some((name, l)); }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => lower_all(&a.as_os_str().encode_wide().collect::<Vec<_>>()) == lower_all(&b.as_os_str().encode_wide().collect::<Vec<_>>()),
        _ => false,
    }
}

/// The whole file, without aborting if there isn't the memory for it.
fn read(p: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let len = f.metadata()?.len();
    let mut v = Vec::new();
    v.try_reserve_exact(len as usize).map_err(|_| std::io::Error::other("not enough memory"))?;
    f.read_to_end(&mut v)?;
    Ok(v)
}

/// Keeps a session to one window: `Local\n7e_pad_session_<name, lowercased>`,
/// held while the window has the session. None if another window holds it.
struct Lock(H);

impl Lock {
    fn take(name: &[u16]) -> Option<Lock> {
        let mut n: Vec<u16> = "Local\\n7e_pad_session_".encode_utf16().chain(lower_all(name)).collect();
        n.push(0);
        let h = unsafe { CreateMutexW(null_mut(), 0, n.as_ptr()) };
        let err = unsafe { GetLastError() };
        if h != 0 && err == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(h) };
            return None;
        }
        // It exists, made by a window this one may not open (an elevated
        // n7e pad): held all the same.
        if h == 0 && err == ERROR_ACCESS_DENIED { return None; }
        // shortcut: no mutex for any other reason (a name past the
        // 260-character limit): go on unlocked.
        Some(Lock(h))
    }
}

impl Drop for Lock {
    fn drop(&mut self) { if self.0 != 0 { unsafe { CloseHandle(self.0) }; } }
}

/// Lowercased as Windows does it (`CharLowerBuffW`), for comparing names.
fn lower_all(s: &[u16]) -> Vec<u16> {
    let mut v = s.to_vec();
    if !v.is_empty() { unsafe { CharLowerBuffW(v.as_mut_ptr(), v.len() as u32) }; }
    v
}

// ---------------------------------------------------------------- Win32 helpers

/// The main window: the edit control's parent.
fn main_window() -> H { unsafe { GetParent((host().edit_window)(host().ctx) as H) } }

fn message(text: &str, icon: u32) {
    let (t, c) = (wide(text), wide("n7e_pad"));
    unsafe { MessageBoxW(main_window(), t.as_ptr(), c.as_ptr(), MB_OK | icon) };
}

#[repr(C)]
#[allow(non_snake_case)]
struct OPENFILENAMEW {
    lStructSize: u32, hwndOwner: H, hInstance: H, lpstrFilter: *const u16,
    lpstrCustomFilter: *mut u16, nMaxCustFilter: u32, nFilterIndex: u32, lpstrFile: *mut u16,
    nMaxFile: u32, lpstrFileTitle: *mut u16, nMaxFileTitle: u32, lpstrInitialDir: *const u16,
    lpstrTitle: *const u16, Flags: u32, nFileOffset: u16, nFileExtension: u16,
    lpstrDefExt: *const u16, lCustData: isize, lpfnHook: usize, lpTemplateName: *const u16,
    pvReserved: *mut c_void, dwReserved: u32, FlagsEx: u32,
}
const OFN_OVERWRITEPROMPT: u32 = 0x2;
const OFN_HIDEREADONLY: u32 = 0x4;
const OFN_NOCHANGEDIR: u32 = 0x8;
const OFN_PATHMUSTEXIST: u32 = 0x800;
const OFN_EXPLORER: u32 = 0x80000;
const OFN_ENABLESIZING: u32 = 0x800000;

/// The Save dialog, in `dir`, suggesting `name` ("Session" if empty): the
/// COM one (`dialog.rs`), which can be made to start there, else the plain
/// one. Their DLLs are loaded only now, as the host does: none is needed at
/// startup.
fn save_dialog(dir: &Path, name: &[u16]) -> Option<PathBuf> {
    let suggested: Vec<u16> = if name.is_empty() { "Session".encode_utf16().collect() } else { name.to_vec() };
    match dialog::save(main_window(), dir, &suggested, "Save Session As") {
        dialog::Outcome::Chosen(p) => return Some(p),
        dialog::Outcome::Cancelled => return None,
        dialog::Outcome::Unavailable => {}
    }
    type GetSaveFileNameW = unsafe extern "system" fn(*mut OPENFILENAMEW) -> i32;
    let f = unsafe {
        let m = LoadLibraryExW(wide("comdlg32.dll").as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if m == 0 { return None; }
        let p = GetProcAddress(m, b"GetSaveFileNameW\0".as_ptr());
        if p == 0 { return None; }
        core::mem::transmute::<usize, GetSaveFileNameW>(p)
    };
    // A full path: this dialog may still open in the last folder used, and
    // a name chosen elsewhere is then refused by `save_as`.
    let start: Vec<u16> = dir.join(OsString::from_wide(&suggested)).as_os_str().encode_wide().collect();
    let mut buf = vec![0u16; 32768];
    let n = start.len().min(32000);
    buf[..n].copy_from_slice(&start[..n]);
    let filter: Vec<u16> = "n7e_pad sessions (*.n7es)\0*.n7es\0\0".encode_utf16().collect();
    let (title, ext) = (wide("Save Session As"), wide("n7es"));
    let mut ofn: OPENFILENAMEW = unsafe { core::mem::zeroed() };
    ofn.lStructSize = core::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = main_window();
    ofn.lpstrFilter = filter.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.lpstrDefExt = ext.as_ptr();
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_EXPLORER | OFN_ENABLESIZING;
    if unsafe { f(&mut ofn) } == 0 { return None; }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(OsString::from_wide(&buf[..n])))
}

/// NUL-terminated UTF-16.
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
fn z(p: &Path) -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() }

// ---------------------------------------------------------------- labels

/// The file name: what follows the last `\` or `/`.
fn file_name(path: &[u16]) -> &[u16] {
    match path.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

fn same_name(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len() && session::lower(a).eq(session::lower(b))
}

/// Menu text for each document (path, modified): `&1 name.txt`, ` *` when
/// modified, the full path when another open file has the same name,
/// "Untitled" for a document with no file. `&` is doubled so it shows.
pub fn labels(docs: &[(&[u16], bool)]) -> Vec<Vec<u16>> {
    docs.iter().enumerate().map(|(i, &(path, modified))| {
        let n = file_name(path);
        let shared = !path.is_empty() && docs.iter().filter(|d| !d.0.is_empty() && same_name(file_name(d.0), n)).count() > 1;
        let shown: Vec<u16> = if path.is_empty() { "Untitled".encode_utf16().collect() } else if shared { path.to_vec() } else { n.to_vec() };
        let mut l: Vec<u16> = if i < 9 { format!("&{} ", i + 1) } else { format!("{} ", i + 1) }.encode_utf16().collect();
        for c in shown {
            if c == b'&' as u16 { l.push(c); }
            l.push(c);
        }
        if modified { l.extend(" *".encode_utf16()); }
        l
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
    fn run(docs: &[(&str, bool)]) -> Vec<String> {
        let paths: Vec<Vec<u16>> = docs.iter().map(|d| w(d.0)).collect();
        let docs: Vec<(&[u16], bool)> = paths.iter().zip(docs).map(|(p, d)| (&p[..], d.1)).collect();
        labels(&docs).iter().map(|l| String::from_utf16(l).unwrap()).collect()
    }

    #[test]
    fn names_numbers_and_marks() {
        assert_eq!(run(&[("C:\\a\\one.txt", false), ("", true), ("C:\\b\\two.log", true)]),
                   ["&1 one.txt", "&2 Untitled *", "&3 two.log *"]);
    }

    #[test]
    fn same_name_shows_the_path() {
        assert_eq!(run(&[("C:\\a\\x.txt", false), ("D:\\b\\X.TXT", false), ("C:\\y.txt", false), ("", false), ("", false)]),
                   ["&1 C:\\a\\x.txt", "&2 D:\\b\\X.TXT", "&3 y.txt", "&4 Untitled", "&5 Untitled"]);
    }

    #[test]
    fn ampersands_are_doubled() {
        assert_eq!(run(&[("C:\\R&D\\a&b.txt", false)]), ["&1 a&&b.txt"]);
        assert_eq!(run(&[("C:\\R&D\\a.txt", false), ("C:\\x\\a.txt", false)]), ["&1 C:\\R&&D\\a.txt", "&2 C:\\x\\a.txt"]);
    }

    #[test]
    fn tenth_and_later_have_no_access_key() {
        let docs: Vec<(String, bool)> = (0..11).map(|i| (format!("C:\\{}.txt", i), false)).collect();
        let docs: Vec<(&str, bool)> = docs.iter().map(|(p, m)| (p.as_str(), *m)).collect();
        let l = run(&docs);
        assert_eq!(l[8], "&9 8.txt");
        assert_eq!(l[9], "10 9.txt");
        assert_eq!(l[10], "11 10.txt");
    }

    #[test]
    fn forward_slashes_and_bare_names() {
        assert_eq!(run(&[("C:/a/b.txt", false), ("c.txt", false)]), ["&1 b.txt", "&2 c.txt"]);
    }

    #[test]
    fn session_menu_text() {
        let t = |s: &str, k| String::from_utf16(&menu_text(&w(s), k)).unwrap();
        assert_eq!(t("work", 0), "&1 work\0");
        assert_eq!(t("R&D", 9), "10 R&&D\0");
    }
}
