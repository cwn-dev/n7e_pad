//! Tests of the undo history (`undo.rs`): examples, and a property test that
//! drives it the way `main.rs` does, against a plain buffer standing in for
//! the edit control.

use super::w;
use crate::undo::*;

/// Revert (`undo`) or apply again one step to `doc`, checking that each edit
/// finds the text it expects, as `main.rs` does.
fn apply(doc: &mut Vec<u16>, h: &History, i: usize, undo: bool) {
    let s = h.step(i);
    let mut each = |e: &Edit| {
        let (cut, put) = if undo { (&e.inserted, &e.removed) } else { (&e.removed, &e.inserted) };
        assert_eq!(doc.get(e.pos..e.pos + cut.len()), Some(&cut[..]), "edit doesn't match the text");
        doc.splice(e.pos..e.pos + cut.len(), put.iter().copied());
    };
    let edits = s.edits.iter().map(|c| c.text().unwrap());
    if undo { edits.rev().for_each(&mut each) } else { edits.for_each(&mut each) }
}

/// A buffer that changes like the edit control, recorded like `main.rs` does.
struct Pad { doc: Vec<u16>, sel: (usize, usize), h: History }

impl Pad {
    fn new(t: &str) -> Pad { Pad { doc: w(t), sel: (0, 0), h: History::default() } }
    fn text(&self) -> String { String::from_utf16(&self.doc).unwrap() }

    /// Replace `[s, e)` with `t` as the control would for a message that had
    /// the selection at `sel`, and record it. Some(whether a new step began),
    /// None if nothing changed.
    fn change(&mut self, sel: (usize, usize), s: usize, e: usize, t: &[u16], kind: Kind) -> Option<bool> {
        let (ss, se) = sel;
        let len0 = self.doc.len();
        let wa = ss.saturating_sub(SLACK);
        let wb = (se + SLACK).min(len0);
        let (from, to) = (wa.saturating_sub(GUARD), (wb + GUARD).min(len0));
        let old = self.doc[from..to].to_vec();
        self.doc.splice(s..e, t.iter().copied());
        self.sel = (s + t.len(), s + t.len());
        let back = kind == Kind::Backspace && ss == se;
        let edit = observe(&old, from, wa, wb, len0, &self.doc, ss, back).expect("change inside the window");
        let edit = edit?;
        Some(self.h.record(edit, kind, sel, self.sel))
    }
    fn select(&mut self, s: usize, e: usize) { self.sel = (s, e); self.h.seal(); }
    fn typ(&mut self, t: &str) {
        for c in w(t) {
            let (s, e) = self.sel;
            self.change((s, e), s, e, &[c], Kind::Typing);
        }
    }
    fn backspace(&mut self) {
        let (s, e) = self.sel;
        let from = if s != e { s } else if s >= 2 && self.doc[s - 2..s] == [13, 10] { s - 2 } else { s.saturating_sub(1) };
        self.change((s, e), from, e, &[], Kind::Backspace);
    }
    fn delete(&mut self) {
        let (s, e) = self.sel;
        let to = if s != e { e } else { (s + 1).min(self.doc.len()) };
        self.change((s, e), s, to, &[], Kind::Delete);
    }
    fn paste(&mut self, t: &str) {
        let (s, e) = self.sel;
        self.change((s, e), s, e, &w(t), Kind::Other);
    }
    fn undo(&mut self) -> bool {
        let Some(i) = self.h.undo() else { return false };
        apply(&mut self.doc, &self.h, i, true);
        self.sel = self.h.step(i).sel_before;
        true
    }
    fn redo(&mut self) -> bool {
        let Some(i) = self.h.redo() else { return false };
        apply(&mut self.doc, &self.h, i, false);
        self.sel = self.h.step(i).sel_after;
        true
    }
}

#[test]
fn typing_undoes_a_word_at_a_time() {
    let mut p = Pad::new("");
    p.typ("hello world\r\nagain");
    assert_eq!(p.h.len(), 3);
    assert!(p.undo());
    assert_eq!(p.text(), "hello world\r\n");
    assert!(p.undo());
    assert_eq!(p.text(), "hello ");
    assert!(p.undo());
    assert_eq!(p.text(), "");
    assert!(!p.undo());
    assert!(p.redo() && p.redo() && p.redo());
    assert_eq!(p.text(), "hello world\r\nagain");
    assert!(!p.redo());
}

#[test]
fn repeated_letters_still_join() {
    // Typing `l` in `hel|lo` must be seen at the caret, not after the second l.
    let mut p = Pad::new("helo");
    p.select(3, 3);
    p.typ("ll");
    assert_eq!(p.text(), "helllo");
    assert_eq!(p.h.len(), 1);
    p.undo();
    assert_eq!(p.text(), "helo");
}

#[test]
fn backspaces_and_deletes_join_into_runs() {
    let mut p = Pad::new("one two\r\nthree");
    p.select(14, 14);
    for _ in 0..6 { p.backspace(); }
    assert_eq!(p.text(), "one two");
    assert_eq!(p.h.len(), 1, "a run of backspaces is one step, a CRLF included");
    p.select(0, 0);
    p.delete();
    p.delete();
    assert_eq!(p.text(), "e two");
    assert_eq!(p.h.len(), 2);
    p.undo();
    assert_eq!(p.text(), "one two");
    assert_eq!(p.sel, (0, 0));
    p.undo();
    assert_eq!(p.text(), "one two\r\nthree");
    assert_eq!(p.sel, (14, 14));
}

#[test]
fn moving_the_caret_starts_a_new_step() {
    let mut p = Pad::new("");
    p.typ("ab");
    p.select(1, 1);
    p.typ("x");
    p.select(3, 3);
    p.typ("y");
    assert_eq!(p.text(), "axby");
    assert_eq!(p.h.len(), 3);
}

#[test]
fn typing_over_a_selection_restores_it() {
    let mut p = Pad::new("cat dog");
    p.select(4, 7);
    p.typ("bird");
    assert_eq!(p.text(), "cat bird");
    assert_eq!(p.h.len(), 1);
    p.undo();
    assert_eq!((p.text().as_str(), p.sel), ("cat dog", (4, 7)));
    p.redo();
    assert_eq!((p.text().as_str(), p.sel), ("cat bird", (8, 8)));
}

#[test]
fn a_new_change_drops_what_was_undone() {
    let mut p = Pad::new("");
    p.paste("a");
    p.paste("b");
    p.undo();
    assert!(p.h.can_redo());
    p.paste("c");
    assert!(!p.h.can_redo());
    assert_eq!(p.text(), "ac");
    assert_eq!(p.h.len(), 2);
}

#[test]
fn the_saved_state_is_remembered() {
    let mut p = Pad::new("x");
    assert!(p.h.at_saved());
    p.select(1, 1);
    p.typ("ab");
    assert!(!p.h.at_saved());
    p.h.mark_saved();
    assert!(p.h.at_saved());
    // Typing on after a save is a new step, so undo comes back to the save.
    p.typ("c");
    assert_eq!(p.h.len(), 2);
    p.undo();
    assert!(p.h.at_saved());
    p.undo();
    assert!(!p.h.at_saved());
    // A change from here can never get back to the saved text.
    p.paste("z");
    assert!(!p.h.at_saved());
    p.undo();
    assert!(!p.h.at_saved());
}

/// A step gives back the selection from before its first change, as given,
/// backward too: for a plugin's edit that is the user's selection, not the
/// range it replaced (#65); later changes in its group don't replace it.
#[test]
fn a_step_keeps_the_selection_before_its_first_change() {
    let mut h = History::default();
    h.begin_group();
    h.record(Edit { pos: 0, removed: w("ab"), inserted: w("ba") }, Kind::Other, (4, 1), (2, 2));
    h.record(Edit { pos: 5, removed: vec![], inserted: w("x") }, Kind::Typing, (5, 5), (6, 6));
    h.end_group();
    let i = h.undo().unwrap();
    assert_eq!((h.step(i).sel_before, h.step(i).sel_after), ((4, 1), (6, 6)));
}

/// The selection a change leaves can be set after it is recorded (#66), but
/// not once the step has been undone.
#[test]
fn the_selection_after_can_be_set_until_undone() {
    let mut h = History::default();
    h.record(Edit { pos: 0, removed: w("ab"), inserted: w("ba") }, Kind::Other, (0, 0), (2, 2));
    h.set_sel_after((2, 0));
    let i = h.undo().unwrap();
    h.set_sel_after((9, 9));
    assert_eq!(h.step(i).sel_after, (2, 0));
}

#[test]
fn groups_make_one_step() {
    let mut p = Pad::new("one\r\ntwo");
    p.h.begin_group();
    p.select(3, 3);
    p.paste("\r\n");
    p.select(5, 5);
    p.typ("new line");
    p.backspace();
    p.h.end_group();
    p.typ("e");
    assert_eq!(p.text(), "one\r\nnew line\r\ntwo");
    assert_eq!(p.h.len(), 2, "the group, then typing after it");
    assert_eq!(p.h.step(0).edits.len(), 1, "the line break, typing and Backspace fold into one edit");
    p.undo();
    p.undo();
    assert_eq!(p.text(), "one\r\ntwo");
    p.redo();
    assert_eq!(p.text(), "one\r\nnew lin\r\ntwo");
}

/// In a group, Backspace past the start of what was typed and typing over a
/// selection inside it still fold into one edit; a change elsewhere is an
/// edit of its own in the same step.
#[test]
fn groups_fold_touching_changes() {
    let mut p = Pad::new("abc xyz");
    p.h.begin_group();
    p.select(3, 3);
    p.typ("12");
    for _ in 0..4 { p.backspace(); }
    assert_eq!(p.text(), "a xyz");
    p.typ("Q");
    p.change((1, 2), 1, 2, &w("RS"), Kind::Other);
    assert_eq!(p.text(), "aRS xyz");
    assert_eq!(p.h.step(0).edits.len(), 1);
    assert_eq!(p.h.step(0).edits[0].text(), Some(&Edit { pos: 1, removed: w("bc"), inserted: w("RS") }));
    p.select(6, 6);
    p.typ("!");
    assert_eq!(p.h.step(0).edits.len(), 2);
    p.h.end_group();
    assert_eq!(p.h.units(), p.h.counted_units());
    p.undo();
    assert_eq!(p.text(), "abc xyz");
    p.redo();
    assert_eq!(p.text(), "aRS xy!z");
}

/// Backspace in a run of the same letter is placed at the caret, so the run
/// of Backspaces joins up.
#[test]
fn backspaces_in_repeated_letters_join() {
    let mut p = Pad::new("xaay");
    p.select(2, 2);
    p.backspace();
    p.backspace();
    assert_eq!(p.text(), "ay");
    assert_eq!(p.h.len(), 1);
    p.undo();
    assert_eq!(p.text(), "xaay");
}

#[test]
fn undo_ends_a_group() {
    let mut p = Pad::new("");
    p.h.begin_group();
    p.typ("ab");
    p.undo();
    p.typ("cd");
    p.typ(" e");
    assert_eq!(p.h.len(), 2, "no longer grouped: words again");
}

#[test]
fn limits_drop_the_oldest_steps() {
    let mut p = Pad::new("");
    p.h = History::with_limits(3, 1000);
    for c in ["a", "b", "c", "d", "e"] { p.paste(c); }
    assert_eq!(p.h.len(), 3);
    while p.undo() {}
    assert_eq!(p.text(), "ab");

    // By size: the newest step stays even when it alone is over the limit.
    let mut p = Pad::new("");
    p.h = History::with_limits(100, 10);
    p.paste("12345");
    p.paste("678");
    assert_eq!((p.h.len(), p.h.units()), (2, 8));
    p.paste("abcdefghijklmnop");
    assert_eq!((p.h.len(), p.h.units()), (1, 16));
    p.undo();
    assert_eq!(p.text(), "12345678");
    assert!(!p.h.at_saved(), "the saved state was dropped");
}

#[test]
fn observe_finds_the_change() {
    // "abcdef" with the caret at 3, typing X: window [0, 6) (clamped).
    let old = w("abcdef");
    let new = w("abcXdef");
    let e = observe(&old, 0, 0, 6, 6, &new, 3, false).unwrap().unwrap();
    assert_eq!(e, Edit { pos: 3, removed: vec![], inserted: w("X") });
    // Nothing changed.
    assert_eq!(observe(&old, 0, 0, 6, 6, &old, 3, false), Ok(None));
}

#[test]
fn observe_notices_a_change_outside_the_window() {
    // Text 0..20; the window is [8, 12) with guards [4, 16).
    let doc: Vec<u16> = (0..20).collect();
    let old = doc[4..16].to_vec();
    // Changed in the guard after the window.
    let mut new = doc.clone();
    new[14] = 99;
    assert_eq!(observe(&old, 4, 8, 12, 20, &new, 10, false), Err(()));
    // Changed in the guard before it.
    let mut new = doc.clone();
    new.remove(5);
    assert_eq!(observe(&old, 4, 8, 12, 20, &new, 10, false), Err(()));
    // More removed than the window holds.
    let mut new = doc.clone();
    new.drain(6..14);
    assert_eq!(observe(&old, 4, 8, 12, 20, &new, 10, false), Err(()));
    // Inside: fine.
    let mut new = doc.clone();
    new.drain(9..11);
    assert_eq!(observe(&old, 4, 8, 12, 20, &new, 10, false).unwrap().unwrap(), Edit { pos: 9, removed: vec![9, 10], inserted: vec![] });
}

#[test]
fn diff_keeps_the_prefix_within_the_cap() {
    assert_eq!(diff(&w("hello"), &w("helllo"), 3, false), (3, 3, 4));
    assert_eq!(diff(&w("hello"), &w("helllo"), 9, false), (4, 4, 5));
    assert_eq!(diff(&w("aaa"), &w("aaa"), 9, false), (3, 3, 3));
    assert_eq!(diff(&w(""), &w("x"), 0, false), (0, 0, 1));
    assert_eq!(diff(&w("abc"), &w(""), 0, false), (0, 3, 0));
    // Backspace ends at the caret: `xa|ay` loses the first a, `a|aa` Delete the second.
    assert_eq!(diff(&w("xaay"), &w("xay"), 2, true), (1, 2, 1));
    assert_eq!(diff(&w("aaa"), &w("aa"), 1, false), (1, 2, 1));
    assert_eq!(diff(&w("ab\r\ncd"), &w("abcd"), 4, true), (2, 4, 2), "a CRLF");
}

/// Random edits, undos and redos against a list of the text after every
/// step: undo must always give back the text before the step, redo the text
/// after, and "saved" must only be claimed for the saved text.
#[test]
fn fuzz_undo_redo_matches_the_states() {
    let mut r = super::fuzz::rng("fuzz_undo_redo_matches_the_states");
    let alphabet = [b'a' as u16, b'b' as u16, b' ' as u16, 13, 10, 9, 0xD83D, 0xDE00, 0xE9];
    for _ in 0..super::fuzz::iters() / 10 {
        let mut p = Pad::new("");
        p.doc = (0..r.below(20)).map(|_| r.pick(&alphabet)).collect();
        p.h = History::with_limits(1 + r.below(12), r.below(60));
        // states[i]: the text with i steps done, for the steps the history holds.
        let mut states = vec![p.doc.clone()];
        let mut saved = Some(p.doc.clone());
        for _ in 0..r.below(60) {
            let len = p.doc.len();
            match r.below(12) {
                0 => if p.undo() { assert_eq!(p.doc, states[p.h.done()]) },
                1 => if p.redo() { assert_eq!(p.doc, states[p.h.done()]) },
                2 => p.h.seal(),
                3 => { p.h.mark_saved(); saved = Some(p.doc.clone()); }
                4 => if r.chance(2) { p.h.begin_group() } else { p.h.end_group() },
                _ => {
                    let a = r.below(len + 1);
                    let b = a + r.below(len - a + 1);
                    let sel = if r.chance(3) { (a, b) } else if r.chance(2) { (p.sel.0.min(len), p.sel.0.min(len)) } else { (a, a) };
                    let (s, e) = sel;
                    // What the control does: at most SLACK either side of the selection.
                    let (from, to, kind) = match r.below(4) {
                        0 => (s, e, Kind::Typing),
                        1 => (if s == e { s.saturating_sub(1 + r.below(2)) } else { s }, e, Kind::Backspace),
                        2 => (s, if s == e { (e + 1 + r.below(2)).min(len) } else { e }, Kind::Delete),
                        _ => (s.saturating_sub(r.below(SLACK + 1)), (e + r.below(SLACK + 1)).min(len), Kind::Other),
                    };
                    let t: Vec<u16> = match kind {
                        Kind::Typing => vec![r.pick(&alphabet)],
                        Kind::Backspace | Kind::Delete => vec![],
                        Kind::Other => (0..r.below(6)).map(|_| r.pick(&alphabet)).collect(),
                    };
                    let done = p.h.done();
                    let Some(new_step) = p.change(sel, from, to, &t, kind) else { continue };
                    states.truncate(done + 1);
                    if new_step { states.push(p.doc.clone()); } else { *states.last_mut().unwrap() = p.doc.clone(); }
                    // Steps dropped from the front for the limits.
                    let dropped = states.len() - 1 - p.h.len();
                    states.drain(..dropped);
                }
            }
            assert_eq!(states.len(), p.h.len() + 1);
            assert_eq!(p.h.units(), p.h.counted_units(), "the size kept for the limit");
            assert_eq!(p.doc, states[p.h.done()]);
            if p.h.at_saved() { assert_eq!(Some(&p.doc), saved.as_ref()); }
        }
        // All the way back and forward again.
        while p.undo() { assert_eq!(p.doc, states[p.h.done()]); }
        while p.redo() { assert_eq!(p.doc, states[p.h.done()]); }
    }
}
