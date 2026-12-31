//! End-to-end tests: launch the real n7e_pad.exe and drive it with window
//! messages. These need an interactive desktop session (a normal login or a
//! GitHub-hosted Windows runner). They don't use the clipboard and never
//! touch the user's own settings or show on screen (`Desktop` in common).

mod common;
use common::*;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- opening

#[test]
fn opens_a_file_and_names_it_in_the_title() {
    let d = TempDir::new("open");
    let p = d.file("hello.txt", b"Hello\r\nWorld");
    let pad = Pad::open(&p);
    pad.wait_visible();
    assert_eq!(pad.text(), "Hello\r\nWorld");
    assert_eq!(pad.title(), "hello.txt - n7e_pad");
    assert!(!pad.modified());
    assert!(!pad.can_undo(), "loading isn't an undoable edit");
    pad.close_discarding();
}

#[test]
fn starts_untitled_without_arguments() {
    let pad = Pad::empty();
    pad.wait_visible();
    assert_eq!(pad.title(), "Untitled - n7e_pad");
    assert_eq!(pad.text(), "");
    pad.close_discarding();
}

/// So that nothing in one test, or one test run, reaches another's windows.
#[test]
fn each_test_has_a_desktop_of_its_own() {
    let mine = Pad::empty();
    let pid = mine.pid;
    std::thread::spawn(move || {
        let other = Pad::empty();
        assert!(!process_windows(other.pid).is_empty());
        assert!(process_windows(pid).is_empty(), "another test's window is in sight");
    }).join().unwrap();
    assert!(!process_windows(pid).is_empty());
}

// ---------------------------------------------------------------- one window for files (issue 45)

/// Start n7e pad from `i` with `p` and the settings `key`, and check it hands
/// the file to a window already open and exits without showing one of its own.
fn hand_over(i: &Install, p: &Path, key: &str) {
    let mut child = Pad::spawn(&i.exe, &format!("\"{}\"", p.display()), key, None, &[]);
    let pid = child.id();
    let status = wait_for("the second n7e_pad to exit", || {
        assert!(!process_windows(pid).iter().any(|(_, class, shown)| class == "n7e_pad" && *shown), "showed a window of its own for {}", p.display());
        child.try_wait().unwrap()
    });
    assert!(status.success());
}

fn quoted(p: &Path) -> String { format!("\"{}\"", p.display()) }

#[test]
fn a_file_opened_while_a_window_is_open_goes_to_that_window() {
    let d = TempDir::new("handover");
    let a = d.file("a.txt", b"first");
    let b = d.file("b.txt", b"second");
    // Only with sessions.dll. Only a window with the same config takes the file.
    let i = sessions_install("handover", &[]);
    let key = new_key();
    let pad = i.launch("", Some(&key));
    pad.wait_visible();
    pad.show(SW_MINIMIZE);
    hand_over(&i, &a, &key);
    wait_for("a.txt shown", || (pad.title() == "a.txt - n7e_pad").then_some(()));
    assert_eq!(pad.text(), "first", "in the empty Untitled document");
    assert!(!pad.minimized(), "restored");
    pad.caret_to_end();
    pad.type_text("!");
    hand_over(&i, &b, &key);
    wait_for("b.txt shown", || (pad.title() == "b.txt - n7e_pad").then_some(()));
    assert_eq!(pad.text(), "second", "a document of its own");
    hand_over(&i, &a, &key);
    wait_for("a.txt shown again", || (pad.title() == "*a.txt - n7e_pad").then_some(()));
    assert_eq!(pad.text(), "first!", "shown, not opened twice");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "second");
    // A missing file is asked about in that window, as on its own command line.
    hand_over(&i, &d.0.join("gone.txt"), &key);
    let (h, text) = pad.message_box();
    assert!(text.starts_with("Cannot find the ") && text.contains("gone.txt"), "{text}");
    pad.press(h, IDNO);
    wait_for("the question gone", || (!pad.has_message_box()).then_some(()));
    assert_eq!(pad.title(), "b.txt - n7e_pad");
    pad.close_discarding();
    config_delete(&key);
}

#[test]
fn a_file_is_never_opened_twice_when_the_open_window_answers_too_late() {
    let d = TempDir::new("handover_late");
    let a = d.file("a.txt", b"first");
    let i = sessions_install("handover_late", &[]);
    let key = new_key();
    let first = i.launch("", Some(&key));
    first.wait_visible();
    let frozen = Frozen::new(first.hwnd);
    // Past forward()'s 2 s wait for an answer: a window of its own.
    let second = i.launch(&quoted(&a), Some(&key));
    second.wait_visible();
    assert_eq!(second.title(), "a.txt - n7e_pad");
    drop(frozen);
    // The message still waiting for the first window must not open the file there too.
    assert!(first.responsive());
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(first.responsive());
    assert_eq!(first.title(), "Untitled - n7e_pad");
    second.close_discarding();
    first.close_discarding();
    config_delete(&key);
}

#[test]
fn a_file_taken_just_before_a_dialog_opens_once_the_dialog_closes() {
    let d = TempDir::new("handover_dialog");
    let a = d.file("a.txt", b"first");
    let i = sessions_install("handover_dialog", &[]);
    let key = new_key();
    let first = i.launch("", Some(&key));
    first.wait_visible();
    // Frozen, the window finds the file (a sent message) before About (posted),
    // and the open it posts itself then runs under the About box.
    let frozen = Frozen::new(first.hwnd);
    first.command_async(IDM_ABOUT);
    let mut child = Pad::spawn(&i.exe, &quoted(&a), &key, None, &[]);
    // Not a fixed wait from the spawn: a start under load can take longer (#82).
    wait_for("the hand-over to start", || handing_over(child.id()).then_some(()));
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(frozen);
    let dlg = first.dialog("About n7e_pad");
    assert!(wait_for("the second n7e_pad to exit", || child.try_wait().unwrap()).success());
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(first.title(), "Untitled - n7e_pad", "not opened under the dialog");
    first.press(dlg, IDOK);
    wait_for("a.txt shown", || (first.title() == "a.txt - n7e_pad").then_some(()));
    first.close_discarding();
    config_delete(&key);
}

#[test]
fn a_file_opens_a_window_of_its_own_with_the_setting_off() {
    let d = TempDir::new("handover_off");
    let a = d.file("a.txt", b"first");
    let i = sessions_install("handover_off", &[]);
    let key = new_key();
    config_set(&key, "open_in_existing_window", "false");
    let first = i.launch("", Some(&key));
    first.wait_visible();
    let second = i.launch(&quoted(&a), Some(&key));
    second.wait_visible();
    assert_eq!(second.title(), "a.txt - n7e_pad");
    assert_eq!(first.title(), "Untitled - n7e_pad");
    second.close_discarding();
    first.close_discarding();
    config_delete(&key);
}

#[test]
fn a_file_opens_a_window_of_its_own_without_sessions_dll() {
    let d = TempDir::new("handover_plain");
    let a = d.file("a.txt", b"first");
    let i = sessions_install("handover_plain", &[]);
    let plain = Path::new(env!("CARGO_BIN_EXE_n7e_pad"));
    // Started without it: not handed over, though the open window has it.
    let key = new_key();
    let first = i.launch("", Some(&key));
    first.wait_visible();
    let second = Pad::launch_exe(plain, &quoted(&a), Some(&key), None, &[]);
    second.wait_visible();
    assert_eq!(second.title(), "a.txt - n7e_pad");
    assert_eq!(first.title(), "Untitled - n7e_pad");
    second.close_discarding();
    first.close_discarding();
    config_delete(&key);
    // The open window without it: not taken, though the new process has it.
    let key = new_key();
    let first = Pad::launch_exe(plain, "", Some(&key), None, &[]);
    first.wait_visible();
    let second = i.launch(&quoted(&a), Some(&key));
    second.wait_visible();
    assert_eq!(second.title(), "a.txt - n7e_pad");
    assert_eq!(first.title(), "Untitled - n7e_pad");
    second.close_discarding();
    first.close_discarding();
    config_delete(&key);
}

#[test]
fn a_new_window_opens_without_a_file_for_another_config_or_over_a_dialog() {
    let d = TempDir::new("handover_not");
    let a = d.file("a.txt", b"first");
    let i = sessions_install("handover_not", &[]);
    let key = new_key();
    let first = i.launch("", Some(&key));
    first.wait_visible();
    // No file: a new window, as always.
    let empty = i.launch("", Some(&key));
    empty.wait_visible();
    empty.close_discarding();
    // Another config: another window.
    let other = i.launch(&quoted(&a), None);
    other.wait_visible();
    assert_eq!(other.title(), "a.txt - n7e_pad");
    other.close_discarding();
    // A hidden window (one starting or closing) isn't asked.
    first.show(SW_HIDE);
    let second = i.launch(&quoted(&a), Some(&key));
    second.wait_visible();
    assert_eq!(second.title(), "a.txt - n7e_pad");
    second.close_discarding();
    first.show(SW_SHOWNOACTIVATE);
    assert_eq!(first.title(), "Untitled - n7e_pad");
    // A window under a modal dialog doesn't take it.
    first.command_async(IDM_ABOUT);
    let dlg = first.dialog("About n7e_pad");
    let second = i.launch(&quoted(&a), Some(&key));
    second.wait_visible();
    assert_eq!(second.title(), "a.txt - n7e_pad");
    second.close_discarding();
    first.press(dlg, IDOK);
    wait_for("about closed", || first.find_dialog("About n7e_pad").is_none().then_some(()));
    assert_eq!(first.title(), "Untitled - n7e_pad");
    first.close_discarding();
    config_delete(&key);
}

#[test]
fn nul_bytes_load_as_spaces_instead_of_truncating() {
    let d = TempDir::new("nul");
    // Not "nul.txt": NUL is a reserved device name, even with an extension.
    let p = d.file("zeros.txt", b"one\0two\0three");
    let pad = Pad::open(&p);
    pad.wait_visible();
    assert_eq!(pad.text(), "one two three");
    pad.close_discarding();
}

#[test]
fn decodes_each_encoding() {
    let d = TempDir::new("enc");
    let mut cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("utf8.txt", "caf\u{e9} \u{1F600}".as_bytes().to_vec(), "caf\u{e9} \u{1F600}"),
        ("bom.txt", b"\xEF\xBB\xBFbom".to_vec(), "bom"),
        ("le.txt", b"\xFF\xFEl\0e\0".to_vec(), "le"),
        ("be.txt", b"\xFE\xFF\0b\0e".to_vec(), "be"),
        ("empty.txt", vec![], ""),
    ];
    if acp() == 1252 { cases.push(("ansi.txt", b"caf\xE9".to_vec(), "caf\u{e9}")); }
    for (name, bytes, want) in cases {
        let pad = Pad::open(&d.file(name, &bytes));
        pad.wait_visible();
        assert_eq!(pad.text(), want, "{name}");
        pad.close_discarding();
    }
}

#[test]
fn a_name_without_extension_falls_back_to_dot_txt() {
    let d = TempDir::new("ext");
    d.file("notes.txt", b"found me");
    let pad = Pad::open(&d.0.join("notes"));
    pad.wait_visible();
    assert_eq!(pad.text(), "found me");
    assert_eq!(pad.title(), "notes.txt - n7e_pad");
    pad.close_discarding();
}

#[test]
fn unquoted_path_keeps_runs_of_spaces() {
    let d = TempDir::new("spaces");
    let p = d.file("two  spaces.txt", b"spaced");
    // Raw, unquoted: the whole rest of the command line is the path.
    let pad = Pad::launch_raw(&p.display().to_string());
    pad.wait_visible();
    assert_eq!(pad.text(), "spaced");
    pad.close_discarding();
}

#[test]
fn relative_paths_resolve_against_the_working_directory() {
    let d = TempDir::new("rel");
    d.file("rel.txt", b"relative");
    let pad = Pad::launch_opts("rel.txt", None, Some(&d.0));
    pad.wait_visible();
    assert_eq!(pad.text(), "relative");
    pad.type_text("!");
    pad.command(IDM_SAVE);
    assert_eq!(std::fs::read(d.0.join("rel.txt")).unwrap(), b"!relative", "saved back to the resolved path");
    pad.close_discarding();
}

#[test]
fn large_file_loads_completely() {
    let d = TempDir::new("large");
    let line = "The quick brown fox jumps over the lazy dog 0123456789\r\n";
    let body = line.repeat(100_000); // ~5.6 MB
    let p = d.file("large.txt", body.as_bytes());
    let pad = Pad::open(&p);
    pad.wait_visible();
    // The control has only a part of it: what is saved is what was loaded.
    pad.type_text("x");
    pad.command(IDM_SAVE);
    assert!(std::fs::read(&p).unwrap() == format!("x{body}").into_bytes());
    pad.close_discarding();
}

// ---------------------------------------------------------------- missing files

#[test]
fn missing_file_yes_creates_it() {
    let d = TempDir::new("missing_yes");
    let p = d.0.join("new.txt");
    let pad = Pad::open(&p);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("Cannot find the") && msg.contains("new.txt") && msg.contains("create a new file"), "{msg}");
    pad.press(h, IDYES);
    pad.wait_visible();
    assert!(p.exists());
    assert_eq!(std::fs::read(&p).unwrap(), b"");
    assert_eq!(pad.title(), "new.txt - n7e_pad");
    assert!(no_message_box_after_activating(&pad), "creating it isn't another program's change");
    pad.close_discarding();
}

#[test]
fn missing_file_no_opens_untitled() {
    let d = TempDir::new("missing_no");
    let p = d.0.join("absent.txt");
    let pad = Pad::open(&p);
    let (h, _) = pad.message_box();
    pad.press(h, IDNO);
    pad.wait_visible();
    assert!(!p.exists());
    assert_eq!(pad.title(), "Untitled - n7e_pad");
    pad.close_discarding();
}

#[test]
fn missing_file_cancel_exits() {
    let d = TempDir::new("missing_cancel");
    let mut pad = Pad::open(&d.0.join("absent.txt"));
    let (h, _) = pad.message_box();
    pad.press(h, IDCANCEL);
    assert_eq!(pad.wait_exit(), 0);
}

// ---------------------------------------------------------------- changed by another program

fn no_message_box_after_activating(pad: &Pad) -> bool {
    pad.activate();
    std::thread::sleep(std::time::Duration::from_millis(400));
    !pad.has_message_box()
}

fn default_button(dlg: HWND) -> i32 { (send(dlg, DM_GETDEFID, 0, 0) & 0xFFFF) as i32 }

#[test]
fn file_changed_elsewhere_no_keeps_the_text_marked_unsaved() {
    let d = TempDir::new("changed_no");
    let p = d.file("c.txt", b"mine");
    let pad = Pad::open(&p);
    pad.wait_visible();
    assert!(no_message_box_after_activating(&pad), "unchanged: no question");
    std::fs::write(&p, b"theirs!").unwrap(); // a new size, whatever the clock's resolution
    pad.activate();
    let (h, msg) = pad.message_box();
    assert!(msg.contains("c.txt") && msg.contains("changed by another program") && msg.ends_with("reload it?"), "{msg}");
    assert_eq!(default_button(h), IDYES, "nothing to lose");
    pad.press(h, IDNO);
    wait_for("* in the title", || (pad.title() == "*c.txt - n7e_pad").then_some(()));
    assert_eq!(pad.text(), "mine");
    assert!(pad.modified());
    assert!(no_message_box_after_activating(&pad), "asked once per change");
    pad.command(IDM_SAVE);
    assert_eq!(std::fs::read(&p).unwrap(), b"mine");
    assert!(no_message_box_after_activating(&pad), "our own save isn't a change");
    pad.close_discarding();
}

#[test]
fn file_changed_elsewhere_yes_reloads_it_in_place() {
    let d = TempDir::new("changed_yes");
    let lines = |who: &str| (0..300).map(|i| format!("{who} {i}\r\n")).collect::<String>();
    let p = d.file("c.txt", lines("mine").as_bytes());
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.type_text("x"); // unsaved changes, which Yes loses
    send(pad.edit(), EM_LINESCROLL, 0, 100);
    pad.set_sel(1000, 1003);
    let top = send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0);
    assert!(top > 0);
    std::fs::write(&p, lines("theirs")).unwrap();
    pad.activate();
    let (h, msg) = pad.message_box();
    assert!(msg.ends_with("reload it and lose your changes?"), "{msg}");
    assert_eq!(default_button(h), IDNO, "Yes would lose changes");
    pad.press(h, IDYES);
    wait_for("the reloaded text", || (pad.text() == lines("theirs")).then_some(()));
    assert_eq!(pad.title(), "c.txt - n7e_pad");
    assert!(!pad.modified());
    assert_eq!(pad.sel(), (1000, 1003), "selection kept");
    assert_eq!(send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), top, "scroll position kept");
    pad.close_discarding();
}

#[test]
fn file_changed_elsewhere_failed_reload_marks_the_text_unsaved() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = TempDir::new("changed_locked");
    let p = d.file("c.txt", b"mine");
    let pad = Pad::open(&p);
    pad.wait_visible();
    std::fs::write(&p, b"theirs!").unwrap();
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap(); // so the reload can't read it
    pad.activate();
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    let err = wait_for("the error", || pad.find_dialog("n7e_pad").filter(|&e|
        try_get_text(dlg_item(e, 0xFFFF)).is_some_and(|t| t.starts_with("Cannot open"))));
    pad.press(err, IDCANCEL);
    wait_for("* in the title", || (pad.title() == "*c.txt - n7e_pad").then_some(()));
    assert_eq!(pad.text(), "mine");
    drop(lock);
    assert!(no_message_box_after_activating(&pad), "asked once per change");
    pad.close_discarding();
}

#[test]
fn file_changed_while_minimized_asks_once_restored() {
    let d = TempDir::new("changed_min");
    let p = d.file("c.txt", b"mine");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.show(SW_MINIMIZE);
    std::fs::write(&p, b"theirs!").unwrap();
    // A taskbar click activates the window while it is still minimized, then restores it.
    send(pad.hwnd, WM_ACTIVATEAPP, 1, 0);
    send(pad.hwnd, WM_ACTIVATE, 1 | 1 << 16, 0);
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(!pad.has_message_box(), "not while minimized");
    pad.show(SW_SHOWNOACTIVATE); // the restore alone, without another activation
    let (h, _) = pad.message_box();
    pad.press(h, IDNO);
    wait_for("* in the title", || (pad.title() == "*c.txt - n7e_pad").then_some(()));
    pad.close_discarding();
}

#[test]
fn saving_over_a_change_made_elsewhere_asks_first() {
    let d = TempDir::new("changed_save");
    let p = d.file("c.txt", b"mine");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.hold_file_checks(); // only the save can notice
    pad.caret_to_end();
    pad.type_text("!");
    std::fs::write(&p, b"theirs").unwrap();
    pad.command_async(IDM_SAVE);
    let (h, msg) = pad.message_box();
    assert!(msg.ends_with("reload it and lose your changes?\n\nNo saves your version over it."), "{msg}");
    assert_eq!(default_button(h), IDNO, "the save asked for");
    pad.press(h, IDNO);
    wait_for("the save", || (pad.title() == "c.txt - n7e_pad").then_some(()));
    assert_eq!(std::fs::read(&p).unwrap(), b"mine!");
    // Yes reloads instead of saving.
    pad.type_text("?");
    std::fs::write(&p, b"theirs again").unwrap();
    pad.command_async(IDM_SAVE);
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    wait_for("the reloaded text", || (pad.text() == "theirs again").then_some(()));
    assert!(!pad.modified());
    assert_eq!(std::fs::read(&p).unwrap(), b"theirs again", "not saved over");
    pad.close_discarding();
}

#[test]
fn a_save_that_fails_partway_is_not_another_programs_change() {
    let d = TempDir::new("failed_save");
    let p = d.file("f.txt", b"a longer text than the one saved");
    let pad = Pad::open(&p);
    pad.wait_visible();
    let mapped = Mapped::new(&p); // so the save writes, then can't shorten the file
    pad.set_sel(0, -1);
    pad.type_text("x");
    pad.command_async(IDM_SAVE);
    let (h, msg) = pad.message_box();
    assert!(msg.starts_with("Cannot create"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("the error closed", || (!pad.has_message_box()).then_some(()));
    assert_eq!(std::fs::read(&p).unwrap(), b"x longer text than the one saved", "written partway");
    assert!(no_message_box_after_activating(&pad), "its own failed save isn't asked about");
    drop(mapped);
    pad.close_discarding();
}

// ---------------------------------------------------------------- saving

/// Open `bytes`, put the caret at the end, type `typed`, save; return the file.
fn edit_and_save(name: &str, bytes: &[u8], typed: &str) -> Vec<u8> {
    let d = TempDir::new("save");
    let p = d.file(name, bytes);
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.caret_to_end();
    pad.type_text(typed);
    assert!(pad.modified());
    assert!(pad.title().starts_with('*'), "title marks unsaved changes: {}", pad.title());
    pad.command(IDM_SAVE);
    assert!(!pad.modified(), "{name}: saving clears the modified flag");
    assert!(!pad.title().starts_with('*'));
    let out = std::fs::read(&p).unwrap();
    pad.close_discarding();
    out
}

#[test]
fn save_keeps_utf8_and_lf() {
    assert_eq!(edit_and_save("lf.txt", b"a\nb", "Z"), b"a\nbZ");
    // Enter in an LF file inserts LF, not CRLF.
    assert_eq!(edit_and_save("lf2.txt", b"a\nb", "\rc"), b"a\nb\nc");
}

#[test]
fn save_keeps_crlf_cr_and_mixed() {
    assert_eq!(edit_and_save("crlf.txt", b"a\r\nb", "\rc"), b"a\r\nb\r\nc");
    assert_eq!(edit_and_save("cr.txt", b"a\rb", "\rc"), b"a\rb\rc");
    assert_eq!(edit_and_save("mixed.txt", b"a\r\nb\nc\rd", "Z"), b"a\r\nb\nc\rdZ", "existing endings aren't converted");
}

#[test]
fn save_keeps_bom_and_utf16() {
    assert_eq!(edit_and_save("bom.txt", b"\xEF\xBB\xBFx", "\u{e9}"), b"\xEF\xBB\xBFx\xC3\xA9");
    assert_eq!(edit_and_save("le.txt", b"\xFF\xFEx\0", "Z"), b"\xFF\xFEx\0Z\0");
    assert_eq!(edit_and_save("be.txt", b"\xFE\xFF\0x", "Z"), b"\xFE\xFF\0x\0Z");
    assert_eq!(edit_and_save("emoji.txt", b"\xFF\xFE", "\u{1F600}"), b"\xFF\xFE\x3D\xD8\x00\xDE");
}

#[test]
fn save_keeps_ansi() {
    if acp() != 1252 { return; }
    assert_eq!(edit_and_save("ansi.txt", b"caf\xE9", "Z"), b"caf\xE9Z");
}

#[test]
fn saving_characters_ansi_cant_hold_asks_first() {
    if acp() != 1252 { return; }
    let d = TempDir::new("ansi_loss");
    let p = d.file("a.txt", b"caf\xE9");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.caret_to_end();
    // Ł isn't in code page 1252, but has a look-alike there (L) that Windows
    // would substitute without a word.
    pad.type_text("\u{141}");
    pad.command_async(IDM_SAVE);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("can't be saved in the ANSI encoding"), "{msg}");
    pad.press(h, IDYES); // save as UTF-8 instead
    wait_for("saved", || (!pad.modified()).then_some(()));
    assert_eq!(std::fs::read(&p).unwrap(), "caf\u{e9}\u{141}".as_bytes());
    // The file is UTF-8 from now on, so the next save doesn't ask.
    pad.type_text("!");
    pad.command(IDM_SAVE);
    assert_eq!(std::fs::read(&p).unwrap(), "caf\u{e9}\u{141}!".as_bytes());
    pad.close_discarding();
}

#[test]
fn saving_a_shorter_text_truncates_the_file() {
    let d = TempDir::new("shorter");
    let p = d.file("s.txt", b"a long line of text");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.command(IDM_SELECTALL);
    pad.type_text("short");
    pad.command(IDM_SAVE);
    assert_eq!(std::fs::read(&p).unwrap(), b"short");
    pad.close_discarding();
}

// ---------------------------------------------------------------- encoding picker (Open / Save As)

#[test]
fn open_dialog_offers_the_originals_encodings() {
    let pad = Pad::empty();
    pad.wait_visible();
    pad.command_async(IDM_OPEN);
    let dlg = pad.dialog("Open");
    assert_eq!(combo_items(encoding_combo(dlg)),
               ["Auto-Detect", "ANSI", "UTF-16 LE", "UTF-16 BE", "UTF-8", "UTF-8 with BOM"]);
    assert_eq!(chosen_encoding(dlg), "Auto-Detect");
    pad.press(dlg, IDCANCEL);
    wait_for("Open dialog closed", || pad.find_dialog("Open").is_none().then_some(()));
    assert!(pad.responsive());
    pad.close_discarding();
}

#[test]
fn opening_with_a_chosen_encoding_skips_detection() {
    let d = TempDir::new("openas");
    let p = d.file("abcd.txt", b"abcd");
    let pad = Pad::empty();
    pad.wait_visible();
    // Forced UTF-16 LE: the four bytes become two characters.
    pad.command_async(IDM_OPEN);
    let dlg = pad.dialog("Open");
    choose_encoding(dlg, "UTF-16 LE");
    submit_file_dialog(dlg, &p);
    wait_for("file loaded as UTF-16 LE", || (pad.text() == "\u{6261}\u{6463}").then_some(()));
    assert_eq!(pad.title(), "abcd.txt - n7e_pad");
    // Auto-Detect again: plain ASCII (a copy, as the open file would just be shown).
    let q = d.file("abcd2.txt", b"abcd");
    pad.command_async(IDM_OPEN);
    let dlg = pad.dialog("Open");
    assert_eq!(chosen_encoding(dlg), "Auto-Detect", "the choice isn't sticky, as in the original");
    submit_file_dialog(dlg, &q);
    wait_for("file loaded as detected", || (pad.text() == "abcd").then_some(()));
    // The open file again: shown as it is, unless an encoding is chosen.
    pad.open_file(&p);
    assert_eq!(pad.text(), "\u{6261}\u{6463}");
    pad.command_async(IDM_OPEN);
    let dlg = pad.dialog("Open");
    choose_encoding(dlg, "UTF-8");
    submit_file_dialog(dlg, &p);
    wait_for("reloaded as UTF-8", || (pad.text() == "abcd").then_some(()));
    pad.close_discarding();
}

#[test]
fn save_as_preselects_the_current_encoding() {
    let d = TempDir::new("preselect");
    let p = d.file("be.txt", b"\xFE\xFF\0b\0e");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.command_async(IDM_SAVEAS);
    let dlg = pad.dialog("Save As");
    assert_eq!(combo_items(encoding_combo(dlg)), ["ANSI", "UTF-16 LE", "UTF-16 BE", "UTF-8", "UTF-8 with BOM"],
               "no Auto-Detect when saving");
    assert_eq!(chosen_encoding(dlg), "UTF-16 BE");
    pad.press(dlg, IDCANCEL);
    wait_for("Save As closed", || pad.find_dialog("Save As").is_none().then_some(()));
    // A new document defaults to UTF-8.
    pad.command(IDM_NEW);
    pad.command_async(IDM_SAVEAS);
    let dlg = pad.dialog("Save As");
    assert_eq!(chosen_encoding(dlg), "UTF-8");
    pad.press(dlg, IDCANCEL);
    wait_for("Save As closed", || pad.find_dialog("Save As").is_none().then_some(()));
    pad.close_discarding();
}

#[test]
fn save_as_writes_the_chosen_encoding_and_keeps_it() {
    let d = TempDir::new("saveas");
    let cases: [(&str, &[u8]); 5] = [
        ("ANSI", b"hi!"),
        ("UTF-16 LE", b"\xFF\xFEh\0i\0!\0"),
        ("UTF-16 BE", b"\xFE\xFF\0h\0i\0!"),
        ("UTF-8", b"hi!"),
        ("UTF-8 with BOM", b"\xEF\xBB\xBFhi!"),
    ];
    for (i, (label, want)) in cases.into_iter().enumerate() {
        let p = d.0.join(format!("out{i}.txt"));
        let pad = Pad::empty();
        pad.wait_visible();
        pad.type_text("hi");
        pad.command_async(IDM_SAVEAS);
        let dlg = pad.dialog("Save As");
        choose_encoding(dlg, label);
        submit_file_dialog(dlg, &p);
        wait_for("saved", || (!pad.modified() && p.exists()).then_some(()));
        assert_eq!(pad.title(), format!("out{i}.txt - n7e_pad"));
        // A plain Save afterwards keeps the encoding picked in Save As.
        pad.caret_to_end();
        pad.type_text("!");
        pad.command(IDM_SAVE);
        assert_eq!(std::fs::read(&p).unwrap(), want, "{label}");
        pad.close_discarding();
    }
}

// ---------------------------------------------------------------- closing

#[test]
fn close_with_changes_asks_and_cancel_keeps_running() {
    let d = TempDir::new("close_cancel");
    let p = d.file("c.txt", b"original");
    let mut pad = Pad::open(&p);
    pad.wait_visible();
    pad.type_text("X");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    let (h, msg) = pad.message_box();
    assert!(msg.starts_with("Do you want to save changes to") && msg.contains("c.txt"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("prompt to close", || (!pad.has_message_box()).then_some(()));
    assert!(pad.alive() && pad.responsive());
    assert_eq!(pad.text(), "Xoriginal");
    pad.close_discarding();
    assert_eq!(std::fs::read(&p).unwrap(), b"original", "Don't Save leaves the file alone");
}

#[test]
fn close_with_changes_yes_saves() {
    let d = TempDir::new("close_yes");
    let p = d.file("y.txt", b"body");
    let mut pad = Pad::open(&p);
    pad.wait_visible();
    pad.type_text("Q");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    assert_eq!(pad.wait_exit(), 0);
    assert_eq!(std::fs::read(&p).unwrap(), b"Qbody");
}

#[test]
fn exit_without_changes_doesnt_ask() {
    let mut pad = Pad::empty();
    pad.wait_visible();
    pad.command_async(IDM_EXIT);
    assert_eq!(pad.wait_exit(), 0);
}

/// Not the original's: New opens a document beside the changed one, which
/// Ctrl+Tab (`IDM_LASTDOC`) brings back, instead of asking to save it.
#[test]
fn new_keeps_the_changed_document() {
    let pad = Pad::empty();
    pad.wait_visible();
    pad.type_text("draft");
    pad.command(IDM_NEW);
    assert!(!pad.has_message_box());
    assert_eq!(pad.text(), "");
    assert!(!pad.modified());
    assert_eq!(pad.title(), "Untitled - n7e_pad");
    // An empty, unchanged Untitled is used again rather than joined by another.
    pad.command(IDM_NEW);
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "draft");
    assert!(pad.modified());
    assert_eq!(pad.title(), "*Untitled - n7e_pad");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "draft", "back and forth between the last two");
    pad.close_discarding();
}

// ---------------------------------------------------------------- editing

#[test]
fn undo_reverts_typing() {
    let pad = Pad::empty();
    pad.wait_visible();
    pad.type_text("abc");
    assert!(pad.can_undo());
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "");
    pad.close_discarding();
}

/// The history goes back many steps (typing a word at a time) and forward
/// again, and a new change drops what was undone.
#[test]
fn undo_and_redo_go_many_steps() {
    let pad = Pad::empty();
    pad.wait_visible();
    assert!(!pad.can_undo() && !pad.can_redo());
    pad.type_text("one two three");
    pad.type_text("\u{8}\u{8}");
    assert_eq!(pad.text(), "one two thr");
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "one two three", "the backspaces are one step");
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "one two ");
    // Ctrl+Z, as the edit control gets it, is the same undo.
    pad.type_text("\u{1A}");
    assert_eq!(pad.text(), "one ");
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "");
    assert!(!pad.can_undo() && pad.can_redo());
    assert!(!pad.modified() && !pad.title().starts_with('*'), "back to the unchanged document");
    pad.command(IDM_REDO);
    assert_eq!((pad.text().as_str(), pad.sel()), ("one ", (4, 4)));
    assert!(pad.modified() && pad.title().starts_with('*'));
    assert_eq!(send(pad.edit(), EM_REDO, 0, 0), 1);
    pad.command(IDM_REDO);
    pad.command(IDM_REDO);
    assert_eq!(pad.text(), "one two thr");
    assert!(!pad.can_redo());
    assert_eq!(send(pad.edit(), EM_REDO, 0, 0), 0, "nothing more to redo");
    // Typing after an undo: the undone step can't come back.
    pad.command(IDM_UNDO);
    pad.type_text("ee!");
    assert_eq!(pad.text(), "one two threeee!");
    assert!(!pad.can_redo());
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "one two three");
    pad.close_discarding();
}

/// Undoing back to the saved text clears the modified flag (and the `*`).
#[test]
fn undo_back_to_the_saved_text_is_unmodified() {
    let d = TempDir::new("undosaved");
    let p = d.file("s.txt", b"abc");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.caret_to_end();
    pad.type_text("d");
    pad.command(IDM_SAVE);
    assert!(!pad.modified());
    pad.type_text("e");
    assert!(pad.modified());
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "abcd");
    assert!(!pad.modified() && pad.title() == "s.txt - n7e_pad", "typing after Save is a new step");
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "abc");
    assert!(pad.modified() && pad.title().starts_with('*'));
    pad.command(IDM_REDO);
    assert!(!pad.modified());
    pad.close_discarding();
}

/// Word Wrap rebuilds the edit control; the history carries on. A change
/// made from outside (WM_SETTEXT) can't be undone and ends it.
#[test]
fn undo_history_survives_word_wrap() {
    let pad = Pad::empty();
    pad.wait_visible();
    pad.type_text("one two");
    pad.command(IDM_WRAP);
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "one ");
    pad.command(IDM_WRAP);
    pad.command(IDM_REDO);
    assert_eq!(pad.text(), "one two");
    set_text(pad.edit(), "new text");
    assert!(!pad.can_undo() && !pad.can_redo());
    pad.close_discarding();
}

/// Delete, the Delete key and Tab on lines are steps of their own, undone in order.
#[test]
fn undo_steps_through_deletes_and_commands() {
    let d = TempDir::new("undocmds");
    let pad = Pad::open(&d.file("c.txt", b"alpha beta gamma"));
    pad.wait_visible();
    pad.set_sel(0, 6);
    pad.command(IDM_DELETE);
    assert_eq!(pad.text(), "beta gamma");
    pad.set_sel(4, 4);
    for _ in 0..3 { send(pad.edit(), WM_KEYDOWN, 0x2E, 1); } // Delete
    assert_eq!(pad.text(), "betamma");
    pad.command(IDM_SELECTALL);
    pad.type_text("\t");
    assert_eq!(pad.text(), "    betamma");
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "betamma");
    pad.command(IDM_UNDO);
    assert_eq!((pad.text().as_str(), pad.sel()), ("beta gamma", (4, 4)), "the Deletes are one step");
    pad.command(IDM_UNDO);
    assert_eq!((pad.text().as_str(), pad.sel()), ("alpha beta gamma", (0, 6)), "the deleted text is selected again");
    assert!(!pad.modified());
    pad.close_discarding();
}

#[test]
fn ctrl_backspace_deletes_the_previous_word() {
    let d = TempDir::new("ctrlbs");
    let pad = Pad::open(&d.file("w.txt", b"hello big world"));
    pad.wait_visible();
    pad.caret_to_end();
    pad.type_text("\u{7F}");
    assert_eq!(pad.text(), "hello big ");
    pad.type_text("\u{7F}");
    assert_eq!(pad.text(), "hello ");
    // A selection is just deleted.
    pad.set_sel(0, 2);
    pad.type_text("\u{7F}");
    assert_eq!(pad.text(), "llo ");
    pad.close_discarding();
}

/// Shift+Tab's command. (The key itself can't be sent: a posted key carries no Shift state.)
#[test]
fn shift_tab_outdents_the_line_or_the_selected_lines() {
    let d = TempDir::new("outdent");
    let pad = Pad::open(&d.file("o.txt", b"\t\tone\r\n    two\r\nthree\r\n\tfour"));
    pad.wait_visible();
    // The caret's line, from anywhere in it.
    pad.set_sel(4, 4);
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "\tone\r\n    two\r\nthree\r\n\tfour");
    assert_eq!(pad.sel(), (3, 3));
    assert!(pad.modified() && pad.title().starts_with('*'));
    // Every selected line, as one undo step.
    pad.command(IDM_SELECTALL);
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "one\r\ntwo\r\nthree\r\nfour");
    assert_eq!(pad.sel(), (0, 21));
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "\tone\r\n    two\r\nthree\r\n\tfour");
    // A backward selection keeps the caret at its start; the line it doesn't reach stays.
    pad.set_sel(12, 1);
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "one\r\ntwo\r\nthree\r\n\tfour");
    assert_eq!((pad.sel(), pad.caret()), ((0, 7), 0));
    // An unindented line: nothing happens.
    pad.set_sel(12, 12);
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "one\r\ntwo\r\nthree\r\n\tfour");
    assert_eq!(pad.sel(), (12, 12));
    pad.close_discarding();
}

/// Undo of Tab or Shift+Tab on lines gives back the user's selection, not the
/// whole lines it changed, backward too; redo the selection Tab left (#66).
#[test]
fn undo_and_redo_of_tab_on_lines_give_back_the_selections() {
    let d = TempDir::new("tabundo");
    let pad = Pad::open(&d.file("t.txt", b"one\r\n  two"));
    pad.wait_visible();
    pad.set_sel(1, 8);
    pad.type_text("\t");
    assert_eq!(pad.text(), "    one\r\n      two");
    let tabbed = (pad.sel(), pad.caret());
    pad.command(IDM_UNDO);
    assert_eq!((pad.text().as_str(), pad.sel(), pad.caret()), ("one\r\n  two", (1, 8), 8));
    assert_eq!(send(pad.edit(), EM_REDO, 0, 0), 1);
    assert_eq!((pad.text().as_str(), (pad.sel(), pad.caret())), ("    one\r\n      two", tabbed));
    pad.command(IDM_UNDO);
    pad.set_sel(8, 1);
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "one\r\ntwo");
    let outdented = (pad.sel(), pad.caret());
    pad.command(IDM_UNDO);
    assert_eq!((pad.text().as_str(), pad.sel(), pad.caret()), ("one\r\n  two", (1, 8), 1));
    assert_eq!(send(pad.edit(), EM_REDO, 0, 0), 1);
    assert_eq!((pad.text().as_str(), (pad.sel(), pad.caret())), ("one\r\ntwo", outdented));
    pad.close_discarding();
}

/// With `tabs_to_spaces=false` in the config file, Tab types a tab, as in the original.
#[test]
fn tab_indents_the_selected_lines() {
    let key = new_key();
    config_set(&key, "tabs_to_spaces", "false");
    let d = TempDir::new("indent");
    let pad = Pad::launch_with_key(&format!("\"{}\"", d.file("i.txt", b"one\r\ntwo\r\n\r\nthree").display()), Some(&key));
    pad.wait_visible();
    // With no selection, Tab types a tab.
    pad.set_sel(1, 1);
    pad.type_text("\t");
    assert_eq!(pad.text(), "o\tne\r\ntwo\r\n\r\nthree");
    pad.command(IDM_UNDO);
    // A selection within a line indents that line.
    pad.set_sel(0, 2);
    pad.type_text("\t");
    assert_eq!(pad.text(), "\tone\r\ntwo\r\n\r\nthree");
    assert_eq!(pad.sel(), (0, 3));
    pad.command(IDM_UNDO);
    // Across lines it indents each non-empty line, as one undo step.
    pad.command(IDM_SELECTALL);
    pad.type_text("\t");
    assert_eq!(pad.text(), "\tone\r\n\ttwo\r\n\r\n\tthree");
    assert_eq!(pad.sel(), (0, 20));
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "one\r\ntwo\r\n\r\nthree");
    // Shift+Tab takes it off again.
    pad.command(IDM_SELECTALL);
    pad.type_text("\t");
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "one\r\ntwo\r\n\r\nthree");
    assert_eq!(pad.sel(), (0, 17));
    pad.close_discarding();
    assert_eq!(config_get(&key, "tabs_to_spaces").as_deref(), Some("false"), "the line is kept");
    config_delete(&key);
}

/// `tabs_to_spaces` is on unless the config file turns it off: Tab types
/// spaces up to the next tab stop (every 4 columns), and indents lines with 4
/// spaces. Tabs already in the file stay tabs, on open and on save.
#[test]
fn tab_types_spaces_to_the_next_tab_stop() {
    let key = new_key();
    let d = TempDir::new("tabspaces");
    let p = d.file("s.txt", b"one\r\n\ttwo\r\n\r\nthree");
    let pad = Pad::launch_with_key(&format!("\"{}\"", p.display()), Some(&key));
    pad.wait_visible();
    assert_eq!(pad.text(), "one\r\n\ttwo\r\n\r\nthree", "the file's tab is kept");
    // From column 1, three spaces reach column 4; from there, four more.
    pad.set_sel(1, 1);
    pad.type_text("\t");
    assert_eq!((pad.text().as_str(), pad.sel()), ("o   ne\r\n\ttwo\r\n\r\nthree", (4, 4)));
    pad.type_text("\t");
    assert_eq!(pad.text(), "o       ne\r\n\ttwo\r\n\r\nthree");
    // Typed spaces, for undo: one step with the typing they follow, as a tab is.
    pad.type_text("x");
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "o       ne\r\n\ttwo\r\n\r\nthree", "x after spaces starts a word of its own");
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "one\r\n\ttwo\r\n\r\nthree");
    // After a tab, columns count from its tab stop: "\tt" ends at column 5.
    pad.set_sel(7, 7);
    pad.type_text("\t");
    assert_eq!(pad.text(), "one\r\n\tt   wo\r\n\r\nthree");
    pad.command(IDM_UNDO);
    // A selection: 4 spaces before each non-empty line, in front of the tab already there.
    pad.command(IDM_SELECTALL);
    pad.type_text("\t");
    assert_eq!((pad.text().as_str(), pad.sel()), ("    one\r\n    \ttwo\r\n\r\n    three", (0, 30)));
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "one\r\n\ttwo\r\n\r\nthree", "Shift+Tab takes them off again");
    // Saving keeps the file's tab, and writes the typed spaces.
    pad.set_sel(0, 0);
    pad.type_text("\t");
    pad.command(IDM_SAVE);
    assert_eq!(std::fs::read(&p).unwrap(), b"    one\r\n\ttwo\r\n\r\nthree");
    pad.close_discarding();
    assert_eq!(config_get(&key, "tabs_to_spaces").as_deref(), Some("true"), "written to the file, to be found and changed");
    config_delete(&key);
}

/// A tab is as wide as 4 spaces (the original's are 8), whatever the font, zoom or word wrap.
#[test]
fn tabs_are_four_characters_wide() {
    let key = new_key();
    // Far from the system font the control has before n7e pad sets its font.
    config_set(&key, "font_size", "30");
    let d = TempDir::new("tabs");
    let pad = Pad::launch_with_key(&format!("\"{}\"", d.file("t.txt", b"\tx\r\n    x").display()), Some(&key));
    pad.wait_visible();
    // Low word: the character's x position.
    let x = |i: usize| send(pad.edit(), EM_POSFROMCHAR, i, 0) & 0xFFFF;
    let check = |when: &str| {
        assert!(x(1) > x(0), "{when}");
        assert_eq!(x(1), x(8), "the x after the tab and after 4 spaces, {when}");
    };
    // Every zoom level, 10% to 500%.
    for _ in 0..9 { pad.command(IDM_ZOOMOUT); }
    for step in 0..50 {
        check(&format!("at zoom step {step}"));
        pad.command(IDM_ZOOMIN);
    }
    // Back to 150%: at 500% and 30 pt the line is wider than a small window, so wrapping would split it after the tab.
    pad.command(IDM_ZOOMRESET);
    for _ in 0..5 { pad.command(IDM_ZOOMIN); }
    pad.command(IDM_WRAP);
    check("after Word Wrap rebuilt the control");
    pad.close_discarding();
    config_delete(&key);
}

/// (vertical, horizontal): whether each scroll bar is in view, taking room from the text.
fn bars_in_view(pad: &Pad) -> (bool, bool) {
    let (w, mut h) = client_size(pad.hwnd);
    if let Some(sb) = child_of_class(pad.hwnd, "msctls_statusbar32") { h -= window_size(sb).1; }
    let (ew, eh) = window_size(pad.edit());
    let (tw, th) = client_size(pad.edit());
    // The text fills the area, or a bar inside it takes some; one out of view is just past its edge.
    assert!((tw == w && ew > w || ew == w && tw < w) && (th == h || eh == h && th < h),
            "area {w}x{h}, control {ew}x{eh}, text {tw}x{th}");
    (tw < w, th < h)
}

#[test]
fn scroll_bars_show_only_when_there_is_something_to_scroll() {
    let pad = Pad::empty();
    pad.wait_visible();
    let bars = || bars_in_view(&pad);
    assert_eq!(bars(), (false, false), "empty");
    set_text(pad.edit(), &"x\r\n".repeat(500));
    assert_eq!(bars(), (true, false), "many lines");
    set_text(pad.edit(), &"x".repeat(5000));
    assert_eq!(bars(), (false, true), "one long line");
    set_text(pad.edit(), "");
    assert_eq!(bars(), (false, false), "emptied");
    pad.command(IDM_WRAP);
    assert_eq!(bars(), (false, false), "word wrap, empty");
    set_text(pad.edit(), &"x ".repeat(5000));
    assert_eq!(bars(), (true, false), "word wrap, one long line");
    // Typing goes through WM_CHAR rather than WM_SETTEXT.
    pad.set_sel(0, -1);
    pad.type_text("\x08");
    assert_eq!(bars(), (false, false), "word wrap, deleted by typing");
    pad.close_discarding();
}

/// Word Wrap off: the horizontal bar stays while a line is as wide as the
/// view, and once none is, the view is back at the left edge and the bar
/// goes (issue 57; the stock control keeps its widest range for ever).
#[test]
fn horizontal_bar_goes_once_no_line_is_too_wide() {
    let pad = Pad::empty();
    pad.wait_visible();
    let bars = || bars_in_view(&pad);
    // A character's x in the view (negative when scrolled past it).
    let x = |i: usize| send(pad.edit(), EM_POSFROMCHAR, i, 0) as u16 as i16 as i32;
    let view = || client_size(pad.edit()).0;
    let len = || pad.text().encode_utf16().count();

    // Backspace by Backspace: the bar stays until the line fits, then goes, the view at the left edge.
    pad.type_text(&"x".repeat(300));
    assert!(bars().1 && x(0) < 0, "a long line, scrolled to its end");
    let cw = x(299) - x(298);
    loop {
        let (n, wide) = (len(), x(len() - 1) - x(0) + cw);
        pad.type_text("\x08");
        if !bars().1 {
            assert!(wide + 2 * cw >= view(), "the bar went with a line {wide} px wide in a {} px view", view());
            break;
        }
        assert!(n > 2, "the bar stayed with the line deleted");
    }
    assert!(len() > 10 && x(0) >= 0 && x(len() - 1) + cw <= view(), "at the left edge, the line in view");

    // Another long line keeps it; the bar goes once both are cut back, here as a selection.
    set_text(pad.edit(), &format!("{}\r\n{}", "a".repeat(300), "b".repeat(300)));
    pad.caret_to_end();
    assert!(bars().1);
    pad.set_sel(310, 602);
    pad.type_text("\x08");
    assert!(bars().1, "the first line is still too wide");
    pad.set_sel(10, 300);
    pad.type_text("\x08");
    assert_eq!(pad.text(), format!("{}\r\n{}", "a".repeat(10), "b".repeat(8)));
    assert!(!bars().1 && x(0) >= 0, "both fit");

    // It comes back with a long line, typed or undone.
    pad.command(IDM_UNDO);
    assert!(bars().1, "undo brought the long line back");
    pad.command(IDM_UNDO);
    set_text(pad.edit(), "");
    pad.type_text(&"y".repeat(300));
    assert!(bars().1, "typed again");
    pad.close_discarding();
}

#[test]
fn time_date_inserts_text() {
    let pad = Pad::empty();
    pad.wait_visible();
    pad.command(IDM_TIMEDATE);
    let t = pad.text();
    assert!(t.len() >= 8 && t.chars().any(|c| c.is_ascii_digit()), "{t:?}");
    pad.close_discarding();
}

#[test]
fn word_wrap_keeps_text_selection_and_unsaved_state() {
    let d = TempDir::new("wrap");
    let pad = Pad::open(&d.file("wrap.txt", b"abcdef\nghij"));
    pad.wait_visible();
    pad.type_text("Z");
    pad.set_sel(2, 5);
    let before = pad.edit();
    assert!(style(before) & WS_HSCROLL != 0);
    pad.command(IDM_WRAP);
    let after = pad.edit();
    assert!(style(after) & WS_HSCROLL == 0, "wrapped control has no horizontal scroll bar");
    assert_eq!(pad.text(), "Zabcdef\nghij");
    assert_eq!(pad.sel(), (2, 5));
    assert!(pad.modified() && pad.title().starts_with('*'));
    pad.command(IDM_WRAP);
    assert_eq!(pad.text(), "Zabcdef\nghij");
    // The LF mode survives the rebuild: Enter still inserts LF.
    pad.caret_to_end();
    pad.type_text("\r");
    assert_eq!(pad.text(), "Zabcdef\nghij\n");
    pad.close_discarding();
}

#[test]
fn zoom_and_status_bar_commands() {
    let pad = Pad::empty();
    pad.wait_visible();
    assert!(child_of_class(pad.hwnd, "msctls_statusbar32").is_some(), "status bar on by default");
    pad.command(IDM_STATUSBAR);
    assert!(child_of_class(pad.hwnd, "msctls_statusbar32").is_none());
    pad.command(IDM_STATUSBAR);
    assert!(child_of_class(pad.hwnd, "msctls_statusbar32").is_some());
    for _ in 0..60 { pad.command(IDM_ZOOMIN); }
    for _ in 0..60 { pad.command(IDM_ZOOMOUT); }
    pad.command(IDM_ZOOMRESET);
    assert!(pad.responsive());
    pad.close_discarding();
}

// ---------------------------------------------------------------- find, replace, go to

const FIND_EDIT: i32 = 0x480;
const REPLACE_EDIT: i32 = 0x481;
const REPLACE_ONE: i32 = 0x400;
const REPLACE_ALL: i32 = 0x401;

#[test]
fn replace_swaps_a_selected_match_then_finds_the_next() {
    let d = TempDir::new("replace_one");
    let pad = Pad::open(&d.file("r.txt", b"one two one two"));
    pad.wait_visible();
    pad.set_sel(0, 3);
    pad.command_async(IDM_REPLACE);
    let dlg = pad.dialog("Replace");
    set_text(dlg_item(dlg, REPLACE_EDIT), "1");
    // The selection isn't a match, so Replace only finds the next one.
    pad.set_sel(4, 4);
    pad.press(dlg, REPLACE_ONE);
    wait_for("next match selected", || (pad.sel() == (8, 11)).then_some(()));
    assert_eq!(pad.text(), "one two one two");
    // Now it is: it's replaced, and the search for the next one fails.
    pad.press(dlg, REPLACE_ONE);
    let (h, msg) = pad.message_box();
    assert_eq!(msg, "Cannot find \"one\"");
    assert_eq!(pad.text(), "one two 1 two");
    pad.press(h, IDCANCEL);
    wait_for("message closed", || (!pad.has_message_box()).then_some(()));
    pad.press(dlg, IDCANCEL);
    wait_for("dialog closed", || pad.find_dialog("Replace").is_none().then_some(()));
    pad.close_discarding();
}

#[test]
fn replace_all_is_case_insensitive_and_one_undo_step() {
    let d = TempDir::new("replace");
    let pad = Pad::open(&d.file("r.txt", b"cat Cat cAT dog"));
    pad.wait_visible();
    pad.set_sel(0, 3); // seeds the Find box, which enables the buttons
    pad.command_async(IDM_REPLACE);
    let dlg = pad.dialog("Replace");
    assert_eq!(get_text(dlg_item(dlg, FIND_EDIT)), "cat", "seeded from the selection");
    set_text(dlg_item(dlg, REPLACE_EDIT), "bird");
    pad.press(dlg, REPLACE_ALL);
    wait_for("replace all", || (pad.text() == "bird bird bird dog").then_some(()));
    pad.press(dlg, IDCANCEL);
    wait_for("dialog closed", || pad.find_dialog("Replace").is_none().then_some(()));
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "cat Cat cAT dog", "Replace All undoes in one step");
    pad.close_discarding();
}

#[test]
fn find_next_previous_and_not_found() {
    let d = TempDir::new("find");
    let pad = Pad::open(&d.file("f.txt", b"ab xx ab xx ab"));
    pad.wait_visible();
    pad.set_sel(0, 2);
    pad.command_async(IDM_FIND);
    let dlg = pad.dialog("Find");
    pad.press(dlg, IDCANCEL);
    wait_for("find closed", || pad.find_dialog("Find").is_none().then_some(()));

    pad.command(IDM_FINDNEXT);
    assert_eq!(pad.sel(), (6, 8));
    pad.command(IDM_FINDNEXT);
    assert_eq!(pad.sel(), (12, 14));
    pad.command(IDM_FINDPREV);
    assert_eq!(pad.sel(), (6, 8));

    pad.set_sel(12, 14);
    pad.command_async(IDM_FINDNEXT);
    let (h, msg) = pad.message_box();
    assert_eq!(msg, "Cannot find \"ab\"");
    pad.press(h, IDCANCEL); // an MB_OK box's button has id IDCANCEL
    wait_for("message closed", || (!pad.has_message_box()).then_some(()));
    assert_eq!(pad.sel(), (12, 14), "selection unchanged when nothing is found");
    pad.close_discarding();
}

#[test]
fn find_wraps_around_when_enabled() {
    let key = new_key();
    config_set(&key, "find_wrap_around", "true");
    let d = TempDir::new("wrap_find");
    let pad = Pad::launch_with_key(&format!("\"{}\"", d.file("f.txt", b"ab xx ab xx ab").display()), Some(&key));
    pad.wait_visible();
    let status = child_of_class(pad.hwnd, "msctls_statusbar32").expect("status bar");
    // SB_GETTEXTLENGTHW: low word is the length of part 0.
    let part0_len = || send(status, 0x40C, 0, 0) & 0xFFFF;

    // Seed the pattern through the dialog; the Wrap around box comes up checked.
    pad.set_sel(0, 2);
    pad.command_async(IDM_FIND);
    let dlg = pad.dialog("Find");
    let wrap_box = descendants(dlg).into_iter().find(|&h| try_get_text(h).is_some_and(|s| s.replace('&', "") == "Wrap around"))
        .expect("Wrap around check box");
    assert_eq!(send(wrap_box, BM_GETCHECK, 0, 0), 1, "checked from fWrapAround");
    pad.press(dlg, IDCANCEL);
    wait_for("find closed", || pad.find_dialog("Find").is_none().then_some(()));

    pad.set_sel(12, 14);
    pad.command(IDM_FINDNEXT);
    assert!(!pad.has_message_box(), "no Cannot find box");
    assert_eq!(pad.sel(), (0, 2), "wrapped to the top");
    assert_eq!(part0_len(), " Found next from the top".len());
    pad.command(IDM_FINDNEXT);
    assert_eq!(pad.sel(), (6, 8));
    assert_eq!(part0_len(), 0, "cleared by a find that didn't wrap");

    pad.set_sel(0, 2);
    pad.command(IDM_FINDPREV);
    assert_eq!(pad.sel(), (12, 14), "wrapped to the bottom");
    assert_eq!(part0_len(), " Found next from the bottom".len());
    pad.close_discarding();
    assert_eq!(config_get(&key, "find_wrap_around").as_deref(), Some("true"), "kept after Find was used");
    assert_eq!(config_get(&key, "find_match_case").as_deref(), Some("false"), "saved after Find was used");
    assert_eq!(config_get(&key, "find_up").as_deref(), Some("false"));
    config_delete(&key);
}

// ---------------------------------------------------------------- regex mode (regex.dll)

const ID_FIND_MODE: i32 = 0x7E00;

fn regex_dll() -> (&'static str, Vec<u8>) { ("regex.dll", std::fs::read(plugin_dll("regex")).unwrap()) }

/// Open Find (or Replace), tick Regex mode as the user would, type `pattern`.
fn regex_dialog(pad: &Pad, replace: bool, pattern: &str) -> HWND {
    pad.command_async(if replace { IDM_REPLACE } else { IDM_FIND });
    let dlg = pad.dialog(if replace { "Replace" } else { "Find" });
    let b = dlg_item(dlg, ID_FIND_MODE);
    assert_ne!(b, 0, "the Regex mode box");
    send(b, BM_SETCHECK, 1, 0);
    pad.press(dlg, ID_FIND_MODE); // the BN_CLICKED a click sends
    set_text(dlg_item(dlg, FIND_EDIT), pattern);
    dlg
}

fn close_dialog(pad: &Pad, dlg: HWND, title: &str) {
    pad.press(dlg, IDCANCEL);
    wait_for("dialog closed", || pad.find_dialog(title).is_none().then_some(()));
}

/// Without regex.dll the dialogs have no Regex mode box, and a saved
/// `find_mode=true` changes nothing: Find is plain text.
#[test]
fn without_the_regex_plugin_find_is_plain_text() {
    let key = new_key();
    config_set(&key, "find_mode", "true");
    let d = TempDir::new("noregex");
    let pad = Pad::launch_with_key(&format!("\"{}\"", d.file("f.txt", b"abc a.c").display()), Some(&key));
    pad.wait_visible();
    pad.set_sel(4, 7); // seeds the Find box with "a.c"
    for (cmd, title) in [(IDM_FIND, "Find"), (IDM_REPLACE, "Replace")] {
        pad.command_async(cmd);
        let dlg = pad.dialog(title);
        assert_eq!(dlg_item(dlg, ID_FIND_MODE), 0, "no box in {title}");
        close_dialog(&pad, dlg, title);
    }
    pad.set_sel(0, 0);
    pad.command(IDM_FINDNEXT);
    assert_eq!(pad.sel(), (4, 7), "the dot is a dot");
    pad.close_discarding();
    config_delete(&key);
}

/// Find Next and Find Previous with Regex mode ticked, Match case, an
/// invalid pattern, and the box remembered as `find_mode`.
#[test]
fn regex_mode_finds_matches() {
    let inst = Install::new("regexfind", &[regex_dll()]);
    let key = new_key();
    let pad = inst.launch("", Some(&key));
    pad.wait_visible();
    set_text(pad.edit(), "cat1 Cat22 cat333");
    pad.set_sel(0, 0);
    let dlg = regex_dialog(&pad, false, r"cat\d+");
    pad.press(dlg, IDOK);
    wait_for("first match", || (pad.sel() == (0, 4)).then_some(()));
    pad.press(dlg, IDOK);
    wait_for("Cat22, case ignored", || (pad.sel() == (5, 10)).then_some(()));
    close_dialog(&pad, dlg, "Find");
    pad.command(IDM_FINDNEXT);
    assert_eq!(pad.sel(), (11, 17), "the whole number, greedy");
    pad.command(IDM_FINDPREV);
    assert_eq!(pad.sel(), (5, 10));

    // Match case: Cat22 is passed over.
    pad.command_async(IDM_FIND);
    let dlg = pad.dialog("Find");
    assert_eq!(send(dlg_item(dlg, ID_FIND_MODE), BM_GETCHECK, 0, 0), 1, "still ticked");
    let case = descendants(dlg).into_iter().find(|&h| try_get_text(h).is_some_and(|s| s.replace('&', "") == "Match case"))
        .expect("Match case box");
    send(case, BM_SETCHECK, 1, 0);
    set_text(dlg_item(dlg, FIND_EDIT), r"cat\d+"); // the selection seeded "Cat22"
    pad.set_sel(0, 0);
    pad.press(dlg, IDOK);
    pad.press(dlg, IDOK);
    wait_for("cat333", || (pad.sel() == (11, 17)).then_some(()));

    // An invalid pattern says why, and the selection stays.
    set_text(dlg_item(dlg, FIND_EDIT), "cat(");
    pad.press(dlg, IDOK);
    let (h, msg) = pad.message_box();
    assert_eq!(msg, "Invalid regular expression: a ( has no ).");
    pad.press(h, IDCANCEL);
    wait_for("message closed", || (!pad.has_message_box()).then_some(()));
    assert_eq!(pad.sel(), (11, 17));
    close_dialog(&pad, dlg, "Find");
    pad.close_discarding();
    assert_eq!(config_get(&key, "find_mode").as_deref(), Some("true"), "the box is remembered");

    // Next time it comes up ticked; unticking it is remembered too.
    let pad = inst.launch("", Some(&key));
    pad.wait_visible();
    pad.command_async(IDM_REPLACE);
    let dlg = pad.dialog("Replace");
    let b = dlg_item(dlg, ID_FIND_MODE);
    assert_eq!(send(b, BM_GETCHECK, 0, 0), 1, "ticked from find_mode");
    send(b, BM_SETCHECK, 0, 0);
    pad.press(dlg, ID_FIND_MODE);
    close_dialog(&pad, dlg, "Replace");
    pad.close_discarding();
    assert_eq!(config_get(&key, "find_mode").as_deref(), Some("false"));
    config_delete(&key);
}

/// Replace and Replace All with groups in Replace with; Replace All is one
/// undo step, and empty matches move on.
#[test]
fn regex_mode_replaces_with_groups() {
    let inst = Install::new("regexreplace", &[regex_dll()]);
    let pad = inst.launch("", None);
    pad.wait_visible();
    set_text(pad.edit(), "Smith, John\r\nDoe, Jane\r\n");
    pad.set_sel(0, 0);
    let dlg = regex_dialog(&pad, true, r"(\w+), (\w+)");
    set_text(dlg_item(dlg, REPLACE_EDIT), "$2 $1 ($$)");
    // The caret isn't a match: Replace only finds the first.
    pad.press(dlg, REPLACE_ONE);
    wait_for("first match", || (pad.sel() == (0, 11)).then_some(()));
    pad.press(dlg, REPLACE_ONE);
    wait_for("replaced, next found", || (pad.text() == "John Smith ($)\r\nDoe, Jane\r\n").then_some(()));
    assert_eq!(pad.sel(), (16, 25));
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "Smith, John\r\nDoe, Jane\r\n");

    pad.press(dlg, REPLACE_ALL);
    wait_for("replace all", || (pad.text() == "John Smith ($)\r\nJane Doe ($)\r\n").then_some(()));
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "Smith, John\r\nDoe, Jane\r\n", "Replace All undoes in one step");

    // ^ matches at every line start, the empty line after the last break too.
    set_text(dlg_item(dlg, FIND_EDIT), "^");
    set_text(dlg_item(dlg, REPLACE_EDIT), "> ");
    pad.press(dlg, REPLACE_ALL);
    wait_for("quoted", || (pad.text() == "> Smith, John\r\n> Doe, Jane\r\n> ").then_some(()));
    close_dialog(&pad, dlg, "Replace");
    pad.close_discarding();
}

/// Wrap around and empty matches: Find Next on `$` goes from line end to
/// line end and wraps to the first, Find Previous wraps to the very end, and
/// Replace on the empty match at the caret inserts there, then moves on.
#[test]
fn regex_mode_wraps_and_moves_past_empty_matches() {
    let inst = Install::new("regexwrap", &[regex_dll()]);
    let key = new_key();
    config_set(&key, "find_wrap_around", "true");
    let pad = inst.launch("", Some(&key));
    pad.wait_visible();
    set_text(pad.edit(), "ab\r\ncd");
    pad.set_sel(0, 0);
    let dlg = regex_dialog(&pad, false, "$");
    pad.press(dlg, IDOK);
    wait_for("the first line's end", || (pad.sel() == (2, 2)).then_some(()));
    close_dialog(&pad, dlg, "Find");
    pad.command(IDM_FINDNEXT);
    assert_eq!(pad.sel(), (6, 6), "on, not stuck");
    pad.command(IDM_FINDNEXT);
    assert_eq!(pad.sel(), (2, 2), "wrapped to the top");
    pad.command(IDM_FINDPREV);
    assert_eq!(pad.sel(), (6, 6), "wrapped to the very end");
    pad.command(IDM_FINDPREV);
    assert_eq!(pad.sel(), (2, 2));

    pad.set_sel(0, 0);
    let dlg = regex_dialog(&pad, true, "^");
    set_text(dlg_item(dlg, REPLACE_EDIT), "> ");
    pad.press(dlg, REPLACE_ONE);
    wait_for("replaced", || (pad.text() == "> ab\r\ncd").then_some(()));
    assert_eq!(pad.sel(), (6, 6), "the next line's start");
    close_dialog(&pad, dlg, "Replace");
    pad.close_discarding();
    config_delete(&key);
}

#[test]
fn go_to_line() {
    let d = TempDir::new("goto");
    let pad = Pad::open(&d.file("g.txt", b"l1\r\nl2\nl3"));
    pad.wait_visible();
    pad.command_async(IDM_GOTO);
    let dlg = pad.dialog("Go To Line");
    assert_eq!(get_text(dlg_item(dlg, 100)), "1", "starts at the current line");
    set_text(dlg_item(dlg, 100), "3");
    pad.press(dlg, IDOK);
    wait_for("go to", || (pad.sel() == (7, 7)).then_some(()));

    // Out of range: complains and stays open.
    pad.command_async(IDM_GOTO);
    let dlg = pad.dialog("Go To Line");
    set_text(dlg_item(dlg, 100), "99");
    pad.press(dlg, IDOK);
    let warn = pad.dialog("n7e_pad - Goto Line");
    pad.press(warn, IDCANCEL);
    wait_for("warning closed", || pad.find_dialog("n7e_pad - Goto Line").is_none().then_some(()));
    let dlg = pad.dialog("Go To Line");
    pad.press(dlg, IDCANCEL);
    wait_for("go to closed", || pad.find_dialog("Go To Line").is_none().then_some(()));
    assert_eq!(pad.sel(), (7, 7));
    pad.close_discarding();
}

// ---------------------------------------------------------------- settings

#[test]
fn settings_persist_between_runs() {
    let key = new_key();
    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    pad.command(IDM_WRAP);
    pad.command(IDM_STATUSBAR);
    pad.close_discarding();
    assert_eq!(config_get(&key, "word_wrap").as_deref(), Some("true"));
    assert_eq!(config_get(&key, "status_bar").as_deref(), Some("false"));

    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    assert!(style(pad.edit()) & WS_HSCROLL == 0, "word wrap restored");
    assert!(child_of_class(pad.hwnd, "msctls_statusbar32").is_none(), "status bar stays hidden");
    pad.close_discarding();
    config_delete(&key);
}

/// Logoff and shutdown end the process without a WM_CLOSE, so the settings
/// are saved on WM_ENDSESSION.
#[test]
fn settings_are_saved_when_the_session_ends() {
    let key = new_key();
    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    pad.command(IDM_WRAP);
    assert_eq!(config_get(&key, "word_wrap"), None, "nothing saved yet");
    send(pad.hwnd, WM_ENDSESSION, 1, 0);
    assert_eq!(config_get(&key, "word_wrap").as_deref(), Some("true"));
    pad.close_discarding();
    config_delete(&key);
}

#[test]
fn window_position_is_restored_exactly() {
    let pos = [("window_x", "100"), ("window_y", "120"), ("window_width", "640"), ("window_height", "480")];
    for maximized in ["false", "true"] {
        let key = new_key();
        for (name, v) in pos { config_set(&key, name, v); }
        config_set(&key, "window_maximized", maximized);
        let pad = Pad::launch_with_key("", Some(&key));
        pad.wait_visible();
        pad.close_discarding();
        // Saved back unchanged, so the window opened where it was saved. (It
        // would creep by the taskbar's size if that were at the top or left.)
        for (name, v) in pos { assert_eq!(config_get(&key, name).as_deref(), Some(v), "{name}, maximized {maximized}"); }
        assert_eq!(config_get(&key, "window_maximized").as_deref(), Some(maximized));
        config_delete(&key);
    }
}

#[test]
fn junk_settings_are_survivable() {
    let key = new_key();
    // A window position on a monitor that doesn't exist, nonsense values and lines.
    // (Not UTF-8, so read as ANSI.)
    std::fs::write(config_path(&key), b"window_x=30000\nwindow_y=30000\nwindow_width=800\nwindow_height=600\n\
        font_size=99999\nfont_weight=123456\nword_wrap=7\nfont_charset=-1\n[section]\nno equals\n=\n\xff\n").unwrap();
    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    assert!(pad.on_a_monitor(), "window was moved onto a monitor: {:?}", pad.rect());
    assert!(pad.responsive());
    pad.type_text("still works");
    assert_eq!(pad.text(), "still works");
    pad.close_discarding();
    // The position it was given instead is saved; the junk it didn't change is left.
    assert_ne!(config_get(&key, "window_x").as_deref(), Some("30000"));
    assert_eq!(config_get(&key, "font_size").as_deref(), Some("99999"));
    assert!(std::fs::read_to_string(config_path(&key)).unwrap().contains("[section]\nno equals\n"));
    config_delete(&key);
}

/// The config file is plain text a person can edit: comments and lines
/// n7e pad doesn't know are kept, and only the settings changed while it
/// ran are written, so an edit made meanwhile (in n7e pad itself, say) stays.
#[test]
fn the_config_file_keeps_what_it_did_not_change() {
    let key = new_key();
    std::fs::write(config_path(&key), "# my settings\r\n; ini-style comment\r\nWord_Wrap = false\r\nmy_own_thing=42\r\n").unwrap();
    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    pad.command(IDM_WRAP);
    // Someone edits the file while the window is open.
    config_set(&key, "status_bar", "false");
    config_set(&key, "font", "Courier New");
    pad.close_discarding();
    let text = std::fs::read_to_string(config_path(&key)).unwrap();
    assert!(text.starts_with("# my settings\r\n; ini-style comment\r\nword_wrap=true\r\nmy_own_thing=42\r\n"), "{text}");
    assert_eq!(config_get(&key, "status_bar").as_deref(), Some("false"), "the edit made meanwhile stays:\n{text}");
    assert_eq!(config_get(&key, "font").as_deref(), Some("Courier New"));
    assert!(config_get(&key, "window_width").is_some(), "settings it didn't list are added");
    assert_eq!(config_get(&key, "find_up"), None, "Find options only once Find was used");

    // And the next start reads them.
    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    assert!(style(pad.edit()) & WS_HSCROLL == 0, "word wrap");
    assert!(child_of_class(pad.hwnd, "msctls_statusbar32").is_none(), "status bar hidden");
    pad.close_discarding();
    config_delete(&key);
}

/// Edit > Preferences opens the config file this window uses, writing it
/// first if it isn't there yet, in the empty Untitled document; choosing it
/// again shows it rather than opening it twice, and an edit saved there
/// survives the window's own save of its settings on closing (issue 10).
#[test]
fn preferences_opens_the_config_file() {
    let key = new_key();
    let path = config_path(&key);
    let _ = std::fs::remove_file(&path);
    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    let items = pad.menu_items(1);
    assert_eq!(items[items.len() - 2..], [("".to_string(), false), ("Pr&eferences".to_string(), false)], "{items:?}");
    assert_eq!(items[items.len() - 3].0, "Time/&Date\tF5");

    pad.command(IDM_PREFERENCES);
    let name = format!("{key}.config - ");
    assert!(pad.title().starts_with(&name), "{}", pad.title());
    assert!(path.exists(), "a missing config is written first");
    assert!(pad.text().contains("word_wrap=false"), "{}", pad.text());
    assert!(!pad.modified());

    pad.set_sel(0, 0);
    pad.type_text("# mine\r");
    pad.command(IDM_PREFERENCES);
    assert!(pad.title().starts_with(&format!("*{name}")), "shown as it is, not opened again: {}", pad.title());
    assert!(pad.text().starts_with("# mine\r\n"));
    pad.command(IDM_LASTDOC);
    assert!(pad.title().starts_with(&format!("*{name}")), "the Untitled document was reused: {}", pad.title());

    pad.command(IDM_SAVE);
    pad.command(IDM_WRAP);
    pad.close_discarding();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# mine\r\n"), "the user's edit stays:\n{text}");
    assert_eq!(config_get(&key, "word_wrap").as_deref(), Some("true"), "{text}");
    config_delete(&key);
}

/// A setting deleted from the config, or the whole file, while a window is
/// open stays deleted when the window closes: it writes only what it changed.
#[test]
fn a_setting_deleted_while_open_stays_deleted() {
    let key = new_key();
    let path = config_path(&key);
    std::fs::write(&path, "font_size=14\r\nword_wrap=true\r\nstatus_bar=false\r\n").unwrap();
    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    std::fs::write(&path, "word_wrap=true\r\nstatus_bar=false\r\n").unwrap();
    pad.close_discarding();
    assert_eq!(config_get(&key, "font_size"), None, "{}", std::fs::read_to_string(&path).unwrap());
    assert_eq!(config_get(&key, "word_wrap").as_deref(), Some("true"));
    assert!(config_get(&key, "window_x").is_some(), "a setting the file never named is added");

    let pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    std::fs::remove_file(&path).unwrap();
    pad.close_discarding();
    // Back to the defaults: font_size, deleted before this window started, is
    // the only setting the file didn't name then, so it comes back at 11.
    for name in ["word_wrap", "status_bar", "window_x"] {
        assert_eq!(config_get(&key, name), None, "{name}");
    }
    assert!(matches!(config_get(&key, "font_size").as_deref(), None | Some("11")));
    config_delete(&key);
}

/// Windows closing together (the taskbar's Close all windows, logoff) take
/// turns at the config, so neither loses the other's change.
#[test]
fn windows_closing_together_keep_each_others_changes() {
    for round in 0..5 {
        let key = new_key();
        let mut a = Pad::launch_with_key("", Some(&key));
        let mut b = Pad::launch_with_key("", Some(&key));
        a.wait_visible();
        b.wait_visible();
        a.command(IDM_WRAP);
        b.command(IDM_STATUSBAR);
        post(a.hwnd, WM_CLOSE, 0, 0);
        post(b.hwnd, WM_CLOSE, 0, 0);
        assert_eq!(a.wait_exit(), 0);
        assert_eq!(b.wait_exit(), 0);
        let text = std::fs::read_to_string(config_path(&key)).unwrap();
        assert_eq!(config_get(&key, "word_wrap").as_deref(), Some("true"), "round {round}:\n{text}");
        assert_eq!(config_get(&key, "status_bar").as_deref(), Some("false"), "round {round}:\n{text}");
        config_delete(&key);
    }
}

/// Without N7E_PAD_CONFIG (the tests' own), the settings are in
/// `.n7e_pad\config` in HOME, else USERPROFILE: written whole, with no temp
/// file left beside them; and a config in another encoding (UTF-16, as
/// Notepad might save it) is read too.
#[test]
fn the_config_file_is_in_home() {
    let home = TempDir::new("cfghome");
    let file = home.0.join(".n7e_pad").join("config");
    let h = home.0.display().to_string();
    for env in [[("HOME", h.as_str()), ("USERPROFILE", "")], [("HOME", ""), ("USERPROFILE", h.as_str())]] {
        let _ = std::fs::remove_dir_all(home.0.join(".n7e_pad"));
        let env = [("N7E_PAD_CONFIG", ""), env[0], env[1]];
        let pad = Pad::launch_exe(Path::new(env!("CARGO_BIN_EXE_n7e_pad")), "", None, None, &env);
        pad.wait_visible();
        pad.command(IDM_WRAP);
        pad.close_discarding();
        assert_eq!(config_get_in(&file, "word_wrap").as_deref(), Some("true"), "{env:?}");
        let names: Vec<_> = std::fs::read_dir(home.0.join(".n7e_pad")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["config", "config.lock"], "no temp file left in the folder");
    }

    let utf16: Vec<u8> = [0xFEFFu16].into_iter().chain("status_bar=false\r\n".encode_utf16())
        .flat_map(u16::to_le_bytes).collect();
    std::fs::write(&file, utf16).unwrap();
    let pad = Pad::launch_exe(Path::new(env!("CARGO_BIN_EXE_n7e_pad")), "", None, None, &[("N7E_PAD_CONFIG", ""), ("HOME", &h)]);
    pad.wait_visible();
    assert!(child_of_class(pad.hwnd, "msctls_statusbar32").is_none(), "read from a UTF-16 file");
    assert!(style(pad.edit()) & WS_HSCROLL != 0, "no word wrap: the file doesn't say so");
    pad.close_discarding();
}

/// A config that can't be written (its folder can't be made) or can't be
/// read is given up on quietly, as the registry's was: no message, a clean
/// exit, and a config that couldn't be read is left as it was.
#[test]
fn a_config_that_cannot_be_saved_fails_quietly() {
    let home = TempDir::new("cfgbad");
    // A file where the folder should be.
    home.file(".n7e_pad", b"not a folder");
    let h = home.0.display().to_string();
    let mut pad = Pad::launch_exe(Path::new(env!("CARGO_BIN_EXE_n7e_pad")), "", None, None, &[("N7E_PAD_CONFIG", ""), ("HOME", &h)]);
    pad.wait_visible();
    pad.command(IDM_WRAP);
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);
    assert_eq!(std::fs::read(home.0.join(".n7e_pad")).unwrap(), b"not a folder");

    // Locked with no sharing by another program: not read, so not written over.
    let key = new_key();
    let path = config_path(&key);
    std::fs::write(&path, "word_wrap=true\r\n").unwrap();
    use std::os::windows::fs::OpenOptionsExt;
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let mut pad = Pad::launch_with_key("", Some(&key));
    pad.wait_visible();
    assert!(style(pad.edit()) & WS_HSCROLL != 0, "the defaults");
    pad.command(IDM_STATUSBAR);
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);
    drop(lock);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "word_wrap=true\r\n");
    config_delete(&key);
}

// ---------------------------------------------------------------- plugins and vim keys

const ID_ABOUT_PLUGINS: i32 = 101;

/// Open Help > About, return the plugin list it shows, and close it.
fn about_plugins(pad: &Pad) -> String {
    pad.command_async(IDM_ABOUT);
    let dlg = pad.dialog("About n7e_pad");
    let list = get_text(dlg_item(dlg, ID_ABOUT_PLUGINS));
    pad.press(dlg, IDOK);
    wait_for("about closed", || pad.find_dialog("About n7e_pad").is_none().then_some(()));
    list
}

#[test]
fn vim_keys_come_from_the_plugin() {
    // No plugins folder: plain typing, even with the old VimMode setting on.
    let key = new_key();
    config_set(&key, "VimMode", "1");
    let plain = Install::new("noplug", &[]);
    let pad = plain.launch("", Some(&key));
    pad.wait_visible();
    pad.type_text("dd");
    assert_eq!(pad.text(), "dd", "plain typing without vim.dll");
    assert!(about_plugins(&pad).starts_with("Plugins: none."));
    pad.close_discarding();

    // With plugins\vim.dll: Normal mode, so "x" deletes instead of typing.
    let vim = Install::with_vim("vimplug");
    let pad = vim.launch("", Some(&key));
    pad.wait_visible();
    pad.type_text("ihi\u{1B}");
    assert_eq!(pad.text(), "hi");
    pad.type_text("x");
    assert_eq!(pad.text(), "h");
    pad.type_text("Aend\u{1B}");
    assert_eq!(pad.text(), "hend");
    assert_eq!(about_plugins(&pad), "Plugins:\n    Vim keys (vim.dll)");
    pad.close_discarding();
    config_delete(&key);
}

#[test]
fn vim_commands_edit_and_save() {
    let vim = Install::with_vim("vim");
    let d = TempDir::new("vimfiles");
    let p = d.file("v.txt", b"one two three\r\nsecond line\r\nthird\r\n");
    let mut pad = vim.launch(&format!("\"{}\"", p.display()), None);
    pad.wait_visible();
    pad.type_text("wdw");
    assert_eq!(pad.text(), "one three\r\nsecond line\r\nthird\r\n");
    pad.type_text("jddp");
    assert_eq!(pad.text(), "one three\r\nthird\r\nsecond line\r\n");
    pad.type_text("ggotop\u{1B}");
    assert_eq!(pad.text(), "one three\r\ntop\r\nthird\r\nsecond line\r\n", "new lines use the file's CRLF");
    pad.type_text("u");
    assert_eq!(pad.text(), "one three\r\nthird\r\nsecond line\r\n", "u undoes");
    pad.type_text(":%s/e/E/g\r");
    assert_eq!(pad.text(), "onE thrEE\r\nthird\r\nsEcond linE\r\n");
    pad.type_text(":w\r");
    assert!(!pad.has_message_box());
    assert_eq!(std::fs::read(&p).unwrap(), b"onE thrEE\r\nthird\r\nsEcond linE\r\n");
    assert!(!pad.modified());
    pad.type_text("x:q!\r");
    assert_eq!(pad.wait_exit(), 0, ":q! closes without asking");
}

/// `:w` saves from inside a plugin callback: the check before saving still
/// asks, and a reload instead of `:wq` keeps the window open.
#[test]
fn vim_saving_over_a_change_made_elsewhere_asks_first() {
    let vim = Install::with_vim("vimchanged");
    let d = TempDir::new("vimchanged");
    let p = d.file("v.txt", b"mine\r\n");
    let mut pad = vim.launch(&format!("\"{}\"", p.display()), None);
    pad.wait_visible();
    pad.hold_file_checks(); // only the save can notice
    std::fs::write(&p, b"theirs\r\n").unwrap();
    pad.type_text(":wq");
    post(pad.edit(), WM_CHAR, '\r' as usize, 1); // the box would block a sent key
    let (h, msg) = pad.message_box();
    assert!(msg.ends_with("No saves your version over it."), "{msg}");
    pad.press(h, IDYES);
    wait_for("the reloaded text", || (pad.text() == "theirs\r\n").then_some(()));
    assert!(pad.alive(), "reloaded instead of saving, so :wq didn't quit");
    pad.type_text("x");
    assert_eq!(pad.text(), "heirs\r\n", "Vim keys still work");
    pad.type_text(":q!\r");
    assert_eq!(pad.wait_exit(), 0);
}

/// A plugin is told about a document loaded during its own callback (here
/// `:w` reloading instead), once the callback returns. Vim then resets, which
/// forgets the column `j` and `k` aim for.
#[test]
fn vim_hears_of_a_reload_during_its_own_save() {
    let vim = Install::with_vim("vimreload");
    let d = TempDir::new("vimreload");
    let p = d.file("v.txt", b"abcdefgh\r\nab\r\nabcdefgh\r\n");
    let pad = vim.launch(&format!("\"{}\"", p.display()), None);
    pad.wait_visible();
    pad.hold_file_checks(); // only the save can notice
    pad.type_text("5lj"); // column 5, down to "ab": on its last character, still aiming for column 5
    assert_eq!(pad.caret(), 11);
    std::fs::write(&p, b"ABCDEFGH\r\nAB\r\nABCDEFGH\r\nmore\r\n").unwrap();
    pad.type_text(":w");
    post(pad.edit(), WM_CHAR, '\r' as usize, 1); // the box would block a sent key
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    wait_for("the reloaded text", || pad.text().starts_with("ABC").then_some(()));
    assert_eq!(pad.caret(), 11, "the caret kept");
    pad.type_text("j");
    assert_eq!(pad.caret(), 15, "column 1 of the next line: the reset forgot column 5");
    pad.close_discarding();
}

/// An insert command plus what was typed comes back out as one step, as does
/// each other command.
#[test]
fn vim_undo_reverts_whole_commands() {
    let vim = Install::with_vim("vimundo");
    let d = TempDir::new("vimundofiles");
    let start = "one two\r\nthree\r\n";
    for keys in ["itop\u{1B}", "Atop\u{1B}", "cwnew\u{1B}", "ccnew\u{1B}", "otop\u{1B}", "Otop\u{1B}", "jOtop\u{1B}", "x", "dd", "jdd", "itop\u{1B}0"] {
        let p = d.file("u.txt", start.as_bytes());
        let pad = vim.launch(&format!("\"{}\"", p.display()), None);
        pad.wait_visible();
        pad.type_text(keys);
        assert_ne!(pad.text(), start, "{keys:?} changed nothing");
        pad.type_text("u");
        assert_eq!(pad.text(), start, "u after {keys:?}");
        pad.close_discarding();
    }
}

/// `R` overwrites as it types, Backspace puts back what it overwrote, and the
/// whole replacement is one undo step; a count and `.` repeat it (#67).
#[test]
fn vim_replace_mode() {
    let vim = Install::with_vim("vimreplace");
    let d = TempDir::new("vimreplacefiles");
    let start = "abcdef\r\nxyz\r\n";
    let p = d.file("r.txt", start.as_bytes());
    let pad = vim.launch(&format!("\"{}\"", p.display()), None);
    pad.wait_visible();
    pad.type_text("lRXY\u{8}Z\u{1B}");
    assert_eq!(pad.text(), "aXZdef\r\nxyz\r\n");
    assert_eq!(pad.caret(), 2, "one left, on the Z");
    pad.type_text("u");
    assert_eq!(pad.text(), start, "one undo step");
    // At the line's end it appends, and Enter breaks the line in the file's CRLF.
    pad.type_text("j02RAB\u{1B}");
    assert_eq!(pad.text(), "abcdef\r\nABAB\r\n");
    pad.type_text("k0.");
    assert_eq!(pad.text(), "ABABef\r\nABAB\r\n");
    pad.type_text("u");
    assert_eq!(pad.text(), "abcdef\r\nABAB\r\n");
    pad.type_text("0R1\r2\u{1B}");
    assert_eq!(pad.text(), "1\r\n2cdef\r\nABAB\r\n");
    pad.close_discarding();
}

/// `u` puts the caret back where it was before the command, as Vim does:
/// after `dd` or `J` on the caret's column, not where the command's edit began (#65).
#[test]
fn vim_undo_puts_the_caret_back() {
    let vim = Install::with_vim("vimundocaret");
    let d = TempDir::new("vimundocaretfiles");
    let p = d.file("c.txt", b"x\r\none two\r\nthree\r\n");
    let pad = vim.launch(&format!("\"{}\"", p.display()), None);
    pad.wait_visible();
    pad.type_text("jwdd");
    assert_eq!(pad.text(), "x\r\nthree\r\n");
    pad.type_text("u");
    assert_eq!(pad.text(), "x\r\none two\r\nthree\r\n");
    assert_eq!(pad.caret(), 7, "on `two`, where `dd` was typed");
    // `J` replaces the line break, after the caret: `u` still comes back to the caret.
    pad.type_text("J");
    assert_eq!(pad.text(), "x\r\none two three\r\n");
    pad.type_text("u");
    assert_eq!(pad.text(), "x\r\none two\r\nthree\r\n");
    assert_eq!(pad.caret(), 7, "where `J` was typed, not at the joined line break");
    pad.close_discarding();
}

/// `u` goes back several changes, `Ctrl+R` forward again, and a count
/// repeats either.
#[test]
fn vim_undo_and_redo_go_many_steps() {
    let vim = Install::with_vim("vimredo");
    let d = TempDir::new("vimredofiles");
    let p = d.file("r.txt", b"one two three\r\n");
    let pad = vim.launch(&format!("\"{}\"", p.display()), None);
    pad.wait_visible();
    pad.type_text("xxAend\u{1B}");
    assert_eq!(pad.text(), "e two threeend\r\n");
    pad.type_text("u");
    assert_eq!(pad.text(), "e two three\r\n");
    pad.type_text("2u");
    assert_eq!(pad.text(), "one two three\r\n");
    pad.type_text("\u{12}");
    assert_eq!(pad.text(), "ne two three\r\n");
    pad.type_text("2\u{12}");
    assert_eq!(pad.text(), "e two threeend\r\n");
    assert!(!pad.can_redo());
    pad.close_discarding();
}

/// `.` types the insert again through `call_edit`, which keeps n7e pad's own
/// key handling: the Ctrl+Backspace in it deletes a word again instead of
/// typing a DEL character.
#[test]
fn vim_dot_replays_ctrl_backspace() {
    let vim = Install::with_vim("vimdot");
    let pad = vim.launch("", None);
    pad.wait_visible();
    pad.type_text("ione two\u{7F}\u{1B}");
    assert_eq!(pad.text(), "one ");
    pad.type_text(".");
    assert_eq!(pad.text(), "oneone  ");
    pad.close_discarding();
}

/// Vim keys indent as the config file's `tabs_to_spaces` says: `>>` with 4
/// spaces or a tab, and a Tab typed in Insert mode (again by `.`) is the
/// editor's, spaces to the next tab stop or a tab.
#[test]
fn vim_indents_as_the_config_says() {
    let vim = Install::with_vim("vimtabs");
    let d = TempDir::new("vimtabs");
    for (on, want) in [(true, ["    ab\r\ncd", "    ab  \r\ncd", "    ab  \r\ncd  "]),
                       (false, ["\tab\r\ncd", "\tab\t\r\ncd", "\tab\t\r\ncd\t"])] {
        let key = new_key();
        if !on { config_set(&key, "tabs_to_spaces", "false"); }
        let pad = vim.launch(&format!("\"{}\"", d.file("t.txt", b"ab\r\ncd").display()), Some(&key));
        pad.wait_visible();
        pad.type_text(">>");
        assert_eq!(pad.text(), want[0], "tabs_to_spaces={on}: >>");
        pad.type_text("A\t\u{1B}");
        assert_eq!(pad.text(), want[1], "tabs_to_spaces={on}: Tab in Insert mode");
        pad.type_text("j.");
        assert_eq!(pad.text(), want[2], "tabs_to_spaces={on}: . repeats it");
        pad.type_text("uu");
        assert_eq!(pad.text(), want[0], "tabs_to_spaces={on}: u undoes each");
        pad.type_text("u");
        assert_eq!(pad.text(), "ab\r\ncd", "tabs_to_spaces={on}: u undoes >>");
        pad.close_discarding();
        config_delete(&key);
    }
}

/// plugins\lines.dll keeps a strip left of the text for the line numbers, as
/// wide as the line count and zoom need, on the control Word Wrap makes too;
/// keys still reach Vim, whose vimrc asks for numbers (Vim's default is none).
#[test]
fn line_numbers_plugin_makes_room() {
    // Window width less client width: the vertical scroll bar, plus the strip.
    let side = |pad: &Pad| { let e = pad.edit(); window_size(e).0 - client_size(e).0 };
    let plain = Install::new("nolines", &[]);
    let pad = plain.launch("", None);
    pad.wait_visible();
    let bar = side(&pad);
    pad.close_discarding();

    let inst = Install::new("lines", &[
        ("lines.dll", std::fs::read(plugin_dll("lines")).unwrap()),
        ("vim.dll", std::fs::read(plugin_dll("vim")).unwrap()),
    ]);
    std::fs::write(inst.dir.0.join("_vimrc"), "set number\n").unwrap();
    let pad = inst.launch("", None);
    pad.wait_visible();
    let two = side(&pad) - bar;
    assert!(two > 0, "room for two digits");
    set_text(pad.edit(), &"x\r\n".repeat(99));
    // Digits plus two digits' space: 5 widths for 100 lines, 4 for fewer.
    assert_eq!((side(&pad) - bar) * 4, two * 5, "room for three digits");
    pad.type_text("x");
    assert!(pad.text().starts_with("\r\nx\r\n"), "Vim's x deleted a character");
    pad.command(IDM_ZOOMIN);
    let zoomed = side(&pad);
    assert!(zoomed - bar > two * 5 / 4, "wider digits when zoomed");
    pad.command(IDM_WRAP);
    assert_eq!(side(&pad), zoomed, "the same strip after Word Wrap");
    assert_eq!(about_plugins(&pad), "Plugins:\n    Line numbers (lines.dll)\n    Vim keys (vim.dll)");
    pad.close_discarding();
}

/// Vim keys run the `set` lines of %HOME%\_vimrc and skip the rest. Here it
/// sets the search options. Line numbers start off, as in Vim, which takes
/// lines.dll's strip away (it numbers lines without Vim keys);
/// `:set relativenumber` brings it back, also when Word Wrap replaces the
/// edit control in the same command.
#[test]
fn vim_reads_the_vimrc() {
    let side = |pad: &Pad| { let e = pad.edit(); window_size(e).0 - client_size(e).0 };
    let plain = Install::new("vimrcplain", &[]);
    let pad = plain.launch("", None);
    pad.wait_visible();
    let bar = side(&pad);
    pad.close_discarding();
    let lines = || ("lines.dll", std::fs::read(plugin_dll("lines")).unwrap());
    let alone = Install::new("vimrclines", &[lines()]);
    let pad = alone.launch("", None);
    pad.wait_visible();
    assert!(side(&pad) > bar, "numbers without Vim keys");
    pad.close_discarding();

    let inst = Install::new("vimrc", &[lines(), ("vim.dll", std::fs::read(plugin_dll("vim")).unwrap())]);
    std::fs::write(inst.dir.0.join("_vimrc"), "\" mine\r\nset nocompatible\r\nsyntax on\r\nset ignorecase smartcase\r\n").unwrap();
    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(side(&pad), bar, "no numbers with Vim keys, as in Vim");
    set_text(pad.edit(), "x FOO Foo foo");
    pad.type_text("/foo\r");
    assert_eq!(pad.caret(), 2, "ignorecase");
    pad.type_text("0/Foo\r");
    assert_eq!(pad.caret(), 6, "smartcase");
    pad.type_text(":set wrap rnu\r");
    // lines.dll finds the new control at its first message from outside: a paint.
    wait_for("a strip for relative numbers", || (side(&pad) > bar).then_some(()));
    pad.type_text(":set nornu\r");
    assert_eq!(side(&pad), bar, "gone again");
    pad.close_discarding();
}

// ---------------------------------------------------------------- several documents (sessions.dll)

fn sessions_install(tag: &str, more: &[&str]) -> Install {
    let mut dlls = vec![("sessions.dll".to_string(), std::fs::read(plugin_dll("sessions")).unwrap())];
    for m in more { dlls.push((format!("{m}.dll"), std::fs::read(plugin_dll(m)).unwrap())); }
    let refs: Vec<(&str, Vec<u8>)> = dlls.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    Install::new(tag, &refs)
}

/// The plugin is `sessions.dll`: its menu is "Sessions" (Alt+S, free among the
/// other menus' accelerators), and About lists it by that name.
#[test]
fn the_sessions_plugin_has_its_own_name() {
    let inst = sessions_install("sessname", &[]);
    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.menu_title(SESSIONS_MENU), "&Sessions");
    assert_eq!(about_plugins(&pad), "Plugins:\n    Sessions (sessions.dll)");
    pad.close_discarding();
}

/// Open adds a document beside the others; each keeps its text, unsaved
/// change, selection and undo history while another is shown. The Sessions menu
/// lists them, and opening one already open shows it.
#[test]
fn open_adds_documents_that_keep_their_state() {
    let d = TempDir::new("docs");
    let a = d.file("a.txt", b"alpha");
    let b = d.file("b.txt", b"beta");
    let inst = sessions_install("docs", &[]);
    let pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    pad.set_sel(5, 5);
    pad.type_text("!");
    pad.set_sel(1, 3);
    pad.open_file(&b);
    assert_eq!(pad.text(), "beta");
    assert!(!pad.modified());
    assert_eq!(pad.menu_items(SESSIONS_MENU), [("&1 a.txt *".to_string(), false), ("&2 b.txt".to_string(), true)]);
    pad.command(SESSIONS_FIRST);
    assert_eq!(pad.text(), "alpha!");
    assert_eq!(pad.title(), "*a.txt - n7e_pad");
    assert_eq!(pad.sel(), (1, 3));
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "alpha", "its own history");
    assert!(!pad.modified(), "undone to the saved text");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "beta");
    // Already open: shown, not opened twice.
    pad.open_file(&a);
    assert_eq!(pad.text(), "alpha");
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 2);
    pad.close_discarding();
}

/// File > Close asks only about unsaved changes, shows the last document
/// shown, and empties the last one left; Ctrl+Tab then goes to the next.
#[test]
fn close_shows_the_last_document() {
    let d = TempDir::new("close");
    let (a, b, c) = (d.file("a.txt", b"a"), d.file("b.txt", b"b"), d.file("c.txt", b"c"));
    let inst = sessions_install("close", &[]);
    let pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    pad.open_file(&b);
    pad.open_file(&c);
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "b");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "c");
    pad.command(IDM_CLOSE);
    assert!(!pad.has_message_box());
    assert_eq!(pad.text(), "b", "the last one shown");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "a", "the last one is gone: the next");
    pad.type_text("x");
    pad.command_async(IDM_CLOSE);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("a.txt"), "{msg}");
    pad.press(h, IDNO);
    // On the title: polling `text()` could ask a.txt's control as it is destroyed (#82).
    wait_for("a closed", || (pad.title() == "b.txt - n7e_pad").then_some(()));
    assert_eq!(pad.text(), "b");
    pad.command(IDM_CLOSE);
    assert_eq!(pad.text(), "");
    assert_eq!(pad.title(), "Untitled - n7e_pad");
    assert_eq!(pad.menu_items(SESSIONS_MENU), [("&1 Untitled".to_string(), true)]);
    assert_eq!(std::fs::read(&a).unwrap(), b"a", "not saved");
    pad.close_discarding();
}

/// Ctrl+W closes a document as File > Close does, and on the last one closes
/// the window, asking first about unsaved changes; Cancel keeps it.
#[test]
fn ctrl_w_closes_the_document_then_the_window() {
    let d = TempDir::new("ctrlw");
    let (a, b) = (d.file("a.txt", b"a"), d.file("b.txt", b"b"));
    let mut pad = Pad::open(&a);
    pad.wait_visible();
    pad.open_file(&b);
    pad.command(IDM_CLOSE_LAST);
    assert!(!pad.has_message_box());
    assert_eq!(pad.text(), "a", "b closed, a shown");
    pad.type_text("x");
    pad.command_async(IDM_CLOSE_LAST);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("a.txt"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("prompt to close", || (!pad.has_message_box()).then_some(()));
    assert!(pad.alive() && pad.responsive());
    assert_eq!(pad.text(), "xa", "Cancel keeps the window and the text");
    pad.command_async(IDM_CLOSE_LAST);
    let (h, _) = pad.message_box();
    pad.press(h, IDNO);
    assert_eq!(pad.wait_exit(), 0, "the last document: the window closes");
    assert_eq!(std::fs::read(&a).unwrap(), b"a", "not saved");

    let mut pad = Pad::empty();
    pad.wait_visible();
    pad.command_async(IDM_CLOSE_LAST);
    assert_eq!(pad.wait_exit(), 0, "nothing to ask about");
}

/// With sessions.dll, which closes the window without asking, Ctrl+W on the
/// last document still asks, and the session doesn't keep what it closed.
#[test]
fn ctrl_w_with_sessions_asks_and_leaves_an_empty_session() {
    let d = TempDir::new("ctrlw_sess");
    let a = d.file("a.txt", b"a");
    let inst = sessions_install("ctrlw_sess", &[]);
    let mut pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    pad.type_text("x");
    pad.command_async(IDM_CLOSE_LAST);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("a.txt"), "{msg}");
    pad.press(h, IDNO);
    assert_eq!(pad.wait_exit(), 0);
    assert_eq!(std::fs::read(&a).unwrap(), b"a", "not saved");
    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.text(), "");
    assert_eq!(pad.menu_items(SESSIONS_MENU), [("&1 Untitled".to_string(), true)]);
    pad.close_discarding();
}

/// Without sessions.dll (which keeps them in its session instead), closing the
/// window asks about each document with unsaved changes, showing it first;
/// Cancel keeps the window.
#[test]
fn closing_the_window_asks_about_each_changed_document() {
    let d = TempDir::new("closeall");
    let (a, b, c) = (d.file("a.txt", b"a"), d.file("b.txt", b"b"), d.file("c.txt", b"c"));
    let pad = Pad::open(&a);
    pad.wait_visible();
    pad.type_text("1");
    pad.open_file(&b);
    pad.open_file(&c);
    pad.type_text("3");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("c.txt"), "the one shown first: {msg}");
    pad.press(h, IDNO);
    wait_for("asked about a.txt", || pad.find_dialog("n7e_pad").and_then(|h| try_get_text(dlg_item(h, 0xFFFF))).filter(|m| m.contains("a.txt")).map(|_| ()));
    assert_eq!(pad.text(), "1a", "shown while asked about");
    let (h, _) = pad.message_box();
    pad.press(h, IDCANCEL);
    wait_for("prompt gone", || (!pad.has_message_box()).then_some(()));
    assert!(pad.responsive(), "still open");
    pad.close_discarding();
}

/// Word Wrap applies to every document, and a file another program changed
/// while it was in the background is asked about when it is shown.
#[test]
fn background_documents_catch_up_when_shown() {
    let d = TempDir::new("catchup");
    let (a, b) = (d.file("a.txt", b"a"), d.file("b.txt", b"b"));
    let inst = sessions_install("catchup", &[]);
    let pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    pad.open_file(&b);
    assert!(style(pad.edit()) & WS_HSCROLL != 0);
    pad.command(IDM_WRAP);
    assert!(style(pad.edit()) & WS_HSCROLL == 0);
    std::fs::write(&a, b"changed elsewhere").unwrap();
    pad.command(IDM_LASTDOC);
    pad.activate();
    let (h, msg) = pad.message_box();
    assert!(msg.contains("a.txt") && msg.contains("changed by another program"), "{msg}");
    pad.press(h, IDYES);
    wait_for("reloaded", || (pad.text() == "changed elsewhere").then_some(()));
    assert!(style(pad.edit()) & WS_HSCROLL == 0, "wrapped too");
    pad.close_discarding();
}

/// lines.dll numbers whichever document is shown, and Vim keys work in each.
#[test]
fn plugins_follow_the_document_shown() {
    let side = |pad: &Pad| { let e = pad.edit(); window_size(e).0 - client_size(e).0 };
    let d = TempDir::new("follow");
    let (a, b) = (d.file("a.txt", b"one"), d.file("b.txt", b"two"));
    let inst = sessions_install("follow", &["lines", "vim"]);
    std::fs::write(inst.dir.0.join("_vimrc"), "set number\n").unwrap();
    let pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    let strip = side(&pad);
    pad.open_file(&b);
    wait_for("a strip on the new control", || (side(&pad) == strip).then_some(()));
    pad.type_text("x");
    assert_eq!(pad.text(), "wo");
    for _ in 0..3 {
        pad.command(IDM_LASTDOC);
        wait_for("the strip after switching", || (side(&pad) == strip).then_some(()));
    }
    pad.type_text("x");
    assert_eq!(pad.text(), "ne", "Vim keys on the document shown");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "wo");
    pad.close_discarding();
}

// ---------------------------------------------------------------- the session (sessions.dll)

/// The session file for an install: the tests set HOME to the exe's folder.
fn session_file(inst: &Install) -> PathBuf { inst.dir.0.join(".n7e_pad").join("session.n7es") }

/// The session file holds this text, as UTF-16LE code units (every field
/// before a text is a whole number of them, so they line up).
fn holds(file: &Path, text: &str) -> bool {
    let units: Vec<u16> = std::fs::read(file).unwrap().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let t: Vec<u16> = text.encode_utf16().collect();
    units.windows(t.len()).any(|w| w == t)
}

fn status_of(pad: &Pad) -> HWND { child_of_class(pad.hwnd, "msctls_statusbar32").expect("status bar") }

/// Closing the window asks nothing and saves no document file; the next start
/// brings every document back, unsaved text and Untitled ones included, with
/// the one shown and each selection.
#[test]
fn the_session_comes_back_at_startup() {
    let d = TempDir::new("sess");
    let (a, b) = (d.file("a.txt", b"alpha"), d.file("b.txt", b"beta"));
    let inst = sessions_install("sess", &[]);
    let mut pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    pad.caret_to_end();
    pad.type_text("!");
    pad.set_sel(4, 1); // backwards: the caret at 1
    pad.command(IDM_NEW);
    pad.type_text("draft \u{1F600}");
    pad.open_file(&b);
    pad.set_sel(1, 3);
    pad.type_text("x");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0, "closed without asking");
    assert_eq!(std::fs::read(&a).unwrap(), b"alpha", "no document file saved");
    assert_eq!(std::fs::read(&b).unwrap(), b"beta");
    let file = session_file(&inst);
    assert!(holds(&file, "alpha!") && holds(&file, "draft \u{1F600}") && holds(&file, "bxa"));
    assert!(!file.with_extension("tmp").exists());

    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.menu_items(SESSIONS_MENU), [
        ("&1 a.txt *".to_string(), false), ("&2 Untitled *".to_string(), false), ("&3 b.txt *".to_string(), true),
    ]);
    assert_eq!(pad.text(), "bxa");
    assert_eq!(pad.sel(), (2, 2));
    assert_eq!(pad.title(), "*b.txt - n7e_pad");
    pad.command(SESSIONS_FIRST);
    assert_eq!(pad.text(), "alpha!");
    assert!(pad.modified());
    assert_eq!((pad.sel(), pad.caret()), ((1, 4), 1), "the selection, caret at its start");
    pad.command(SESSIONS_FIRST + 1);
    assert_eq!(pad.text(), "draft \u{1F600}");
    // Undo can't go back past the restored text.
    assert!(!pad.can_undo());
    let mut pad = pad;
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0, "closed without asking");

    // Nothing left unsaved: an empty session, and an empty window next time.
    let pad = inst.launch("", None);
    pad.wait_visible();
    for _ in 0..3 {
        pad.command_async(IDM_CLOSE);
        let (h, _) = pad.message_box();
        pad.press(h, IDNO);
        wait_for("asked", || (!pad.has_message_box()).then_some(()));
    }
    assert!(pad.text().is_empty() && !pad.modified());
    let mut pad = pad;
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);
    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.menu_items(SESSIONS_MENU), [("&1 Untitled".to_string(), true)]);
    assert_eq!(pad.title(), "Untitled - n7e_pad");
    pad.close_discarding();
}

/// The length of status-bar part 0's text (SB_GETTEXTLENGTHW's low word). The
/// host shows an empty plugin status as " ".
fn report_len(pad: &Pad) -> usize { send(status_of(pad), 0x40C, 0, 0) & 0xFFFF }

/// Go to document `i` of the session, whose file can't be loaded: say what the
/// message must hold, and whether to take it off the list. The document shown stays.
fn cant_load(pad: &Pad, i: u16, says: &[&str], off: bool) {
    let was = (pad.edit(), pad.title(), pad.text());
    pad.command_async(SESSIONS_FIRST + i);
    let (h, msg) = pad.message_box();
    for s in says { assert!(msg.contains(s), "{s:?} in {msg}"); }
    assert!(msg.contains("take it off the list"), "{msg}");
    assert_eq!(send(h, DM_GETDEFID, 0, 0) & 0xFFFF, IDNO as usize, "No is the default");
    pad.press(h, if off { IDYES } else { IDNO });
    wait_for("answered", || (!pad.has_message_box()).then_some(()));
    assert_eq!((pad.edit(), pad.title(), pad.text()), was, "still shown, as it was");
}

/// A restored document whose file another program changed meanwhile is
/// asked about, through the stamp the session kept. Nothing is said at startup
/// about one not shown whose file has gone or can't be read, as it isn't looked
/// at: going to it says so, and it stays in the list unless the user takes it off.
#[test]
fn the_session_notices_changed_missing_and_unreadable_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = TempDir::new("sesschg");
    let (a, b, c) = (d.file("a.txt", b"a"), d.file("b.txt", b"b"), d.file("c.txt", b"c"));
    let cmd = d.file("d.txt", b"d");
    let inst = sessions_install("sesschg", &[]);
    let mut pad = inst.launch(&format!("\"{}\"", b.display()), None);
    pad.wait_visible();
    pad.open_file(&c);
    pad.open_file(&a);
    pad.caret_to_end();
    pad.type_text("x");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);
    std::thread::sleep(std::time::Duration::from_millis(20)); // a new write time
    std::fs::write(&a, b"changed elsewhere").unwrap();
    std::fs::remove_file(&b).unwrap();
    // Open with no sharing: n7e pad can't read it, though it is there.
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&c).unwrap();

    let pad = inst.launch(&format!("\"{}\"", cmd.display()), None);
    pad.wait_visible();
    assert_eq!(pad.menu_items(SESSIONS_MENU), [
        ("&1 b.txt".to_string(), false), ("&2 c.txt".to_string(), false), ("&3 a.txt *".to_string(), false), ("&4 d.txt".to_string(), true),
    ]);
    assert!(report_len(&pad) <= 1, "nothing to report");
    pad.command(SESSIONS_FIRST + 2);
    pad.activate();
    let (h, msg) = pad.message_box();
    assert!(msg.contains("a.txt") && msg.contains("changed by another program") && msg.contains("lose your changes"), "{msg}");
    pad.press(h, IDNO);
    wait_for("kept", || (!pad.has_message_box()).then_some(()));
    assert_eq!(pad.text(), "ax");
    assert!(pad.modified());
    pad.caret_to_end();
    pad.type_text("y");
    cant_load(&pad, 0, &["Cannot find the", "b.txt"], false);
    cant_load(&pad, 1, &["Cannot open the", "c.txt"], false);
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 4, "both still listed");
    cant_load(&pad, 0, &["Cannot find the", "b.txt"], true);
    assert_eq!(pad.menu_items(SESSIONS_MENU), [
        ("&1 c.txt".to_string(), false), ("&2 a.txt *".to_string(), true), ("&3 d.txt".to_string(), false),
    ]);
    let mut pad = pad;
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0, "closed without asking");
    let file = session_file(&inst);
    // The session holds paths as n7e pad keeps them: long, though TEMP may be short.
    let dir = long_name(&d.0);
    assert!(holds(&file, &dir.join("c.txt").display().to_string()), "c.txt kept in the session");
    assert!(!holds(&file, "\\b.txt"), "b.txt taken off, however spelt");

    // Readable again: it comes back.
    drop(lock);
    let pad = inst.launch("", None);
    pad.wait_visible();
    pad.command(SESSIONS_FIRST);
    assert_eq!((pad.title().as_str(), pad.text().as_str()), ("c.txt - n7e_pad", "c"));
    assert_eq!(pad.menu_items(SESSIONS_MENU), [
        ("&1 c.txt".to_string(), true), ("&2 a.txt *".to_string(), false), ("&3 d.txt".to_string(), false),
    ]);
    pad.close_discarding();
}

/// How many documents have an edit control: those loaded.
fn loaded(pad: &Pad) -> usize { descendants(pad.hwnd).into_iter().filter(|&h| class_of(h) == "Edit").count() }

/// At startup only the document shown is loaded (issue 104). The others are
/// listed, and each is loaded as the session left it when something first
/// shows it, its file as it is by then.
#[test]
fn the_session_loads_only_the_document_shown() {
    let d = TempDir::new("sesslazy");
    let (a, b, c) = (d.file("a.txt", b"alpha"), d.file("b.txt", b"beta"), d.file("c.txt", b"gamma"));
    let inst = sessions_install("sesslazy", &["lines"]);
    let mut pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    pad.open_file(&b);
    pad.set_sel(1, 3);
    pad.open_file(&c);
    pad.command(IDM_NEW);
    pad.type_text("draft");
    pad.set_sel(4, 1);
    pad.command(SESSIONS_FIRST);
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);

    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.menu_items(SESSIONS_MENU), [
        ("&1 a.txt".to_string(), true), ("&2 b.txt".to_string(), false), ("&3 c.txt".to_string(), false), ("&4 Untitled *".to_string(), false),
    ]);
    assert_eq!((pad.text().as_str(), loaded(&pad)), ("alpha", 1));
    // Not read yet, so this is no change to ask about.
    std::fs::write(&b, b"written since").unwrap();
    pad.activate();
    pad.command(IDM_LASTDOC); // the next one, as none was shown before
    assert_eq!((pad.title().as_str(), pad.text().as_str(), pad.sel()), ("b.txt - n7e_pad", "written since", (1, 3)));
    assert!(!pad.can_undo() && !pad.modified());
    assert_eq!(loaded(&pad), 2);
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "alpha", "and back");
    pad.open_file(&c);
    assert_eq!((pad.text().as_str(), loaded(&pad)), ("gamma", 3), "the one listed, not another");
    pad.command(SESSIONS_FIRST + 3);
    assert_eq!((pad.title().as_str(), pad.text().as_str()), ("*Untitled - n7e_pad", "draft"));
    assert_eq!((pad.sel(), pad.caret()), ((1, 4), 1), "the caret at its start");
    assert!(!pad.can_undo());
    let side = |pad: &Pad| { let e = pad.edit(); window_size(e).0 - client_size(e).0 };
    let strip = side(&pad);
    pad.command(SESSIONS_FIRST);
    assert_eq!((side(&pad), loaded(&pad)), (strip, 4), "line numbers in both");
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 4);
    // Closing shows one not loaded yet too.
    let mut pad = pad;
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);
    let pad = inst.launch("", None);
    pad.wait_visible();
    pad.command(IDM_CLOSE);
    assert_eq!((pad.text().as_str(), loaded(&pad)), ("written since", 1));
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 3);
    pad.close_discarding();
}

/// Documents never shown go back into the session exactly as they were, start
/// after start: the file is the same, byte for byte, unsaved text (of a file
/// that has gone, too), encodings, stamps, selections and top lines included.
#[test]
fn documents_never_shown_stay_in_the_session() {
    let d = TempDir::new("sesskeep");
    let lines: String = (0..300).map(|i| format!("line {i}\r\n")).collect();
    let (long, ansi) = (d.file("long.txt", lines.as_bytes()), d.file("ansi.txt", b"caf\xE9"));
    let mut wide = vec![0xFF, 0xFE];
    wide.extend("\u{1F600} wide".encode_utf16().flat_map(u16::to_le_bytes));
    let (utf16, gone) = (d.file("utf16.txt", &wide), d.file("gone.txt", b"gone"));
    let inst = sessions_install("sesskeep", &[]);
    let mut pad = inst.launch(&format!("\"{}\"", long.display()), None);
    pad.wait_visible();
    send(pad.edit(), EM_LINESCROLL, 0, 200);
    let top = send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0);
    pad.set_sel(2005, 2001);
    send(pad.edit(), EM_LINESCROLL, 0, top as isize - send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0) as isize);
    pad.open_file(&ansi);
    pad.set_sel(1, 1);
    for p in [&utf16, &gone] {
        pad.open_file(p);
        pad.caret_to_end();
        pad.type_text("!");
        pad.set_sel(3, 1);
    }
    // Emptied, not saved: that isn't "load the file".
    pad.open_file(&d.file("emptied.txt", b"was here"));
    pad.command(IDM_SELECTALL);
    pad.command(IDM_DELETE);
    pad.command(IDM_NEW);
    pad.type_text("shown");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);
    std::fs::remove_file(&gone).unwrap();
    let file = session_file(&inst);
    let kept = std::fs::read(&file).unwrap();
    for _ in 0..2 {
        let mut pad = inst.launch("", None);
        pad.wait_visible();
        assert_eq!((pad.text().as_str(), loaded(&pad)), ("shown", 1));
        std::fs::remove_file(&file).unwrap();
        post(pad.hwnd, WM_CLOSE, 0, 0);
        assert_eq!(pad.wait_exit(), 0, "closed without asking");
        assert!(std::fs::read(&file).unwrap() == kept, "the same session");
    }

    let pad = inst.launch("", None);
    pad.wait_visible();
    pad.command(SESSIONS_FIRST);
    assert!(pad.text() == lines && !pad.modified());
    assert_eq!((pad.sel(), pad.caret(), send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0)), ((2001, 2005), 2001, top));
    pad.command(SESSIONS_FIRST + 1);
    assert_eq!((pad.text().as_str(), pad.sel()), ("caf\u{e9}", (1, 1)));
    pad.command(SESSIONS_FIRST + 2);
    assert_eq!((pad.title().as_str(), pad.text().as_str(), pad.caret()), ("*utf16.txt - n7e_pad", "\u{1F600} wide!", 1));
    pad.command(IDM_SAVE);
    wide.extend([b'!', 0]);
    assert!(std::fs::read(&utf16).unwrap() == wide, "saved in its own encoding");
    pad.command(SESSIONS_FIRST + 3);
    assert_eq!((pad.title().as_str(), pad.text().as_str(), pad.caret()), ("*gone.txt - n7e_pad", "gone!", 1));
    pad.command(SESSIONS_FIRST + 4);
    assert_eq!((pad.title().as_str(), pad.text().as_str()), ("*emptied.txt - n7e_pad", ""));
    pad.close_discarding();
}

/// The document that was shown, when its file can't be loaded: the status bar
/// says so, until the user starts work, and an empty document is shown. It is
/// left out if the file has gone, else kept, as are the others.
#[test]
fn the_document_shown_last_cant_be_loaded() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = TempDir::new("sesslast");
    let (a, b, locked) = (d.file("a.txt", b"a"), d.file("b.txt", b"b"), d.file("locked.txt", b"l"));
    let gone = d.0.join("gone.txt");
    let _lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();
    let inst = sessions_install("sesslast", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let (a, b) = (a.display().to_string(), b.display().to_string());
    for (p, name, report) in [(&gone, "gone.txt", " Not found, so not opened: gone.txt"),
                              (&locked, "locked.txt", " Couldn't be read, kept in the session: locked.txt")] {
        let kept = p == &locked;
        std::fs::write(&file, session_bytes(&[(&a, Some("text"), false), (&p.display().to_string(), None, true), (&b, None, false)])).unwrap();
        let mut pad = inst.launch("", None);
        pad.wait_visible();
        assert_eq!((pad.title().as_str(), pad.text().as_str(), loaded(&pad)), ("Untitled - n7e_pad", "", 1));
        let mut names = vec!["&1 a.txt *".to_string(), "&2 b.txt".into(), "&3 Untitled".into()];
        if kept { names = vec!["&1 a.txt *".into(), format!("&2 {name}"), "&3 b.txt".into(), "&4 Untitled".into()]; }
        assert_eq!(pad.menu_items(SESSIONS_MENU).into_iter().map(|i| i.0).collect::<Vec<_>>(), names);
        assert_eq!(report_len(&pad), report.len());
        pad.type_text("x");
        wait_for("the report cleared", || (report_len(&pad) <= 1).then_some(()));
        post(pad.hwnd, WM_CLOSE, 0, 0);
        assert_eq!(pad.wait_exit(), 0, "closed without asking");
        assert!(holds(&file, "text") && holds(&file, "b.txt") && holds(&file, name) == kept, "{name}");
    }

    // A file opened from the command line meanwhile isn't the user starting work.
    std::fs::write(&file, session_bytes(&[(&gone.display().to_string(), None, true)])).unwrap();
    let pad = inst.launch(&format!("\"{b}\""), None);
    pad.wait_visible();
    assert_eq!(pad.title(), "b.txt - n7e_pad");
    assert_eq!(report_len(&pad), " Not found, so not opened: gone.txt".len());
    pad.close_discarding();
}

/// Closing a document moves on to another: if that can't be loaded, there is
/// an empty one instead, and what the user closed is closed all the same.
#[test]
fn closing_moves_on_to_a_document_that_cant_be_loaded() {
    let d = TempDir::new("sessnext");
    let (a, gone) = (d.file("a.txt", b"a"), d.0.join("gone.txt").display().to_string());
    let inst = sessions_install("sessnext", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    for off in [false, true] {
        std::fs::write(&file, session_bytes(&[(&gone, None, false), (&a.display().to_string(), Some("changed"), true)])).unwrap();
        let pad = inst.launch("", None);
        pad.wait_visible();
        pad.command_async(IDM_CLOSE);
        let (h, msg) = pad.message_box();
        assert!(msg.contains("save changes to") && msg.contains("a.txt"), "{msg}");
        pad.press(h, IDNO);
        let h = wait_for("the other one's message", || pad.find_dialog("n7e_pad")
            .filter(|&h| try_get_text(dlg_item(h, 0xFFFF)).is_some_and(|m| m.contains("gone.txt") && m.contains("take it off"))));
        pad.press(h, if off { IDYES } else { IDNO });
        wait_for("answered", || (!pad.has_message_box()).then_some(()));
        wait_for("closed", || (pad.title() == "Untitled - n7e_pad" && pad.text().is_empty() && !pad.modified()).then_some(()));
        let n = pad.menu_items(SESSIONS_MENU);
        if off { assert_eq!(n, [("&1 Untitled".to_string(), true)]); }
        else { assert_eq!(n, [("&1 gone.txt".to_string(), false), ("&2 Untitled".to_string(), true)]); }
        assert_eq!(std::fs::read(&a).unwrap(), b"a", "not saved");
        pad.close_discarding();
    }
}

/// A middle click in the Sessions menu closes the document clicked, once it is
/// shown: if it can't be loaded, the one shown stays open.
#[test]
fn a_middle_click_closes_only_the_document_clicked() {
    let d = TempDir::new("sessmid");
    let (a, b) = (d.file("a.txt", b"a").display().to_string(), d.file("b.txt", b"b").display().to_string());
    let gone = d.0.join("gone.txt").display().to_string();
    let inst = sessions_install("sessmid", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, session_bytes(&[(&a, None, true), (&b, None, false), (&gone, None, false)])).unwrap();
    let pad = inst.launch("", None);
    pad.wait_visible();
    pad.middle_click(2);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("gone.txt") && msg.contains("take it off the list"), "{msg}");
    assert_eq!(pad.text(), "a");
    pad.press(h, IDNO);
    wait_for("answered", || (!pad.has_message_box()).then_some(()));
    // A click on the item shows the other, and closes nothing.
    pad.command(SESSIONS_FIRST + 1);
    assert_eq!((pad.text().as_str(), pad.menu_items(SESSIONS_MENU).len()), ("b", 3));
    pad.middle_click(0);
    wait_for("a.txt closed", || (pad.menu_items(SESSIONS_MENU).len() == 2).then_some(()));
    assert_eq!(pad.menu_items(SESSIONS_MENU), [("&1 b.txt".to_string(), true), ("&2 gone.txt".to_string(), false)]);
    pad.close_discarding();

    // Taken off the list from before the one shown, whose place is then the one clicked.
    std::fs::write(&file, session_bytes(&[(&gone, None, false), (&a, Some("unsaved"), true)])).unwrap();
    let pad = inst.launch("", None);
    pad.wait_visible();
    pad.middle_click(0);
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    wait_for("taken off", || (!pad.has_message_box() && pad.menu_items(SESSIONS_MENU).len() == 1).then_some(()));
    // Posted after any Close the click led to, so by then that has run.
    pad.command_async(IDM_SELECTALL);
    wait_for("Select All", || (pad.sel() == (0, 7)).then_some(()));
    assert!(!pad.has_message_box(), "asked to save the one shown");
    assert_eq!((pad.text().as_str(), pad.menu_items(SESSIONS_MENU)), ("unsaved", vec![("&1 a.txt *".to_string(), true)]));
    pad.close_discarding();
}

/// A file only listed is one the window has open: Save As onto it is refused,
/// and one that has gone, named on the command line, can be made anew in its place.
#[test]
fn a_file_only_listed_is_open() {
    let d = TempDir::new("sessonly");
    let gone = d.0.join("gone.txt");
    let inst = sessions_install("sessonly", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let path = long_name(&d.0).join("gone.txt").display().to_string();
    std::fs::write(&file, session_bytes(&[("", Some("x"), true), (&path, None, false)])).unwrap();
    let mut pad = inst.launch("", None);
    pad.wait_visible();
    pad.command_async(IDM_SAVEAS);
    submit_file_dialog(pad.dialog("Save As"), &gone);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("open in another document"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("refused", || (!pad.has_message_box()).then_some(()));
    assert!(!gone.exists(), "nothing written");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);

    let pad = inst.launch(&format!("\"{}\"", gone.display()), None);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("gone.txt") && msg.contains("create a new file"), "{msg}");
    pad.press(h, IDYES);
    pad.wait_visible();
    assert_eq!(pad.title(), "gone.txt - n7e_pad");
    assert!(gone.exists());
    assert_eq!(pad.menu_items(SESSIONS_MENU), [("&1 Untitled *".to_string(), false), ("&2 gone.txt".to_string(), true)]);
    pad.close_discarding();
}

/// A session file with records (path, text, current), each modified if it
/// has text and stamped with its file's stamp (if it has a file), as sessions.dll's
/// `session.rs` lays them out.
fn session_bytes(recs: &[(&str, Option<&str>, bool)]) -> Vec<u8> {
    let mut b = b"N7ES".to_vec();
    b.extend(1u32.to_le_bytes());
    b.extend((recs.len() as u32).to_le_bytes());
    let units = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    for &(path, text, current) in recs {
        let m = std::fs::metadata(path).ok();
        let flags = current as u32 | if text.is_some() { 2 | 8 } else { 0 } | if m.is_some() { 4 } else { 0 };
        b.extend(flags.to_le_bytes());
        b.extend(5u32.to_le_bytes()); // UTF-8
        b.extend(m.as_ref().map_or(0, std::os::windows::fs::MetadataExt::last_write_time).to_le_bytes());
        b.extend(m.as_ref().map_or(0, |m| m.len()).to_le_bytes());
        b.extend([0u8; 24]); // selection, top line
        b.extend((path.encode_utf16().count() as u32).to_le_bytes());
        b.extend(units(path));
        if let Some(t) = text {
            b.extend((t.encode_utf16().count() as u64).to_le_bytes());
            b.extend(units(t));
        }
    }
    b
}

/// Two stored texts for one path each get a document: neither is dropped.
#[test]
fn the_session_keeps_two_texts_for_one_path() {
    let d = TempDir::new("sessdup");
    let a = d.file("a.txt", b"disk");
    let inst = sessions_install("sessdup", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let p = a.display().to_string();
    std::fs::write(&file, session_bytes(&[(&p, Some("one"), true), (&p, Some("two"), false)])).unwrap();
    let mut pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 2, "two documents");
    assert_eq!(pad.text(), "one");
    pad.command(SESSIONS_FIRST + 1);
    assert_eq!(pad.text(), "two");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0, "the window keeps the session");
    assert!(holds(&file, "one") && holds(&file, "two"));

    // Named again with no text kept, there is nothing to lose: one document, as two
    // would overwrite each other, wherever the other is and whether it is loaded or not.
    let up = p.to_uppercase();
    let (x, a) = (("", Some("x")), (p.as_str(), None));
    for (recs, go, text) in [
        ([(x.0, x.1, true), (a.0, a.1, false), (&up, None, false)], 1, "disk"),
        ([(x.0, x.1, true), (a.0, a.1, false), (&up, None, false)], 2, "disk"),
        ([(x.0, x.1, false), (a.0, a.1, false), (&up, None, true)], 1, "disk"),
        ([(x.0, x.1, false), (a.0, a.1, false), (&up, Some("mine"), true)], 1, "mine"),
        ([(x.0, x.1, true), (a.0, a.1, false), (&up, Some("mine"), false)], 1, "mine"),
    ] {
        std::fs::write(&file, session_bytes(&recs)).unwrap();
        let pad = inst.launch("", None);
        pad.wait_visible();
        pad.command(SESSIONS_FIRST + go);
        assert_eq!(pad.text(), text, "{recs:?}, {go}");
        let items = pad.menu_items(SESSIONS_MENU);
        assert_eq!((items.len(), items[0].1, items[1].1), (2, false, true), "{recs:?}, {go}: {items:?}");
        pad.close_discarding();
    }

    // Closing the one shown moves on to the other, which is the same file: both go.
    std::fs::write(&file, session_bytes(&[(&p, None, false), (&up, None, true)])).unwrap();
    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.text(), "disk");
    pad.command(IDM_CLOSE);
    assert_eq!((pad.text().as_str(), pad.menu_items(SESSIONS_MENU)), ("", vec![("&1 Untitled".to_string(), true)]));
    assert_eq!(std::fs::read(&p).unwrap(), b"disk");
    pad.close_discarding();
}

/// Paths in the session and on the command line are matched in their long
/// spelling: a file the session names by its 8.3 short name is the file the
/// Open dialog gives by its long one, and a command line naming a gone file
/// by its short name shows the session's text for it rather than asking to
/// create it.
#[test]
fn the_session_matches_short_and_long_spellings() {
    let d = TempDir::new("sessshort");
    let dir = d.0.join("a long folder name");
    std::fs::create_dir(&dir).unwrap();
    let x = dir.join("x.txt");
    std::fs::write(&x, b"on disk").unwrap();
    let (short, long) = (short_name(&dir), long_name(&dir));
    if short == long {
        eprintln!("8.3 names are off on this volume: nothing to compare");
        return;
    }
    let inst = sessions_install("sessshort", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let (x_short, gone_long) = (short.join("x.txt").display().to_string(), long.join("gone.txt").display().to_string());
    std::fs::write(&file, session_bytes(&[(&x_short, None, false), (&gone_long, Some("kept"), true)])).unwrap();
    let pad = inst.launch(&format!("\"{}\"", short.join("gone.txt").display()), None);
    pad.wait_visible();
    assert!(!pad.has_message_box(), "not asked to create it");
    assert_eq!(pad.text(), "kept");
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 2);
    pad.open_file(&long.join("x.txt"));
    assert_eq!(pad.text(), "on disk");
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 2, "shown, not opened twice");
    pad.close_discarding();
}

/// A file on the command line opens beside the session's documents, and is
/// shown; one the session has open already is shown as it is.
#[test]
fn a_file_on_the_command_line_opens_beside_the_session() {
    let d = TempDir::new("sesscmd");
    let (a, b) = (d.file("a.txt", b"alpha"), d.file("b.txt", b"beta"));
    let inst = sessions_install("sesscmd", &[]);
    let mut pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    pad.caret_to_end();
    pad.type_text("!");
    pad.command(IDM_NEW);
    pad.type_text("draft");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);

    let mut pad = inst.launch(&format!("\"{}\"", b.display()), None);
    pad.wait_visible();
    assert_eq!(pad.menu_items(SESSIONS_MENU), [
        ("&1 a.txt *".to_string(), false), ("&2 Untitled *".to_string(), false), ("&3 b.txt".to_string(), true),
    ]);
    assert_eq!(pad.text(), "beta");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);

    let pad = inst.launch(&format!("\"{}\"", a.display()), None);
    pad.wait_visible();
    assert_eq!(pad.text(), "alpha!", "shown with its unsaved change, not loaded again");
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 3);
    pad.close_discarding();
}

/// The first window has the session. Another window opened meanwhile is a
/// plain one: it asks about unsaved changes, and its text never reaches the
/// session. The end of the Windows session asks the first window nothing,
/// and saves the session.
#[test]
fn the_session_belongs_to_the_first_window() {
    let inst = sessions_install("sessone", &[]);
    let file = session_file(&inst);
    let mut one = inst.launch("", None);
    one.wait_visible();
    one.type_text("first");
    let mut two = inst.launch("", None);
    two.wait_visible();
    two.type_text("other");

    assert_eq!(send(one.hwnd, WM_QUERYENDSESSION, 0, 0), 1);
    assert!(!one.has_message_box());
    assert!(holds(&file, "first"));

    post(two.hwnd, WM_CLOSE, 0, 0);
    let (h, msg) = two.message_box();
    assert!(msg.contains("Untitled"), "{msg}");
    two.press(h, IDCANCEL);
    wait_for("cancelled", || (!two.has_message_box()).then_some(()));
    assert!(two.responsive() && two.alive(), "still open");

    one.type_text(" more");
    post(one.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(one.wait_exit(), 0, "closed without asking");
    two.close_discarding();
    assert!(holds(&file, "first more") && !holds(&file, "other"));

    let pad = inst.launch("", None);
    pad.wait_visible();
    assert_eq!(pad.text(), "first more");
    pad.close_discarding();
}

/// Closing asks nothing only once the session is written: when it can't be,
/// that is said, and the usual questions follow. The old session file is
/// left whole.
#[test]
fn a_session_that_cant_be_saved_leaves_the_questions() {
    let inst = sessions_install("sessfail", &[]);
    let file = session_file(&inst);
    let mut pad = inst.launch("", None);
    pad.wait_visible();
    pad.type_text("kept");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0);
    let before = std::fs::read(&file).unwrap();

    let mut pad = inst.launch("", None);
    pad.wait_visible();
    // A folder where the temporary file goes: it can't be written.
    let tmp = file.with_extension("tmp");
    std::fs::create_dir(&tmp).unwrap();
    pad.type_text(" more");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("couldn't be saved") && msg.contains("ask about each unsaved document"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("the usual question", || pad.find_dialog("n7e_pad").and_then(|h| try_get_text(dlg_item(h, 0xFFFF)))
        .filter(|m| m.contains("save changes to Untitled")).map(|_| ()));
    let (h, _) = pad.message_box();
    pad.press(h, IDCANCEL);
    wait_for("prompt gone", || (!pad.has_message_box()).then_some(()));
    assert!(pad.responsive() && pad.alive(), "still open");
    assert_eq!(std::fs::read(&file).unwrap(), before, "the last good session file is untouched");
    std::fs::remove_dir(&tmp).unwrap();
    post(pad.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(pad.wait_exit(), 0, "saved, so closed without asking");
    assert!(holds(&file, "kept more"));

    // Those not shown yet are asked about too, each shown for it.
    std::fs::write(&file, session_bytes(&[("", Some("hidden"), false), ("", Some("shown"), true)])).unwrap();
    let mut pad = inst.launch("", None);
    pad.wait_visible();
    std::fs::create_dir(&tmp).unwrap();
    post(pad.hwnd, WM_CLOSE, 0, 0);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("couldn't be saved"), "{msg}");
    pad.press(h, IDCANCEL);
    for text in ["shown", "hidden"] {
        let h = wait_for("the question", || pad.find_dialog("n7e_pad").filter(|_| pad.text() == text)
            .filter(|&h| try_get_text(dlg_item(h, 0xFFFF)).is_some_and(|m| m.contains("save changes to Untitled"))));
        pad.press(h, if text == "shown" { IDNO } else { IDCANCEL });
    }
    wait_for("cancelled", || (!pad.has_message_box()).then_some(()));
    assert!(pad.responsive() && pad.alive(), "still open");
    std::fs::remove_dir(&tmp).unwrap();
    pad.close_discarding();
}

/// A session file that can't be read is said so at startup and left as it
/// was: the window then asks about unsaved changes as usual, and doesn't
/// write over it.
#[test]
fn a_damaged_session_is_left_alone() {
    let inst = sessions_install("sessbad", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut bad = session_bytes(&[]);
    bad.push(0);
    std::fs::write(&file, &bad).unwrap();
    let mut pad = inst.launch("", None);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("couldn't be restored") && msg.contains("damaged") && msg.contains("left as it was"), "{msg}");
    pad.press(h, IDCANCEL); // an MB_OK box's button
    pad.wait_visible();
    pad.type_text("x");
    post(pad.hwnd, WM_CLOSE, 0, 0);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("save changes to Untitled"), "{msg}");
    pad.press(h, IDNO);
    assert_eq!(pad.wait_exit(), 0);
    assert_eq!(std::fs::read(&file).unwrap(), bad, "not written over");
}

/// Another spelling of the same session folder (forward slashes, other case)
/// is still the same session: a second window never owns it too, which would
/// let the one closed last write over the other's unsaved text.
#[test]
fn the_session_is_owned_once_however_home_is_spelled() {
    let inst = sessions_install("sessspell", &[]);
    let file = session_file(&inst);
    let mut one = inst.launch("", None);
    one.wait_visible();
    one.type_text("first");
    let other = inst.dir.0.display().to_string().replace('\\', "/").to_uppercase();
    let mut two = inst.launch_env("", None, &[("HOME", &other)]);
    two.wait_visible();
    two.type_text("second");
    post(two.hwnd, WM_CLOSE, 0, 0);
    let (h, msg) = two.message_box();
    assert!(msg.contains("Untitled"), "a plain window asks: {msg}");
    two.press(h, IDNO);
    assert_eq!(two.wait_exit(), 0);
    post(one.hwnd, WM_CLOSE, 0, 0);
    assert_eq!(one.wait_exit(), 0, "the first closes without asking");
    assert!(holds(&file, "first") && !holds(&file, "second"));
}

/// The first restored document comes back scrolled as it was, like the
/// others, also with Word Wrap on (where the line in view is a row).
#[test]
fn the_session_keeps_the_scroll_position() {
    let d = TempDir::new("sessscroll");
    // Whichever row is first in view, its text says which it is.
    let lines: String = (0..400).map(|i| (0..40).map(|k| format!("{i}.{k} ")).collect::<String>() + "\r\n").collect();
    let a = d.file("a.txt", lines.as_bytes());
    let row = |pad: &Pad| {
        let at = send(pad.edit(), 0x00BB /* EM_LINEINDEX */, send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), 0);
        pad.text()[at..at + 12].to_string()
    };
    let inst = sessions_install("sessscroll", &[]);
    for wrap in [false, true] {
        let mut pad = inst.launch(&format!("\"{}\"", a.display()), None);
        pad.wait_visible();
        if wrap { pad.command(IDM_WRAP); }
        send(pad.edit(), EM_LINESCROLL, 0, 150);
        let top = row(&pad);
        assert!(!top.starts_with("0."), "{top}");
        post(pad.hwnd, WM_CLOSE, 0, 0);
        assert_eq!(pad.wait_exit(), 0);
        // The same settings, so the same Word Wrap and window size.
        let again = inst.launch("", Some(&pad.key));
        again.wait_visible();
        assert_eq!(row(&again), top, "wrap {wrap}");
        assert_eq!(style(again.edit()) & WS_HSCROLL == 0, wrap);
        again.close_discarding();
    }
}

/// So does one loaded only when it is first shown, though the line numbers' strip
/// comes after its text and breaks its rows elsewhere; unless Word Wrap was switched
/// meanwhile, which makes its rows others: then its caret is in view (from the
/// Sessions menu not always beside line numbers, a known gap: CLAUDE.md 7).
#[test]
fn a_document_shown_later_keeps_its_scroll_position() {
    let d = TempDir::new("sesslater");
    // Short words and lines of many lengths: some take a row more beside the strip.
    let lines: Vec<String> = (0..100).map(|i| "x ".repeat(150 + i) + "\r\n").collect();
    let caret = lines[..90].concat().len();
    let a = d.file("a.txt", lines.concat().as_bytes());
    let top = |pad: &Pad| send(pad.edit(), 0x00BB /* EM_LINEINDEX */, send(pad.edit(), EM_GETFIRSTVISIBLELINE, 0, 0), 0);
    for (wrap, more, turns) in [(false, &[][..], 2), (true, &[], 2), (false, &["lines"], 1), (true, &["lines"], 1)] {
        let inst = sessions_install("sesslater", more);
        let mut pad = inst.launch(&format!("\"{}\"", a.display()), None);
        pad.wait_visible();
        if wrap { pad.command(IDM_WRAP); }
        pad.set_sel(caret, caret as isize);
        send(pad.edit(), EM_LINESCROLL, 0, 50); // the caret out of view
        let was = top(&pad);
        assert!(was > 0);
        pad.command(IDM_NEW);
        pad.type_text("x");
        for switched in [false, true].into_iter().take(turns) {
            post(pad.hwnd, WM_CLOSE, 0, 0);
            assert_eq!(pad.wait_exit(), 0);
            // The same settings, so the same Word Wrap and window size.
            pad = inst.launch("", Some(&pad.key));
            pad.wait_visible();
            assert_eq!(pad.text(), "x");
            if switched { pad.command(IDM_WRAP); }
            pad.command(SESSIONS_FIRST);
            assert_eq!(pad.caret(), caret);
            if switched {
                let y = (send(pad.edit(), EM_POSFROMCHAR, caret, 0) >> 16) as u16 as i16 as i32;
                assert!((0..client_size(pad.edit()).1).contains(&y), "the caret is at {y}, wrap {wrap}");
            } else {
                assert_eq!(top(&pad), was, "wrap {wrap}, {more:?}");
                pad.command(SESSIONS_FIRST + 1);
            }
        }
        pad.close_discarding();
    }
}

/// sessions.dll loads after lines.dll, so lines.dll has the startup control
/// when the restore puts the first document into it: the strip must still be
/// as wide as that document's line count needs (3 digits for 100 lines), with
/// Word Wrap on or off.
#[test]
fn a_restored_document_gets_its_line_number_strip() {
    let side = |pad: &Pad| { let e = pad.edit(); window_size(e).0 - client_size(e).0 };
    let inst = sessions_install("sesslines", &["lines"]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, session_bytes(&[("", Some(&"x\r\n".repeat(99)), true)])).unwrap();
    let pad = inst.launch("", None);
    pad.wait_visible();
    let three = side(&pad);
    set_text(pad.edit(), "x\r\n");
    let one_line = side(&pad);
    // 99 line breaks make 100 lines: three digits, one more than a single line needs.
    assert!(three > one_line, "100 lines need a wider strip than 1: {three} against {one_line}");
    pad.close_discarding();
}

/// A file whose folder or drive can't be reached (an unplugged drive, an
/// offline share) isn't counted as deleted: it stays in the session for when
/// it is back. Neither it nor a share that doesn't answer holds up the window,
/// whether it was shown last or not.
#[test]
fn the_session_keeps_files_it_cant_reach() {
    let d = TempDir::new("sessreach");
    // As the session has it once it was loaded: GitHub's TEMP is an 8.3 short path.
    let a = long_name(&d.file("a.txt", b"here"));
    let deleted = d.0.join("deleted.txt");
    let drive = ('D'..='Z').rev().find(|c| !Path::new(&format!("{c}:\\")).exists()).expect("a free drive letter");
    let unplugged = format!("{drive}:\\stick\\notes.txt");
    // TEST-NET-1: never answers, or fails at once without a network.
    let offline = r"\\192.0.2.1\share\plan.txt".to_string();
    let inst = sessions_install("sessreach", &[]);
    let file = session_file(&inst);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let (p, deleted) = (a.display().to_string(), deleted.display().to_string());
    for shown in [&p, &unplugged, &offline] {
        let recs = [&p, &deleted, &unplugged, &offline].map(|f| (f.as_str(), None, f == shown));
        std::fs::write(&file, session_bytes(&recs)).unwrap();
        let started = std::time::Instant::now();
        let mut pad = inst.launch("", None);
        pad.wait_visible();
        assert!(started.elapsed() < std::time::Duration::from_secs(6), "waited {:?}", started.elapsed());
        let mut names = vec!["&1 a.txt", "&2 deleted.txt", "&3 notes.txt", "&4 plan.txt"];
        if shown != &p {
            names.push("&5 Untitled");
            let name = if shown == &offline { "plan.txt" } else { "notes.txt" };
            assert_eq!(report_len(&pad), format!(" Couldn't be read, kept in the session: {name}").len());
        } else { assert!(report_len(&pad) <= 1, "nothing to report"); }
        assert_eq!(pad.menu_items(SESSIONS_MENU).into_iter().map(|i| i.0).collect::<Vec<_>>(), names);
        post(pad.hwnd, WM_CLOSE, 0, 0);
        assert_eq!(pad.wait_exit(), 0);
        for f in [&p, &deleted, &unplugged, &offline] { assert!(holds(&file, f), "{f} isn't kept in the session, with {shown} shown"); }
    }
}

/// Save As onto a file another document in the window has open is refused:
/// two documents for one file would overwrite each other.
#[test]
fn save_as_refuses_a_file_open_in_another_document() {
    let d = TempDir::new("saveasdup");
    let a = d.file("a.txt", b"a");
    let pad = Pad::open(&a);
    pad.wait_visible();
    pad.command(IDM_NEW);
    pad.type_text("x");
    // Gone from disk, so the dialog doesn't ask to replace it first.
    std::fs::remove_file(&a).unwrap();
    pad.command_async(IDM_SAVEAS);
    let dlg = pad.dialog("Save As");
    submit_file_dialog(dlg, &a);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("open in another document"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("refused", || (!pad.has_message_box()).then_some(()));
    assert!(!a.exists(), "nothing written");
    assert_eq!(pad.title(), "*Untitled - n7e_pad");
    pad.close_discarding();
}

/// A file named with 8.3 short names (as some programs pass paths, and as
/// GitHub's runners spell TEMP) is the same file as its long spelling, which
/// the file dialogs give: opened again it is shown, not opened twice, and Save
/// As onto it from another document is refused, also once it has gone from disk.
#[test]
fn two_spellings_of_one_file_are_one_document() {
    let d = TempDir::new("spellings");
    let dir = d.0.join("a long folder name");
    std::fs::create_dir(&dir).unwrap();
    let long = dir.join("a.txt");
    std::fs::write(&long, b"a").unwrap();
    let short = short_name(&long);
    if short == long_name(&long) {
        eprintln!("8.3 names are off on this volume: nothing to compare");
        return;
    }
    let inst = sessions_install("spellings", &[]);
    let pad = inst.launch(&format!("\"{}\"", short.display()), None);
    pad.wait_visible();
    // A changed Untitled, so the Open below can't reuse it.
    pad.command(IDM_NEW);
    pad.type_text("x");
    pad.open_file(&long);
    assert_eq!(pad.text(), "a");
    assert_eq!(pad.menu_items(SESSIONS_MENU).len(), 2, "shown, not opened twice");
    pad.command(IDM_LASTDOC);
    assert_eq!(pad.text(), "x");
    std::fs::remove_file(&long).unwrap();
    pad.command_async(IDM_SAVEAS);
    submit_file_dialog(pad.dialog("Save As"), &short);
    let (h, msg) = pad.message_box();
    assert!(msg.contains("open in another document"), "{msg}");
    pad.press(h, IDCANCEL);
    wait_for("refused", || (!pad.has_message_box()).then_some(()));
    assert!(!long.exists(), "nothing written");
    pad.close_discarding();
}

/// A plugin gets typed keys, and only from outside the edit control.
#[test]
fn plugin_sees_keystrokes() {
    let inst = Install::new("testplug", &[("testplug.dll", std::fs::read(plugin_dll("testplug")).unwrap())]);
    let pad = inst.launch("", None);
    pad.wait_visible();
    pad.type_text("a!b");
    assert_eq!(pad.text(), "a?b");
    // Typing changed by a plugin is still one undo step.
    pad.command(IDM_UNDO);
    assert_eq!(pad.text(), "");
    assert_eq!(about_plugins(&pad), "Plugins:\n    Test plugin (testplug.dll)");
    pad.close_discarding();
}

/// Files in plugins\ that aren't usable plugins are skipped quietly.
#[test]
fn bad_plugins_are_skipped() {
    let testplug = std::fs::read(plugin_dll("testplug")).unwrap();
    let no_export = std::fs::read(r"C:\Windows\System32\version.dll").unwrap();
    let inst = Install::new("badplug", &[
        ("empty.dll", Vec::new()),
        ("text.dll", b"not a DLL at all".to_vec()),
        ("noexport.dll", no_export),
        ("plugin.dll", testplug),
    ]);
    std::fs::create_dir_all(inst.dir.0.join("plugins").join("folder.dll")).unwrap();
    for mode in ["refuse", "old", "short"] {
        let pad = inst.launch_env("", None, &[("N7E_TESTPLUG", mode)]);
        pad.wait_visible();
        assert!(!pad.has_message_box(), "{mode}: no error box");
        pad.type_text("a!");
        assert_eq!(pad.text(), "a!", "{mode}: plugin not active");
        assert_eq!(about_plugins(&pad),
                   "Plugins:\n    empty.dll (not loaded)\n    noexport.dll (not loaded)\n    plugin.dll (not loaded)\n    text.dll (not loaded)",
                   "{mode}");
        pad.close_discarding();
    }
    // The same folder with a well-behaved plugin.dll: only that one loads,
    // also when built before `on_command` and `on_menu` were added.
    for mode in ["ok", "v1"] {
        let pad = inst.launch_env("", None, &[("N7E_TESTPLUG", mode)]);
        pad.wait_visible();
        pad.type_text("a!");
        assert_eq!(pad.text(), "a?", "{mode}");
        pad.close_discarding();
    }
}


// ---------------------------------------------------------------- move_lines.dll

/// Alt+Up or Alt+Down, as the dedicated arrow keys send it (extended, Alt down).
fn alt_arrow(pad: &Pad, down: bool) {
    send(pad.edit(), 0x0104, if down { 0x28 } else { 0x26 }, (1 << 24) | (1 << 29) | 1);
}

fn move_lines_dll() -> (&'static str, Vec<u8>) { ("move_lines.dll", std::fs::read(plugin_dll("move_lines")).unwrap()) }

/// Alt+Up and Alt+Down move the caret's line, or the selected lines, keeping
/// them selected, one undo step a move; nothing at the first or last line.
#[test]
fn alt_arrows_move_lines() {
    let inst = Install::new("movelines", &[move_lines_dll()]);
    let pad = inst.launch("", None);
    pad.wait_visible();
    set_text(pad.edit(), "one\r\ntwo\r\nthree");
    pad.set_sel(6, 6);
    alt_arrow(&pad, false);
    assert_eq!(pad.text(), "two\r\none\r\nthree");
    assert_eq!(pad.sel(), (1, 1));
    alt_arrow(&pad, false);
    assert_eq!(pad.text(), "two\r\none\r\nthree", "the first line stays");
    alt_arrow(&pad, true);
    alt_arrow(&pad, true);
    assert_eq!(pad.text(), "one\r\nthree\r\ntwo", "the last line still has no line break");
    assert_eq!(pad.sel(), (13, 13));
    alt_arrow(&pad, true);
    assert_eq!(pad.text(), "one\r\nthree\r\ntwo", "the last line stays");
    pad.command(16); // Edit > Undo: one move back
    assert_eq!(pad.text(), "one\r\ntwo\r\nthree");
    pad.command(16);
    assert_eq!(pad.text(), "two\r\none\r\nthree");

    // A selection over two lines, made backward: both move, still selected so.
    set_text(pad.edit(), "one\r\ntwo\r\nthree");
    pad.set_sel(8, 2);
    alt_arrow(&pad, true);
    assert_eq!(pad.text(), "three\r\none\r\ntwo");
    assert_eq!((pad.sel(), pad.caret()), ((9, 15), 9));
    // The keypad's arrows (not extended) are left alone. (Shift or Ctrl held can't be
    // tested: a sent key carries no modifier state.)
    send(pad.edit(), 0x0104, 0x26, (1 << 29) | 1);
    assert_eq!(pad.text(), "three\r\none\r\ntwo");
    // One Undo puts both lines back, and the selection as it was, backward
    // (#65: it used to select the three lines the move replaced, 0..15).
    pad.command(16);
    assert_eq!(pad.text(), "one\r\ntwo\r\nthree");
    assert_eq!((pad.sel(), pad.caret()), ((2, 8), 2));
    // Redo moves them again, selected as the move left them (#66: it used to
    // leave the caret at the end of the replaced lines).
    assert_eq!(send(pad.edit(), EM_REDO, 0, 0), 1);
    assert_eq!(pad.text(), "three\r\none\r\ntwo");
    assert_eq!((pad.sel(), pad.caret()), ((9, 15), 9));
    pad.close_discarding();

    // Without the plugin the keys do nothing.
    let pad = Pad::empty();
    pad.wait_visible();
    set_text(pad.edit(), "one\r\ntwo");
    pad.set_sel(6, 6);
    alt_arrow(&pad, false);
    assert_eq!(pad.text(), "one\r\ntwo");
    pad.close_discarding();
}

/// With Vim keys, undo after Alt+Down gives back the selection from before
/// the move, highlighted, and redo the moved lines selected, however the lines
/// were selected (`v` `j`, `V` `j`, a mouse drag, which Vim takes into Visual
/// mode, or a selection made in Normal mode), and `u` / `Ctrl+R` exactly as
/// Ctrl+Z / Ctrl+Y (PR 83: from Visual mode Ctrl+Z collapsed it, and `u` always
/// did; the user's decision is that both keep the highlight).
#[test]
fn vim_undo_after_moving_lines_gives_back_the_selection() {
    let inst = Install::new("movelinesvimz", &[move_lines_dll(), ("vim.dll", std::fs::read(plugin_dll("vim")).unwrap())]);
    let pad = inst.launch("", None);
    pad.wait_visible();
    for how in ["vj", "Vj", "mouse", "normal"] {
        // Ctrl+Z with Ctrl+Y (Edit > Redo, EM_REDO), then `u` with `Ctrl+R`.
        for vim_keys in [false, true] {
            let case = format!("{how}, vim keys: {vim_keys}");
            set_text(pad.edit(), "a\r\nb\r\nc\r\nd");
            pad.type_text("\u{1B}");
            pad.set_sel(3, 3);
            match how {
                "normal" => pad.set_sel(3, 9),
                "mouse" => {
                    post(pad.edit(), 0x0201, 1, point(&pad, 3));
                    post(pad.edit(), 0x0200, 1, point(&pad, 7));
                    post(pad.edit(), 0x0202, 0, point(&pad, 7));
                    sel_settles(&pad, (3, 7));
                }
                keys => pad.type_text(keys),
            }
            let before = (pad.sel(), pad.caret());
            assert!(before.0.0 == 3 && before.0.1 >= 7 && before.1 == before.0.1, "{case}: {before:?}");
            alt_arrow(&pad, true);
            assert_eq!(pad.text(), "a\r\nd\r\nb\r\nc", "{case}");
            let moved = (pad.sel(), pad.caret());
            for _ in 0..2 {
                // In Visual mode `u` lowercases, as in Vim: Esc to Normal mode first.
                pad.type_text(if vim_keys { "\u{1B}u" } else { "\u{1A}" });
                assert_eq!((pad.text().as_str(), (pad.sel(), pad.caret())), ("a\r\nb\r\nc\r\nd", before), "{case}: undo");
                if vim_keys { pad.type_text("\u{12}"); } else { assert_eq!(send(pad.edit(), EM_REDO, 0, 0), 1); }
                assert_eq!((pad.text().as_str(), (pad.sel(), pad.caret())), ("a\r\nd\r\nb\r\nc", moved), "{case}: redo");
            }
        }
    }
    pad.close_discarding();
}

/// With Vim keys, Alt+arrows move lines in Normal mode, and in Visual mode
/// Vim carries on from the moved selection: `d` deletes the moved line.
#[test]
fn alt_arrows_move_lines_beside_vim() {
    let inst = Install::new("movelinesvim", &[move_lines_dll(), ("vim.dll", std::fs::read(plugin_dll("vim")).unwrap())]);
    let pad = inst.launch("", None);
    pad.wait_visible();
    set_text(pad.edit(), "a\r\nb\r\nc\r\n");
    pad.set_sel(0, 0);
    alt_arrow(&pad, true);
    assert_eq!(pad.text(), "b\r\na\r\nc\r\n");
    pad.type_text("V");
    alt_arrow(&pad, true);
    assert_eq!(pad.text(), "b\r\nc\r\na\r\n");
    pad.type_text("d");
    assert_eq!(pad.text(), "b\r\nc\r\n");
    pad.close_discarding();
}

// ---------------------------------------------------------------- double and triple click

/// Post a button press and release at character `i` of the text; `dbl` makes
/// the press a double click's second one. Posted, not sent, so that the
/// messages carry their time (a triple click is timed) and keep their order.
fn click(pad: &Pad, i: usize, dbl: bool) {
    let l = point(pad, i);
    post(pad.edit(), if dbl { 0x0203 } else { 0x0201 }, 1, l);
    post(pad.edit(), 0x0202, 0, l);
}

/// A point just inside character `i`, as a mouse message's lParam.
fn point(pad: &Pad, i: usize) -> isize {
    let v = send(pad.edit(), 0x00D6 /* EM_POSFROMCHAR */, i, 0);
    ((((v >> 16) & 0xFFFF) + 2) << 16 | ((v & 0xFFFF) + 2)) as isize
}

fn double_click(pad: &Pad, i: usize) { click(pad, i, false); click(pad, i, true); }

/// The selection once it is `want`, or whatever it is after 2 s.
fn sel_settles(pad: &Pad, want: (usize, usize)) -> (usize, usize) {
    let start = std::time::Instant::now();
    loop {
        let s = pad.sel();
        if s == want || start.elapsed() > std::time::Duration::from_secs(2) { return s; }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

#[test]
fn double_click_selects_a_word_and_triple_click_a_line() {
    let pad = Pad::empty();
    pad.wait_visible();
    set_text(pad.edit(), "foo bar.baz  qux\r\nline two\r\n");
    double_click(&pad, 5);
    assert_eq!(sel_settles(&pad, (4, 7)), (4, 7), "the word, with no space after it");
    click(&pad, 5, false);
    assert_eq!(sel_settles(&pad, (0, 18)), (0, 18), "the third click: the line and its break");
    pad.set_sel(0, 0);
    double_click(&pad, 12);
    assert_eq!(sel_settles(&pad, (11, 13)), (11, 13), "a run of blanks");
    // Dragging after a double click extends by words.
    pad.set_sel(0, 0);
    click(&pad, 1, false);
    post(pad.edit(), 0x0203, 1, point(&pad, 1));
    post(pad.edit(), 0x0200, 1, point(&pad, 14));
    post(pad.edit(), 0x0202, 0, point(&pad, 14));
    assert_eq!(sel_settles(&pad, (0, 16)), (0, 16), "from foo to qux, whole words");
    assert_eq!(pad.caret(), 16);
    assert_eq!(pad.text(), "foo bar.baz  qux\r\nline two\r\n");

    // With Word Wrap a triple click takes the file's line, not the row.
    pad.command(32);
    let long = "word ".repeat(80);
    set_text(pad.edit(), &format!("{long}\r\nnext"));
    double_click(&pad, 302);
    click(&pad, 302, false);
    assert_eq!(sel_settles(&pad, (0, 402)), (0, 402));
    pad.close_discarding();
}

/// With Vim keys, Shift+Tab does nothing in Visual mode, as Tab doesn't; in
/// Insert mode it still outdents (#87). The key's command, as in
/// `shift_tab_outdents_the_line_or_the_selected_lines`.
#[test]
fn vim_shift_tab_does_nothing_in_visual_mode() {
    let inst = Install::with_vim("vimshifttab");
    let pad = inst.launch("", None);
    pad.wait_visible();
    set_text(pad.edit(), "\tone\r\n\ttwo\r\n\tthree");
    let text = pad.text();
    for keys in ["ggvj", "\u{1B}ggVj"] {
        pad.type_text(keys);
        let sel = pad.sel();
        assert_ne!(sel.0, sel.1, "{keys}: a selection");
        pad.command(IDM_OUTDENT);
        assert_eq!((pad.text(), pad.sel()), (text.clone(), sel), "{keys}: nothing changes");
    }
    // A selection made with the mouse is Visual mode too.
    pad.type_text("\u{1B}");
    double_click(&pad, 2);
    assert_eq!(sel_settles(&pad, (1, 4)), (1, 4));
    pad.command(IDM_OUTDENT);
    assert_eq!((pad.text(), pad.sel()), (text.clone(), (1, 4)));
    // Insert mode: the caret's line is outdented, as without Vim keys.
    pad.type_text("\u{1B}ggi");
    pad.command(IDM_OUTDENT);
    assert_eq!(pad.text(), "one\r\n\ttwo\r\n\tthree");
    pad.close_discarding();
}

/// `>` and `<` in Visual mode keep the lines selected, however they were
/// selected, so the key can be repeated; undo gives back each selection in
/// turn (#1).
#[test]
fn vim_visual_indent_keeps_the_selection() {
    let inst = Install::with_vim("vimvisualindent");
    let pad = inst.launch("", None);
    pad.wait_visible();
    let text = ["a\r\nb\r\nc\r\nd", "a\r\n    b\r\n    c\r\nd", "a\r\n        b\r\n        c\r\nd"];
    for (how, sels) in [("vj", [(3, 7), (7, 15), (11, 23)]), ("Vj", [(3, 9), (3, 17), (3, 25)]), ("mouse", [(3, 7), (7, 15), (11, 23)])] {
        set_text(pad.edit(), text[0]);
        pad.type_text("\u{1B}");
        pad.set_sel(3, 3);
        if how == "mouse" {
            post(pad.edit(), 0x0201, 1, point(&pad, 3));
            post(pad.edit(), 0x0200, 1, point(&pad, 7));
            post(pad.edit(), 0x0202, 0, point(&pad, 7));
            // The button-up, posted, starts Visual mode; a key, sent, could overtake it.
            wait_for("Visual mode", || (send(status_of(&pad), 0x40C /* SB_GETTEXTLENGTHW */, 0, 0) & 0xFFFF == " -- VISUAL --".len()).then_some(()));
        } else {
            pad.type_text(how);
        }
        let is = |n: usize, what: &str| assert_eq!((pad.text().as_str(), pad.sel()), (text[n], sels[n]), "{how}: {what}");
        is(0, "selected");
        for (keys, n) in [(">", 1), (">", 2), ("<", 1), ("\u{1A}", 2), ("u", 1), ("u", 0)] {
            pad.type_text(keys);
            is(n, &format!("after {keys:?}"));
        }
    }
    pad.close_discarding();
}

#[test]
fn double_click_selects_a_word_for_vim_keys() {
    let inst = Install::with_vim("dblclickvim");
    let pad = inst.launch("", None);
    pad.wait_visible();
    set_text(pad.edit(), "foo bar baz");
    double_click(&pad, 5);
    assert_eq!(sel_settles(&pad, (4, 7)), (4, 7));
    pad.type_text("d");
    assert_eq!(pad.text(), "foo  baz", "Visual mode's d takes the word alone");
    pad.close_discarding();
}
