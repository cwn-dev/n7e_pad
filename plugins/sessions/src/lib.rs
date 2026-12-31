//! The Sessions menu and the session for n7e pad: `plugins\sessions.dll`.
//!
//! The host keeps the open documents (File > Open adds one, File > Close
//! closes one); this plugin lists them in a menu of its own, which it fills
//! in each time it opens, and shows the one chosen.
//!
//! **The session.** There is one: the documents of the last window closed,
//! unsaved text and Untitled documents included, kept in
//! `~\.n7e_pad\session.n7es` (`~` is `%HOME%`, else `%USERPROFILE%`, as for
//! Vim keys' vimrc). When n7e pad starts, its first window takes the session,
//! opens the document that was shown and lists the others, which the host
//! loads when they are first shown (`restore`); closing that window, or logging
//! off, saves them and asks nothing (`on_closing`). `session.lock`, held open
//! with no sharing, keeps the session to one window: windows opened while it is
//! open (File > New Window, a second start, another sign-in or PC sharing the
//! folder) are plain ones, which ask about unsaved changes as usual.
//!
//! The rule that keeps unsaved text safe: the window's documents are closed
//! without asking only after the session file holding their text has been
//! written in full and moved into place (`save`), and a window saves the
//! session only if it took over all of its unsaved text; otherwise the file is
//! left as it was. The host gives a document never shown back as it got it.
//!
//! shortcut: no periodic autosave, so a crash loses what was typed since the
//! session was last saved (closing the window, logging off). Planned for when
//! big files are handled faster (docs/large-files-plan.md).

mod session;

use core::ffi::c_void;
use core::ptr::null;
use n7e_plugin_api::*;
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// HWND, HMENU, HANDLE.
type H = isize;

#[link(name = "user32")]
extern "system" {
    fn AppendMenuW(m: H, flags: u32, id: usize, s: *const u16) -> i32;
    fn CallNextHookEx(hook: H, code: i32, w: usize, l: isize) -> isize;
    fn DeleteMenu(m: H, pos: u32, flags: u32) -> i32;
    fn EndMenu() -> i32;
    fn GetMenuItemCount(m: H) -> i32;
    fn GetParent(h: H) -> H;
    fn MenuItemFromPoint(w: H, m: H, pt: Point) -> i32;
    fn MessageBoxW(owner: H, text: *const u16, caption: *const u16, flags: u32) -> i32;
    fn PostMessageW(w: H, m: u32, wp: usize, lp: isize) -> i32;
    fn SetWindowsHookExW(id: i32, f: unsafe extern "system" fn(i32, usize, isize) -> isize, hmod: H, thread: u32) -> H;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Point { x: i32, y: i32 }
/// The start of a `MSG`, as far as `pt`.
#[repr(C)]
struct Msg { hwnd: H, message: u32, wparam: usize, lparam: isize, time: u32, pt: Point }
const WH_MSGFILTER: i32 = -1;
const MSGF_MENU: i32 = 2;
const WM_COMMAND: u32 = 0x0111;
const WM_MBUTTONUP: u32 = 0x0208;
const MF_STRING: u32 = 0;
const MF_CHECKED: u32 = 8;
const MF_BYPOSITION: u32 = 0x400;
const MB_OK: u32 = 0;
const MB_ICONERROR: u32 = 0x10;
const ERROR_SHARING_VIOLATION: i32 = 32;
const MOVEFILE_REPLACE_EXISTING: u32 = 1;
const MOVEFILE_WRITE_THROUGH: u32 = 8;

/// The menu's ids, relative to the first the host gave it: `i` shows document `i`.
const DOC_IDS: usize = 256;

struct State {
    host: *const HostApi,
    first: u32,
    added: bool,
    /// `session.lock`, open with no sharing from startup if no other window
    /// had it: closed by Windows when the process ends, however it ends.
    lock: Option<std::fs::File>,
    /// This window saves the session: it has the lock and restored all of
    /// the session's unsaved text.
    owner: bool,
    /// The status bar shows sessions.dll's report, to be cleared when it's stale.
    status_ours: bool,
    /// `on_closing` has run, and the user has done nothing since: `shutdown`
    /// needn't save the session again (nor save text the user then chose not
    /// to keep, if that save failed).
    closing_seen: bool,
    /// The Sessions menu and the main window, for `menu_filter`, set up the
    /// first time the menu opens.
    menu: H,
    main: H,
    hook: H,
    /// The document a middle click is closing: shown first, by its menu item's command.
    closing: Option<u32>,
}

// Everything runs on the UI thread, inside the host's callbacks or `menu_filter`.
static mut STATE: State = State {
    host: null(), first: 0, added: false, lock: None, owner: false,
    status_ours: false, closing_seen: false, menu: 0, main: 0, hook: 0, closing: None,
};
fn st() -> &'static mut State { unsafe { &mut *core::ptr::addr_of_mut!(STATE) } }

static PLUGIN: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Sessions"),
    on_message,
    on_document_loaded,
    shutdown,
    on_command: Some(on_command),
    on_menu: Some(on_menu),
    on_closing: Some(on_closing),
    find_label: Utf8::EMPTY,
    find: None,
};

/// # Safety
/// `host` must be null or point to a `HostApi` that outlives the plugin.
#[no_mangle]
pub unsafe extern "C" fn n7e_plugin_init(host: *const HostApi, api_version: u32) -> *const PluginApi {
    if host.is_null() || api_version != API_VERSION { return null(); }
    // Needs the documents, `add_menu` and the session functions, up to `list_doc`.
    let need = core::mem::offset_of!(HostApi, list_doc) + core::mem::size_of::<usize>();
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
    // Keys, clicks and IME input: the user is at work, and has seen the
    // startup report. (Not the host's own messages: opening a file from the
    // command line sends a WM_SETTEXT.)
    const INPUT: [u32; 9] = [0x0100, 0x0102, 0x0201, 0x007B, 0x0104, 0x0106, 0x0286, 0x010F, 0x010E];
    if INPUT.contains(&m) && st().status_ours { show_report(&[]); }
    false
}

/// The first document, at startup: add the menu, and bring the session back.
/// (Host functions can't be called from `n7e_plugin_init`.)
extern "C" fn on_document_loaded() {
    let s = st();
    if s.added { return; }
    s.added = true;
    let title = wide("&Sessions");
    let mut first = 0;
    (host().add_menu)(host().ctx, Utf16::new(&title), &mut first);
    s.first = first;
    restore();
}

extern "C" fn on_command(id: u32) {
    st().closing_seen = false;
    if st().status_ours { show_report(&[]); }
    let h = host();
    let n = (h.doc_count)(h.ctx);
    if (id as usize) < DOC_IDS { (h.switch_doc)(h.ctx, id as usize); }
    // Not if it couldn't be loaded: another document is still shown, and has its
    // place if it was taken off the list.
    if st().closing.take() == Some(id) && (h.doc_count)(h.ctx) == n && (h.doc_current)(h.ctx) == id as usize {
        unsafe { PostMessageW(st().main, WM_COMMAND, CMD_CLOSE as usize, 0) };
    }
}

/// The Sessions menu is opening: list the documents, the one shown checked,
/// each closed by a middle click (`menu_filter`).
extern "C" fn on_menu(menu: *mut c_void) {
    let h = host();
    let m = menu as H;
    let s = st();
    s.closing = None;
    if s.hook == 0 {
        // A thread hook on the menu's modal loop; it costs nothing outside it.
        s.menu = m;
        s.main = main_window();
        s.hook = unsafe { SetWindowsHookExW(WH_MSGFILTER, menu_filter, 0, GetCurrentThreadId()) };
    }
    let n = (h.doc_count)(h.ctx);
    let cur = (h.doc_current)(h.ctx);
    // shortcut: lists the first 256 documents (the ids the menu has), enough
    // for a menu; a "More..." dialog if anyone opens more.
    let docs: Vec<(Vec<u16>, bool)> = (0..n.min(DOC_IDS))
        .map(|i| (unsafe { (h.doc_path)(h.ctx, i).as_slice() }.to_vec(), (h.doc_modified)(h.ctx, i)))
        .collect();
    let docs: Vec<(&[u16], bool)> = docs.iter().map(|(p, m)| (&p[..], *m)).collect();
    let first = st().first as usize;
    while unsafe { GetMenuItemCount(m) > 0 && DeleteMenu(m, 0, MF_BYPOSITION) != 0 } {}
    for (i, mut l) in labels(&docs).into_iter().enumerate() {
        l.push(0);
        let flags = MF_STRING | if i == cur { MF_CHECKED } else { 0 };
        unsafe { AppendMenuW(m, flags, first + i, l.as_ptr()) };
    }
}

/// Clicks inside the open Sessions menu: the middle button on an item closes
/// that document as File > Close does, asking first if it has unsaved changes.
/// The menu is ended and the item's command posted, so it runs once the menu has
/// gone: `on_command` shows the document, then has it closed.
unsafe extern "system" fn menu_filter(code: i32, w: usize, l: isize) -> isize {
    let s = st();
    if code == MSGF_MENU && l != 0 {
        let msg = &*(l as *const Msg);
        if msg.message == WM_MBUTTONUP {
            // -1 when the point isn't on this menu, or it isn't open.
            let i = MenuItemFromPoint(0, s.menu, msg.pt);
            if i >= 0 && (i as usize) < DOC_IDS {
                EndMenu();
                s.closing = Some(i as u32);
                PostMessageW(s.main, WM_COMMAND, s.first as usize + i as usize, 0);
                return 1;
            }
        }
    }
    CallNextHookEx(0, code, w, l)
}

// ---------------------------------------------------------------- closing

/// Closing the window, or logging off: save the session, if this window has
/// it, and spare the questions only if that worked.
extern "C" fn on_closing() -> bool {
    st().closing_seen = true;
    if !st().owner { return false; }
    match save() {
        Ok(()) => true,
        Err(e) => {
            message(&format!("The session couldn't be saved:\n{e}\n\nn7e_pad will ask about each unsaved document instead."), MB_ICONERROR);
            false
        }
    }
}

/// The window is going without `on_closing` since the user's last action (a
/// logoff that asked, was called off, and then was forced): save the session.
extern "C" fn shutdown() {
    if st().closing_seen || !st().owner { return; }
    let _ = save();
}

// ---------------------------------------------------------------- the session

/// `~\.n7e_pad`, where the session is kept.
fn folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))?;
    Some(PathBuf::from(home).join(".n7e_pad"))
}

/// Write this window's documents to the session: to `session.tmp`, flushed
/// to disk, then moved over `session.n7es`, so the session file is always
/// whole, the old one or the new one.
fn save() -> Result<(), String> {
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
    let file = dir.join("session.n7es");
    let tmp = dir.join("session.tmp");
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

/// At startup: take the session, unless another window has it, open the
/// document that was shown (into the empty Untitled the window starts with) and
/// list the others around it. This window then saves the session on closing,
/// unless some of it couldn't be taken over: then its file is left alone.
fn restore() {
    let Some(dir) = folder() else { return };
    let file = dir.join("session.n7es");
    // The lock is a file, not a named mutex: it holds across sign-ins and
    // PCs sharing the folder, and however the folder's path is spelled.
    let lock = std::fs::create_dir_all(&dir).and_then(|()| std::fs::OpenOptions::new()
        .read(true).write(true).create(true).share_mode(0).open(dir.join("session.lock")));
    match lock {
        // Held from here on, even if this window doesn't save the session: no
        // other window may write over a file this one couldn't read.
        Ok(f) => st().lock = Some(f),
        // Another window has it.
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => return,
        Err(e) => return message(&format!(
            "The session can't be used:\n{}: {e}\n\nClosing asks about unsaved changes as usual.", dir.display()), MB_ICONERROR),
    }
    let fail = |why: &str| message(&format!(
        "The session couldn't be restored:\n{}\n\n{why}\n\nIts file is left as it was, and this window won't save over it: \
         closing asks about unsaved changes as usual. Move or delete the file to start a new session.", file.display()), MB_ICONERROR);
    let bytes = match read(&file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => { st().owner = true; return; }
        Err(e) => return fail(&e.to_string()),
    };
    let docs = match session::parse(&bytes) {
        Ok(d) => d,
        Err(session::Error::NotASession) => return fail("It isn't a session file."),
        Err(session::Error::NewerVersion) => return fail("It was saved by a later version of n7e_pad."),
        Err(session::Error::Damaged) => return fail("The file is damaged."),
    };

    let h = host();
    // Only this one is loaded. The files of the others aren't looked at, however
    // large, changed, gone or out of reach: the host does that when they are shown.
    let shown = docs.iter().position(|d| d.current).or(docs.len().checked_sub(1));
    let (mut opened, mut gone, mut report) = (false, false, String::new());
    if let Some(d) = shown.map(|k| &docs[k]) {
        let path = OsString::from_wide(&session::units(d.path).unwrap_or_default());
        let reach = if d.text.is_none() && !path.is_empty() { probe(path.clone().into()) } else { Reach::There };
        opened = reach == Reach::There && with_doc(d, |o| (h.open_doc)(h.ctx, o) != usize::MAX);
        gone = reach == Reach::Gone;
        let name = String::from_utf16_lossy(file_name(&path.encode_wide().collect::<Vec<_>>()));
        // No unsaved text, and no file: left out. Else it can still be tried again.
        if gone { report = format!("Not found, so not opened: {name}"); }
        else if !opened { report = format!("Couldn't be read, kept in the session: {name}"); }
    }
    let (mut at, mut kept_all) = (0, true);
    for (k, d) in docs.iter().enumerate() {
        let shown = Some(k) == shown;
        if shown && gone { continue; }
        if (shown && opened) || with_doc(d, |o| (h.list_doc)(h.ctx, at, o)) { at += 1; } else { kept_all = false; }
    }
    if kept_all { st().owner = true; } else { fail("Not all of it could be opened (not enough memory)."); }
    show_report(&report.encode_utf16().collect::<Vec<_>>());
}

/// `f` with `d` as the host takes it. False if there isn't the memory.
fn with_doc(d: &session::Rec<&[u8]>, f: impl FnOnce(&OpenDoc) -> bool) -> bool {
    let (Some(path), Some(text)) = (session::units(d.path), session::units(d.text.unwrap_or_default())) else { return false };
    f(&OpenDoc {
        size: core::mem::size_of::<OpenDoc>() as u32,
        path: Utf16::new(&path),
        text: Utf16::new(&text),
        encoding: d.encoding,
        has_stamp: d.stamp.is_some(),
        stamp: d.stamp.map_or(Stamp::default(), |(time, size)| Stamp { time, size }),
        modified: d.modified,
        anchor: d.sel.0.min(usize::MAX as u64) as usize,
        caret: d.sel.1.min(usize::MAX as u64) as usize,
        top: d.top.min(usize::MAX as u64) as usize,
    })
}

/// Where a session's file stands.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Reach {
    /// Try to load it.
    There,
    /// Not in its folder, on a drive or share that answers: deleted or moved.
    Gone,
    /// Its drive or share doesn't answer (unplugged, offline), or not in time.
    Away,
}

/// How long `probe` waits for an answer, at startup.
const PROBE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// `reach`, on a thread of its own, waiting `PROBE_WAIT` at most: on this
/// thread, a share that doesn't answer would hold up the window for the
/// network's timeout. A thread still waiting is left to finish alone, and
/// its file counts as `Away`.
fn probe(p: PathBuf) -> Reach {
    let (tx, rx) = std::sync::mpsc::channel();
    // Without a thread, it is loaded on this one, as it would be anyway.
    if std::thread::Builder::new().stack_size(64 * 1024).spawn(move || { let _ = tx.send(reach(&p)); }).is_err() { return Reach::There; }
    rx.recv_timeout(PROBE_WAIT).unwrap_or(Reach::Away)
}

/// Whether `p` can be loaded, is gone, or is out of reach. Gone only if the
/// drive or share it is on answers: a file on an unplugged USB stick or an
/// offline share is kept in the session, not dropped from it.
fn reach(p: &Path) -> Reach {
    match std::fs::metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // `C:\`, or `\\server\share\`.
            let root = p.ancestors().last().filter(|r| !r.as_os_str().is_empty());
            if root.is_some_and(|r| std::fs::metadata(r).is_ok()) { Reach::Gone } else { Reach::Away }
        }
        _ => Reach::There,
    }
}

/// Put `report` in the status bar, or clear one of sessions.dll's own that is
/// now stale; other plugins' status text is left alone.
fn show_report(report: &[u16]) {
    let h = host();
    if !report.is_empty() || st().status_ours {
        (h.set_status)(h.ctx, Utf16::new(report), 0);
        st().status_ours = !report.is_empty();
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

// ---------------------------------------------------------------- Win32 helpers

/// The main window: the edit control's parent.
fn main_window() -> H { unsafe { GetParent((host().edit_window)(host().ctx) as H) } }

fn message(text: &str, icon: u32) {
    let (t, c) = (wide(text), wide("n7e_pad"));
    unsafe { MessageBoxW(main_window(), t.as_ptr(), c.as_ptr(), MB_OK | icon) };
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
    fn reach_tells_gone_from_away() {
        let dir = std::env::temp_dir().join(format!("n7e_sessions_reach_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let here = dir.join("here.txt");
        std::fs::write(&here, b"x").unwrap();
        assert_eq!(reach(&here), Reach::There);
        assert_eq!(reach(&dir.join("deleted.txt")), Reach::Gone);
        assert_eq!(reach(&dir.join("no folder").join("x.txt")), Reach::Gone, "the drive answers");
        let free = ('D'..='Z').rev().map(|c| format!("{c}:\\")).find(|r| !Path::new(r).exists()).unwrap();
        assert_eq!(reach(&Path::new(&free).join("stick").join("x.txt")), Reach::Away, "{free}");
        assert_eq!(reach(Path::new("relative.txt")), Reach::Away);
        assert_eq!((probe(here), probe(dir.join("deleted.txt"))), (Reach::There, Reach::Gone));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn forward_slashes_and_bare_names() {
        assert_eq!(run(&[("C:/a/b.txt", false), ("c.txt", false)]), ["&1 b.txt", "&2 c.txt"]);
    }
}
