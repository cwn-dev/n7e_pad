//! The watcher: changes another program makes while n7e pad is in front. It
//! runs only while n7e pad is the active app, which the windows gui.rs opens
//! in parallel keep taking away; so it has this test binary to itself (cargo
//! runs test binaries one at a time), and its tests take turns.

mod common;
use common::*;
use std::sync::{Mutex, MutexGuard};

/// One n7e_pad at a time, so none takes the foreground from another.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// No question within half a second.
fn quiet(pad: &Pad) -> bool {
    std::thread::sleep(std::time::Duration::from_millis(500));
    !pad.has_message_box()
}

#[test]
fn changes_made_while_in_front_are_asked_about_at_once() {
    let _turn = one_at_a_time();
    let d = TempDir::new("watch");
    let p = d.file("w.txt", b"mine");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.activate(); // in front, whether or not this desktop gave it the foreground
    assert!(quiet(&pad), "nothing has changed");
    let tmp = d.file("w.tmp", b"renamed in");
    assert!(quiet(&pad), "another file in the folder changed");
    pad.caret_to_end();
    pad.type_text("!");
    pad.command(IDM_SAVE);
    assert!(quiet(&pad), "our own save");

    // Written in place: asked at once, without switching away and back.
    std::fs::write(&p, b"theirs").unwrap();
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    wait_for("the reloaded text", || (pad.text() == "theirs").then_some(()));

    // Replaced by a rename, as many editors save (written well before, so
    // only the rename itself can be noticed).
    std::fs::rename(&tmp, &p).unwrap();
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    wait_for("the renamed-in text", || (pad.text() == "renamed in").then_some(()));

    // Not watched while another program is in front: asked on coming back.
    pad.deactivate();
    std::fs::write(&p, b"while away").unwrap();
    assert!(quiet(&pad), "not while away");
    pad.activate();
    let (h, _) = pad.message_box();
    pad.press(h, IDNO);
    wait_for("* in the title", || (pad.title() == "*w.txt - n7e_pad").then_some(()));
    pad.close_discarding();
}

#[test]
fn a_folder_that_cant_be_watched_is_looked_at_every_two_seconds() {
    let _turn = one_at_a_time();
    let d = TempDir::new("unwatchable");
    let p = d.file("u.txt", b"mine");
    let _deny = DenyListing::new(&d.0);
    assert!(std::fs::read_dir(&d.0).is_err(), "the folder can't be listed, so it can't be watched");
    let pad = Pad::open(&p);
    pad.wait_visible();
    pad.activate();
    assert!(quiet(&pad), "nothing has changed");
    std::fs::write(&p, b"theirs").unwrap();
    let (h, _) = pad.message_box();
    pad.press(h, IDYES);
    wait_for("the reloaded text", || (pad.text() == "theirs").then_some(()));
    pad.close_discarding();
}
