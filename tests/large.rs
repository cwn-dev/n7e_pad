//! End-to-end tests of large files (`src/large.rs`): the real exe with
//! `large_file_mb=1` and files of 3 MB, which it then shows a section at a
//! time; and long texts with Word Wrap. Above all, that no part of one is
//! ever taken for the whole, and that no failure costs the user their text.
//! As for gui.rs, they need an interactive desktop session.

mod common;
use common::*;
use std::path::{Path, PathBuf};

const LINES: usize = 48_000;
const WM_VSCROLL: u32 = 0x0115;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_CLEAR: u32 = 0x0303;
const WM_IME_COMPOSITION: u32 = 0x010F;
const GCS_COMPSTR: isize = 0x0008;
const GCS_RESULTSTR: isize = 0x0800;
const WM_MOUSEWHEEL: u32 = 0x020A;
const EM_GETLINECOUNT: u32 = 0x00BA;
const EM_LINEINDEX: u32 = 0x00BB;
const EM_REPLACESEL: u32 = 0x00C2;
const VK_PRIOR: usize = 0x21;
const VK_NEXT: usize = 0x22;
const FIND_EDIT: i32 = 0x480;
const PART: &str = "Only part of the file is loaded: this works in files that are loaded whole";

/// Line `n` (from 1) is 64 bytes of UTF-8 but 59 UTF-16 units, so that a
/// place in the file is never the same number as one in the text. Only some
/// have characters that aren't in the font: the control takes several times as
/// long to lay those out.
fn line(n: usize) -> String { format!("{n:07} {}{}\r\n", if n % 100 < 10 { "é中😀 " } else { "ééééé" }, if n == 100 || n == 40_000 { "a needle in the haystack...................." } else { "nothing to see on this one.................." }) }

fn bytes(lines: std::ops::RangeInclusive<usize>) -> Vec<u8> { lines.map(line).collect::<String>().into_bytes() }

/// Line `n` starts at this byte of the file.
const fn at(n: usize) -> usize { (n - 1) * 64 }

struct Large { dir: TempDir, file: PathBuf, key: String }

impl Drop for Large {
    fn drop(&mut self) { config_delete(&self.key); }
}

impl Large {
    fn new(tag: &str) -> Large {
        let (dir, key) = (TempDir::new(tag), new_key());
        config_set(&key, "large_file_mb", "1");
        let file = dir.file("big.txt", &bytes(1..=LINES));
        std::fs::create_dir(dir.0.join("tmp")).unwrap();
        Large { dir, file, key }
    }
    /// `exe` with this file, and a folder of its own for temporary files.
    fn launch(&self, exe: &Path, args: &str) -> Pad { self.launch_tmp(exe, args, &self.dir.0.join("tmp")) }
    fn launch_tmp(&self, exe: &Path, args: &str, tmp: &Path) -> Pad {
        let tmp = tmp.to_str().unwrap();
        shown(Pad::launch_exe(exe, args, Some(&self.key), None, &[("TMP", tmp), ("TEMP", tmp)]))
    }
    fn args(&self) -> String { format!("\"{}\"", self.file.display()) }
    fn open(&self) -> Pad { self.launch(Path::new(env!("CARGO_BIN_EXE_n7e_pad")), &self.args()) }
    fn open_in(&self, i: &Install) -> Pad { self.launch(&i.exe, &self.args()) }
    fn is(&self, b: &[u8], what: &str) { same(&std::fs::read(&self.file).unwrap(), b, what); }
    fn untouched(&self) { self.is(&bytes(1..=LINES), "the file is as it was"); }
    /// The temporary files there are.
    fn temps(&self) -> Vec<PathBuf> { std::fs::read_dir(self.dir.0.join("tmp")).unwrap().map(|e| e.unwrap().path()).collect() }
}

/// Without printing megabytes.
fn same(got: &[u8], want: &[u8], what: &str) {
    if got == want { return; }
    let i = got.iter().zip(want).take_while(|(a, b)| a == b).count();
    let near = |b: &[u8]| String::from_utf8_lossy(&b[i.saturating_sub(40).min(b.len())..(i + 40).min(b.len())]).into_owned();
    panic!("{what}: {} bytes, not {}; from byte {i} on: {:?}, not {:?}", got.len(), want.len(), near(got), near(want));
}

/// `b` with `new` in place of the `cut` bytes at `at`.
fn splice(b: &mut Vec<u8>, at: usize, cut: usize, new: &str) { b.splice(at..at + cut, new.bytes()); }

/// The document is shown a section at a time.
fn is_large(pad: &Pad) -> bool { child_of_class(pad.hwnd, "ScrollBar").is_some() }

/// Wait for a message box, answer it, and wait until it has gone; what it said.
fn answer(pad: &Pad, button: i32) -> String {
    let (h, msg) = pad.message_box();
    pad.press(h, button);
    wait_for("answered", || (pad.find_dialog("n7e_pad") != Some(h)).then_some(()));
    msg
}

fn undo_all(pad: &Pad) -> usize {
    let mut n = 0;
    while pad.can_undo() { pad.command(IDM_UNDO); n += 1; }
    n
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

/// The number of the first line in view that still has all of it, edited or not.
fn about(pad: &Pad) -> usize {
    let t: Vec<u16> = pad.text().encode_utf16().skip(send(pad.edit(), EM_LINEINDEX, send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), 0)).take(20_000).collect();
    let t = String::from_utf16_lossy(&t);
    let n = t.split(|c: char| !c.is_ascii_digit()).find(|n| n.len() == 7).expect("a line's number");
    n.parse().unwrap()
}

fn key(pad: &Pad, vk: usize) { send(pad.edit(), WM_KEYDOWN, vk, 1); }

fn scroll_bar(pad: &Pad, code: usize) {
    send(pad.hwnd, WM_VSCROLL, code, child_of_class(pad.hwnd, "ScrollBar").expect("the file's scroll bar"));
}

#[repr(C)]
struct ScrollInfo { size: u32, mask: u32, min: i32, max: i32, page: u32, pos: i32, track: i32 }
#[link(name = "user32")]
extern "system" { fn SetScrollInfo(h: isize, bar: i32, si: *const ScrollInfo, redraw: i32) -> i32; }

/// Dragging the scroll bar's thumb takes it to byte `to` of the file.
fn drag_bar(pad: &Pad, to: usize) {
    let bar = child_of_class(pad.hwnd, "ScrollBar").expect("the file's scroll bar");
    unsafe { SetScrollInfo(bar as isize, 2, &ScrollInfo { size: 28, mask: 4, min: 0, max: 0, page: 0, pos: to as i32, track: 0 }, 0) };
    scroll_bar(pad, 5);
}

/// Little is loaded at each step of a drag, to be quick, but never less than
/// fills the window.
#[test]
fn dragging_the_scroll_bar_goes_through_the_file() {
    for wrap in ["false", "true"] {
        let l = Large::new("dragbar");
        config_set(&l.key, "word_wrap", wrap);
        let pad = l.open();
        for n in [2, 20_000, 20_010, 20_100, 47_000, 100, 33_333] {
            drag_bar(&pad, at(n));
            assert_eq!(top(&pad), n, "wrap {wrap}");
            let below = send(pad.edit(), EM_GETLINECOUNT, 0, 0) - top_row(&pad);
            assert!(below > 60, "wrap {wrap}, line {n}: only {below} rows from the top of the view on");
        }
        for code in [4, 8] { scroll_bar(&pad, code); }
        assert_eq!(top(&pad), 33_333, "wrap {wrap}: let go");
        assert!(pad.text().len() < 40_000, "wrap {wrap}: {}", pad.text().len());
        drag_bar(&pad, at(LINES + 1));
        assert!(pad.text().ends_with(&line(LINES)), "wrap {wrap}: the end");
        for code in [4, 8] { scroll_bar(&pad, code); }
        assert!(pad.text().ends_with(&line(LINES)), "wrap {wrap}: the end, let go");
        assert!(!pad.modified());
        close(pad);
        l.untouched();
    }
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

/// Up to the limit a file is held in memory, and so not locked; a byte more and it stays on disk.
#[test]
fn only_a_file_over_the_limit_stays_on_disk() {
    let l = Large::new("limit");
    let mut b = bytes(1..=16_384);
    assert_eq!(b.len(), 1 << 20);
    let p = l.dir.file("at.txt", &b);
    let pad = shown(Pad::launch_with_key(&format!("\"{}\"", p.display()), Some(&l.key)));
    assert_eq!(pad.title(), "at.txt - n7e_pad");
    pad.type_text("x");
    assert!(is_large(&pad) && free(&p), "in memory");
    pad.command(IDM_SAVE);
    b.insert(0, b'x');
    assert!(std::fs::read(&p).unwrap() == b, "saved whole");
    pad.close_discarding();
    // That was the byte more.
    let pad = shown(Pad::launch_with_key(&format!("\"{}\"", p.display()), Some(&l.key)));
    assert_eq!(pad.title(), "at.txt - n7e_pad");
    pad.type_text("x");
    assert!(is_large(&pad) && !free(&p), "on disk");
    pad.command(IDM_UNDO);
    close(pad);
}

/// A text is in the control as long as it is short. One that grows is in
/// memory from then on, with its selection, view and undo history.
#[test]
fn a_text_that_grows_long_is_held_in_memory() {
    let l = Large::new("grows");
    for wrap in ["false", "true"] {
        std::fs::write(&l.file, bytes(1..=1100)).unwrap();
        config_set(&l.key, "word_wrap", wrap);
        let pad = l.open();
        assert!(!is_large(&pad));
        let text = String::from_utf8(bytes(1..=1100)).unwrap();
        go_to(&pad, 700);
        wait_for("line 700", || (caret(&pad) == 700).then_some(()));
        // Typed, as another process can't paste or send EM_REPLACESEL: 64,900 units, and these.
        for _ in 0..7 { pad.type_text(&"y".repeat(100)); }
        assert!(is_large(&pad), "wrap {wrap}");
        let grown = text.replace("0000700 ", &format!("{}0000700 ", "y".repeat(700)));
        assert_eq!(number_at(&pad, pad.caret()), 700, "wrap {wrap}: the caret");
        pad.type_text("z");
        pad.command(IDM_SAVE);
        l.is(grown.replace("y0000700", "yz0000700").as_bytes(), "saved");
        assert!(undo_all(&pad) > 0);
        pad.command(IDM_SAVE);
        l.is(text.as_bytes(), "undone");
        close(pad);
    }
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

/// The caret can be between a CR and its LF (what was between them deleted,
/// say). It is on the line they end, also once it is scrolled out of what is
/// loaded: that crashed a debug build (issue 106).
#[test]
fn a_caret_inside_a_line_break_is_on_the_line_it_ends() {
    let l = Large::new("inbreak");
    let pad = l.open();
    go_to(&pad, 100);
    let i = pad.caret() + 58;
    pad.set_sel(i, i as isize);
    assert_eq!(pad.caret(), i);
    // Another program can have only the length of the status bar's " Ln 100, Col 59".
    let ln = || send(child_of_class(pad.hwnd, "msctls_statusbar32").unwrap(), 0x40C, 1, 0) & 0xFFFF;
    wait_for("the status bar", || (ln() == 15).then_some(()));
    scroll_bar(&pad, 7);
    assert!(top(&pad) > 40_000, "the caret isn't loaded");
    assert_eq!(ln(), 15);
    close(pad);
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
    let i = install("vimgo_i", &["vim", "lines"]);
    let pad = l.open_in(&i);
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

        // Visual mode shows as much of the selection as is loaded, whichever way it goes.
        to("30000G", 30_000);
        pad.type_text("vG");
        assert_eq!(status(&pad), "-- VISUAL --");
        assert!(pad.text().ends_with(&line(LINES)) && all_selected(&pad));
        pad.type_text("gg");
        assert!(top(&pad) == 1 && all_selected(&pad) && status(&pad) == "-- VISUAL --");
        pad.type_text("\u{1b}");
        assert_eq!(caret(&pad), 1);
        pad.type_text("4GVgg");
        assert_eq!(send(pad.edit(), EM_GETSEL, 0, 0), (59 * 4) << 16, "lines 1 to 4");
        pad.type_text("\u{1b}");

        // Searches go on through all of the file, and round its end.
        let to = |keys: &str, n: usize| {
            pad.type_text(keys);
            assert_eq!(number_at(&pad, send(pad.edit(), EM_LINEINDEX, usize::MAX, 0)), n, "{keys}, wrap {wrap}");
        };
        to("gg", 1);
        to("/needle\r", 100);
        assert_eq!(status(&pad), "");
        to("n", 40_000);
        assert_eq!(status(&pad), "");
        to("n", 100);
        assert_eq!(status(&pad), "search hit BOTTOM, continuing at TOP");
        to("N", 40_000);
        assert_eq!(status(&pad), "search hit TOP, continuing at BOTTOM");
        to("30000G?needle\r", 100);
        to("30000G2n", 40_000);
        to("30000G/needle\r", 40_000);
        to("*", 100);
        to("#", 40_000);
        to("v2N", 40_000);
        pad.type_text("\u{1b}/NEVER\r");
        assert_eq!(status(&pad), "E486: Pattern not found: NEVER");
        to("", 40_000);
    }
    // Esc stops one, if it is typed meanwhile.
    pad.type_text("gg/needlf");
    let frozen = Frozen::new(pad.hwnd);
    for (m, w) in [(WM_CHAR, 13), (WM_KEYDOWN, 0x1B)] { post(pad.edit(), m, w, 1); }
    drop(frozen);
    wait_for("the search", || (status(&pad) == "Stopped").then_some(()));
    assert_eq!(caret(&pad), 1);
    pad.type_text(":q\r");
    let mut pad = pad;
    assert_eq!(pad.wait_exit(), 0);
    l.untouched();
}


/// Ctrl+Home and Ctrl+End go to the file's ends, also with Vim keys on.
#[test]
fn ctrl_home_and_end_reach_the_files_ends() {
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
            // From line 30,000, which isn't loaded: all that is, is selected.
            let start = send(pad.edit(), EM_GETSEL, 0, 0) & 0xFFFF;
            assert_eq!(start, 0, "{what}");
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
    assert_eq!(pad.title(), "big.txt - n7e_pad");
    assert_eq!((caret(&pad), top(&pad)), (at, first), "the same place");
    // Shown when the window closes this time.
    close(pad);
    let pad = shown(i.launch("", Some(&l.key)));
    assert_eq!((pad.title().as_str(), caret(&pad), top(&pad)), ("big.txt - n7e_pad", at, first));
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
    key(&pad, 0x28); // Down
    pad.type_text("x");
    pad.command(IDM_LASTDOC);
    pad.command(IDM_WRAP);
    assert_eq!(pad.text(), "abc");
    pad.command(IDM_LASTDOC);
    assert!(pad.text().len() < 70_000);
    assert!(pad.modified() && pad.title() == "*big.txt - n7e_pad", "in Word Wrap's new control too");
    assert_eq!((number_at(&pad, pad.caret()), top(&pad)), (30_001, first), "the same places");
    pad.command(IDM_UNDO);
    assert_eq!((caret(&pad), pad.title().as_str()), (30_001, "big.txt - n7e_pad"));
    pad.command(IDM_WRAP);
    assert_eq!((caret(&pad), top(&pad)), (30_001, first));

    // Closed: its place is taken by the other document.
    pad.command(IDM_CLOSE);
    assert!(!is_large(&pad));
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
    assert_eq!(pad.title(), "big.txt - n7e_pad");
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
    assert!(is_large(&pad) && pad.title() == "big.txt - n7e_pad");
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

/// What was typed and undone before that came out can't be redone: the undo
/// history has it in UTF-8.
#[test]
fn nothing_in_utf8_is_redone_once_the_file_is_ansi() {
    if acp() != 1252 { return; }
    let l = Large::new("ansi_redo");
    let mut b = bytes(1..=LINES);
    b.extend_from_slice(b"caf\xE9");
    std::fs::write(&l.file, &b).unwrap();
    let lock = RangeLock::new(&l.file, (b.len() - 1000) as u32, 1000); // for this process alone
    let pad = l.open();
    pad.type_text("é");
    assert!(pad.text().starts_with("é0000001 é"));
    pad.command(IDM_UNDO);
    assert!(pad.can_redo());
    drop(lock);
    wait_for("ANSI", || pad.text().starts_with("0000001 Ã©").then_some(()));
    pad.command(IDM_REDO);
    assert!(pad.text().starts_with("0000001 Ã©") && !pad.modified(), "{:?}", &pad.text()[..20]);
    pad.type_text("é");
    pad.command(IDM_SAVE);
    b.insert(0, 0xE9);
    l.is(&b, "in ANSI");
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
    assert!(pad.text() == text, "Word Wrap's new control has it too");
    std::fs::rename(away, &l.file).unwrap();
    scroll_bar(&pad, 7);
    assert!(pad.text().ends_with(&line(LINES)));
    close(pad);
}

// ---------------------------------------------------------------- editing

/// Whatever changes the text does to a line of a large file just what it does
/// to that line of a small one: to the text, the selection, the `*` and the
/// undo steps, and to the file when it is saved.
#[test]
fn every_change_is_as_in_a_small_file() {
    let i = install("every_i", &["move_lines"]);
    for wrap in [false, true] {
        let l = Large::new("every");
        if wrap { config_set(&l.key, "word_wrap", "true"); }
        let small = l.dir.file("small.txt", &bytes(19_990..=20_010));
        let (big, little) = (l.open_in(&i), l.launch(&i.exe, &format!("\"{}\"", small.display())));
        assert!(is_large(&big) && !is_large(&little));
        type Op<'a> = (&'a str, &'a dyn Fn(&Pad, usize));
        let replace = |pad: &Pad| {
            pad.command_async(IDM_REPLACE);
            let dlg = pad.dialog("Replace");
            set_text(dlg_item(dlg, FIND_EDIT), "é");
            set_text(dlg_item(dlg, 0x481), "[中]");
            let was = pad.caret();
            pad.press(dlg, 0x400);
            wait_for("found", || (pad.caret() != was).then_some(()));
            pad.press(dlg, 0x400);
            wait_for("replaced", || pad.text().contains("[中]").then_some(()));
            wait_for("found the next", || (pad.caret() > was + 50).then_some(()));
            pad.press(dlg, IDCANCEL);
            wait_for("closed", || pad.find_dialog("Replace").is_none().then_some(()));
        };
        let e = |pad: &Pad| pad.edit();
        let ops: &[Op] = &[
            ("typing", &|p, _| p.type_text("a word 中😀")),
            ("Enter", &|p, _| p.type_text("\r")),
            ("Backspace", &|p, _| p.type_text("\u{8}\u{8}\u{8}")),
            ("Ctrl+Backspace", &|p, _| p.type_text("\u{7F}")),
            ("over a selection", &|p, at| { p.set_sel(at + 9, at as isize + 13); p.type_text("x"); }),
            ("Backspace over the emoji", &|p, at| { p.set_sel(at + 66, at as isize + 66); p.type_text("\u{8}\u{8}"); }),
            ("Tab", &|p, _| p.type_text("\t")),
            ("Tab on lines", &|p, at| { p.set_sel(at, at as isize + 100); p.type_text("\t"); }),
            ("Shift+Tab", &|p, _| p.command(IDM_OUTDENT)),
            ("Delete", &|p, at| { p.set_sel(at, at as isize); key(p, 0x2E); key(p, 0x2E); }),
            ("Delete item", &|p, at| { p.set_sel(at + 5, at as isize + 70); p.command(IDM_DELETE); }),
            ("clear", &|p, at| { p.set_sel(at, at as isize + 3); send(e(p), WM_CLEAR, 0, 0); }),
            ("a paste", &|p, _| { let t: Vec<u16> = "some\r\nlines, é\r\n\0".encode_utf16().collect(); send(e(p), EM_REPLACESEL, 1, t.as_ptr() as isize); }),
            ("Alt+Down", &|p, _| { send(e(p), 0x0104, 0x28, 1 | 1 << 24 | 1 << 29); }),
            ("Alt+Up twice", &|p, _| for _ in 0..2 { send(e(p), 0x0104, 0x26, 1 | 1 << 24 | 1 << 29); }),
            ("Replace", &|p, at| { p.set_sel(at, at as isize); replace(p); }),
            ("undo", &|p, _| p.command(IDM_UNDO)),
            ("undo twice", &|p, _| { p.command(IDM_UNDO); p.command(IDM_UNDO); }),
            ("redo", &|p, _| p.command(IDM_REDO)),
            ("typing on", &|p, _| p.type_text("end")),
        ];
        go_to(&big, 20_000);
        go_to(&little, 11);
        // The text from line 19,990 to 20,010, and where the caret is in it.
        let look = |p: &Pad| {
            let t = p.text();
            let (from, to) = (t.find("0019990 ").unwrap(), t.find("0020010 ").unwrap());
            (t[from..to].to_string(), p.caret() - t[..from].encode_utf16().count(), p.modified(), p.can_redo())
        };
        let start = big.text().find("0020000 ").map(|i| big.text()[..i].encode_utf16().count()).unwrap();
        assert_eq!((big.caret(), little.caret()), (start, 590));
        for (what, op) in ops {
            // The section stays put, as the caret does.
            op(&big, start);
            op(&little, 590);
            assert_eq!(look(&big), look(&little), "{what}, wrap {wrap}");
        }
        // Time/Date isn't the same in both for sure.
        let was = look(&big);
        big.command(IDM_TIMEDATE);
        assert_ne!(look(&big), was);
        big.command(IDM_UNDO);
        assert_eq!(look(&big).0, was.0, "Time/Date undone");

        big.command(IDM_SAVE);
        little.command(IDM_SAVE);
        let edited = [bytes(1..=19_989), std::fs::read(&small).unwrap(), bytes(20_011..=LINES)].concat();
        assert_ne!(edited, bytes(1..=LINES));
        l.is(&edited, "saved");
        assert_eq!((big.title().as_str(), little.title().as_str()), ("big.txt - n7e_pad", "small.txt - n7e_pad"));
        assert!(l.temps().is_empty());

        // From elsewhere in the file: undo comes back to it.
        go_to(&big, 1);
        big.command(IDM_UNDO);
        assert!((19_900..20_010).contains(&about(&big)), "{} is at the top", about(&big));
        let steps = 1 + undo_all(&big);
        assert_eq!(steps, undo_all(&little), "as many steps");
        assert_eq!(look(&big).0, look(&little).0);
        assert!(big.modified(), "not what was saved");
        big.command(IDM_SAVE);
        l.untouched();
        // Not all: the last to redo is the Time/Date.
        for _ in 0..steps { big.command(IDM_REDO); }
        big.command(IDM_SAVE);
        l.is(&edited, "redone");
        close(big);
        little.close_discarding();
    }
}

/// Edits all over the file, each out of the last one's section: they stay,
/// lines are counted with them, Find finds them, and undoing them goes to each.
#[test]
fn edits_stay_when_the_section_moves() {
    for wrap in [false, true] {
        let l = Large::new("stay");
        if wrap { config_set(&l.key, "word_wrap", "true"); }
        let i = install("stay_i", &["lines"]);
        let pad = l.open_in(&i);
        let mut want = bytes(1..=LINES);
        go_to(&pad, 40_000);
        pad.type_text("x\ry");
        splice(&mut want, at(40_000), 0, "x\r\ny");
        go_to(&pad, 20_000);
        let c = pad.caret();
        pad.set_sel(c, c as isize + 59);
        pad.command(IDM_DELETE);
        splice(&mut want, at(20_000), 64, "");
        scroll_bar(&pad, 7);
        ctrl_key(&pad, 0x23, false);
        pad.type_text("the end é");
        want.extend("the end é".bytes());
        go_to(&pad, 1);
        pad.type_text("中😀");
        splice(&mut want, 0, 0, "中😀");

        // The line it was on, as the Go To box suggests, counts all of these.
        assert_eq!(go_to(&pad, 30_000), "1");
        assert_eq!(caret(&pad), 30_001);
        assert_eq!(go_to(&pad, 40_000), "30000");
        assert!(pad.text().split_at(byte_of(&pad, pad.caret())).1.starts_with("y0040000 "));
        assert_eq!(go_to(&pad, LINES + 1), "40000");
        assert_eq!(pad.text().split_at(byte_of(&pad, pad.caret())).1, "the end é", "the last line");
        // Back to each: still there.
        go_to(&pad, 1);
        assert!(pad.text().starts_with("中😀0000001 "));
        go_to(&pad, 20_000);
        assert_eq!(caret(&pad), 20_001);
        pad.command_async(IDM_FIND);
        let dlg = pad.dialog("Find");
        for what in ["y004", "end é"] {
            set_text(dlg_item(dlg, FIND_EDIT), what);
            pad.press(dlg, IDOK);
            wait_for(what, || pad.text()[..byte_of(&pad, pad.caret())].ends_with(what).then_some(()));
        }
        pad.press(dlg, IDCANCEL);

        assert_eq!(pad.title(), "*big.txt - n7e_pad");
        l.untouched();
        pad.command(IDM_SAVE);
        l.is(&want, "saved");
        assert_eq!((pad.title().as_str(), l.temps().len()), ("big.txt - n7e_pad", 0));

        // The last edit first, wherever the view is: 😀, 中, the end, line 20,000, line 40,000.
        pad.command(IDM_UNDO);
        assert!(top(&pad) < 20 && pad.modified());
        let mut n = 1;
        while pad.can_undo() {
            pad.command(IDM_UNDO);
            n += 1;
            let there = pad.text()[..byte_of(&pad, pad.caret())].len();
            assert!(there > 0 || n < 4, "step {n}");
        }
        assert_eq!(top(&pad).max(39_900), top(&pad), "the first edit");
        pad.command(IDM_SAVE);
        l.untouched();
        while pad.can_redo() { pad.command(IDM_REDO); }
        pad.command(IDM_SAVE);
        l.is(&want, "redone");
        // Undone back to what was saved: nothing to save, and nothing asked.
        pad.type_text("z");
        assert!(pad.modified());
        pad.command(IDM_UNDO);
        assert_eq!(pad.title(), "big.txt - n7e_pad");
        close(pad);
        l.is(&want, "as saved");
    }
}

/// The byte of `pad`'s text (UTF-8) that code unit `i` is at.
fn byte_of(pad: &Pad, i: usize) -> usize {
    String::from_utf16_lossy(&pad.text().encode_utf16().take(i).collect::<Vec<_>>()).len()
}

/// What needs all of the text says that it can't be done, and does nothing.
#[test]
fn what_needs_the_whole_file_says_so() {
    let l = Large::new("whole");
    let pad = l.open();
    go_to(&pad, 20_000);
    let text = pad.text();
    set_text(pad.edit(), "x");
    assert_eq!(status(&pad), PART);
    assert!(pad.text() == text && !pad.modified() && !pad.can_undo());
    close(pad);
    l.untouched();
}

/// Vim keys change and save the file; what they'd do to lines that aren't
/// loaded, they don't do to the part that is.
#[test]
fn vim_keys_edit() {
    let l = Large::new("vim");
    let i = install("vim_i", &["vim", "lines"]);
    let pad = l.open_in(&i);
    let mut want = bytes(1..=LINES);
    let go = |n: usize| wait_for("the count", || { pad.type_text(&format!("{n}G")); (caret(&pad).abs_diff(n) < 2).then_some(()) });
    go(30_000);
    pad.type_text("2dd");
    splice(&mut want, at(30_000), 128, "");
    assert_eq!(caret(&pad), 30_002);
    pad.type_text("ggOnew 中😀\u{1b}");
    splice(&mut want, 0, 0, "new 中😀\r\n");
    pad.type_text("40000G");
    assert_eq!(caret(&pad), 40_001, "with a line more and two fewer");
    pad.type_text("cwtext\u{1b}>>");
    let find = |want: &[u8], s: &str| want.windows(s.len()).position(|w| w == s.as_bytes()).unwrap();
    let i = find(&want, "0040001 ");
    splice(&mut want, i, 7, "    text");
    // Same again on the next line.
    pad.type_text("j0.");
    let i = find(&want, "0040002 ");
    splice(&mut want, i, 0, "    ");
    pad.type_text(":w\r");
    l.is(&want, ":w");
    assert!(!pad.modified());

    pad.type_text("\u{1b}uuuuu:w\r");
    l.untouched();
    pad.type_text("x:q!\r");
    let mut pad = pad;
    assert_eq!(pad.wait_exit(), 0);
    l.untouched();
}

/// Vim keys' commands take in as much of the file as they say, loaded or not,
/// each is one undo step, and `u` gives back every byte.
#[test]
fn vim_keys_take_in_the_whole_file() {
    let l = Large::new("vimwhole");
    let i = install("vimwhole_i", &["vim"]);
    let pad = l.open_in(&i);
    let whole = bytes(1..=LINES);
    let text = String::from_utf8(whole.clone()).unwrap();
    // Lines `a` to `b` of it.
    let part = |a: usize, b: usize| &text[at(a)..at(b + 1)];
    let without = |a: usize, b: usize| part(1, a - 1).to_owned() + part(b + 1, LINES);
    let first_on_each = |s: &str| s.split_inclusive('\n').map(|l| l.replacen('é', "E", 1)).collect::<String>();
    // Each save has the lines counted again; until that is done, the last one's number isn't known.
    let to_20000 = |what: &str| {
        // Undoing may have left the caret there already, so the caret alone doesn't tell.
        wait_for("the count", || { pad.type_text("48001G"); (pad.caret() == pad.text().encode_utf16().count() && !status(&pad).contains("still being counted")).then_some(()) });
        pad.type_text("20000G");
        assert_eq!(caret(&pad), 20_000, "{what}");
    };
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        for (keys, want, says) in [
            // Up to the last line's end; without a line break left after it.
            ("dG", text[..at(20_000) - 2].to_owned(), "28002 fewer lines"),
            ("dgg", part(20_001, LINES).to_owned(), "20000 fewer lines"),
            ("30000dd", text[..at(20_000) - 2].to_owned(), "28002 fewer lines"),
            ("25000dd", without(20_000, 44_999), "25000 fewer lines"),
            ("d40000G", without(20_000, 40_000), "20001 fewer lines"),
            ("d/needle\r", text[..at(20_000)].to_owned() + &text[at(40_000) + "0040000 é中😀 a ".len()..], ""),
            ("d?0000100\r", text[..at(100)].to_owned() + part(20_000, LINES), ""),
            (":2,3d\r", without(2, 3), ""),
            (":2,30000d\r", without(2, 30_000), "29999 fewer lines"),
            (":.,+5d\r", without(20_000, 20_005), "6 fewer lines"),
            (":.,$-1d\r", text[..at(20_000)].to_owned(), "28001 fewer lines"), // the last is the empty one after the last line break
            (":%s/ on /-ON-/g\r", text.replace(" on ", "-ON-"), ""),
            (":%s/é/E/g\r", text.replace('é', "E"), ""),
            (":10,40000s/é/E/\r", part(1, 9).to_owned() + &first_on_each(part(10, 40_000)) + part(40_001, LINES), "39991 substitutions on 39991 lines"),
            ("V40000G:s/é/E/\r", part(1, 19_999).to_owned() + &first_on_each(part(20_000, 40_000)) + part(40_001, LINES), "20001 substitutions on 20001 lines"),
            ("V40000Gd", without(20_000, 40_000), "20001 fewer lines"),
            ("v40000Gx", text[..at(20_000)].to_owned() + &text[at(40_000) + 1..], ""),
            ("vggcnew\u{1b}", "new".to_owned() + &text[at(20_000) + 1..], ""),
            ("vgg\u{1b}40000G:'<,'>d\r", part(20_001, LINES).to_owned(), "20000 fewer lines"),
            ("30000GyyggVG\"0p", part(30_000, 30_000).to_owned(), ""),
            ("30000GyGggP", part(30_000, LINES).to_owned() + "\r\n" + &text, ""),
            ("V30000G>", part(1, 19_999).to_owned() + &part(20_000, 30_000).lines().map(|l| format!("    {l}\r\n")).collect::<String>() + part(30_001, LINES), "-- VISUAL LINE --"),
        ].into_iter().enumerate().filter(|(i, _)| !cfg!(debug_assertions) || (i % 2 == 0) == wrap).map(|c| c.1) { // each only once in debug, where it takes a while
            to_20000(&format!("before {keys:?}, wrap {wrap}"));
            pad.type_text(keys);
            if says != "" { assert_eq!(status(&pad), says, "{keys:?}, wrap {wrap}"); }
            pad.type_text("\u{1b}:w\r");
            l.is(want.as_bytes(), &format!("{keys:?}, wrap {wrap}"));
            // More than one step where there is more than one command.
            pad.type_text(if keys.contains('P') { "uu" } else { "u" });
            assert!(!pad.can_undo(), "{keys:?}, wrap {wrap}: one step");
            pad.command(IDM_SAVE);
            l.is(&whole, &format!("u after {keys:?}, wrap {wrap}"));
        }
        // `.` does it again.
        to_20000("before .");
        pad.type_text("40000GdG20000G.:w\r");
        l.is(text[..at(20_000) - 2].as_bytes(), "dG and .");
        pad.type_text("uu");
        pad.command(IDM_SAVE);
        l.is(&whole, "uu");
    }
    close(pad);
}

/// More than fits in a register, or in memory at all, is refused before
/// anything changes; what doesn't need the text there isn't.
#[test]
fn vim_keys_refuse_too_much_text() {
    let l = Large::new("vimtoo");
    let i = install("vimtoo_i", &["vim"]);
    let whole = bytes(1..=80_000);
    std::fs::write(&l.file, &whole).unwrap();
    let pad = l.open_in(&i);
    wait_for("the count", || { pad.type_text("5G"); (caret(&pad) == 5).then_some(()) });
    for keys in ["dG", "yG", "cG", ">G", "gUG", "79000dd", ":5,$d\r", ":%y\r", "d/0079999\r", "vGd", "VGy", "ggVG>", "vGrx"] {
        pad.type_text("5G");
        pad.type_text(keys);
        assert_eq!(status(&pad), "This takes more than 4 MB of the text at once. Nothing was done.", "{keys:?}");
        assert!(!pad.modified() && !pad.can_undo() && free(&l.file), "{keys:?}");
        pad.type_text("\u{1b}\u{1b}");
        pad.type_text("5G\"0P");
        assert_eq!(status(&pad), "E353: Nothing in register 0", "{keys:?}");
    }
    pad.type_text("ggVG:s/nothing/all/\r:w\r");
    l.is(String::from_utf8(whole.clone()).unwrap().replace("nothing", "all").as_bytes(), ":s");
    pad.type_text("u:w\r");
    l.is(&whole, "u");
    close(pad);
}

// ---------------------------------------------------------------- more than is loaded

/// Put `s` in place of the selection, as a program can.
fn replace_sel(pad: &Pad, s: &str) {
    let s: Vec<u16> = s.encode_utf16().chain([0]).collect();
    send(pad.edit(), EM_REPLACESEL, 1, s.as_ptr() as isize);
}

/// Whether all that is loaded is selected, or none of it (some characters mustn't be).
fn all_selected(pad: &Pad) -> bool {
    // EM_GETSEL's answer has 16 bits for each end, and -1 if one doesn't fit.
    let r = send(pad.edit(), EM_GETSEL, 0, 0);
    let n = pad.text().encode_utf16().count();
    r & 0xFFFF == 0 && (n > 0xFFFF || r >> 16 & 0xFFFF == n)
}

/// Select All takes in all of the file, without loading it or moving the view,
/// and what is done to the selection is done to all of it, as one undo step.
#[test]
fn select_all_is_all_of_the_file() {
    let l = Large::new("all");
    let whole = bytes(1..=LINES);
    let pad = l.open();
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        go_to(&pad, 20_000);
        let first = top(&pad);
        for (what, f, left) in [
            ("a letter", &(|p: &Pad| p.type_text("x")) as &dyn Fn(&Pad), "x"),
            ("Backspace", &|p| p.type_text("\u{8}"), ""),
            ("Ctrl+Backspace", &|p| p.type_text("\u{7F}"), ""),
            ("Delete", &|p| key(p, VK_DELETE), ""),
            ("the menu's Delete", &|p| p.command(IDM_DELETE), ""),
            ("Enter", &|p| p.type_text("\r"), "\r\n"),
            ("a pair", &|p| p.type_text("😀"), "😀"),
            ("text put in", &|p| replace_sel(p, "é😀b"), "é😀b"),
        ] {
            pad.command(IDM_SELECTALL);
            assert_eq!(top(&pad), first, "the view stays");
            assert!(all_selected(&pad) && !pad.modified(), "{what}");
            // Through other parts, which are selected as well, and back.
            for code in [7, 6] { scroll_bar(&pad, code); assert!(all_selected(&pad), "{what}"); }
            f(&pad);
            assert_eq!(pad.text(), left, "{what}");
            assert!(pad.modified() && !free(&l.file), "{what}");
            pad.command(IDM_UNDO);
            assert!(!pad.modified() && !pad.can_undo() && free(&l.file), "{what}: one step");
            // As before it: all is selected.
            assert!(all_selected(&pad), "{what}, undone");
            pad.command(IDM_REDO);
            assert_eq!(pad.text(), left, "{what}, redone");
            pad.command(IDM_SAVE);
            l.is(left.as_bytes(), what);
            pad.command(IDM_UNDO);
            pad.command(IDM_SAVE);
            l.is(&whole, what);
            assert!(l.temps().is_empty());
            go_to(&pad, 20_000);
            scroll_bar(&pad, 0);
            scroll_bar(&pad, 1);
        }
        // An IME's text takes the selection's place once there is some (here none),
        // not while it is being put together: Esc may end that.
        pad.command(IDM_SELECTALL);
        for flags in [GCS_COMPSTR, 0] {
            send(pad.edit(), WM_IME_COMPOSITION, 0, flags);
            assert!(all_selected(&pad) && !pad.modified() && free(&l.file), "{flags}");
        }
        send(pad.edit(), WM_IME_COMPOSITION, 0, GCS_RESULTSTR);
        assert!(pad.text().is_empty());
        assert_eq!(undo_all(&pad), 1);
        // What is typed next joins the step, as after a selection in a small file.
        pad.command(IDM_SELECTALL);
        pad.type_text("abc");
        assert_eq!((pad.text().as_str(), undo_all(&pad)), ("abc", 1));
        // An arrow key ends it at the end it points to.
        for (vk, n) in [(VK_LEFT, 1), (VK_RIGHT, LINES + 1)] {
            pad.command(IDM_SELECTALL);
            key(&pad, vk);
            pad.type_text("|");
            let t = pad.text();
            assert!(if n == 1 { t.starts_with("|0000001 ") } else { t.ends_with("..\r\n|") }, "{vk}");
            pad.command(IDM_UNDO);
        }
    }
    close(pad);
    l.untouched();
}

/// A selection from one part of the file to another, however it is made: it
/// stays while the view is elsewhere, its caret stays at its end, and it is
/// what a command takes.
#[test]
fn a_selection_goes_on_past_what_is_loaded() {
    let l = Large::new("wide");
    let whole = bytes(1..=LINES);
    let pad = l.open();
    let without = |from: usize, to: usize| { let mut b = whole.clone(); b.drain(from..to); b };
    let deleted = |want: &[u8], what: &str| {
        pad.type_text("\u{8}");
        pad.command(IDM_SAVE);
        l.is(want, what);
        pad.command(IDM_UNDO);
        pad.command(IDM_SAVE);
        l.is(&whole, "undone");
    };
    let click = |i: usize, shift: bool| if shift { shift_click(&pad, i) } else { click(&pad, i, 0) };
    let top_at = || send(pad.edit(), EM_LINEINDEX, send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), 0);
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        // Shift+Ctrl+End, then a line back; and the other way.
        go_to(&pad, 100);
        ctrl_key(&pad, VK_END, true);
        shift_key(&pad, VK_UP);
        deleted(&without(at(100), at(LINES)), "Shift+Ctrl+End, Shift+Up");
        go_to(&pad, 40_000);
        ctrl_key(&pad, VK_HOME, true);
        for _ in 0..3 { shift_key(&pad, VK_DOWN); }
        shift_key(&pad, VK_RIGHT);
        assert_eq!(pad.caret(), 59 * 3 + 1);
        deleted(&without(at(4) + 1, at(40_000)), "Shift+Ctrl+Home, 3 down, 1 right");
        // Over the place it started from.
        go_to(&pad, 40_000);
        ctrl_key(&pad, VK_HOME, true);
        ctrl_key(&pad, VK_END, true);
        deleted(&without(at(40_000), whole.len()), "there and to the end");

        // Scrolled a long way and back, and then on from there.
        go_to(&pad, 100);
        shift_key(&pad, VK_DOWN);
        for code in [7, 6] { scroll_bar(&pad, code); }
        // (Down would start from the view, as in a small file.)
        shift_key(&pad, VK_RIGHT);
        deleted(&without(at(100), at(101) + 1), "scrolled away and back");

        // Shift and a click in another part; again elsewhere, and then back past the start.
        go_to(&pad, 20_000);
        scroll_bar(&pad, 7);
        let n = top(&pad);
        click(top_at() + 3, true);
        deleted(&without(at(20_000), at(n) + 3), "Shift+click");
        go_to(&pad, 20_000);
        scroll_bar(&pad, 7);
        click(top_at(), true);
        scroll_bar(&pad, 6);
        click(59 * 2, true);
        deleted(&without(at(3), at(20_000)), "and back");
        // A plain click starts afresh, wherever it is.
        go_to(&pad, 20_000);
        scroll_bar(&pad, 6);
        click(59, false);
        shift_key(&pad, VK_RIGHT);
        deleted(&without(at(2), at(2) + 1), "a click");

        // Page after page with Shift, down and some back up.
        go_to(&pad, 16_000);
        let pages = if wrap { 60 } else { 200 };
        for _ in 0..pages { shift_key(&pad, VK_NEXT); }
        for _ in 0..pages / 4 { shift_key(&pad, VK_PRIOR); }
        let n = caret(&pad);
        assert!(n > 16_000 + 500, "{n}");
        deleted(&without(at(16_000), at(n)), "Shift+Page Down");
        assert_eq!(number_at(&pad, pad.caret()), n, "undo gives the selection back, its caret at the same end");

        // Typing goes where the selection was, also with neither end in view.
        go_to(&pad, 1000);
        ctrl_key(&pad, VK_END, true);
        scroll_bar(&pad, 6);
        pad.type_text("é😀");
        assert!(pad.text().ends_with("..\r\né😀") && pad.caret() == pad.text().encode_utf16().count());
        let mut want = whole[..at(1000)].to_vec();
        want.extend("é😀".bytes());
        pad.command(IDM_SAVE);
        l.is(&want, "typed over");
        pad.command(IDM_UNDO);
        pad.command(IDM_SAVE);
        l.is(&whole, "undone");

        // Nothing selected and the caret far away: that is where a key or a command goes.
        go_to(&pad, 30_000);
        scroll_bar(&pad, 6);
        assert_eq!(top(&pad), 1);
        pad.type_text("x");
        assert!((29_900..=30_001).contains(&about(&pad)), "{}", about(&pad));
        scroll_bar(&pad, 6);
        replace_sel(&pad, "y");
        scroll_bar(&pad, 6);
        pad.command(IDM_OUTDENT);
        scroll_bar(&pad, 6);
        key(&pad, VK_DELETE);
        let mut want = whole.clone();
        splice(&mut want, at(30_000), 1, "xy");
        pad.command(IDM_SAVE);
        l.is(&want, "at the caret");
        undo_all(&pad);
        pad.command(IDM_SAVE);
        l.is(&whole, "undone");
    }
    close(pad);
    l.untouched();
}

/// Tab and Shift+Tab on lines that aren't all loaded.
#[test]
fn tab_indents_lines_in_other_parts() {
    let l = Large::new("tabs");
    let whole = bytes(1..=LINES);
    let pad = l.open();
    let indented = |b: &[u8], from: usize, to: usize| {
        let mut v = whole[..at(from)].to_vec();
        for n in from..to { v.extend(b); v.extend(line(n).bytes()); }
        v.extend(&whole[at(to)..]);
        v
    };
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        for backward in [false, true] {
            let what = format!("wrap {wrap}, backward {backward}");
            let from = if wrap { 24_000 } else { 13_000 };
            go_to(&pad, if backward { 27_000 } else { from });
            shift_key(&pad, VK_RIGHT);
            scroll_bar(&pad, 7);
            go_to_view(&pad, if backward { from } else { 27_000 });
            let n = top(&pad);
            shift_click(&pad, send(pad.edit(), EM_LINEINDEX, send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), 0) + 3);
            let (first, last) = if backward { (n, 27_000) } else { (from, n + 1) };
            for k in 1..3 {
                pad.type_text("\t");
                pad.command(IDM_SAVE);
                l.is(&indented(" ".repeat(4 * k).as_bytes(), first, last), &format!("Tab, {what}"));
            }
            pad.command(IDM_OUTDENT);
            pad.command(IDM_SAVE);
            l.is(&indented(b"    ", first, last), &format!("Shift+Tab, {what}"));
            assert_eq!(undo_all(&pad), 3);
            pad.command(IDM_SAVE);
            l.is(&whole, "undone");
            // Undo gave the selection back.
            pad.type_text("x");
            pad.command(IDM_SAVE);
            let (a, b) = if backward { (at(n) + 3, at(27_000)) } else { (at(from), at(n) + 3) };
            let mut want = whole.clone();
            splice(&mut want, a, b - a, "x");
            l.is(&want, &format!("the selection, {what}"));
            undo_all(&pad);
            pad.command(IDM_SAVE);
            l.is(&whole, "undone");
        }
    }
    close(pad);
}

/// A plugin that takes what it is given for all of the text can't put
/// something else in its place; what goes through the control does as typed.
#[test]
fn an_older_plugin_does_no_harm() {
    let l = Large::new("older");
    let i = install("older_i", &["testplug"]);
    let whole = bytes(1..=LINES);
    let pad = l.open_in(&i);
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        go_to(&pad, 20_000);
        pad.type_text("^");
        assert!(status(&pad) == PART && !pad.modified() && !pad.can_undo(), "{}", status(&pad));
        ctrl_key(&pad, VK_END, true);
        pad.type_text("^");
        assert!(status(&pad) == PART && !pad.modified() && !pad.can_undo(), "{}", status(&pad));
        pad.type_text("!");
        pad.command(IDM_SAVE);
        let mut want = whole[..at(20_000)].to_vec();
        want.push(b'?');
        l.is(&want, "typed over the selection");
        assert_eq!(undo_all(&pad), 1);
        pad.command(IDM_SAVE);
        l.is(&whole, "undone");
    }
    close(pad);
}

/// Alt+Up and Alt+Down (move_lines.dll) move lines that go on past what is loaded.
#[test]
fn alt_arrows_move_lines_in_other_parts() {
    let l = Large::new("moves");
    let i = install("moves_i", &["move_lines"]);
    let whole = bytes(1..=LINES);
    let pad = l.open_in(&i);
    let alt = |vk: usize| { send(pad.edit(), 0x0104 /* WM_SYSKEYDOWN */, vk, 1 | 1 << 24 | 1 << 29); };
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        for backward in [false, true] {
            let what = format!("wrap {wrap}, backward {backward}");
            let from = if wrap { 24_000 } else { 13_000 };
            go_to(&pad, if backward { 27_000 } else { from });
            shift_key(&pad, VK_RIGHT);
            go_to_view(&pad, if backward { from } else { 27_000 });
            let n = top(&pad);
            shift_click(&pad, send(pad.edit(), EM_LINEINDEX, send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), 0) + 3);
            let (first, last) = if backward { (n, 27_000 - 1) } else { (from, n) };
            // The lines `first` to `last`, `by` lines from where they were.
            let moved = |by: isize| {
                let mut v: Vec<Vec<u8>> = whole.chunks(64).map(|l| l.to_vec()).collect();
                if by < 0 { v[first - 2..last].rotate_left(1); } else { v[first - 1..last + by as usize].rotate_right(by as usize); }
                v.concat()
            };
            let mut at_ = 0;
            for (vk, by) in [(VK_DOWN, 1), (VK_DOWN, 2), (VK_UP, 1), (VK_UP, 0), (VK_UP, -1)] {
                alt(vk);
                pad.command(IDM_SAVE);
                l.is(&moved(by), &format!("{by} lines, {what}"));
                at_ += 1;
            }
            // The selection has moved with them.
            pad.type_text("x");
            pad.command(IDM_SAVE);
            let mut want = moved(-1);
            let (a, b) = if backward { (at(first - 1) + 3, at(last)) } else { (at(first - 1), at(last - 1) + 3) };
            splice(&mut want, a, b - a, "x");
            l.is(&want, &format!("the selection, {what}"));
            assert_eq!(undo_all(&pad), at_ + 1);
            pad.command(IDM_SAVE);
            l.is(&whole, "undone");
        }
        // At the file's ends nothing moves; the caret's line does everywhere else.
        ctrl_key(&pad, VK_HOME, false);
        alt(VK_UP);
        ctrl_key(&pad, VK_END, false);
        alt(VK_DOWN);
        assert!(!pad.can_undo());
        go_to(&pad, 40_000);
        for _ in 0..3 { alt(VK_UP); }
        pad.command(IDM_SAVE);
        let mut want = whole.clone();
        want[at(39_997)..at(40_001)].rotate_right(64);
        l.is(&want, "one line");
        undo_all(&pad);
        pad.command(IDM_SAVE);
    }
    close(pad);
}

/// Have line `n` or one close before it at the top of the view, with the caret where it is.
fn go_to_view(pad: &Pad, n: usize) {
    for _ in 0..20_000 {
        let now = top(pad);
        if now.abs_diff(n) < 40 { return; }
        let by = if now < n { (n - now) / 2 + 1 } else { (now - n) / 2 + 1 } as isize;
        send(pad.edit(), EM_LINESCROLL, 0, if now < n { by } else { -by });
    }
    panic!("never at {n}");
}

fn shift_click(pad: &Pad, i: usize) { holding(pad, &[VK_SHIFT], || click(pad, i, 4)); }

/// Press and let go of the mouse button at character `i`.
fn click(pad: &Pad, i: usize, keys: usize) {
    let v = send(pad.edit(), EM_POSFROMCHAR, i, 0);
    let at = ((v >> 16 & 0xFFFF) + 2) << 16 | v & 0xFFFF;
    send(pad.edit(), WM_LBUTTONDOWN, 1 | keys, at as isize);
    send(pad.edit(), WM_LBUTTONUP, keys, at as isize);
}

/// What would need more text in memory than a file loaded whole may have is
/// refused before anything changes, or the clipboard does.
#[test]
fn too_much_text_is_refused() {
    let l = Large::new("toomuch");
    let whole = bytes(1..=80_000);
    std::fs::write(&l.file, &whole).unwrap();
    let i = install("toomuch_i", &["move_lines"]);
    let pad = l.open_in(&i);
    go_to(&pad, 5);
    ctrl_key(&pad, VK_END, true);
    let copied = "The selection is too long to copy: more than 4 MB. Nothing was copied.";
    let shifted = "This is too much text to do that with at once. Nothing was changed.";
    let e = pad.edit();
    let ctrl = |vk: usize| ctrl_key(&pad, vk, false);
    for (what, act, why) in [
        ("Copy", &(|| { send(e, 0x0301 /* WM_COPY */, 0, 0); }) as &dyn Fn(), copied),
        ("Ctrl+C", &|| pad.type_text("\u{3}"), copied),
        ("Ctrl+Insert", &|| ctrl(0x2D), copied),
        ("Cut", &|| { send(e, 0x0300 /* WM_CUT */, 0, 0); }, copied),
        ("Ctrl+X", &|| pad.type_text("\u{18}"), copied),
        ("Shift+Delete", &|| shift_key(&pad, VK_DELETE), copied),
        ("Tab", &|| pad.type_text("\t"), shifted),
        ("Shift+Tab", &|| pad.command(IDM_OUTDENT), shifted),
        ("Alt+Up", &|| { send(e, 0x0104 /* WM_SYSKEYDOWN */, VK_UP, 1 | 1 << 24 | 1 << 29); }, "This takes more than 4 MB of the text at once. Nothing was done."),
    ] {
        key(&pad, 0x10); // Shift alone: takes the last message away
        act();
        assert_eq!(status(&pad), why, "{what}");
        assert!(!pad.modified() && !pad.can_undo() && all_selected(&pad), "{what}");
        assert!(free(&l.file), "{what}");
    }
    // What doesn't need it there is done all the same. After a save there is
    // nowhere left to have it from, so that step goes, and it says so.
    pad.type_text("x");
    let mut want = whole[..at(5)].to_vec();
    want.push(b'x');
    pad.command(IDM_UNDO);
    assert!(!pad.modified());
    pad.command(IDM_REDO);
    pad.command(IDM_SAVE);
    l.is(&want, "typed over");
    assert!(!pad.can_undo());
    assert_eq!(status(&pad), "What was replaced or deleted before the save is too much to keep: undo stops there");
    close(pad);
}

/// Replace All goes through all of the file, wherever a match is, as one undo step.
#[test]
fn replace_all_replaces_throughout() {
    let l = Large::new("replall");
    let whole = String::from_utf8(bytes(1..=LINES)).unwrap();
    let i = install("replall_i", &["regex", "lines"]);
    let pad = l.open_in(&i);
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        go_to(&pad, 20_000);
        for (regex, case, find, with, want) in [
            (false, false, "NOTHING TO", "x", whole.replace("nothing to", "x")),
            (false, true, "é", "中😀é", whole.replace('é', "中😀é")),
            (false, false, "......", "", whole.replace("......", "")),
            (false, true, "0", "00", whole.replace('0', "00")),
            (true, true, r"(\d{7}) (.*)\r\n(\d+)", "$3 $1", {
                // Two lines at a time, so half of them cross what would be a part's edge.
                let mut v = String::new();
                for n in (1..LINES).step_by(2) { v += &format!("{:07} {n:07}{}", n + 1, &line(n + 1)[7..]); }
                v
            }),
            (true, false, "^", "> ", (1..=LINES).map(|n| format!("> {}", line(n))).collect::<String>() + "> "),
        ] {
            let what = format!("{find}, wrap {wrap}");
            let dlg = pad.find_dialog("Replace").unwrap_or_else(|| { pad.command_async(IDM_REPLACE); pad.dialog("Replace") });
            for (id, on) in [(0x7E00, regex), (0x411, case)] {
                send(dlg_item(dlg, id), BM_SETCHECK, on as usize, 0);
                pad.press(dlg, id);
            }
            press_replace_all(&pad, find, with);
            wait_for(&what, || { assert!(!pad.has_message_box(), "{what}: {}", pad.message_box().1); pad.modified().then_some(()) });
            assert_eq!((pad.caret(), top_row(&pad), status(&pad).as_str()), (0, 0, ""), "{what}: at the start");
            pad.command(IDM_SAVE);
            l.is(want.as_bytes(), &what);
            pad.command(IDM_UNDO);
            assert!(!pad.can_undo(), "{what}: one step");
            pad.command(IDM_SAVE);
            l.is(whole.as_bytes(), &what);
            pad.command(IDM_REDO);
            pad.command(IDM_SAVE);
            l.is(want.as_bytes(), &what);
            pad.command(IDM_UNDO);
            pad.command(IDM_SAVE);
            l.untouched();
            assert!(l.temps().is_empty());
        }
        // With edits of its own before it, and one after.
        go_to(&pad, 30_000);
        pad.type_text("nothing at all");
        let dlg = pad.dialog("Replace");
        send(dlg_item(dlg, 0x7E00), BM_SETCHECK, 0, 0);
        pad.press(dlg, 0x7E00);
        press_replace_all(&pad, "nothing", "$1");
        wait_for("replaced", || pad.text().contains("$1").then_some(()));
        go_to(&pad, 2);
        pad.type_text("nothing");
        pad.command(IDM_SAVE);
        let mut want: Vec<String> = whole.split_inclusive('\n').map(str::to_string).collect();
        want[29_999].insert_str(0, "nothing at all");
        for s in &mut want { *s = s.replace("nothing", "$1"); }
        want[1].insert_str(0, "nothing");
        l.is(want.concat().as_bytes(), "with other edits");
        assert_eq!(undo_all(&pad), 3 + 2, "two words more");
        pad.command(IDM_SAVE);
        l.untouched();
    }
    // Nothing is found, or the pattern is wrong.
    for (find, says) in [("NEVER", "Cannot find \"NEVER\""), ("(", "")] {
        send(dlg_item(pad.dialog("Replace"), 0x7E00), BM_SETCHECK, says.is_empty() as usize, 0);
        pad.press(pad.dialog("Replace"), 0x7E00);
        press_replace_all(&pad, find, "x");
        let msg = answer(&pad, IDCANCEL);
        assert!(msg == says || says.is_empty() && !msg.contains("Cannot find"), "{msg}");
        assert!(!pad.modified() && !pad.can_undo() && free(&l.file));
    }
    close_dialog(&pad);
    close(pad);
    l.untouched();
}

fn top_row(pad: &Pad) -> usize { send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0) }


/// Replace All shows how far it is, and Esc, an edit or anything else that
/// ends it leaves the file as it was: never half of it replaced.
#[test]
fn replace_all_stops_with_nothing_done() {
    let l = Large::new("replstop");
    // Enough for it to take a while, and other messages to get in between.
    let whole = bytes(1..=LINES).repeat(if cfg!(debug_assertions) { 2 } else { 10 });
    std::fs::write(&l.file, &whole).unwrap();
    config_set(&l.key, "find_mode", "true");
    let i = install("replstop_i", &["regex"]);
    let pad = l.open_in(&i);
    let replacing = || {
        let dlg = press_replace_all(&pad, r"\w+ nothing", "all");
        wait_for("replacing", || (status(&pad).starts_with("Replacing, ") && status(&pad).ends_with("% (Esc stops)")).then_some(()));
        assert!(!free(&l.file), "locked meanwhile");
        dlg
    };
    let stopped = |what: &str| {
        assert_eq!(status(&pad), "Replace All was stopped: nothing was replaced", "{what}");
        assert!(!pad.modified() && !pad.can_undo() && free(&l.file), "{what}");
        l.is(&whole, what);
    };
    replacing();
    // It can be looked through meanwhile.
    scroll_bar(&pad, 7);
    assert!(pad.text().ends_with(&line(LINES)) && status(&pad).starts_with("Replacing"));
    key(&pad, 0x1B);
    stopped("Esc in the text");
    replacing();
    close_dialog(&pad);
    stopped("Esc in the dialog");
    replacing();
    close_dialog(&pad);
    // An edit wins, and is all there is.
    replacing();
    pad.type_text("x");
    assert!(pad.modified());
    assert_eq!(undo_all(&pad), 1);
    assert!(free(&l.file) && !pad.modified());
    // Saving, another document, closing.
    replacing();
    pad.command(IDM_SAVE);
    stopped("Save");
    replacing();
    pad.command(IDM_NEW);
    assert!(pad.text().is_empty() && !status(&pad).starts_with("Replacing"));
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(free(&l.file));
    pad.command(IDM_LASTDOC);
    assert!(!pad.modified() && !pad.can_undo());
    replacing();
    close(pad);
    l.is(&whole, "closed");
}

/// Dragging with the mouse past the window's edge selects on and on.
#[test]
fn a_mouse_drag_selects_through_the_file() {
    let l = Large::new("drag");
    let whole = bytes(1..=LINES);
    let pad = l.open();
    for wrap in [false, true] {
        if wrap { pad.command(IDM_WRAP); }
        go_to(&pad, 16_300);
        let from = top(&pad);
        let height = client_size(pad.edit()).1 as isize;
        send(pad.edit(), WM_LBUTTONDOWN, 1, 2 << 16);
        for i in 0..3000 {
            send(pad.edit(), WM_MOUSEMOVE, 1, (height + 60) << 16 | i & 1);
            if top(&pad) > 16_600 { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        send(pad.edit(), WM_MOUSEMOVE, 1, 30 << 16);
        let i = pad.caret();
        send(pad.edit(), WM_LBUTTONUP, 0, 30 << 16);
        let n = number_at(&pad, i);
        assert!(n > 16_600, "{n}");
        pad.type_text("x");
        let mut want = whole.clone();
        splice(&mut want, at(from), at(n) - at(from), "x");
        pad.command(IDM_SAVE);
        l.is(&want, "dragged");
        pad.command(IDM_UNDO);
        pad.command(IDM_SAVE);
        l.is(&whole, "undone");
    }
    close(pad);
}

// ---------------------------------------------------------------- the lock

/// Whether another program can write to `p`, and rename over it, now; it can read it.
fn free(p: &Path) -> bool {
    assert!(std::fs::read(p).is_ok(), "others can read it");
    let write = std::fs::OpenOptions::new().write(true).open(p).is_ok();
    let away = p.with_extension("away");
    let rename = std::fs::rename(p, &away).is_ok();
    if rename { std::fs::rename(&away, p).unwrap(); }
    assert_eq!(write, rename);
    write
}

/// While it has unsaved edits, and only then, no other program can change the file.
#[test]
fn a_file_with_unsaved_edits_is_locked() {
    let l = Large::new("lock");
    let pad = l.open();
    go_to(&pad, 30_000);
    // The dialog closes first, and `free` renames the file: gone just then, it can't be read there.
    wait_for("line 30,000", || (caret(&pad) == 30_000).then_some(()));
    assert!(free(&l.file), "only looked at");
    pad.type_text("x");
    assert!(!free(&l.file));
    pad.command(IDM_UNDO);
    assert!(free(&l.file), "undone");
    pad.command(IDM_REDO);
    assert!(!free(&l.file), "redone");
    pad.type_text("\u{8}");
    assert!(free(&l.file), "the same text again, however it came to be");
    pad.type_text("y");
    pad.command(IDM_SAVE);
    assert!(free(&l.file), "saved");
    pad.type_text("z");
    // Hidden, it keeps its lock.
    pad.command(IDM_NEW);
    assert!(!free(&l.file), "hidden");
    pad.type_text("abc");
    pad.command(IDM_UNDO);
    pad.command(IDM_WRAP);
    assert!(!free(&l.file), "hidden, Word Wrap");
    pad.command(IDM_LASTDOC);
    assert!(!free(&l.file) && pad.modified());
    // Closed without saving.
    pad.command_async(IDM_CLOSE);
    assert!(answer(&pad, IDNO).contains("big.txt"));
    wait_for("closed, and the file free", || (!is_large(&pad) && free(&l.file)).then_some(()));
    let mut want = bytes(1..=LINES);
    splice(&mut want, at(30_000), 0, "y");
    l.is(&want, "only what was saved");
    close(pad);
}

/// A key or a command that finds nothing to change leaves the file free.
#[test]
fn what_changes_nothing_leaves_the_file_free() {
    let l = Large::new("nothing");
    let i = install("nothing_i", &["regex"]);
    let mut b = b"\r\n\r\n\r\n".to_vec();
    b.extend_from_slice(&bytes(1..=LINES));
    std::fs::write(&l.file, &b).unwrap();
    let pad = l.open_in(&i);
    let check = |what: &str| {
        assert!(!pad.modified() && !pad.can_undo(), "{what}");
        assert!(free(&l.file), "{what}");
    };
    pad.type_text("\u{7F}");
    check("Ctrl+Backspace at the start of the file");
    pad.set_sel(0, 4);
    pad.type_text("\t");
    check("Tab on empty lines");
    send(pad.edit(), WM_CHAR, 0xD83D, 1);
    check("half a character");
    go_to(&pad, 30_000);
    pad.command(IDM_OUTDENT);
    check("Shift+Tab on a line that isn't indented");
    for regex in [false, true] {
        pad.command_async(IDM_REPLACE);
        let dlg = pad.dialog("Replace");
        set_text(dlg_item(dlg, FIND_EDIT), "zzz");
        if regex {
            send(dlg_item(dlg, 0x7E00), 0x00F1 /* BM_SETCHECK */, 1, 0);
            send(dlg, WM_COMMAND, 0x7E00, 0);
        }
        pad.press(dlg, 0x400);
        assert!(answer(&pad, IDCANCEL).contains("Cannot find"));
        pad.press(dlg, IDCANCEL);
        wait_for("closed", || pad.find_dialog("Replace").is_none().then_some(()));
        check(if regex { "Replace with no match, Regex mode" } else { "Replace with no match" });
    }
    pad.type_text("x");
    assert!(!free(&l.file));
    pad.command(IDM_UNDO);
    close(pad);
    l.is(&b, "as it was");
}

/// Give `p` another time, which a lock doesn't keep others from.
fn touch(p: &Path) {
    use std::os::windows::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().access_mode(0x0100 /* FILE_WRITE_ATTRIBUTES */).open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
}

/// A drive that is taken out, or a share that drops, ends the lock without a
/// word. What another program has then made of the file isn't taken for the
/// text that was locked: a save would mix the two.
#[test]
fn a_lock_that_has_ended_vouches_for_nothing() {
    let l = Large::new("unplugged");
    let pad = l.open();
    go_to(&pad, 30_000);
    pad.type_text("mine ");
    let mut want = bytes(1..=LINES);
    splice(&mut want, at(30_000), 0, "mine ");
    let check = |b: &[u8]| {
        l.is(b, "saved");
        assert!(!pad.modified() && free(&l.file));
    };
    // Still locked: only its time is another, so there is nothing to ask,
    // whether coming back finds it or saving does.
    for back in [true, false] {
        pad.deactivate();
        touch(&l.file);
        if back {
            pad.activate();
            std::thread::sleep(std::time::Duration::from_millis(500));
            assert!(!pad.has_message_box() && !free(&l.file));
        }
        pad.command_async(IDM_SAVE);
        wait_for("saved", || { assert!(!pad.has_message_box()); (!pad.modified()).then_some(()) });
        check(&want);
        pad.type_text("again ");
        splice(&mut want, at(30_000) + 5, 0, "again ");
    }

    // Out and in again, with nothing changed: it goes on.
    pad.type_text("and ");
    splice(&mut want, at(30_000) + 17, 0, "and ");
    pad.unplug(&l.file);
    assert!(free(&l.file));
    pad.type_text("more ");
    splice(&mut want, at(30_000) + 21, 0, "more ");
    assert!(!free(&l.file), "locked again");
    pad.unplug(&l.file);
    pad.command(IDM_SAVE);
    check(&want);

    // Changed meanwhile, to the same size.
    pad.type_text("unsaved ");
    pad.deactivate();
    pad.unplug(&l.file);
    want[..7].copy_from_slice(b"changed");
    std::thread::sleep(std::time::Duration::from_millis(20)); // a new write time
    std::fs::write(&l.file, &want).unwrap();
    pad.activate();
    let msg = answer(&pad, IDNO);
    assert!(msg.contains("lose your changes") && msg.contains("can't be saved any more, not even as another file"), "{msg}");
    assert!(pad.modified() && pad.text().contains("more unsaved 0030000"));
    pad.command_async(IDM_SAVE);
    let msg = answer(&pad, IDCANCEL);
    assert!(msg.contains("another program has changed the file") && msg.contains("still here, unsaved"), "{msg}");
    let to = l.dir.0.join("other.txt");
    save_as(&pad, &to, None);
    assert!(answer(&pad, IDCANCEL).contains("another program has changed the file"));
    assert!(!to.exists());
    l.is(&want, "theirs");
    assert!(l.temps().is_empty());

    // Once more, found by saving: it asks before anything else, and Yes gives theirs.
    pad.hold_file_checks(); // or the watcher may ask first
    want[..7].copy_from_slice(b"another");
    std::fs::write(&l.file, &want).unwrap();
    pad.command_async(IDM_SAVE);
    let msg = answer(&pad, IDYES);
    assert!(msg.contains("lose your changes") && msg.contains("can't be saved any more"), "{msg}");
    wait_for("reloaded", || (!pad.modified()).then_some(()));
    assert!(!pad.text().contains("unsaved "));
    l.is(&want, "theirs");
    close(pad);
}

/// A file that can't be locked, or isn't what is shown any more, takes no
/// edits, and says why.
#[test]
fn a_file_in_use_or_changed_takes_no_edits() {
    let l = Large::new("inuse");
    let pad = l.open();
    go_to(&pad, 30_000);
    let text = pad.text();
    let refused = |what: &str, why: &str, act: &dyn Fn()| {
        key(&pad, 0x10); // Shift alone: takes the last message away
        assert_eq!(status(&pad), "", "before {what}");
        act();
        assert_eq!(status(&pad), format!("This can't be changed: {why}"), "{what}");
        assert!(pad.text() == text && !pad.modified() && !pad.can_undo(), "{what}");
        assert_eq!(pad.title(), "big.txt - n7e_pad", "{what}");
    };
    let writer = std::fs::OpenOptions::new().append(true).open(&l.file).unwrap();
    let in_use = "another program has the file open for writing";
    let w: Vec<u16> = "x\0".encode_utf16().collect();
    refused("typing", in_use, &|| pad.type_text("x"));
    refused("Ctrl+Backspace", in_use, &|| pad.type_text("\u{7F}"));
    refused("Delete", in_use, &|| key(&pad, 0x2E));
    refused("EM_REPLACESEL", in_use, &|| { send(pad.edit(), EM_REPLACESEL, 1, w.as_ptr() as isize); });
    refused("Time/Date", in_use, &|| pad.command(IDM_TIMEDATE));
    let at_ = pad.caret();
    refused("Tab on a line", in_use, &|| { pad.set_sel(at_, at_ as isize + 7); pad.type_text("\t"); });
    pad.set_sel(at_, at_ as isize);
    drop(writer);
    assert_eq!(caret(&pad), 30_000);
    pad.type_text("x");
    assert!(pad.modified());
    pad.command(IDM_UNDO);

    // Changed meanwhile, and not asked about yet: the edit asks.
    pad.deactivate();
    let mut b = bytes(1..=LINES);
    b[at(30_000)..][..7].copy_from_slice(b"changed");
    std::thread::sleep(std::time::Duration::from_millis(20)); // a new write time
    std::fs::write(&l.file, &b).unwrap();
    for button in [IDNO, IDYES] {
        post(pad.edit(), WM_CHAR, b'x' as usize, 1);
        let msg = answer(&pad, button);
        assert!(msg.contains("changed by another program"), "{msg}");
        let no = "This can't be changed: another program has changed the file";
        if button == IDNO { wait_for("refused", || (status(&pad) == no).then_some(())); }
        assert!(!pad.modified() && !pad.can_undo());
    }
    wait_for("reloaded", || pad.text().contains("changed é").then_some(()));
    l.is(&b, "not ours to change");
    pad.type_text("x");
    assert!(pad.modified());
    pad.command(IDM_UNDO);
    close(pad);
}

// ---------------------------------------------------------------- saving

fn encoded(s: &str, enc: &str) -> Vec<u8> {
    match enc {
        "ANSI" => s.chars().map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }).collect(),
        "UTF-16 LE" => s.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        "UTF-16 BE" => s.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        _ => s.as_bytes().to_vec(),
    }
}

/// In every encoding, what isn't edited is saved byte for byte, NULs and lone
/// line breaks included, and what is, in that encoding.
#[test]
fn every_encoding_is_kept() {
    if acp() != 1252 { return; } // the ANSI bytes are Windows-1252's
    let line = |n: usize| format!("{n:07} é{}nothing to see on this one\r\n", if n > 5000 { "\0\r\n\n\r" } else { " " });
    for (enc, bom) in [("ANSI", &b""[..]), ("UTF-8", b""), ("UTF-8 with BOM", b"\xEF\xBB\xBF"), ("UTF-16 LE", b"\xFF\xFE"), ("UTF-16 BE", b"\xFE\xFF")] {
        let l = Large::new("encs");
        let part = |r: std::ops::RangeInclusive<usize>| encoded(&r.map(line).collect::<String>(), enc);
        let all = [bom, &part(1..=40_000)].concat();
        std::fs::write(&l.file, &all).unwrap();
        let pad = l.open();
        assert!(is_large(&pad), "{enc}");
        // Line 5000 and before have one break each, the ones after four.
        go_to(&pad, 5000 + 10_000 * 4 + 1);
        assert_eq!(caret(&pad), 15_001, "{enc}");
        let typed = if enc == "ANSI" { "é\r" } else { "é中😀\r" };
        pad.type_text(typed);
        pad.command(IDM_SAVE);
        let want = [bom, &part(1..=15_000), &encoded(&typed.replace('\r', "\r\n"), enc), &part(15_001..=40_000)].concat();
        l.is(&want, enc);
        // Edited, a line's NULs become spaces, as in any file that is loaded whole.
        undo_all(&pad);
        pad.command(IDM_SAVE);
        l.is(&all, enc);
        close(pad);
    }
}

fn save_as(pad: &Pad, to: &Path, encoding: Option<&str>) {
    pad.command_async(IDM_SAVEAS);
    let dlg = pad.dialog("Save As");
    if let Some(e) = encoding { choose_encoding(dlg, e); }
    // The box has the file's own name. Text that is only set doesn't count
    // over that, as typing does: so type the last character.
    // Explorer's "Hide extensions for known file types", which is on by default,
    // takes the extension off there.
    let own = pad.title().trim_start_matches('*').split(" - ").next().unwrap().to_string();
    let stem = Path::new(&own).file_stem().unwrap().to_str().unwrap();
    let boxes = || descendants(dlg).into_iter().filter(|&h| style(h) & 0x1000_0000 != 0);
    let name = wait_for_or(
        || format!("{own:?} or {stem:?} in Save As, which shows {:?}", boxes().map(|h| (class_of(h), try_get_text(h))).collect::<Vec<_>>()),
        || boxes().find(|&h| try_get_text(h).is_some_and(|t| t == own || t == stem)));
    let edit = descendants(name).pop().unwrap_or(name);
    let (start, last) = to.to_str().unwrap().split_at(to.to_str().unwrap().len() - 1);
    set_text(edit, start);
    send(edit, EM_SETSEL, start.len(), start.len() as isize);
    send(edit, WM_CHAR, last.as_bytes()[0] as usize, 1);
    assert_eq!(get_text(edit), to.to_str().unwrap());
    post(dlg, WM_COMMAND, IDOK as usize, 0);
}

/// Characters that ANSI doesn't have: asked about, as in a small file.
#[test]
fn saving_as_ansi_asks_first() {
    if acp() != 1252 { return; }
    let l = Large::new("lossy");
    let ansi = encoded(&(1..=LINES).map(|n| format!("{n:07} caf\u{E9}, and nothing to see on this one ..................\r\n")).collect::<String>(), "ANSI");
    std::fs::write(&l.file, &ansi).unwrap();
    let size = ansi.len() / LINES;
    let pad = l.open();
    go_to(&pad, 30_000);
    pad.type_text("a中b");
    assert!(number_at(&pad, pad.caret()) == 30_000 && pad.text().contains("a中b0030000"));
    let ask = |button| {
        pad.command_async(IDM_SAVE);
        assert!(answer(&pad, button).contains("can't be saved in the ANSI encoding"));
        assert!(pad.responsive());
    };
    ask(IDCANCEL);
    assert!(pad.modified());
    l.is(&ansi, "not saved");
    // As ANSI anyway: the text shown is then what was saved.
    ask(IDNO);
    wait_for("saved", || (!pad.modified()).then_some(()));
    let with = |s: &[u8]| [&ansi[..29_999 * size], s, &ansi[29_999 * size..]].concat();
    l.is(&with(b"a?b"), "with a ?");
    assert!(pad.text().contains("a?b0030000"));
    assert!(!pad.can_undo(), "the history had what was lost");
    // As UTF-8 instead: all of the file.
    pad.type_text("中");
    ask(IDYES);
    wait_for("saved", || (!pad.modified()).then_some(()));
    let utf8 = String::from_utf8(with(b"a?bXYZ").iter().flat_map(|&b| (b as char).to_string().into_bytes()).collect()).unwrap().replace("XYZ", "中");
    l.is(utf8.as_bytes(), "UTF-8");
    assert_eq!(number_at(&pad, pad.caret()), 30_000, "the same place");
    pad.type_text("é");
    pad.command(IDM_SAVE);
    l.is(utf8.replace("中", "中é").as_bytes(), "UTF-8 from then on");

    // And another encoding for another file.
    let to = l.dir.0.join("le.txt");
    save_as(&pad, &to, Some("UTF-16 LE"));
    wait_for("saved", || pad.title().starts_with("le.txt").then_some(()));
    same(&std::fs::read(&to).unwrap(), &[b"\xFF\xFE".to_vec(), encoded(&utf8.replace("中", "中é"), "UTF-16 LE")].concat(), "UTF-16 LE");
    assert_eq!(number_at(&pad, pad.caret()), 30_000);
    close(pad);
}

/// Save As writes the whole document to the other file and leaves the first alone.
#[test]
fn save_as_leaves_the_file_alone() {
    let l = Large::new("saveas");
    let pad = l.open();
    go_to(&pad, 30_000);
    pad.type_text("mine ");
    let mut want = bytes(1..=LINES);
    splice(&mut want, at(30_000), 0, "mine ");
    let to = l.dir.0.join("other.txt");
    save_as(&pad, &to, None);
    wait_for("saved", || (pad.title() == "other.txt - n7e_pad").then_some(()));
    same(&std::fs::read(&to).unwrap(), &want, "the other file");
    l.untouched();
    assert!(free(&l.file) && free(&to));
    // Edits, undo and saves go on there.
    pad.command(IDM_UNDO);
    assert!(!free(&to) && free(&l.file));
    pad.command(IDM_SAVE);
    same(&std::fs::read(&to).unwrap(), &bytes(1..=LINES), "undone");
    close(pad);
    assert!(l.temps().is_empty());
}

/// The copy over the file stops partway. The start of the file and the
/// temporary file have it all between them, the document is whole here, and
/// saving once more, or elsewhere, writes all of it.
#[test]
fn a_save_that_stops_partway_loses_nothing() {
    for (elsewhere, grows) in [(false, true), (true, true), (false, false), (true, false)] {
        let l = Large::new("partway");
        let what = format!("elsewhere {elsewhere}, grows {grows}");
        let pad = l.open();
        go_to(&pad, 40_000);
        let c = pad.caret();
        if grows { pad.type_text("one more"); } else { pad.set_sel(c, c as isize + 59 * 100); pad.command(IDM_DELETE); }
        go_to(&pad, 10_000);
        pad.type_text("first ");
        let mut want = bytes(1..=LINES);
        if grows { splice(&mut want, at(40_000), 0, "one more"); } else { splice(&mut want, at(40_000), 6400, ""); }
        splice(&mut want, at(10_000), 0, "first ");
        // Written a MB at a time: some of it gets through.
        let stop = NoWriting::new(&l.file, 2 << 20);
        let fails = || {
            pad.command_async(IDM_SAVE);
            let msg = answer(&pad, IDCANCEL);
            let temps = l.temps();
            assert_eq!(temps.len(), 1, "{what}: {temps:?}");
            assert!(msg.contains("stopped partway") && msg.contains(&temps[0].file_name().unwrap().to_string_lossy().into_owned()), "{what}: {msg}");
            temps[0].clone()
        };
        let joined = |temp: &Path| {
            // As the README says to do by hand.
            let name = temp.file_name().unwrap().to_string_lossy().into_owned();
            let from: usize = name.strip_prefix("big.txt.from-").unwrap().split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap();
            let mut b = std::fs::read(&l.file).unwrap();
            b.truncate(from);
            b.extend(std::fs::read(temp).unwrap());
            (from, b)
        };
        let (from, b) = joined(&fails());
        assert_eq!(from, at(10_000), "{what}: from the first change on");
        same(&b, &want, &what);
        assert_ne!(std::fs::read(&l.file).unwrap(), want);
        assert!(pad.modified() && pad.title() == "*big.txt - n7e_pad", "{what}");
        assert!(!free(&l.file), "{what}: still ours");

        // All of the text can be looked at, and changed.
        go_to(&pad, 45_000);
        assert_eq!(caret(&pad), if grows { 45_000 } else { 45_100 }, "{what}");
        pad.type_text("then ");
        splice(&mut want, at(45_000) + if grows { 14 } else { 6 }, 0, "then ");
        go_to(&pad, 9000);
        pad.type_text("before ");
        splice(&mut want, at(9000), 0, "before ");
        go_to(&pad, 10_000);
        assert!(pad.text().contains("\r\nfirst 0010000 "), "{what}");
        // Again, and it fails again: only the new temporary file is needed.
        let (from, b) = joined(&fails());
        assert_eq!(from, at(9000), "{what}");
        same(&b, &want, &what);
        if elsewhere {
            let to = l.dir.0.join("rescued.txt");
            save_as(&pad, &to, None);
            wait_for("saved", || (pad.title() == "rescued.txt - n7e_pad").then_some(()));
            same(&std::fs::read(&to).unwrap(), &want, &what);
        } else {
            drop(stop);
            pad.command(IDM_SAVE);
            l.is(&want, &what);
            assert_eq!(pad.title(), "big.txt - n7e_pad");
        }
        assert!(l.temps().is_empty(), "{what}: not needed any more");
        // The history goes back past all that.
        undo_all(&pad);
        assert!(pad.modified());
        let end = l.dir.0.join("undone.txt");
        save_as(&pad, &end, None);
        wait_for("saved", || (pad.title() == "undone.txt - n7e_pad").then_some(()));
        same(&std::fs::read(&end).unwrap(), &bytes(1..=LINES), &what);
        close(pad);
    }
}

/// With nowhere to put the temporary file, or no way to write to the file,
/// nothing is touched, and the text can be saved elsewhere.
#[test]
fn a_save_that_cant_start_changes_nothing() {
    for read_only in [false, true] {
        let l = Large::new("cant");
        let exe = Path::new(env!("CARGO_BIN_EXE_n7e_pad"));
        let pad = if read_only { l.open() } else { l.launch_tmp(exe, &l.args(), &l.dir.0.join("nowhere")) };
        go_to(&pad, 30_000);
        pad.type_text("mine ");
        let set = |on| { let mut p = std::fs::metadata(&l.file).unwrap().permissions(); p.set_readonly(on); std::fs::set_permissions(&l.file, p).unwrap(); };
        if read_only { set(true); }
        for _ in 0..2 {
            pad.command_async(IDM_SAVE);
            let msg = answer(&pad, IDCANCEL);
            assert!(msg.starts_with("Cannot save the ") && msg.ends_with("Your changes are still here, unsaved."), "{msg}");
        }
        l.untouched();
        assert!(l.temps().is_empty() && pad.modified());
        // Closing asks, and a save that fails calls it off.
        post(pad.hwnd, WM_CLOSE, 0, 0);
        answer(&pad, IDYES);
        answer(&pad, IDCANCEL);
        assert!(pad.modified() && pad.responsive());
        let to = l.dir.0.join("other.txt");
        save_as(&pad, &to, None);
        wait_for("saved", || (pad.title() == "other.txt - n7e_pad").then_some(()));
        let mut want = bytes(1..=LINES);
        splice(&mut want, at(30_000), 0, "mine ");
        same(&std::fs::read(&to).unwrap(), &want, "elsewhere");
        if read_only { set(false); }
        close(pad);
    }
}

/// A file that is only looked at, and has gone: Save doesn't say that it is saved.
#[test]
fn a_file_that_has_gone_isnt_saved() {
    let l = Large::new("gone_save");
    let pad = l.open();
    std::fs::remove_file(&l.file).unwrap();
    pad.command_async(IDM_SAVE);
    let msg = answer(&pad, IDCANCEL);
    assert!(msg.contains("Cannot save the ") && msg.contains("the file can't be reached") && !msg.contains("Your changes"), "{msg}");
    close(pad);
}

// ---------------------------------------------------------------- closing

/// Closing the window, or the session's end, asks about a large file's
/// edits, also with sessions.dll, which can't keep them.
#[test]
fn closing_asks_about_unsaved_edits() {
    for sessions in [false, true] {
        let l = Large::new("closing");
        let i = install("closing_i", if sessions { &["sessions"] } else { &[] });
        let what = format!("sessions {sessions}");
        let mut pad = l.open_in(&i);
        go_to(&pad, 30_000);
        pad.type_text("x");
        pad.command(IDM_NEW);
        pad.type_text("draft");
        // The large one is hidden: shown, and asked about.
        post(pad.hwnd, WM_CLOSE, 0, 0);
        let msg = answer(&pad, IDCANCEL);
        assert!(msg.contains("big.txt"), "{what}: {msg}");
        assert!(pad.alive() && pad.responsive() && pad.title() == "*big.txt - n7e_pad", "{what}");
        assert!(!free(&l.file), "{what}: still unsaved");
        // Asked again next time, as nothing was answered for good.
        let ask = std::thread::spawn({ let h = pad.hwnd; move || send_plain(h, WM_QUERYENDSESSION) });
        assert!(answer(&pad, IDCANCEL).contains("big.txt"), "{what}");
        assert_eq!(ask.join().unwrap(), 0, "{what}: logoff called off");
        l.untouched();

        // No: closes, and the file is as it was.
        post(pad.hwnd, WM_CLOSE, 0, 0);
        assert!(answer(&pad, IDNO).contains("big.txt"), "{what}");
        if !sessions { assert!(answer(&pad, IDNO).contains("Untitled")); }
        assert_eq!(pad.wait_exit(), 0, "{what}");
        l.untouched();
        drop(pad);
        if sessions {
            let pad = l.launch(&i.exe, "");
            assert_eq!(pad.menu_items(SESSIONS_MENU).iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["&1 big.txt", "&2 Untitled *"], "{what}");
            pad.command(SESSIONS_FIRST);
            assert!(!pad.modified() && is_large(&pad), "{what}: without the edits");
            assert_eq!(top(&pad), 30_000, "{what}: its place");
            go_to(&pad, 30_000);
            pad.command(SESSIONS_FIRST + 1);
            assert_eq!(pad.text(), "draft");
            pad.command(SESSIONS_FIRST);
            // Yes: saved.
            pad.type_text("y");
            post(pad.hwnd, WM_CLOSE, 0, 0);
            answer(&pad, IDYES);
            let mut pad = pad;
            assert_eq!(pad.wait_exit(), 0);
            let mut want = bytes(1..=LINES);
            splice(&mut want, at(30_000), 0, "y");
            l.is(&want, "saved on closing");
        }
    }
}

/// `send`, from another thread (which is on another desktop).
fn send_plain(h: HWND, m: u32) -> usize {
    #[link(name = "user32")]
    extern "system" { fn SendMessageW(h: HWND, m: u32, w: usize, l: isize) -> isize; }
    unsafe { SendMessageW(h, m, 0, 0) as usize }
}

// ---------------------------------------------------------------- Word Wrap

/// 12,800 lines, 800 KB: under the limit for large files, but Word Wrap would
/// take over a second to lay it out.
const LONG: usize = 12_800;

/// A long text is in the control only in part, with and without Word Wrap. It can be
/// edited, undone and saved all the same, and Word Wrap switched with all that in it.
#[test]
fn word_wrap_loads_a_long_text_in_parts() {
    let l = Large::new("wrap");
    std::fs::write(&l.file, bytes(1..=LONG)).unwrap();
    let mut want = bytes(1..=LONG);
    let pad = l.open();
    assert!(is_large(&pad));
    // Unsaved edits from before it was turned on.
    go_to(&pad, 6000);
    pad.type_text("before ");
    splice(&mut want, at(6000), 0, "before ");
    pad.command(IDM_WRAP);
    assert!(is_large(&pad) && pad.text().len() < 200_000);
    assert!(pad.modified() && pad.title() == "*big.txt - n7e_pad");
    assert_eq!(caret(&pad), 6000, "the caret");
    pad.type_text("and ");
    splice(&mut want, at(6000) + 7, 0, "and ");
    go_to(&pad, 12_000);
    pad.type_text("with wrap ");
    splice(&mut want, at(12_000) + 11, 0, "with wrap ");

    // Switched off: undo still knows what was done in either.
    pad.command(IDM_WRAP);
    assert!(is_large(&pad) && pad.modified());
    assert_eq!(caret(&pad), 12_000);
    pad.command(IDM_SAVE);
    l.is(&want, "saved with Word Wrap off again");
    assert_eq!(undo_all(&pad), 4, "a word a step");
    pad.command(IDM_SAVE);
    l.is(&bytes(1..=LONG), "undone");
    assert_eq!(pad.title(), "big.txt - n7e_pad");
    // And on again, with all of that to redo.
    pad.command(IDM_WRAP);
    while pad.can_redo() { pad.command(IDM_REDO); }
    assert!(is_large(&pad) && pad.modified() && about(&pad) > 11_900);
    pad.command(IDM_SAVE);
    l.is(&want, "saved with Word Wrap on");
    assert_eq!(pad.title(), "big.txt - n7e_pad");
    assert!(free(&l.file) && l.temps().is_empty(), "as a small file is saved");
    pad.type_text("x");
    assert!(free(&l.file), "nothing is read from it again, so it isn't locked");
    pad.command(IDM_UNDO);

    // Replace All reaches all of it, in one step.
    pad.command_async(IDM_REPLACE);
    let dlg = pad.dialog("Replace");
    set_text(dlg_item(dlg, FIND_EDIT), "nothing");
    set_text(dlg_item(dlg, 0x481), "a lot");
    pad.press(dlg, 0x401);
    wait_for("replaced", || pad.text().contains("a lot").then_some(()));
    pad.press(dlg, IDCANCEL);
    let replaced = String::from_utf8(want.clone()).unwrap().replace("nothing", "a lot").into_bytes();
    pad.command(IDM_SAVE);
    l.is(&replaced, "Replace All");
    pad.command(IDM_UNDO);
    pad.command(IDM_WRAP);
    pad.command(IDM_SAVE);
    l.is(&want, "Replace All undone");
    pad.close_discarding();
}

/// A line longer than what is loaded: where that starts isn't where the line
/// does, and where it ends isn't where the line does. It is changed as one, or,
/// if it is too long to read (4 MB here), not at all.
#[test]
fn a_line_longer_than_what_is_loaded() {
    let l = Large::new("long_line");
    config_set(&l.key, "word_wrap", "true");
    let i = install("long_line_i", &["vim"]);
    // In memory, and on disk.
    for (words, vim) in [(45_000, false), (160_000, false), (160_000, true), (700_000, false), (700_000, true)] {
        // No line break. Of 7 characters, so that a part, which starts 32,768
        // before a row does, starts with a space: Shift+Tab would take that out.
        let text = "ab     ".repeat(words);
        std::fs::write(&l.file, &text).unwrap();
        let pad = if vim { l.open_in(&i) } else { l.open() };
        assert!(is_large(&pad));
        // To a part in the middle that starts with a space.
        for _ in 0..200 {
            if pad.text().starts_with(' ') { break; }
            for _ in 0..5 { key(&pad, VK_NEXT); }
        }
        assert!(pad.text().starts_with(' ') && !text.ends_with(&pad.text()), "in the middle");
        // Tab needs what is before it in the line, so for that to be too much: its end.
        if words == 700_000 && !vim { ctrl_key(&pad, VK_END, false); }
        let part = pad.text();
        let caret = pad.caret();
        let unchanged = |what: &str| {
            assert!(pad.text() == part && !pad.modified() && !pad.can_undo(), "{what}");
            assert!(free(&l.file), "{what}");
            pad.set_sel(caret, caret as isize);
        };
        if vim {
            for (keys, want) in [(">>", format!("    {text}")), ("<<", text.clone()), ("o", format!("{text}\r\n")), ("dd", String::new()), ("O", format!("\r\n{text}"))] {
                pad.type_text(keys);
                pad.type_text("\u{1b}");
                // `O` needs only the line's start, which isn't far.
                if words == 700_000 && keys != "O" {
                    assert_eq!(status(&pad), "This takes more than 4 MB of the text at once. Nothing was done.", "{keys}");
                    unchanged(keys);
                    key(&pad, 0x10); // Shift alone: takes the message away
                    continue;
                }
                assert_eq!(pad.modified(), want != text, "{keys}");
                pad.command(IDM_SAVE);
                l.is(want.as_bytes(), keys);
                assert_eq!(undo_all(&pad), (want != text) as usize, "{keys}");
                pad.command(IDM_SAVE);
                l.is(text.as_bytes(), keys);
            }
        } else {
            let word = if words == 700_000 { part.rfind("ab").unwrap() } else { caret + part[caret..].find("ab").unwrap() };
            // The line's start is where it changes, though that isn't loaded.
            pad.set_sel(word, word as isize + 2);
            if words == 700_000 {
                pad.type_text("\t");
                assert_eq!(status(&pad), "This is too much text to do that with at once. Nothing was changed.");
                unchanged("Tab");
            } else {
                pad.type_text("\t");
                assert!(pad.modified());
                pad.command(IDM_SAVE);
                l.is(format!("    {text}").as_bytes(), "Tab");
                pad.command(IDM_OUTDENT);
                pad.command(IDM_SAVE);
                l.is(text.as_bytes(), "Shift+Tab");
                pad.command(IDM_OUTDENT);
                assert!(!pad.modified(), "nothing to take out");
            }
        }
        close(pad);
        l.is(text.as_bytes(), "as it was");
    }
}

/// Word Wrap switched while the document is hidden, and a new Untitled long text.
#[test]
fn word_wrap_switched_while_a_long_text_is_hidden() {
    let l = Large::new("wraphid");
    std::fs::write(&l.file, bytes(1..=LONG)).unwrap();
    let mut want = bytes(1..=LONG);
    let pad = l.open();
    go_to(&pad, 6000);
    pad.type_text("x");
    splice(&mut want, at(6000), 0, "x");
    for _ in 0..2 {
        pad.command(IDM_NEW);
        pad.command(IDM_WRAP);
        pad.command(IDM_LASTDOC);
        assert!(pad.modified() && number_at(&pad, pad.caret()) == 6000);
        pad.type_text("y");
        splice(&mut want, at(6000) + 1, 0, "y");
        pad.command(IDM_LASTDOC);
        pad.command(IDM_CLOSE);
    }
    assert!(is_large(&pad));
    pad.command(IDM_SAVE);
    l.is(&want, "switched twice");
    assert_eq!(undo_all(&pad), 3, "x, y and y");
    pad.command(IDM_SAVE);
    l.is(&bytes(1..=LONG), "undone");
    close(pad);
}

/// The session keeps a long text's unsaved edits, all of the text, whether
/// Word Wrap shows it in part or not.
#[test]
fn the_session_keeps_all_of_a_long_text() {
    let l = Large::new("wrapsess");
    std::fs::write(&l.file, bytes(1..=LONG)).unwrap();
    config_set(&l.key, "word_wrap", "true");
    let mut want = bytes(1..=LONG);
    let i = install("wrapsess_i", &["sessions"]);
    let pad = l.open_in(&i);
    assert!(is_large(&pad));
    go_to(&pad, 9000);
    pad.type_text("kept ");
    splice(&mut want, at(9000), 0, "kept ");
    close(pad);
    l.is(&bytes(1..=LONG), "not saved");
    let pad = l.launch(&i.exe, "");
    assert!(is_large(&pad) && pad.modified() && pad.title() == "*big.txt - n7e_pad");
    assert_eq!(caret(&pad), 9000);
    config_set(&l.key, "word_wrap", "false");
    close(pad);
    // Without Word Wrap next time.
    config_set(&l.key, "word_wrap", "false");
    let pad = l.launch(&i.exe, "");
    assert!(is_large(&pad) && pad.modified());
    assert_eq!(caret(&pad), 9000);
    pad.command(IDM_SAVE);
    l.is(&want, "saved");
    close(pad);
}
