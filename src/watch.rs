//! Watches the open file while n7e pad is in front (v2), so a change another
//! program makes then is asked about at once. A thread waits for change
//! notifications on the file's folder, looks at the file's `Stamp` and posts
//! a message to the window when it moves; it never touches `App`. Looking off
//! the UI thread also means a slow or lost network share can't hang the window.
//!
//! It runs only while the app is active (`main.rs` starts it on
//! `WM_ACTIVATEAPP` and stops it on leaving). A folder handle held all the time
//! would keep a USB drive from being ejected, and a change made while away is
//! found by the first look when it starts again.

use crate::ffi::*;
use crate::logic;
use crate::text::{self, Stamp};
use core::ptr::{null, null_mut};
use std::sync::Arc;

/// After a change in the folder, give the rest of a save this long to land.
const SETTLE_MS: u32 = 100;
/// How often to look when the folder can't be watched (some network shares).
const POLL_MS: u32 = 2000;

/// A Win32 event, closed by whichever side lets go of it last.
struct Event(HANDLE);
// A kernel handle may be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}
impl Drop for Event {
    fn drop(&mut self) { unsafe { CloseHandle(self.0) }; }
}

/// A running watcher. Dropping it stops the thread, which is not waited for:
/// it may be in a slow call to a network share.
pub struct Watcher(Arc<Event>);

impl Drop for Watcher {
    fn drop(&mut self) { unsafe { SetEvent(self.0 .0) }; }
}

impl Watcher {
    /// Watches `path` (no NUL), whose stamp was `known` when loaded or saved.
    /// Posts `msg` to `hwnd` each time the stamp is found to differ from the
    /// last look, starting with a look at once. `None` if no thread starts.
    pub fn start(hwnd: HWND, msg: u32, path: &[u16], known: Option<Stamp>) -> Option<Watcher> {
        // Manual reset, not signalled.
        let ev = unsafe { CreateEventW(null_mut(), 1, 0, null()) };
        if ev == 0 { return None; }
        let stop = Arc::new(Event(ev));
        let theirs = stop.clone();
        let path = path.to_vec();
        std::thread::Builder::new().stack_size(64 * 1024)
            .spawn(move || run(hwnd, msg, &path, known, &theirs))
            .ok()?;
        Some(Watcher(stop))
    }
}

fn run(hwnd: HWND, msg: u32, path: &[u16], mut last: Option<Stamp>, stop: &Event) {
    let file: Vec<u16> = path.iter().copied().chain([0]).collect();
    let dir: Vec<u16> = logic::parent_dir(path).iter().copied().chain([0]).collect();
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
    // Asked for before the first look, so no change can slip in between.
    let mut change = unsafe { FindFirstChangeNotificationW(dir.as_ptr(), 0, filter) };
    loop {
        let now = text::stamp(&file);
        // A file that can't be read now (deleted, or mid-save by another editor) hasn't changed yet.
        if now.is_some() && now != last {
            last = now;
            unsafe { PostMessageW(hwnd, msg, 0, 0) };
        }
        let watching = change != INVALID_HANDLE_VALUE;
        let handles = [stop.0, change];
        let r = unsafe {
            if watching { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) }
            else { WaitForMultipleObjects(1, handles.as_ptr(), 0, POLL_MS) }
        };
        // Anything but a change or the poll's time-out: told to stop (or the wait failed).
        if r != WAIT_OBJECT_0 + 1 && r != WAIT_TIMEOUT { break; }
        if watching {
            if unsafe { WaitForMultipleObjects(1, handles.as_ptr(), 0, SETTLE_MS) } != WAIT_TIMEOUT { break; }
            // Watch again before looking: a change from now on signals at once.
            if unsafe { FindNextChangeNotification(change) } == 0 {
                // The folder is gone (or can't be watched any more): look now and then.
                unsafe { FindCloseChangeNotification(change) };
                change = INVALID_HANDLE_VALUE;
            }
        }
    }
    if change != INVALID_HANDLE_VALUE { unsafe { FindCloseChangeNotification(change) }; }
}
