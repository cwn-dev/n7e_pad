//! The Alt menu-bar test. A posted tap of Alt opens the menu bar only in its
//! thread's active window (#89). It got this binary when all tests shared one
//! desktop and gui.rs's windows took that away (#91); now each has its own.

mod common;
use common::*;

#[repr(C)]
struct Gti { size: u32, flags: u32, h: [isize; 6], rc: [i32; 4] }
extern "system" {
    fn GetWindowThreadProcessId(h: isize, pid: *mut u32) -> u32;
    fn GetGUIThreadInfo(t: u32, g: *mut Gti) -> i32;
    fn GetCurrentThreadId() -> u32;
    fn AttachThreadInput(a: u32, b: u32, attach: i32) -> i32;
    fn SetActiveWindow(h: isize) -> isize;
}

fn pad_thread(pad: &Pad) -> u32 { unsafe { GetWindowThreadProcessId(pad.hwnd as isize, core::ptr::null_mut()) } }

/// The window's thread's `GUITHREADINFO`: `flags` and `h[0]`, its active window.
fn gui_thread_info(pad: &Pad) -> Gti {
    let mut g = Gti { size: core::mem::size_of::<Gti>() as u32, flags: 0, h: [0; 6], rc: [0; 4] };
    unsafe { GetGUIThreadInfo(pad_thread(pad), &mut g) };
    g
}

/// The window's thread is in a menu loop (`GUI_INMENUMODE`).
fn in_menu_mode(pad: &Pad) -> bool { gui_thread_info(pad).flags & 4 != 0 }

/// Make the window its thread's active window, as it is for any key a real
/// keyboard sends it. A posted tap of Alt opens the menu bar only then (#89).
/// Attaching to its input for a moment does it without the foreground, which no
/// window has on a test's desktop.
fn make_active(pad: &Pad) {
    unsafe {
        AttachThreadInput(GetCurrentThreadId(), pad_thread(pad), 1);
        SetActiveWindow(pad.hwnd as isize);
        AttachThreadInput(GetCurrentThreadId(), pad_thread(pad), 0);
    }
    assert_eq!(gui_thread_info(pad).h[0], pad.hwnd as isize, "the window is active");
}

/// Alt+Down as the keyboard sends it, Alt's own key messages around the
/// arrow's, posted so a menu loop it may start can't block the test. Letting
/// go of Alt mustn't put the window in menu mode (#66, PR 83: the next
/// Ctrl+Z then went to the menu bar).
#[test]
fn letting_go_of_alt_after_moving_lines_leaves_the_menu_bar_alone() {
    let inst = Install::new("movelinesalt", &[("move_lines.dll", std::fs::read(plugin_dll("move_lines")).unwrap())]);
    let pad = inst.launch("", None);
    pad.wait_visible();
    set_text(pad.edit(), "a\r\nb\r\nc\r\nd");
    pad.set_sel(3, 8);
    // Active, or Alt's release couldn't open the menu bar whatever the move did.
    make_active(&pad);
    let alt = (1 << 29) | (0x38 << 16) | 1;
    post(pad.edit(), 0x0104, 0x12, alt);
    post(pad.edit(), 0x0104, 0x28, (1 << 24) | (1 << 29) | (0x50 << 16) | 1);
    post(pad.edit(), 0x0105, 0x12, alt | (3 << 30));
    let t = std::time::Instant::now();
    while pad.text() != "a\r\nd\r\nb\r\nc" && t.elapsed().as_secs() < 5 { std::thread::sleep(std::time::Duration::from_millis(20)); }
    std::thread::sleep(std::time::Duration::from_millis(300));
    let menu = in_menu_mode(&pad);
    let active = gui_thread_info(&pad).h[0] == pad.hwnd as isize;
    if menu { post(pad.hwnd, 0x001F /* WM_CANCELMODE */, 0, 0); }
    assert_eq!(pad.text(), "a\r\nd\r\nb\r\nc");
    assert!(active, "the window stayed active, so the check below means something");
    assert!(!menu, "Alt's release opened the menu bar");
    // The first Ctrl+Z then undoes the move and selects lines 2-3 again.
    post(pad.edit(), 0x0102 /* WM_CHAR */, 0x1A, 0x2C0001);
    let t = std::time::Instant::now();
    while pad.text() != "a\r\nb\r\nc\r\nd" && t.elapsed().as_secs() < 5 { std::thread::sleep(std::time::Duration::from_millis(20)); }
    assert_eq!((pad.text().as_str(), pad.sel()), ("a\r\nb\r\nc\r\nd", (3, 8)));
    // A tap of Alt alone still opens the menu bar.
    make_active(&pad);
    post(pad.edit(), 0x0104, 0x12, alt);
    post(pad.edit(), 0x0105, 0x12, alt | (3 << 30));
    let t = std::time::Instant::now();
    while !in_menu_mode(&pad) && t.elapsed().as_secs() < 5 { std::thread::sleep(std::time::Duration::from_millis(20)); }
    assert!(in_menu_mode(&pad), "a tap of Alt opens the menu bar");
    post(pad.hwnd, 0x001F /* WM_CANCELMODE */, 0, 0);
    pad.close_discarding();
}
