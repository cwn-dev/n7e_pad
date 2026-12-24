//! Undo and redo (v2): the history of changes to the document, with no
//! window state, so it can be tested on its own.
//!
//! The edit control's own undo is one level that toggles. n7e pad keeps its
//! own history instead: `main.rs` notes the text around the selection before
//! each message that can change the text, and `observe` works out afterwards
//! what changed. Only that part is copied, so a keystroke costs a few dozen
//! code units however big the document is.
//!
//! Limits: at most `MAX_STEPS` steps and `MAX_UNITS` code units of removed
//! and inserted text in all of them; the oldest steps go first. The newest
//! step is kept even when it alone is over the limit (Replace All in a big
//! file), so the last change can always be undone.

use crate::pieces::State;
use std::collections::VecDeque;

/// Steps kept at most.
pub const MAX_STEPS: usize = 10_000;
/// UTF-16 code units of text kept at most, over all steps: 64 MiB.
pub const MAX_UNITS: usize = 32 << 20;
/// The edit control changes text at most this far either side of the
/// selection: Backspace or Delete removes a CRLF or a surrogate pair.
pub const SLACK: usize = 4;
/// Characters just outside that, checked afterwards to make sure the change
/// stayed inside (`observe`).
pub const GUARD: usize = 8;

/// What made a change, which decides whether it joins the step before it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Typed characters: one step per word, with the spaces after it.
    Typing,
    /// Backspace: a run of them is one step.
    Backspace,
    /// The Delete key: a run of them is one step.
    Delete,
    /// Anything else (paste, cut, Replace All, Tab on lines, a plugin's edit):
    /// a step of its own.
    Other,
}

/// `removed` was at `pos` and `inserted` took its place.
#[derive(Debug, PartialEq, Eq)]
pub struct Edit {
    pub pos: usize,
    pub removed: Vec<u16>,
    pub inserted: Vec<u16>,
}

impl Edit {
    fn units(&self) -> usize { self.removed.len() + self.inserted.len() }
}

/// What a step keeps of a change.
#[derive(Debug)]
pub enum Change {
    Text(Edit),
    /// Where that text is too long to keep, in a document on disk: all of it
    /// as it was, or, once undone, as it is with the change. Exchanging the
    /// two undoes and redoes it (`large::undo_redo`).
    Whole(State),
}

impl Change {
    fn units(&self) -> usize { match self { Change::Text(e) => e.units(), Change::Whole(s) => s.units() } }
    pub fn text(&self) -> Option<&Edit> { if let Change::Text(e) = self { Some(e) } else { None } }
}

/// One undo step: its edits in the order they were made, and the selection
/// before the first and after the last, as given to `EM_SETSEL`: (anchor,
/// caret) for a plugin's edit (`h_replace`, then its `set_selection`) and Tab
/// on lines, (start, end) for the rest.
#[derive(Debug)]
pub struct Step {
    pub edits: Vec<Change>,
    pub sel_before: (usize, usize),
    pub sel_after: (usize, usize),
    kind: Kind,
    /// Another change of the same kind may still join this step.
    open: bool,
}

impl Step {
    fn units(&self) -> usize { self.edits.iter().map(Change::units).sum() }
}

pub struct History {
    steps: VecDeque<Step>,
    /// `steps[..done]` can be undone, `steps[done..]` redone.
    done: usize,
    /// `done` when the document was last saved or loaded; None once that
    /// state can't be reached any more.
    saved: Option<usize>,
    /// Code units kept in `steps`.
    units: usize,
    /// A plugin's group is open (`begin_group`): every change joins one step.
    group: bool,
    /// The group's step exists: it is the last one.
    group_started: bool,
    max_steps: usize,
    max_units: usize,
}

impl Default for History {
    fn default() -> History { History::with_limits(MAX_STEPS, MAX_UNITS) }
}

fn is_space(c: u16) -> bool { matches!(c, 0x20 | 0x09 | 0x0A | 0x0D) }

/// Fold `e`, made right after `last` and touching the text `last` left
/// (`[pos, pos + inserted.len())`), into `last`: one edit that does both.
fn compose(last: &mut Edit, e: Edit) {
    let (p, end) = (last.pos, last.pos + last.inserted.len());
    let (q, e_end) = (e.pos, e.pos + e.removed.len());
    // What `e` removed outside that text was there before `last` too.
    let (before, after) = (p.saturating_sub(q), e_end.saturating_sub(end));
    last.removed.splice(0..0, e.removed[..before].iter().copied());
    last.removed.extend_from_slice(&e.removed[e.removed.len() - after..]);
    // Inside it, `e` replaced part of what `last` inserted.
    last.inserted.splice(q.max(p) - p..e_end.min(end) - p, e.inserted);
    last.pos = p.min(q);
}

impl History {
    pub fn with_limits(max_steps: usize, max_units: usize) -> History {
        History {
            steps: VecDeque::new(), done: 0, saved: Some(0), units: 0, group: false, group_started: false,
            max_steps: max_steps.max(1), max_units,
        }
    }

    pub fn can_undo(&self) -> bool { self.done > 0 }
    pub fn can_redo(&self) -> bool { self.done < self.steps.len() }
    /// The document is as it was when last saved or loaded.
    pub fn at_saved(&self) -> bool { self.saved == Some(self.done) }
    pub fn step(&self, i: usize) -> &Step { &self.steps[i] }

    /// Forget everything. `saved`: the document as it is counts as saved.
    pub fn clear(&mut self, saved: bool) {
        self.steps.clear();
        self.done = 0;
        self.units = 0;
        self.saved = saved.then_some(0);
        // A plugin's group doesn't carry over into a new document.
        self.group = false;
        self.group_started = false;
    }

    /// The next change starts a new step (the caret moved, say).
    pub fn seal(&mut self) {
        if let Some(s) = self.done.checked_sub(1).and_then(|i| self.steps.get_mut(i)) { s.open = false; }
    }

    /// The document was saved: this state is the unmodified one.
    pub fn mark_saved(&mut self) {
        self.seal();
        // An open group carries on in a new step.
        self.group_started = false;
        self.saved = Some(self.done);
    }

    /// The file no longer holds the saved text (a save failed partway, or
    /// another program's change was kept): no state is unmodified any more.
    pub fn forget_saved(&mut self) { self.saved = None; }

    /// Changes from now until `end_group` make one step (a plugin's command).
    pub fn begin_group(&mut self) {
        self.seal();
        self.group = true;
        self.group_started = false;
    }

    pub fn end_group(&mut self) {
        self.seal();
        self.group = false;
        self.group_started = false;
    }

    pub fn in_group(&self) -> bool { self.group }

    /// Typing goes on in the last step.
    pub fn reopen(&mut self) {
        if self.done < self.steps.len() { return; }
        if let Some(s) = self.steps.back_mut() { s.open = true; }
    }

    /// The last change selected `sel` once made (Tab on lines, a plugin's
    /// `set_selection`): redo gives that back. Only while it can't be redone.
    pub fn set_sel_after(&mut self, sel: (usize, usize)) {
        if self.done < self.steps.len() { return; }
        if let Some(s) = self.steps.back_mut() { s.sel_after = sel; }
    }

    /// Add a change. `sel_before` and `sel_after`: the selection around it.
    /// True if it began a new step, false if it joined the last one.
    pub fn record(&mut self, e: Edit, kind: Kind, sel_before: (usize, usize), sel_after: (usize, usize)) -> bool {
        if e.removed.is_empty() && e.inserted.is_empty() { return false; }
        self.record_change(Change::Text(e), kind, sel_before, sel_after)
    }

    pub fn record_change(&mut self, c: Change, kind: Kind, sel_before: (usize, usize), sel_after: (usize, usize)) -> bool {
        self.drop_redo();
        let c = match c { Change::Text(e) => self.join(e, kind).map(Change::Text), c => Some(c) };
        let new_step = match c {
            None => false,
            Some(e) => {
                self.units += e.units();
                if self.group && self.group_started {
                    // A change elsewhere in the group: an edit of its own in the group's step.
                    self.steps.back_mut().unwrap().edits.push(e);
                    false
                } else {
                    self.steps.push_back(Step { edits: vec![e], sel_before, sel_after, kind, open: true });
                    self.done = self.steps.len();
                    self.group_started = self.group;
                    true
                }
            }
        };
        self.steps.back_mut().unwrap().sel_after = sel_after;
        self.trim();
        new_step
    }

    /// Give `f` the document that change `k` of step `i` holds, if it does, to exchange.
    pub fn exchange(&mut self, i: usize, k: usize, f: impl FnOnce(&mut State) -> bool) -> bool {
        let Change::Whole(s) = &mut self.steps[i].edits[k] else { return false };
        let was = s.units();
        let done = f(s);
        self.units = self.units - was + s.units();
        done
    }

    /// The document is getting another base (a save): `f` gives what each
    /// `Change::Whole` is on that. A step with one that has none, and those
    /// past it, can't be got to any more.
    pub fn carry(&self, mut f: impl FnMut(&State) -> Option<State>) -> Vec<Option<State>> {
        self.wholes().map(|x| f(x)).collect()
    }

    fn wholes(&self) -> impl Iterator<Item = &State> {
        self.steps.iter().flat_map(|s| &s.edits).filter_map(|c| if let Change::Whole(s) = c { Some(s) } else { None })
    }

    /// It has it: `to` is what `carry` gave. True if steps had to go.
    pub fn rebase(&mut self, to: Vec<Option<State>>) -> bool {
        let (mut to, mut lost) = (to.into_iter(), Vec::new());
        for (i, s) in self.steps.iter_mut().enumerate() {
            for c in &mut s.edits {
                let Change::Whole(s) = c else { continue };
                match to.next().flatten() { Some(new) => *s = new, None => lost.push(i) }
            }
        }
        if let Some(&i) = lost.iter().find(|&&i| i >= self.done) { self.steps.truncate(i); }
        if let Some(&i) = lost.iter().rfind(|&&i| i < self.done) {
            self.steps.drain(..=i);
            self.done -= i + 1;
            self.saved = self.saved.and_then(|s| s.checked_sub(i + 1));
            self.group_started = false;
        }
        self.saved = self.saved.filter(|&s| s <= self.steps.len());
        self.units = self.steps.iter().map(Step::units).sum();
        !lost.is_empty()
    }

    /// Fold `e` into the last edit if it carries straight on from it (in a
    /// group, if it touches the text that edit left); otherwise hand it back.
    fn join(&mut self, e: Edit, kind: Kind) -> Option<Edit> {
        let group = self.group && self.group_started;
        let Some(step) = self.steps.back_mut() else { return Some(e) };
        let Some(Change::Text(last)) = step.edits.last_mut() else { return Some(e) };
        let end = last.pos + last.inserted.len();
        let joins = if group {
            // So typing, Backspace and the like in a group stay one edit, which
            // undo swaps back in one go.
            e.pos <= end && e.pos + e.removed.len() >= last.pos
        } else {
            let pure = e.inserted.is_empty() && last.inserted.is_empty();
            step.open && step.kind == kind && match kind {
                // Typing on, until a new word starts after a space or line break.
                Kind::Typing => e.removed.is_empty() && e.pos == end
                    && !(last.inserted.last().is_some_and(|&c| is_space(c)) && !is_space(e.inserted[0])),
                Kind::Backspace => pure && e.pos + e.removed.len() == last.pos,
                Kind::Delete => pure && e.pos == last.pos,
                Kind::Other => false,
            }
        };
        if !joins { return Some(e); }
        let old = last.units();
        compose(last, e);
        self.units = self.units - old + last.units();
        None
    }

    /// A new change makes the undone steps unreachable.
    fn drop_redo(&mut self) {
        while self.steps.len() > self.done {
            let s = self.steps.pop_back().unwrap();
            self.units -= s.units();
        }
        if self.saved.is_some_and(|s| s > self.done) { self.saved = None; }
    }

    /// Drop the oldest steps until the history is within its limits.
    fn trim(&mut self) {
        while self.steps.len() > self.max_steps || (self.units > self.max_units && self.steps.len() > 1) {
            let s = self.steps.pop_front().unwrap();
            self.units -= s.units();
            self.done -= 1;
            self.saved = match self.saved { Some(0) | None => None, Some(n) => Some(n - 1) };
        }
    }

    /// Step back: the index of the step to revert (its edits from last to
    /// first). Ends any group.
    pub fn undo(&mut self) -> Option<usize> {
        self.end_group();
        if self.done == 0 { return None; }
        self.done -= 1;
        // Typing after this doesn't join the step before.
        self.seal();
        Some(self.done)
    }

    /// Step forward: the index of the step to apply again (its edits in order).
    pub fn redo(&mut self) -> Option<usize> {
        self.end_group();
        if self.done == self.steps.len() { return None; }
        self.done += 1;
        Some(self.done - 1)
    }

    /// Put back a step `undo` or `redo` handed out but that could not be
    /// carried out.
    pub fn cancel(&mut self, undone: bool) {
        if undone { self.done += 1; } else { self.done -= 1; }
    }
}

#[cfg(test)]
impl History {
    pub fn len(&self) -> usize { self.steps.len() }
    /// Steps that can be undone: `step(..done())`.
    pub fn done(&self) -> usize { self.done }
    pub fn units(&self) -> usize { self.units }
    /// What `units` should be: the text the steps hold.
    pub fn counted_units(&self) -> usize { self.steps.iter().map(Step::units).sum() }
}

/// The part of `new` that differs from `old`, as (common prefix, end of the
/// change in `old`, end in `new`). The prefix is at most `cap` long: the
/// caller knows the change starts at or after that point, which keeps the
/// result where the caret was when the same character repeats (typing `l`
/// in `hel|lo`), so that runs of typing join up. `back`: the change ends at
/// `cap` instead (Backspace), so the suffix is matched up to there first and
/// Backspace in `xa|ay` takes the first `a`, not the second.
pub fn diff(old: &[u16], new: &[u16], cap: usize, back: bool) -> (usize, usize, usize) {
    let max = old.len().min(new.len());
    let (mut p, mut q) = (0, 0);
    let q_cap = if back { old.len().saturating_sub(cap) } else { 0 };
    while q < max && q < q_cap && old[old.len() - 1 - q] == new[new.len() - 1 - q] { q += 1; }
    while p < max - q && p < cap && old[p] == new[p] { p += 1; }
    while q < max - p && old[old.len() - 1 - q] == new[new.len() - 1 - q] { q += 1; }
    (p, old.len() - q, new.len() - q)
}

/// What a message changed. Before it, the text was `len0` code units long
/// and `old` held `[from, from + old.len())` of it: the window `[wa, wb)`
/// where the change can be (the selection plus `SLACK`) with up to `GUARD`
/// units either side. `new` is the whole text after. `caret` is where the
/// selection started; the change is taken to start no later than that, or
/// with `back` to end there (see `diff`).
///
/// Ok(None): nothing changed. Err: the change went outside the window, or
/// memory ran out copying it; the history can no longer be trusted.
pub fn observe(old: &[u16], from: usize, wa: usize, wb: usize, len0: usize, new: &[u16], caret: usize, back: bool) -> Result<Option<Edit>, ()> {
    let to = from + old.len();
    if !(from <= wa && wa <= wb && wb <= to && to <= len0) { return Err(()); }
    let d = new.len() as isize - len0 as isize;
    // The window and the guard after it, moved by the change in length.
    let (nb, nto) = (wb as isize + d, to as isize + d);
    if nb < wa as isize { return Err(()); }
    let (nb, nto) = (nb as usize, nto as usize);
    // The guards must be unchanged; the text before `from` and after `to` is taken to be.
    if new.get(from..wa) != Some(&old[..wa - from]) || new.get(nb..nto) != Some(&old[wb - from..]) { return Err(()); }
    let (o, n) = (&old[wa - from..wb - from], &new[wa..nb]);
    let (p, oe, ne) = diff(o, n, caret.saturating_sub(wa), back);
    if p == oe && p == ne { return Ok(None); }
    let copy = |s: &[u16]| -> Result<Vec<u16>, ()> {
        let mut v = Vec::new();
        v.try_reserve_exact(s.len()).map_err(|_| ())?;
        v.extend_from_slice(s);
        Ok(v)
    };
    Ok(Some(Edit { pos: wa + p, removed: copy(&o[p..oe])?, inserted: copy(&n[p..ne])? }))
}
