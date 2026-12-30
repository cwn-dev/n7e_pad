//! Drives the real n7e_pad.exe from outside, through window messages, the
//! way a user (or UI automation) would. Only messages that Windows marshals
//! between processes are used: WM_GETTEXT/WM_SETTEXT, WM_CHAR, WM_COMMAND,
//! EM_SETSEL and EM_GETSEL with null pointers.
//!
//! Every instance gets its own config file (N7E_PAD_CONFIG, see
//! `config_path`), so the tests never read or overwrite the user's own
//! settings, nor each other's, and they don't touch the clipboard. Every test
//! has a desktop of its own (`Desktop`), so its windows aren't seen on screen.
#![allow(dead_code, non_snake_case, clippy::upper_case_acronyms)]

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub type HWND = isize;

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(cb: unsafe extern "system" fn(HWND, isize) -> i32, l: isize) -> i32;
    fn GetWindowThreadProcessId(h: HWND, pid: *mut u32) -> u32;
    fn AttachThreadInput(a: u32, b: u32, attach: i32) -> i32;
    fn SetKeyboardState(keys: *const [u8; 256]) -> i32;
    fn GetClassNameW(h: HWND, buf: *mut u16, n: i32) -> i32;
    fn IsWindowVisible(h: HWND) -> i32;
    fn IsWindow(h: HWND) -> i32;
    fn IsIconic(h: HWND) -> i32;
    fn FindWindowExW(parent: HWND, after: HWND, class: *const u16, title: *const u16) -> HWND;
    fn GetDlgItem(h: HWND, id: i32) -> HWND;
    fn PostMessageW(h: HWND, m: u32, w: usize, l: isize) -> i32;
    fn SendMessageTimeoutW(h: HWND, m: u32, w: usize, l: isize, flags: u32, ms: u32, res: *mut usize) -> isize;
    fn MonitorFromWindow(h: HWND, flags: u32) -> isize;
    fn GetMenu(h: HWND) -> isize;
    fn GetMenuState(m: isize, id: u32, flags: u32) -> u32;
    fn GetSubMenu(m: isize, pos: i32) -> isize;
    fn GetMenuItemCount(m: isize) -> i32;
    fn GetMenuItemRect(h: HWND, m: isize, i: u32, r: *mut [i32; 4]) -> i32;
    fn GetCursorPos(p: *mut [i32; 2]) -> i32;
    fn SetWindowPos(h: HWND, after: HWND, x: i32, y: i32, w: i32, hh: i32, flags: u32) -> i32;
    fn GetMenuStringW(m: isize, item: u32, buf: *mut u16, n: i32, flags: u32) -> i32;
    fn GetWindowRect(h: HWND, r: *mut [i32; 4]) -> i32;
    fn GetClientRect(h: HWND, r: *mut [i32; 4]) -> i32;
    fn GetWindowLongPtrW(h: HWND, i: i32) -> isize;
    fn EnumChildWindows(parent: HWND, cb: unsafe extern "system" fn(HWND, isize) -> i32, l: isize) -> i32;
    fn GetParent(h: HWND) -> HWND;
    fn ShowWindow(h: HWND, cmd: i32) -> i32;
    fn EnableWindow(h: HWND, enable: i32) -> i32;
    fn CreateDesktopW(name: *const u16, device: *const u16, mode: *const u8, flags: u32, access: u32, sa: *const u8) -> isize;
    fn GetThreadDesktop(tid: u32) -> isize;
    fn SetThreadDesktop(d: isize) -> i32;
    fn CloseDesktop(d: isize) -> i32;
}

pub fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), 64) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// All descendant windows of `parent`, in Z order.
pub fn descendants(parent: HWND) -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, l: isize) -> i32 { (*(l as *mut Vec<HWND>)).push(h); 1 }
    let mut v: Vec<HWND> = Vec::new();
    unsafe { EnumChildWindows(parent, cb, &mut v as *mut Vec<HWND> as isize) };
    v
}

pub const CB_GETCOUNT: u32 = 0x0146;
pub const CB_GETCURSEL: u32 = 0x0147;
pub const CB_GETLBTEXT: u32 = 0x0148;
pub const CB_GETLBTEXTLEN: u32 = 0x0149;
pub const CB_SETCURSEL: u32 = 0x014E;
const CBN_SELCHANGE: usize = 1;
const CBN_SELENDOK: usize = 9;

/// Items of a combo box (CB_GETLBTEXT is marshalled across processes).
pub fn combo_items(cb: HWND) -> Vec<String> {
    (0..send(cb, CB_GETCOUNT, 0, 0)).map(|i| {
        let n = send(cb, CB_GETLBTEXTLEN, i, 0);
        let mut buf = vec![0u16; n + 1];
        let got = send(cb, CB_GETLBTEXT, i, buf.as_mut_ptr() as isize).min(n);
        String::from_utf16_lossy(&buf[..got])
    }).collect()
}

/// The Open / Save As dialog's "Encoding:" combo box: a direct child
/// ComboBox of the dialog (the file-type and file-name boxes are nested
/// deeper, inside the dialog's DirectUI host).
pub fn encoding_combo(dlg: HWND) -> HWND {
    wait_for("encoding combo", || {
        descendants(dlg).into_iter().find(|&h| {
            let direct = unsafe { GetParent(h) == dlg && IsWindowVisible(h) != 0 };
            direct && class_of(h) == "ComboBox"
                && combo_items(h).iter().any(|s| s == "ANSI")
        })
    })
}

/// Pick `label` in the encoding combo the way a mouse click would.
pub fn choose_encoding(dlg: HWND, label: &str) {
    let cb = encoding_combo(dlg);
    let i = combo_items(cb).iter().position(|s| s == label).unwrap_or_else(|| panic!("no {label:?} item"));
    send(cb, CB_SETCURSEL, i, 0);
    // A click sends both; the file dialog reads the choice on CBN_SELENDOK.
    send(dlg, WM_COMMAND, CBN_SELENDOK << 16, cb);
    send(dlg, WM_COMMAND, CBN_SELCHANGE << 16, cb);
}

/// The selected item of the encoding combo.
pub fn chosen_encoding(dlg: HWND) -> String {
    let cb = encoding_combo(dlg);
    let i = send(cb, CB_GETCURSEL, 0, 0);
    combo_items(cb).swap_remove(i)
}

/// Type a full path into the file name box and press Open / Save.
pub fn submit_file_dialog(dlg: HWND, path: &Path) {
    let name_box = wait_for("file name box", || {
        descendants(dlg).into_iter().find(|&h| unsafe { IsWindowVisible(h) != 0 } && class_of(h) == "Edit")
    });
    set_text(name_box, &path.display().to_string());
    post(dlg, WM_COMMAND, IDOK as usize, 0);
}

/// GWL_STYLE of any window (readable across processes).
pub fn style(h: HWND) -> u32 { unsafe { GetWindowLongPtrW(h, -16) as u32 } }
pub const WS_HSCROLL: u32 = 0x0010_0000;
pub fn window_size(h: HWND) -> (i32, i32) { let mut r = [0; 4]; unsafe { GetWindowRect(h, &mut r) }; (r[2] - r[0], r[3] - r[1]) }
pub fn client_size(h: HWND) -> (i32, i32) { let mut r = [0; 4]; unsafe { GetClientRect(h, &mut r) }; (r[2], r[3]) }

/// A visible child window of `parent` with this class, if any.
pub fn child_of_class(parent: HWND, class: &str) -> Option<HWND> {
    let h = unsafe { FindWindowExW(parent, 0, wz(class).as_ptr(), std::ptr::null()) };
    (h != 0 && unsafe { IsWindowVisible(h) } != 0).then_some(h)
}
#[link(name = "kernel32")]
extern "system" {
    fn GetACP() -> u32;
    fn CreateFileMappingW(file: isize, sa: *mut std::ffi::c_void, protect: u32, hi: u32, lo: u32, name: *const u16) -> isize;
    fn MapViewOfFile(map: isize, access: u32, hi: u32, lo: u32, n: usize) -> *mut std::ffi::c_void;
    fn UnmapViewOfFile(view: *const std::ffi::c_void) -> i32;
    fn LockFile(file: isize, from: u32, from_hi: u32, len: u32, len_hi: u32) -> i32;
    fn LockFileEx(file: isize, flags: u32, reserved: u32, len: u32, len_hi: u32, overlapped: *mut u64) -> i32;
    fn CloseHandle(h: isize) -> i32;
    fn GetShortPathNameW(path: *const u16, out: *mut u16, n: u32) -> u32;
    fn GetLongPathNameW(path: *const u16, out: *mut u16, n: u32) -> u32;
    fn OpenThread(access: u32, inherit: i32, tid: u32) -> isize;
    fn SuspendThread(h: isize) -> u32;
    fn ResumeThread(h: isize) -> u32;
    fn OpenSemaphoreW(access: u32, inherit: i32, name: *const u16) -> isize;
    fn GetCurrentThreadId() -> u32;
    fn CreateProcessW(exe: *const u16, cmdline: *mut u16, psa: *const u8, tsa: *const u8, inherit: i32, flags: u32, env: *const u16, cwd: *const u16, si: *mut StartupInfoEx, pi: *mut ProcessInfo) -> i32;
    fn InitializeProcThreadAttributeList(list: *mut usize, count: u32, flags: u32, size: *mut usize) -> i32;
    fn UpdateProcThreadAttribute(list: *mut usize, flags: u32, attr: usize, value: *const isize, size: usize, prev: *mut u8, ret: *mut usize) -> i32;
    fn SetHandleInformation(h: isize, mask: u32, flags: u32) -> i32;
    fn WaitForSingleObject(h: isize, ms: u32) -> u32;
    fn GetExitCodeProcess(h: isize, code: *mut u32) -> i32;
    fn TerminateProcess(h: isize, code: u32) -> i32;
    fn GetCurrentProcess() -> isize;
    fn DuplicateHandle(from: isize, h: isize, to: isize, new: *mut isize, access: u32, inherit: i32, options: u32) -> i32;
    fn CreateEventW(sa: *const u8, manual: i32, set: i32, name: *const u16) -> isize;
    fn GetFileType(h: isize) -> u32;
    fn GetFinalPathNameByHandleW(h: isize, buf: *mut u16, n: u32, flags: u32) -> u32;
}

/// STARTUPINFOEXW.
#[repr(C)]
struct StartupInfoEx {
    cb: u32, reserved: usize, desktop: *const u16, title: usize, pos: [u32; 7], flags: u32,
    show: u16, cb2: u16, reserved2: usize, stdio: [isize; 3], attrs: *mut usize,
}
#[repr(C)]
#[derive(Default)]
struct ProcessInfo { process: isize, thread: isize, pid: u32, tid: u32 }

/// A desktop of its own for each test thread. Windows, the active window and
/// n7e pad's search for a window already open are per desktop, so nothing else
/// reaches the test: not other tests, another test run, or the user's typing.
struct Desktop { name: Vec<u16>, desktop: isize, before: isize }
impl Desktop {
    fn new() -> Desktop {
        let name = wz(&format!("n7e_pad_test_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        unsafe {
            let desktop = CreateDesktopW(name.as_ptr(), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000 /* GENERIC_ALL */, std::ptr::null());
            assert!(desktop != 0, "CreateDesktopW: {}", std::io::Error::last_os_error());
            let before = GetThreadDesktop(GetCurrentThreadId());
            // EnumWindows, SendMessage and the rest work on the calling thread's desktop.
            assert!(SetThreadDesktop(desktop) != 0, "SetThreadDesktop: {}", std::io::Error::last_os_error());
            Desktop { name, desktop, before }
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) { unsafe { SetThreadDesktop(self.before); CloseDesktop(self.desktop); } }
}
thread_local! { static DESKTOP: Desktop = Desktop::new(); }

/// A process started by `start`. std's `Command` can't name a desktop.
pub struct Child { h: OwnedHandle, pid: u32 }
impl Child {
    /// `exe` with the command-line tail `args`, on this thread's desktop.
    fn start(exe: &Path, args: &str, cwd: Option<&Path>, env: &[(&str, &OsStr)]) -> std::io::Result<Child> {
        let z = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
        let mut cmdline = wz(&format!("\"{}\"{}{args}", exe.display(), if args.is_empty() { "" } else { " " }));
        // Names in capitals: they are compared without case, and Windows wants them sorted.
        let mut vars: std::collections::BTreeMap<OsString, OsString> = std::env::vars_os().map(|(k, v)| (k.to_ascii_uppercase(), v)).collect();
        vars.extend(env.iter().map(|&(k, v)| (k.to_ascii_uppercase().into(), v.to_owned())));
        let mut block: Vec<u16> = vars.iter().flat_map(|(k, v)| k.encode_wide().chain([b'=' as u16]).chain(z(v))).collect();
        block.push(0);
        let cwd = cwd.map(|d| z(d.as_os_str()));
        // Its panic message goes to our stderr; no other handle of ours reaches it.
        let err = std::io::stderr().as_raw_handle() as isize;
        let mut attrs = [0usize; 16];
        let mut size = std::mem::size_of_val(&attrs);
        let mut pi = ProcessInfo::default();
        DESKTOP.with(|d| unsafe {
            let mut si = StartupInfoEx {
                cb: std::mem::size_of::<StartupInfoEx>() as u32, reserved: 0, desktop: d.name.as_ptr(), title: 0, pos: [0; 7], flags: 0x100, // STARTF_USESTDHANDLES
                show: 0, cb2: 0, reserved2: 0, stdio: [0, 0, err], attrs: attrs.as_mut_ptr(),
            };
            let ok = SetHandleInformation(err, 1, 1) != 0 // HANDLE_FLAG_INHERIT
                && InitializeProcThreadAttributeList(si.attrs, 1, 0, &mut size) != 0
                && UpdateProcThreadAttribute(si.attrs, 0, 0x20002 /* PROC_THREAD_ATTRIBUTE_HANDLE_LIST */, &err, 8, std::ptr::null_mut(), std::ptr::null_mut()) != 0
                // CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT
                && CreateProcessW(z(exe.as_os_str()).as_ptr(), cmdline.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 1, 0x400 | 0x80000,
                    block.as_ptr(), cwd.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()), &mut si, &mut pi) != 0;
            if !ok { return Err(std::io::Error::last_os_error()); }
            CloseHandle(pi.thread);
            Ok(Child { h: OwnedHandle::from_raw_handle(pi.process as _), pid: pi.pid })
        })
    }
    fn raw(&self) -> isize { self.h.as_raw_handle() as isize }
    pub fn id(&self) -> u32 { self.pid }
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if unsafe { WaitForSingleObject(self.raw(), 0) } != 0 { return Ok(None); }
        let mut code = 0;
        unsafe { GetExitCodeProcess(self.raw(), &mut code) };
        Ok(Some(ExitStatus::from_raw(code)))
    }
    pub fn kill(&mut self) { unsafe { TerminateProcess(self.raw(), 1); WaitForSingleObject(self.raw(), u32::MAX); } }
}

/// True once n7e pad process `pid` has started handing its file to a window:
/// it makes this semaphore (`claim_name` in main.rs) before its first send.
pub fn handing_over(pid: u32) -> bool {
    let name = wz(&format!("Local\\n7e_pad_open_{pid}"));
    let s = unsafe { OpenSemaphoreW(0x0010_0000 /* SYNCHRONIZE */, 0, name.as_ptr()) };
    if s != 0 { unsafe { CloseHandle(s) }; }
    s != 0
}

/// An existing `p` spelt with 8.3 short names, or with long ones (as n7e pad
/// keeps paths).
pub fn short_name(p: &Path) -> PathBuf { name_as(p, GetShortPathNameW) }
pub fn long_name(p: &Path) -> PathBuf { name_as(p, GetLongPathNameW) }
fn name_as(p: &Path, f: unsafe extern "system" fn(*const u16, *mut u16, u32) -> u32) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    let z: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
    let mut buf = vec![0u16; 32768];
    let n = unsafe { f(z.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    assert!(n > 0 && n < buf.len(), "{} not found", p.display());
    PathBuf::from(OsString::from_wide(&buf[..n]))
}

pub const WM_SETTEXT: u32 = 0x000C;
pub const WM_GETTEXT: u32 = 0x000D;
pub const WM_GETTEXTLENGTH: u32 = 0x000E;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_ACTIVATE: u32 = 0x0006;
pub const WM_ACTIVATEAPP: u32 = 0x001C;
pub const WM_ENDSESSION: u32 = 0x0016;
pub const WM_QUERYENDSESSION: u32 = 0x0011;
pub const WM_NULL: u32 = 0x0000;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_COMMAND: u32 = 0x0111;
pub const EM_GETSEL: u32 = 0x00B0;
pub const EM_SETSEL: u32 = 0x00B1;
pub const EM_GETMODIFY: u32 = 0x00B8;
pub const EM_CANUNDO: u32 = 0x00C6;
/// n7e pad's own redo messages (RichEdit's numbers; see EM_REDO in main.rs).
pub const EM_REDO: u32 = 0x0454;
pub const EM_CANREDO: u32 = 0x0455;
pub const EM_POSFROMCHAR: u32 = 0x00D6;
pub const EM_GETCARETINDEX: u32 = 0x1512;
pub const BM_GETCHECK: u32 = 0x00F0;
pub const BM_SETCHECK: u32 = 0x00F1;
pub const EM_LINESCROLL: u32 = 0x00B6;
pub const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
pub const DM_GETDEFID: u32 = 0x0400;
pub const SW_MINIMIZE: i32 = 6;
pub const SW_HIDE: i32 = 0;
pub const SW_SHOWNOACTIVATE: i32 = 4;

pub const IDOK: i32 = 1;
pub const IDCANCEL: i32 = 2;
pub const IDYES: i32 = 6;
pub const IDNO: i32 = 7;

// Command ids (same as the app and the original Notepad).
pub const IDM_NEW: u16 = 1;
pub const IDM_OPEN: u16 = 2;
pub const IDM_SAVE: u16 = 3;
pub const IDM_SAVEAS: u16 = 4;
pub const IDM_EXIT: u16 = 7;
pub const IDM_UNDO: u16 = 16;
pub const IDM_FIND: u16 = 21;
pub const IDM_FINDNEXT: u16 = 22;
pub const IDM_REPLACE: u16 = 23;
pub const IDM_GOTO: u16 = 24;
pub const IDM_SELECTALL: u16 = 25;
pub const IDM_TIMEDATE: u16 = 26;
pub const IDM_STATUSBAR: u16 = 27;
pub const IDM_FINDPREV: u16 = 29;
pub const IDM_WRAP: u16 = 32;
pub const IDM_ZOOMIN: u16 = 34;
pub const IDM_ZOOMOUT: u16 = 35;
pub const IDM_ZOOMRESET: u16 = 36;
pub const IDM_ABOUT: u16 = 65;
pub const IDM_DELETE: u16 = 771;
pub const IDM_OUTDENT: u16 = 1000;
pub const IDM_REDO: u16 = 1002;
pub const IDM_CLOSE: u16 = 1003;
pub const IDM_LASTDOC: u16 = 1004;
pub const IDM_CLOSE_LAST: u16 = 1005;
pub const IDM_PREFERENCES: u16 = 1006;
/// sessions.dll's menu is the first a plugin adds: its items are `SESSIONS_FIRST + i`.
pub const SESSIONS_FIRST: u16 = 0x8000;
/// The menu bar with sessions.dll: File, Edit, Format, View, Sessions, Help.
pub const SESSIONS_MENU: i32 = 4;

const SMTO_ABORTIFHUNG: u32 = 2;
/// Only ends a test that is stuck, so it is long: with three runs opening file
/// dialogs at once, some took over 10 s to show.
pub const TIMEOUT: Duration = Duration::from_secs(60);

pub fn acp() -> u32 { unsafe { GetACP() } }

fn wz(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

/// Poll `f` until it returns `Some`, or panic after `TIMEOUT`.
pub fn wait_for<T>(what: &str, f: impl FnMut() -> Option<T>) -> T { wait_for_or(|| what.into(), f) }

/// `wait_for`, with `what` asked for only on giving up, so it can say how things are then.
pub fn wait_for_or<T>(what: impl Fn() -> String, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() { return v; }
        if start.elapsed() > TIMEOUT { panic!("timed out waiting for {}", what()); }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Top-level windows of a process: (hwnd, class, visible).
pub fn process_windows(pid: u32) -> Vec<(HWND, String, bool)> {
    struct Ctx { pid: u32, out: Vec<(HWND, String, bool)> }
    unsafe extern "system" fn cb(h: HWND, l: isize) -> i32 {
        let ctx = &mut *(l as *mut Ctx);
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == ctx.pid {
            let mut buf = [0u16; 64];
            let n = GetClassNameW(h, buf.as_mut_ptr(), 64).max(0) as usize;
            ctx.out.push((h, String::from_utf16_lossy(&buf[..n]), IsWindowVisible(h) != 0));
        }
        1
    }
    let mut ctx = Ctx { pid, out: Vec::new() };
    unsafe { EnumWindows(cb, &mut ctx as *mut Ctx as isize) };
    ctx.out
}

pub fn send(h: HWND, m: u32, w: usize, l: isize) -> usize {
    let mut r = 0usize;
    // Not SMTO_ABORTIFHUNG: after 5 s of work on a busy machine it came back as
    // if answered, with the window still at it.
    let ok = unsafe { SendMessageTimeoutW(h, m, w, l, 0 /* SMTO_NORMAL */, TIMEOUT.as_millis() as u32, &mut r) };
    assert!(ok != 0, "window {h:#x} did not answer message {m:#x}: hung or gone");
    r
}

pub fn post(h: HWND, m: u32, w: usize, l: isize) {
    assert!(unsafe { PostMessageW(h, m, w, l) } != 0, "PostMessage {m:#x} failed");
}

/// Like `get_text`, but `None` if the window is gone (dialogs close under us).
pub fn try_get_text(h: HWND) -> Option<String> {
    let mut n = 0usize;
    if unsafe { SendMessageTimeoutW(h, WM_GETTEXTLENGTH, 0, 0, SMTO_ABORTIFHUNG, 2000, &mut n) } == 0 { return None; }
    let mut buf = vec![0u16; n + 1];
    let mut got = 0usize;
    if unsafe { SendMessageTimeoutW(h, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize, SMTO_ABORTIFHUNG, 2000, &mut got) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..got.min(n)]))
}

pub fn get_text(h: HWND) -> String {
    let n = send(h, WM_GETTEXTLENGTH, 0, 0);
    let mut buf = vec![0u16; n + 1];
    let got = send(h, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize).min(n);
    String::from_utf16_lossy(&buf[..got])
}

pub fn set_text(h: HWND, s: &str) {
    let w = wz(s);
    send(h, WM_SETTEXT, 0, w.as_ptr() as isize);
}

pub fn dlg_item(h: HWND, id: i32) -> HWND { unsafe { GetDlgItem(h, id) } }

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A scratch folder for one test, removed when dropped.
pub struct TempDir(pub PathBuf);
impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("n7e_pad_it_{}_{}_{}", std::process::id(), tag, n));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }
}
impl Drop for TempDir {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// A file mapped into this process's memory while it lives. Windows then
/// lets other programs write to the file but not make it shorter: a save of
/// less text writes its bytes and then fails, at `SetEndOfFile`.
pub struct Mapped { _file: std::fs::File, map: isize, view: *mut std::ffi::c_void }
impl Mapped {
    pub fn new(p: &Path) -> Mapped {
        // std opens with every sharing mode, so n7e_pad can still open it to write.
        let file = std::fs::File::open(p).unwrap();
        // PAGE_READONLY, FILE_MAP_READ, the whole file.
        let map = unsafe { CreateFileMappingW(file.as_raw_handle() as isize, std::ptr::null_mut(), 2, 0, 0, std::ptr::null()) };
        assert!(map != 0, "CreateFileMappingW failed");
        let view = unsafe { MapViewOfFile(map, 4, 0, 0, 0) };
        assert!(!view.is_null(), "MapViewOfFile failed");
        Mapped { _file: file, map, view }
    }
}
impl Drop for Mapped {
    fn drop(&mut self) { unsafe { UnmapViewOfFile(self.view); CloseHandle(self.map); } }
}

/// A window's thread suspended while it lives: the window looks busy (not yet
/// hung, which takes 5 s) to anything sending it a message.
pub struct Frozen(isize);
impl Frozen {
    pub fn new(h: HWND) -> Frozen {
        let tid = unsafe { GetWindowThreadProcessId(h, std::ptr::null_mut()) };
        let t = unsafe { OpenThread(0x0002 /* THREAD_SUSPEND_RESUME */, 0, tid) };
        assert!(t != 0 && unsafe { SuspendThread(t) } != u32::MAX, "suspend the window's thread");
        Frozen(t)
    }
}
impl Drop for Frozen {
    fn drop(&mut self) { unsafe { ResumeThread(self.0); CloseHandle(self.0); } }
}

/// Denies everyone the right to list `dir` (only the folder itself, not
/// what's in it) while it lives, with `icacls`. Change notifications for the
/// folder are then refused, but its files can still be read and written.
pub struct DenyListing(PathBuf);
impl DenyListing {
    pub fn new(dir: &Path) -> DenyListing {
        icacls(dir, &["/deny", "*S-1-1-0:(RD)"]); // S-1-1-0: Everyone; RD: list folder
        DenyListing(dir.to_path_buf())
    }
}
impl Drop for DenyListing {
    // Before TempDir's drop, which has to list the folder to empty it.
    fn drop(&mut self) { icacls(&self.0, &["/remove:d", "*S-1-1-0"]); }
}
fn icacls(dir: &Path, args: &[&str]) {
    let out = Command::new("icacls").arg(dir).args(args).output().expect("icacls");
    assert!(out.status.success(), "icacls {args:?}: {}", String::from_utf8_lossy(&out.stdout));
}

/// Lets other processes read a file, but not write byte `from` or any after
/// it, until dropped: a save then stops there. It doesn't count as having the
/// file open for writing.
pub struct NoWriting(#[allow(dead_code)] std::fs::File);

impl NoWriting {
    pub fn new(p: &Path, from: u64) -> NoWriting {
        let f = std::fs::File::open(p).unwrap();
        let mut ov = [0u64, 0, from, 0];
        assert_ne!(unsafe { LockFileEx(f.as_raw_handle() as isize, 0 /* shared */ | 1 /* at once */, 0, u32::MAX, 0, ov.as_mut_ptr()) }, 0);
        NoWriting(f)
    }
}

/// Part of a file that no other process can read, until dropped. It doesn't
/// count as having the file open for writing.
pub struct RangeLock(std::fs::File);

impl RangeLock {
    pub fn new(p: &Path, from: u32, len: u32) -> RangeLock {
        let f = std::fs::File::open(p).unwrap();
        assert_ne!(unsafe { LockFile(f.as_raw_handle() as isize, from, 0, len, 0) }, 0);
        RangeLock(f)
    }
}

/// A running n7e_pad.exe.
pub struct Pad {
    pub child: Child,
    pub pid: u32,
    pub hwnd: HWND,
    pub key: String,
    owns_key: bool,
}

impl Pad {
    /// Launch with a raw command-line tail (passed exactly as given).
    pub fn launch_raw(args: &str) -> Pad { Pad::launch_with_key(args, None) }

    /// Launch with a file path, quoted.
    pub fn open(path: &Path) -> Pad { Pad::launch_raw(&format!("\"{}\"", path.display())) }

    pub fn empty() -> Pad { Pad::launch_raw("") }

    /// `key`: use these settings (`config_path(key)`; the caller deletes
    /// them) instead of private ones that are deleted on drop.
    pub fn launch_with_key(args: &str, key: Option<&str>) -> Pad { Pad::launch_opts(args, key, None) }

    pub fn launch_opts(args: &str, key: Option<&str>, cwd: Option<&Path>) -> Pad {
        Pad::launch_exe(Path::new(env!("CARGO_BIN_EXE_n7e_pad")), args, key, cwd, &[])
    }

    /// Launch a particular copy of the exe (see `Install`), with extra
    /// environment variables.
    pub fn launch_exe(exe: &Path, args: &str, key: Option<&str>, cwd: Option<&Path>, env: &[(&str, &str)]) -> Pad {
        let owns_key = key.is_none();
        let key = key.map(str::to_owned).unwrap_or_else(new_key);
        let child = Pad::spawn(exe, args, &key, cwd, env);
        let pid = child.id();
        let hwnd = wait_for("main window", || {
            process_windows(pid).into_iter().find(|(_, c, _)| c == "n7e_pad").map(|(h, _, _)| h)
        });
        Pad { child, pid, hwnd, key, owns_key }
    }

    /// Start the exe with the settings `key`, without waiting for a window
    /// (one that hands its file to an open window shows none).
    pub fn spawn(exe: &Path, args: &str, key: &str, cwd: Option<&Path>, env: &[(&str, &str)]) -> Child {
        let config = config_path(key);
        let mut vars = vec![
            // Settings of its own, whatever HOME is (see below and `Install`).
            ("N7E_PAD_CONFIG", config.as_os_str()),
            // Vim keys read %HOME%\_vimrc: the exe's folder has none unless a test writes one.
            ("HOME", exe.parent().unwrap().as_os_str()),
        ];
        vars.extend(env.iter().map(|&(k, v)| (k, OsStr::new(v))));
        Child::start(exe, args, cwd, &vars).expect("launch n7e_pad")
    }

    /// Wait until the main window is showing (after any startup prompt).
    pub fn wait_visible(&self) -> &Self {
        wait_for("main window visible", || (unsafe { IsWindowVisible(self.hwnd) } != 0).then_some(()));
        self
    }

    /// The edit control shown (id 15, as in the original); background documents' have id 0.
    pub fn edit(&self) -> HWND {
        // For a moment, while another document is being shown, none has the id.
        wait_for("the edit control", || Some(unsafe { GetDlgItem(self.hwnd, 15) }).filter(|&e| e != 0))
    }

    pub fn text(&self) -> String { get_text(self.edit()) }
    pub fn title(&self) -> String { get_text(self.hwnd) }
    pub fn modified(&self) -> bool { send(self.edit(), EM_GETMODIFY, 0, 0) != 0 }
    pub fn can_undo(&self) -> bool { send(self.edit(), EM_CANUNDO, 0, 0) != 0 }
    pub fn can_redo(&self) -> bool { send(self.edit(), EM_CANREDO, 0, 0) != 0 }

    /// Selection (start, end), via the packed return value (fine below 64K).
    pub fn sel(&self) -> (usize, usize) {
        let r = send(self.edit(), EM_GETSEL, 0, 0);
        (r & 0xFFFF, (r >> 16) & 0xFFFF)
    }
    pub fn set_sel(&self, s: usize, e: isize) { send(self.edit(), EM_SETSEL, s, e); }
    /// Which end of the selection the caret is at.
    pub fn caret(&self) -> usize { send(self.edit(), EM_GETCARETINDEX, 0, 0) }
    pub fn caret_to_end(&self) { let n = self.text().encode_utf16().count(); self.set_sel(n, n as isize); }

    /// Type text into the edit control as WM_CHARs.
    pub fn type_text(&self, s: &str) {
        let e = self.edit();
        for u in s.encode_utf16() { send(e, WM_CHAR, u as usize, 1); }
    }

    /// Run a menu command and wait for it (don't use for commands that open a dialog).
    pub fn command(&self, id: u16) { send(self.hwnd, WM_COMMAND, id as usize, 0); }

    /// Start a command that opens a dialog; returns at once.
    pub fn command_async(&self, id: u16) { post(self.hwnd, WM_COMMAND, id as usize, 0); }

    pub fn alive(&mut self) -> bool { self.child.try_wait().unwrap().is_none() }

    /// Answers WM_NULL within the timeout (a hung UI thread fails this).
    pub fn responsive(&self) -> bool {
        let mut r = 0usize;
        unsafe { SendMessageTimeoutW(self.hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 5000, &mut r) != 0 }
    }

    /// A visible dialog (#32770) of this process whose title is `title`.
    pub fn dialog(&self, title: &str) -> HWND {
        wait_for(&format!("dialog {title:?}"), || self.find_dialog(title))
    }
    pub fn find_dialog(&self, title: &str) -> Option<HWND> {
        process_windows(self.pid).into_iter()
            .find(|(h, c, v)| *v && c == "#32770" && try_get_text(*h).as_deref() == Some(title))
            .map(|(h, _, _)| h)
    }

    /// The text of a visible message box (title "n7e_pad").
    pub fn message_box(&self) -> (HWND, String) {
        let h = self.dialog("n7e_pad");
        (h, get_text(dlg_item(h, 0xFFFF)))
    }

    /// Click button `id` of `dlg`: the WM_COMMAND (BN_CLICKED) the button sends.
    /// Not BM_CLICK, which is lost while the dialog isn't the active window (#60).
    pub fn press(&self, dlg: HWND, id: i32) { post(dlg, WM_COMMAND, id as usize, 0); }

    pub fn has_message_box(&self) -> bool { self.find_dialog("n7e_pad").is_some() }

    /// What the window gets when the user switches back to it from another
    /// program, and when they switch away. Simulated: no window has the real
    /// foreground on a desktop that isn't the one on screen.
    pub fn activate(&self) {
        send(self.hwnd, WM_ACTIVATEAPP, 1, 0);
        send(self.hwnd, WM_ACTIVATE, 1, 0); // WA_ACTIVE
    }
    pub fn deactivate(&self) { send(self.hwnd, WM_ACTIVATEAPP, 0, 0); }

    /// Leave a change on disk for Save alone to notice. A disabled window (as
    /// under a modal dialog) also puts off the watcher's question, should
    /// anything activate the window again, but Save still asks.
    pub fn hold_file_checks(&self) {
        self.deactivate();
        unsafe { EnableWindow(self.hwnd, 0) };
    }

    /// End every handle it has to file `p`, as taking out the drive does: the
    /// file is free, and can't be read through them any more.
    pub fn unplug(&self, p: &Path) {
        let (theirs, name) = (self.child.raw(), std::fs::canonicalize(p).unwrap());
        let (mut buf, mut ended) = ([0u16; 1024], 0);
        unsafe {
            let (us, event) = (GetCurrentProcess(), CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()));
            for h in (4..0x4000).step_by(4) {
                let mut ours = 0;
                if DuplicateHandle(theirs, h, us, &mut ours, 0, 0, 2 /* DUPLICATE_SAME_ACCESS */) == 0 { continue; }
                // 1: FILE_TYPE_DISK. Asking a pipe for its name can hang.
                let n = if GetFileType(ours) == 1 { GetFinalPathNameByHandleW(ours, buf.as_mut_ptr(), 1024, 0) as usize } else { 0 };
                CloseHandle(ours);
                if String::from_utf16_lossy(&buf[..n.min(1024)]) != name.to_str().unwrap() { continue; }
                DuplicateHandle(theirs, h, 0, std::ptr::null_mut(), 0, 0, 1 /* DUPLICATE_CLOSE_SOURCE */);
                // Something that isn't a file takes its number, before another file does.
                let mut new = 0;
                for _ in 0..1000 { if new != h { DuplicateHandle(us, event, theirs, &mut new, 0, 0, 2); } }
                assert_eq!(new, h, "the handle's number");
                ended += 1;
            }
            CloseHandle(event);
        }
        assert!(ended > 0, "{} isn't open", p.display());
    }

    pub fn show(&self, cmd: i32) { unsafe { ShowWindow(self.hwnd, cmd) }; }
    pub fn minimized(&self) -> bool { unsafe { IsIconic(self.hwnd) != 0 } }

    pub fn menu_checked(&self, id: u16) -> bool {
        unsafe { GetMenuState(GetMenu(self.hwnd), id as u32, 0) & 8 != 0 }
    }

    /// Open `p` through File > Open, and wait until it is the document shown.
    pub fn open_file(&self, p: &Path) {
        self.command_async(IDM_OPEN);
        let dlg = self.dialog("Open");
        submit_file_dialog(dlg, p);
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        wait_for(&format!("{name} shown"), || self.title().trim_start_matches('*').starts_with(&format!("{name} - ")).then_some(()));
    }

    /// The items of the menu bar's `pos`-th menu (text, checked), as the
    /// window fills it in just before showing it; a separator is "".
    pub fn menu_items(&self, pos: i32) -> Vec<(String, bool)> {
        unsafe {
            let m = GetSubMenu(GetMenu(self.hwnd), pos);
            send(self.hwnd, 0x0117 /* WM_INITMENUPOPUP */, m as usize, pos as isize);
            items_of(m)
        }
    }

    /// Open the Sessions menu and middle-click its `i`-th item. The mouse stays
    /// where it is: the open menu is moved to have the item under the pointer.
    pub fn middle_click(&self, i: u16) {
        let popup = || process_windows(self.pid).into_iter().find(|w| w.1 == "#32768" && w.2).map(|w| w.0);
        post(self.hwnd, 0x0112 /* WM_SYSCOMMAND */, 0xF100 /* SC_KEYMENU */, 's' as isize);
        let menu = wait_for("the Sessions menu", popup);
        // Again if the user moved the mouse just then.
        wait_for("the menu closed", || {
            let (mut p, mut r, mut m) = ([0; 2], [0; 4], [0; 4]);
            unsafe {
                GetCursorPos(&mut p);
                GetWindowRect(menu, &mut m);
                // 0 once the menu has closed.
                if GetMenuItemRect(self.hwnd, GetSubMenu(GetMenu(self.hwnd), SESSIONS_MENU), i as u32, &mut r) != 0 {
                    // SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE
                    SetWindowPos(menu, 0, m[0] + p[0] - (r[0] + r[2]) / 2, m[1] + p[1] - (r[1] + r[3]) / 2, 0, 0, 1 | 4 | 16);
                    PostMessageW(menu, 0x0208 /* WM_MBUTTONUP */, 0, 0);
                }
            }
            std::thread::sleep(Duration::from_millis(50));
            popup().is_none().then_some(())
        });
    }

    /// The text of the menu bar's `pos`-th item, accelerator `&` included.
    pub fn menu_title(&self, pos: i32) -> String {
        let mut buf = [0u16; 128];
        let n = unsafe { GetMenuStringW(GetMenu(self.hwnd), pos as u32, buf.as_mut_ptr(), 128, 0x400) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }

    pub fn on_a_monitor(&self) -> bool { unsafe { MonitorFromWindow(self.hwnd, 0) != 0 } }

    pub fn rect(&self) -> [i32; 4] { let mut r = [0; 4]; unsafe { GetWindowRect(self.hwnd, &mut r) }; r }

    /// Wait for the process to exit; returns its exit code.
    pub fn wait_exit(&mut self) -> i32 {
        let start = Instant::now();
        loop {
            if let Some(s) = self.child.try_wait().unwrap() { return s.code().unwrap_or(-1); }
            if start.elapsed() > TIMEOUT { panic!("n7e_pad did not exit"); }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Close; if there are unsaved changes, answer the prompt with Don't Save.
    pub fn close_discarding(mut self) {
        post(self.hwnd, WM_CLOSE, 0, 0);
        let start = Instant::now();
        while self.alive() && start.elapsed() < TIMEOUT {
            if let Some(h) = self.find_dialog("n7e_pad") { self.press(h, IDNO); }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(self.wait_exit(), 0);
    }

    pub fn config_get(&self, name: &str) -> Option<String> { config_get(&self.key, name) }
}

impl Drop for Pad {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            self.child.kill();
        }
        if self.owns_key { config_delete(&self.key); }
    }
}

/// A menu's items (text, checked); a separator is "".
fn items_of(m: isize) -> Vec<(String, bool)> {
    unsafe {
        (0..GetMenuItemCount(m).max(0) as u32).map(|i| {
            let mut buf = [0u16; 512];
            let n = GetMenuStringW(m, i, buf.as_mut_ptr(), 512, 0x400 /* MF_BYPOSITION */).max(0) as usize;
            (String::from_utf16_lossy(&buf[..n]), GetMenuState(m, i, 0x400) & 8 != 0)
        }).collect()
    }
}

/// The config file of the settings `key` (what `N7E_PAD_CONFIG` names).
pub fn config_path(key: &str) -> PathBuf { std::env::temp_dir().join(format!("{key}.config")) }

/// A setting's value in a config file, as its last line naming it says.
pub fn config_get_in(path: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().filter_map(|l| l.split_once('=')).filter(|(n, _)| n.trim().eq_ignore_ascii_case(name))
        .last().map(|(_, v)| v.trim().to_owned())
}

pub fn config_get(key: &str, name: &str) -> Option<String> { config_get_in(&config_path(key), name) }

/// Add a `name=value` line to the settings `key` (the last line naming a setting wins).
pub fn config_set(key: &str, name: &str, value: &str) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(config_path(key)).unwrap();
    writeln!(f, "{name}={value}").unwrap();
}

pub fn config_delete(key: &str) {
    let _ = std::fs::remove_file(config_path(key));
    let _ = std::fs::remove_file(std::env::temp_dir().join(format!("{key}.config.lock")));
}

/// A fresh, unique settings name for tests that relaunch: see `config_path`.
pub fn new_key() -> String {
    format!("n7e_pad_test_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

// ---------------------------------------------------------------- plugins

/// Build the plugin DLLs (vim.dll, lines.dll, move_lines.dll, testplug.dll) once per test binary and
/// return the folder holding them. Cargo doesn't build another workspace
/// member's cdylib for an integration test, so this runs cargo itself, with
/// its own target folder so it never waits on the outer cargo's lock.
pub fn plugin_build_dir() -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let exe = Path::new(env!("CARGO_BIN_EXE_n7e_pad"));
        let target = exe.parent().and_then(Path::parent).expect("target folder").join("plugin-tests");
        let release = !cfg!(debug_assertions);
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut cmd = Command::new(cargo);
        cmd.args(["build", "--locked", "-p", "n7e_vim", "-p", "n7e_lines", "-p", "n7e_move_lines", "-p", "n7e_regex", "-p", "n7e_sessions", "-p", "n7e_testplug", "--manifest-path"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .arg("--target-dir").arg(&target);
        if release { cmd.arg("--release"); }
        let out = cmd.output().expect("run cargo to build the plugins");
        assert!(out.status.success(), "building the plugins failed:\n{}", String::from_utf8_lossy(&out.stderr));
        target.join(if release { "release" } else { "debug" })
    })
}

/// A built plugin DLL, e.g. `plugin_dll("vim")`.
pub fn plugin_dll(name: &str) -> PathBuf { plugin_build_dir().join(format!("{name}.dll")) }

/// A copy of n7e_pad.exe in a scratch folder, with a `plugins` folder beside
/// it holding the given files (name in the folder, contents).
pub struct Install {
    pub dir: TempDir,
    pub exe: PathBuf,
}

impl Install {
    pub fn new(tag: &str, plugins: &[(&str, Vec<u8>)]) -> Install {
        let dir = TempDir::new(tag);
        let exe = dir.0.join("n7e_pad.exe");
        std::fs::copy(env!("CARGO_BIN_EXE_n7e_pad"), &exe).unwrap();
        if !plugins.is_empty() {
            let p = dir.0.join("plugins");
            std::fs::create_dir_all(&p).unwrap();
            for (name, bytes) in plugins { std::fs::write(p.join(name), bytes).unwrap(); }
        }
        Install { dir, exe }
    }

    /// An install with just plugins\vim.dll.
    pub fn with_vim(tag: &str) -> Install {
        Install::new(tag, &[("vim.dll", std::fs::read(plugin_dll("vim")).unwrap())])
    }

    pub fn launch(&self, args: &str, key: Option<&str>) -> Pad { self.launch_env(args, key, &[]) }

    pub fn launch_env(&self, args: &str, key: Option<&str>, env: &[(&str, &str)]) -> Pad {
        Pad::launch_exe(&self.exe, args, key, None, env)
    }
}

// ---------------------------------------------------------------- keys held down, and Replace All

pub const VK_SHIFT: usize = 0x10;
pub const VK_CONTROL: usize = 0x11;
pub const VK_END: usize = 0x23;
pub const VK_HOME: usize = 0x24;
pub const VK_LEFT: usize = 0x25;
pub const VK_UP: usize = 0x26;
pub const VK_RIGHT: usize = 0x27;
pub const VK_DOWN: usize = 0x28;
pub const VK_DELETE: usize = 0x2E;

/// `f` with these keys held down, as far as the app can tell.
pub fn holding(pad: &Pad, held: &[usize], f: impl FnOnce()) {
    let mut keys = [0u8; 256];
    for &k in held { keys[k] = 0x80; }
    unsafe {
        let (us, app) = (GetCurrentThreadId(), GetWindowThreadProcessId(pad.hwnd, std::ptr::null_mut()));
        assert!(AttachThreadInput(us, app, 1) != 0);
        assert!(SetKeyboardState(&keys) != 0);
        f();
        SetKeyboardState(&[0; 256]);
        AttachThreadInput(us, app, 0);
    }
}

pub fn ctrl_key(pad: &Pad, vk: usize, shift: bool) {
    holding(pad, if shift { &[VK_CONTROL, VK_SHIFT] } else { &[VK_CONTROL] }, || { send(pad.edit(), WM_KEYDOWN, vk, 1 | 1 << 24); });
}
pub fn shift_key(pad: &Pad, vk: usize) { holding(pad, &[VK_SHIFT], || { send(pad.edit(), WM_KEYDOWN, vk, 1 | 1 << 24); }); }

/// Open the Replace dialog, if it isn't, and press Replace All.
pub fn press_replace_all(pad: &Pad, find: &str, with: &str) -> isize {
    let dlg = pad.find_dialog("Replace").unwrap_or_else(|| { pad.command_async(IDM_REPLACE); pad.dialog("Replace") });
    set_text(dlg_item(dlg, 0x480), find);
    set_text(dlg_item(dlg, 0x481), with);
    pad.press(dlg, 0x401);
    dlg
}

pub fn close_dialog(pad: &Pad) {
    pad.press(pad.dialog("Replace"), IDCANCEL);
    wait_for("closed", || pad.find_dialog("Replace").is_none().then_some(()));
}
