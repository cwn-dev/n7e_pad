//! End-to-end tests of large files (`src/large.rs`): the real exe with
//! `large_file_mb=1` and files of 3 MB, which it then shows a section at a
//! time, for viewing only. Above all, that no part of one is ever taken for
//! the whole. As for gui.rs, they need an interactive desktop session.

mod common;
use common::*;
use std::path::{Path, PathBuf};

const LINES: usize = 48_000;
const IDM_REDO: u16 = 1002;
const IDM_LASTDOC: u16 = 1004;
const WM_VSCROLL: u32 = 0x0115;
const WM_CUT: u32 = 0x0300;
const WM_PASTE: u32 = 0x0302;
const WM_CLEAR: u32 = 0x0303;
const WM_MOUSEWHEEL: u32 = 0x020A;
const EM_LINEINDEX: u32 = 0x00BB;
const EM_REPLACESEL: u32 = 0x00C2;
const VK_PRIOR: usize = 0x21;
const VK_NEXT: usize = 0x22;
const FIND_EDIT: i32 = 0x480;
const REFUSED: &str = "View only: a file over 1 MB can't be changed or saved";

/// Line `n` (from 1) is 64 bytes of UTF-8 but 59 UTF-16 units, so that a
/// place in the file is never the same number as one in the text.
fn line(n: usize) -> String { format!("{n:07} é中😀 {}\r\n", if n == 100 || n == 40_000 { "a needle in the haystack...................." } else { "nothing to see on this one.................." }) }

fn bytes(lines: std::ops::RangeInclusive<usize>) -> Vec<u8> { lines.map(line).collect::<String>().into_bytes() }

struct Large { dir: TempDir, file: PathBuf, key: String }

impl Drop for Large {
    fn drop(&mut self) { config_delete(&self.key); }
}

impl Large {
    fn new(tag: &str) -> Large {
        let (dir, key) = (TempDir::new(tag), new_key());
        config_set(&key, "large_file_mb", "1");
        let file = dir.file("big.txt", &bytes(1..=LINES));
        Large { dir, file, key }
    }
    fn args(&self) -> String { format!("\"{}\"", self.file.display()) }
    fn open(&self) -> Pad { shown(Pad::launch_with_key(&self.args(), Some(&self.key))) }
    fn open_in(&self, i: &Install) -> Pad { shown(i.launch(&self.args(), Some(&self.key))) }
    fn untouched(&self) { assert!(std::fs::read(&self.file).unwrap() == bytes(1..=LINES), "the file has changed"); }
}

fn shown(pad: Pad) -> Pad { pad.wait_visible(); pad }

fn install(tag: &str, plugins: &[&str]) -> Install {
    let dlls: Vec<(String, Vec<u8>)> = plugins.iter().map(|p| (format!("{p}.dll"), std::fs::read(plugin_dll(p)).unwrap())).collect();
    Install::new(tag, &dlls.iter().map(|(n, b)| (n.as_str(), b.clone())).collect::<Vec<_>>())
}

/// Status-bar part 0.
fn status(pad: &Pad) -> String { get_text(child_of_class(pad.hwnd, "msctls_statusbar32").expect("status bar")).trim().to_string() }

/// The number that the text has at character `i`.
fn number_at(pad: &Pad, i: usize) -> usize {
    let t: Vec<u16> = pad.text().encode_utf16().skip(i).take(7).collect();
    String::from_utf16_lossy(&t).parse().unwrap_or(0)
}

/// The number of the first line in view, and of the caret's line if the caret is at its start.
fn top(pad: &Pad) -> usize { number_at(pad, send(pad.edit(), EM_LINEINDEX, send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), 0)) }
fn caret(pad: &Pad) -> usize { number_at(pad, pad.caret()) }

fn key(pad: &Pad, vk: usize) { send(pad.edit(), WM_KEYDOWN, vk, 1); }

fn scroll_bar(pad: &Pad, code: usize) {
    send(pad.hwnd, WM_VSCROLL, code, child_of_class(pad.hwnd, "ScrollBar").expect("the file's scroll bar"));
}

/// Go To line `n`; the line the box suggested, the caret's.
fn go_to(pad: &Pad, n: usize) -> String {
    pad.command_async(IDM_GOTO);
    let dlg = pad.dialog("Go To Line");
    let was = get_text(dlg_item(dlg, 100));
    set_text(dlg_item(dlg, 100), &n.to_string());
    pad.press(dlg, IDOK);
    // The scan may still be counting: the box then says so and stays.
    wait_for("Go To", || {
        if let Some(warn) = pad.find_dialog("n7e_pad - Goto Line") {
            assert!(get_text(dlg_item(warn, 0xFFFF)).contains("still being counted"));
            pad.press(warn, IDCANCEL);
            wait_for("closed", || pad.find_dialog("n7e_pad - Goto Line").is_none().then_some(()));
            pad.press(dlg, IDOK);
        }
        pad.find_dialog("Go To Line").is_none().then_some(())
    });
    was
}

fn close(mut pad: Pad) {
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0, "closed without asking");
}

/// Up to the limit a file is as it always was; a byte more and it is large.
#[test]
fn only_a_file_over_the_limit_is_large() {
    let l = Large::new("limit");
    let mut b = bytes(1..=16_384);
    assert_eq!(b.len(), 1 << 20);
    let p = l.dir.file("at.txt", &b);
    let pad = shown(Pad::launch_with_key(&format!("\"{}\"", p.display()), Some(&l.key)));
    assert_eq!(pad.title(), "at.txt - n7e_pad");
    assert!(pad.text().into_bytes() == b);
    assert!(child_of_class(pad.hwnd, "ScrollBar").is_none());
    pad.type_text("x");
    pad.command(IDM_SAVE);
    b.insert(0, b'x');
    assert!(std::fs::read(&p).unwrap() == b, "saved whole");
    pad.close_discarding();
    // That was the byte more.
    let pad = shown(Pad::launch_with_key(&format!("\"{}\"", p.display()), Some(&l.key)));
    assert_eq!(pad.title(), "at.txt (view only) - n7e_pad");
    close(pad);
}

/// Every part of the file comes into view in turn, by key, by wheel and by
/// scroll bar, with and without Word Wrap, though the control holds little of it.
#[test]
fn scrolling_goes_through_the_whole_file() {
    let l = Large::new("scroll");
    let pad = l.open();
    assert_eq!((top(&pad), caret(&pad)), (1, 1));
    let held = pad.text().len();
    assert!(held < 1_100_000, "{held}");
    let through = |start: usize| {
        go_to(&pad, start);
        let (mut was, mut page) = (top(&pad), 0);
        for i in 0..100 {
            key(&pad, VK_NEXT);
            let now = top(&pad);
            if i > 1 { assert_eq!(now - was, page, "at {was}, page {i}"); }
            (page, was) = (now - was, now);
        }
        assert!(was > start + 1000 && caret(&pad) >= was, "{was}");
        for i in 0..100 {
            key(&pad, VK_PRIOR);
            let now = top(&pad);
            if i > 1 { assert_eq!(was - now, page, "back at {was}, page {i}"); }
            was = now;
        }
        for _ in 0..200 {
            send(pad.edit(), WM_MOUSEWHEEL, (-120i32 as u32 as usize) << 16, 0);
            let now = top(&pad);
            assert!(now > was && now < was + 20, "wheel from {was} to {now}");
            was = now;
        }
    };
    // Across the end of the first section, of 16,384 lines.
    through(15_000);
    pad.command(IDM_WRAP);
    assert!(pad.text().len() < 70_000, "a smaller section with Word Wrap");
    through(30_000);

    scroll_bar(&pad, 7); // SB_BOTTOM
    assert!(pad.text().ends_with(&line(LINES)), "the end");
    let last = top(&pad);
    assert!(last > LINES - 100 && last < LINES);
    scroll_bar(&pad, 0); // SB_LINEUP
    assert_eq!(top(&pad), last - 1);
    scroll_bar(&pad, 2); // SB_PAGEUP
    assert!(top(&pad) < last - 5);
    scroll_bar(&pad, 6); // SB_TOP
    assert_eq!(top(&pad), 1);
    close(pad);
    l.untouched();
}

#[test]
fn go_to_any_line_and_back() {
    let l = Large::new("goto");
    let pad = l.open();
    for (n, was) in [(30_000, 1), (LINES, 30_000), (2, LINES), (16_385, 2), (16_384, 16_385)] {
        assert_eq!(go_to(&pad, n), was.to_string(), "it suggests the caret's line");
        assert_eq!(caret(&pad), n);
    }
    // One more than there are: the last line break starts an empty line.
    go_to(&pad, LINES + 1);
    assert!(pad.text().ends_with(&line(LINES)) && pad.caret() == pad.text().encode_utf16().count());
    pad.command_async(IDM_GOTO);
    let dlg = pad.dialog("Go To Line");
    set_text(dlg_item(dlg, 100), &(LINES + 2).to_string());
    pad.press(dlg, IDOK);
    let warn = pad.dialog("n7e_pad - Goto Line");
    assert_eq!(get_text(dlg_item(warn, 0xFFFF)), "The line number is beyond the total number of lines");
    close_with(pad);
}

fn close_with(mut pad: Pad) { let _ = pad.alive(); drop(pad); }

/// Find Next and Previous over the whole file, wrapping round, plain and in Regex mode.
#[test]
fn find_searches_the_whole_file() {
    let l = Large::new("find");
    config_set(&l.key, "find_wrap_around", "true");
    let i = install("find_i", &["regex"]);
    let pad = l.open_in(&i);
    // The caret is at the match's end. (EM_GETSEL can't say more from outside: its answer is 16 bits.)
    let found = |n: usize, note: &str| {
        let to_there = line(n).split_inclusive("needle").next().unwrap().to_string();
        wait_for(&format!("the needle in line {n}"), || {
            let t: Vec<u16> = pad.text().encode_utf16().take(pad.caret()).collect();
            (String::from_utf16_lossy(&t).ends_with(&to_there) && status(&pad) == note).then_some(())
        });
    };
    pad.command_async(IDM_FIND);
    let dlg = pad.dialog("Find");
    set_text(dlg_item(dlg, FIND_EDIT), "NEEDLE");
    pad.press(dlg, IDOK);
    found(100, "");
    pad.command(IDM_FINDNEXT);
    found(40_000, "");
    pad.command(IDM_FINDNEXT);
    found(100, "Found next from the top");
    pad.command(IDM_FINDPREV);
    found(40_000, "Found next from the bottom");
    pad.command(IDM_FINDPREV);
    found(100, "");

    const ID_FIND_MODE: i32 = 0x7E00;
    send(dlg_item(dlg, ID_FIND_MODE), BM_SETCHECK, 1, 0);
    pad.press(dlg, ID_FIND_MODE);
    set_text(dlg_item(dlg, FIND_EDIT), r"n\w+le\b");
    pad.press(dlg, IDOK);
    found(40_000, "");
    set_text(dlg_item(dlg, FIND_EDIT), "n(");
    pad.press(dlg, IDOK);
    let (h, msg) = pad.message_box();
    assert!(!msg.contains("Cannot find"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("closed", || (!pad.has_message_box()).then_some(()));
    set_text(dlg_item(dlg, FIND_EDIT), "n[x]le");
    pad.press(dlg, IDOK);
    let (_, msg) = pad.message_box();
    assert_eq!(msg, "Cannot find \"n[x]le\"");
    close_with(pad);
    l.untouched();
}

/// Whatever would change the text, or save it, changes nothing and says why.
#[test]
fn every_change_is_refused() {
    let l = Large::new("refuse");
    let i = install("refuse_i", &["move_lines"]);
    let pad = l.open_in(&i);
    let e = pad.edit();
    go_to(&pad, 20_000);
    let at = pad.caret();
    let text = pad.text();
    let refused = |what: &str, act: &dyn Fn()| {
        pad.set_sel(at, at as isize + 7);
        key(&pad, 0x10); // Shift alone: takes the last message away
        assert_eq!(status(&pad), "", "before {what}");
        act();
        assert_eq!(status(&pad), REFUSED, "{what}");
        assert!(pad.text() == text, "{what} changed the text");
        assert!(!pad.modified() && !pad.can_undo() && pad.title() == "big.txt (view only) - n7e_pad", "{what}");
        assert!(pad.find_dialog("Save As").is_none() && !pad.has_message_box(), "{what}");
    };
    refused("typing", &|| pad.type_text("x"));
    refused("Enter", &|| pad.type_text("\r"));
    refused("Backspace", &|| pad.type_text("\u{8}"));
    refused("Ctrl+Backspace", &|| pad.type_text("\u{7F}"));
    refused("Tab", &|| pad.type_text("\t"));
    refused("Ctrl+V", &|| pad.type_text("\u{16}"));
    refused("Delete", &|| key(&pad, 0x2E));
    refused("paste", &|| { send(e, WM_PASTE, 0, 0); });
    refused("clear", &|| { send(e, WM_CLEAR, 0, 0); });
    refused("cut", &|| { pad.set_sel(at, at as isize); send(e, WM_CUT, 0, 0); });
    let w: Vec<u16> = "x\0".encode_utf16().collect();
    refused("EM_REPLACESEL", &|| { send(e, EM_REPLACESEL, 1, w.as_ptr() as isize); });
    refused("WM_SETTEXT", &|| set_text(e, "x"));
    refused("EM_SETMODIFY", &|| { send(e, 0xB9, 1, 0); });
    for (what, id) in [("Delete item", IDM_DELETE), ("Time/Date", IDM_TIMEDATE), ("Shift+Tab", IDM_OUTDENT), ("Save", IDM_SAVE), ("Save As", IDM_SAVEAS)] {
        refused(what, &|| pad.command(id));
    }
    refused("Alt+Down", &|| { send(e, 0x0104, 0x28, 1 | 1 << 24 | 1 << 29); });
    assert_eq!(pad.caret(), at + 7, "the selection stays too");
    pad.command(IDM_UNDO);
    pad.command(IDM_REDO);
    assert!(pad.text() == text);

    pad.command_async(IDM_REPLACE);
    let dlg = pad.dialog("Replace");
    set_text(dlg_item(dlg, FIND_EDIT), "0");
    set_text(dlg_item(dlg, 0x481), "x");
    for (what, id) in [("Replace", 0x400), ("Replace All", 0x401)] {
        refused(what, &|| { pad.press(dlg, id); wait_for(what, || (status(&pad) == REFUSED).then_some(())); });
    }
    close(pad);
    l.untouched();
}

/// Vim keys move about the section and can't change or save it either.
#[test]
fn vim_keys_only_look() {
    let l = Large::new("vim");
    let pad = l.open_in(&Install::with_vim("vim_i"));
    let text = pad.text();
    for keys in ["dd", "3dd", "x", "p", "cw", "cwtext", ">>", ":%s/nothing/x/\r", "J", ":w\r", ":wq\r"] {
        pad.set_sel(1, 1);
        pad.type_text(keys);
        assert_eq!(status(&pad), REFUSED, "{keys}");
        assert!(pad.text() == text && !pad.modified(), "{keys}");
        assert_eq!(pad.caret(), 1, "{keys}: as if it hadn't been typed");
        key(&pad, 0x10); // Shift alone: takes the message away
        assert_eq!(status(&pad), if keys.starts_with("cw") { "-- INSERT --" } else { "" }, "{keys}: nothing was done");
        pad.type_text("\u{1b}");
    }
    pad.type_text("u");
    assert!(pad.text() == text && !pad.modified(), "u");
    pad.type_text(":q\r");
    let mut pad = pad;
    assert_eq!(pad.wait_exit(), 0);
    l.untouched();
}

/// The caret is on the empty line after the file's last line break, with the
/// end of the file filling the view.
fn at_the_end(pad: &Pad, what: &str) {
    let t = pad.text();
    assert!(t.ends_with(&line(LINES)), "{what}: the end is loaded");
    assert_eq!(pad.caret(), t.encode_utf16().count(), "{what}: the caret");
    assert!((LINES - 100..LINES - 3).contains(&top(pad)), "{what}: {} is at the top", top(pad));
}

/// Vim's `G`, `gg`, `30000G` and `:30000` go by the whole file, not by the part loaded.
#[test]
fn vim_keys_go_to_any_line() {
    let l = Large::new("vimgo");
    let pad = l.open_in(&install("vimgo_i", &["vim", "lines"]));
    // Until the lines are counted, one further on can't be found.
    wait_for("the count", || { pad.type_text(&format!("{LINES}G")); (caret(&pad) == LINES).then_some(()) });
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        let to = |keys: &str, n: usize| {
            pad.type_text(keys);
            assert_eq!(caret(&pad), n, "{keys}, wrap {wrap}");
            assert!(top(&pad) <= n && n < top(&pad) + 100, "{keys}: {} is at the top", top(&pad));
        };
        to("gg", 1);
        assert_eq!(top(&pad), 1);
        pad.type_text("G");
        at_the_end(&pad, "G");
        to("30000G", 30_000);
        to("j", 30_001);
        to("20000gg", 20_000);
        to(":40000\r", 40_000);
        to(":1\r", 1);
        pad.type_text(":$\r");
        at_the_end(&pad, ":$");
        to("gg", 1);
        pad.type_text("999999G");
        at_the_end(&pad, "past the last line");

        // Visual mode: the selection is cut to what is loaded, and says so.
        to("30000G", 30_000);
        pad.type_text("vG");
        assert!(status(&pad).starts_with("The selection was cut"), "{}", status(&pad));
        assert!(pad.text().ends_with(&line(LINES)));
        pad.type_text("gg");
        assert!(top(&pad) == 1 && status(&pad).starts_with("The selection was cut"));
        pad.type_text("\u{1b}");
        assert_eq!(caret(&pad), 1);
        // Within what is loaded all of it stays.
        to("gg", 1);
        pad.type_text("4GVgg");
        assert_eq!(send(pad.edit(), 0xB0 /* EM_GETSEL */, 0, 0), (59 * 4) << 16, "lines 1 to 4");
        pad.type_text("\u{1b}");
    }
    pad.type_text(":q\r");
    let mut pad = pad;
    assert_eq!(pad.wait_exit(), 0);
    l.untouched();
}

extern "system" {
    fn GetWindowThreadProcessId(h: isize, pid: *mut u32) -> u32;
    fn GetCurrentThreadId() -> u32;
    fn AttachThreadInput(a: u32, b: u32, attach: i32) -> i32;
    fn SetKeyboardState(keys: *const [u8; 256]) -> i32;
}

/// A key with Ctrl, and perhaps Shift, held down as far as the app can tell.
fn ctrl_key(pad: &Pad, vk: usize, shift: bool) {
    let mut keys = [0u8; 256];
    keys[0x11] = 0x80;
    if shift { keys[0x10] = 0x80; }
    unsafe {
        let (us, app) = (GetCurrentThreadId(), GetWindowThreadProcessId(pad.hwnd as isize, std::ptr::null_mut()));
        assert!(AttachThreadInput(us, app, 1) != 0);
        assert!(SetKeyboardState(&keys) != 0);
        send(pad.edit(), WM_KEYDOWN, vk, 1 | 1 << 24);
        SetKeyboardState(&[0; 256]);
        AttachThreadInput(us, app, 0);
    }
}

/// Ctrl+Home and Ctrl+End go to the file's ends, also with Vim keys on.
#[test]
fn ctrl_home_and_end_reach_the_files_ends() {
    const VK_END: usize = 0x23;
    const VK_HOME: usize = 0x24;
    let l = Large::new("ends");
    let i = Install::with_vim("ends_i");
    for vim in [false, true] {
        let pad = if vim { l.open_in(&i) } else { l.open() };
        for wrap in [false, true] {
            if wrap { pad.command(IDM_WRAP); }
            let what = format!("vim {vim}, wrap {wrap}");
            // From the start, the middle and the end itself.
            ctrl_key(&pad, VK_END, false);
            at_the_end(&pad, &what);
            ctrl_key(&pad, VK_END, false);
            at_the_end(&pad, &what);
            ctrl_key(&pad, VK_HOME, false);
            assert_eq!((caret(&pad), top(&pad)), (1, 1), "{what}");
            go_to(&pad, 30_000);
            ctrl_key(&pad, VK_HOME, false);
            assert_eq!((caret(&pad), top(&pad)), (1, 1), "{what}");
            go_to(&pad, 30_000);
            ctrl_key(&pad, VK_END, true);
            at_the_end(&pad, &format!("Shift, {what}"));
            assert!(status(&pad).starts_with("The selection was cut"), "{what}: {}", status(&pad));
            // Near enough, all of the selection is kept.
            go_to(&pad, 5);
            ctrl_key(&pad, VK_HOME, true);
            assert_eq!(send(pad.edit(), 0xB0 /* EM_GETSEL */, 0, 0), (59 * 4) << 16, "{what}: lines 1 to 4");
            assert_eq!((pad.caret(), top(&pad)), (0, 1), "{what}");
        }
        pad.command(IDM_WRAP);
        close(pad);
    }
    l.untouched();
}

/// The session keeps a large file by its path, with its place, and never
/// the section as its text.
#[test]
fn the_session_keeps_a_large_file_by_its_path() {
    let l = Large::new("sess");
    let i = install("sess_i", &["sessions"]);
    let pad = l.open_in(&i);
    go_to(&pad, 30_000);
    let (at, first) = (caret(&pad), top(&pad));
    pad.command(IDM_NEW);
    pad.type_text("draft");
    close(pad);
    let kept = std::fs::read(i.dir.0.join(".n7e_pad").join("session.n7es")).unwrap();
    assert!(kept.len() < 2000, "{} bytes", kept.len());

    let pad = shown(i.launch("", Some(&l.key)));
    assert_eq!(pad.text(), "draft");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.title(), "big.txt (view only) - n7e_pad");
    assert_eq!((caret(&pad), top(&pad)), (at, first), "the same place");
    pad.type_text("x");
    assert_eq!(status(&pad), REFUSED);
    // Shown when the window closes this time.
    close(pad);
    let pad = shown(i.launch("", Some(&l.key)));
    assert_eq!((pad.title().as_str(), caret(&pad), top(&pad)), ("big.txt (view only) - n7e_pad", at, first));
    close(pad);
    l.untouched();
}

/// Other documents are what they were, and so is the large one on coming
/// back, also when Word Wrap was switched meanwhile.
#[test]
fn a_large_file_beside_other_documents() {
    let l = Large::new("beside");
    let pad = l.open();
    go_to(&pad, 30_000);
    let first = top(&pad);
    pad.command(IDM_NEW);
    assert_eq!((pad.title().as_str(), pad.text().as_str()), ("Untitled - n7e_pad", ""));
    pad.type_text("abc");
    assert_eq!(pad.text(), "abc");
    assert!(pad.can_undo());
    pad.command(IDM_LASTDOC);
    assert_eq!((caret(&pad), top(&pad)), (30_000, first));
    pad.type_text("x");
    assert_eq!(status(&pad), REFUSED);
    pad.command(IDM_LASTDOC);
    pad.command(IDM_WRAP);
    assert_eq!(pad.text(), "abc");
    pad.command(IDM_LASTDOC);
    assert_eq!((caret(&pad), top(&pad)), (30_000, first));
    assert!(pad.text().len() < 70_000);
    pad.type_text("x");
    assert_eq!(status(&pad), REFUSED, "still, in Word Wrap's new control");
    pad.command(IDM_WRAP);
    assert_eq!((caret(&pad), top(&pad)), (30_000, first));

    // Closed: its place is taken by a document that can be changed.
    pad.command(1003);
    assert_eq!(pad.text(), "abc");
    pad.type_text("d");
    assert!(pad.modified());
    pad.close_discarding();
    l.untouched();
}

/// Another program's change is asked about. Yes keeps the place, No leaves
/// nothing unsaved. A file that has become small is then an ordinary one.
#[test]
fn a_change_by_another_program_is_asked_about() {
    let l = Large::new("change");
    let pad = l.open();
    go_to(&pad, 30_000);
    let first = top(&pad);
    let answer = |button| {
        pad.activate();
        let (h, msg) = pad.message_box();
        assert!(msg.ends_with("reload it?"), "{msg}");
        pad.press(h, button);
        wait_for("answered", || (!pad.has_message_box()).then_some(()));
        assert!(pad.responsive());
    };
    let mut b = bytes(1..=LINES + 1);
    std::fs::write(&l.file, &b).unwrap();
    answer(IDNO);
    assert!(!pad.modified());
    assert_eq!(pad.title(), "big.txt (view only) - n7e_pad");
    b = String::from_utf8(b).unwrap().replace("nothing", "changed").into_bytes();
    b.extend_from_slice(b"x");
    // Renamed over it, as many editors save: nothing may hold the file.
    let new = l.dir.file("new.txt", &b);
    std::fs::rename(&new, &l.file).unwrap();
    answer(IDYES);
    assert_eq!((caret(&pad), top(&pad)), (30_000, first));
    assert!(pad.text().contains("changed") && !pad.text().contains("nothing"));

    std::fs::write(&l.file, "small\r\n").unwrap();
    answer(IDYES);
    assert_eq!((pad.title().as_str(), pad.text().as_str()), ("big.txt - n7e_pad", "small\r\n"));
    pad.type_text("x");
    pad.command(IDM_SAVE);
    assert_eq!(std::fs::read(&l.file).unwrap(), b"xsmall\r\n");
    std::fs::write(&l.file, bytes(1..=LINES)).unwrap();
    answer(IDYES);
    assert_eq!(pad.title(), "big.txt (view only) - n7e_pad");
    pad.type_text("x");
    assert_eq!(status(&pad), REFUSED);
    close(pad);
    l.untouched();
}

/// A file that starts as UTF-8 and turns out not to be is shown as ANSI, as
/// a small one would have been.
#[test]
fn bytes_that_are_not_utf8_late_in_the_file_make_it_ansi() {
    if acp() != 1252 { return; } // the bytes below are Windows-1252's
    let l = Large::new("ansi");
    let mut b = bytes(1..=LINES);
    b.extend_from_slice(b"caf\xE9");
    std::fs::write(&l.file, &b).unwrap();
    let pad = l.open();
    wait_for("ANSI", || pad.text().starts_with("0000001 Ã©").then_some(()));
    scroll_bar(&pad, 7);
    assert!(pad.text().ends_with("\r\ncafé"));
    close(pad);
}

/// lines.dll makes room for the whole file's line numbers.
#[test]
fn line_numbers_have_room_for_the_whole_files() {
    let l = Large::new("lines");
    let i = install("lines_i", &["lines"]);
    let strip = |pad: &Pad| { let e = pad.edit(); window_size(e).0 - client_size(e).0 };
    let small = l.dir.file("small.txt", &bytes(1..=10_000));
    let pad = shown(i.launch(&format!("\"{}\"", small.display()), Some(&l.key)));
    let five = strip(&pad);
    close(pad);
    let pad = l.open_in(&i);
    wait_for("room for 48001", || (strip(&pad) == five).then_some(()));
    go_to(&pad, 40_000);
    assert_eq!(strip(&pad), five);
    pad.command(IDM_WRAP);
    assert_eq!(strip(&pad), five, "with Word Wrap's small section too");
    close(pad);
}

/// A part of the file that can't be read for a while only holds up the count.
#[test]
fn the_count_goes_on_once_the_file_can_be_read() {
    let l = Large::new("locked");
    let lock = RangeLock::new(&l.file, 5 << 19, 1 << 19); // its last half MB, for this process alone
    let pad = l.open();
    pad.command_async(IDM_GOTO);
    let dlg = pad.dialog("Go To Line");
    set_text(dlg_item(dlg, 100), &LINES.to_string());
    std::thread::sleep(std::time::Duration::from_millis(700)); // more than one try
    pad.press(dlg, IDOK);
    let warn = pad.dialog("n7e_pad - Goto Line");
    assert!(get_text(dlg_item(warn, 0xFFFF)).contains("still being counted"));
    pad.press(warn, IDCANCEL);
    pad.press(dlg, IDCANCEL);
    wait_for("closed", || pad.find_dialog("Go To Line").is_none().then_some(()));
    drop(lock);
    go_to(&pad, LINES);
    assert_eq!(caret(&pad), LINES);
    close(pad);
}

/// A file that can't be read any more keeps showing what is loaded.
#[test]
fn a_file_that_goes_away_leaves_what_is_loaded() {
    let l = Large::new("gone");
    let pad = l.open();
    let text = pad.text();
    let away: &Path = &l.dir.0.join("away.txt");
    std::fs::rename(&l.file, away).unwrap();
    scroll_bar(&pad, 7);
    assert!(pad.text() == text);
    assert_eq!(status(&pad), "Cannot read the file: it has changed or can't be reached");
    pad.command(IDM_WRAP);
    let part = pad.text();
    assert!(part.len() > 30_000 && part.len() < 70_000 && text.contains(&part), "Word Wrap's new control has a part of it");
    std::fs::rename(away, &l.file).unwrap();
    scroll_bar(&pad, 7);
    assert!(pad.text().ends_with(&line(LINES)));
    close(pad);
}
