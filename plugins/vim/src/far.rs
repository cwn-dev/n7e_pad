//! Vim keys in a large document, of which the host has only a part loaded.
//!
//! The engine gets each key with that part, and says if the key needs more of
//! the document than that (`engine::Need`). `Far` then has the host give it
//! other text (`Doc::reach`) and feeds the key again, until it has all that
//! the command needs, or the host refuses, as it does more text than a
//! file that is loaded whole can have. So a command does in a part just what it does
//! in the whole, or nothing. What may go further than that, but needn't have
//! it all in memory, isn't the engine's: going to a line or a match, `:s`,
//! and Visual mode's selection, whose ends may be any distance apart.
//!
//! No Win32 and no host here, only the `Doc` that `lib.rs` makes of it, so it
//! is tested with a plain buffer, against the engine on the whole of it.

use crate::engine::{self, Ctx, Effect, Find, Mode, Need, Out, Part, Text, Vim};
use n7e_plugin_api::Places;

/// The document, as `HostApi`'s functions of the same names give it: a place is
/// where something is in all of it, an index where in `text`.
pub trait Doc {
    fn text(&self) -> &[u16];
    fn places(&self) -> Places;
    /// False if refused, and the user knows why.
    fn reach(&mut self, from: u64, to: u64) -> bool;
    fn place_at(&self, i: usize) -> u64;
    fn index_at(&self, place: u64) -> usize;
    fn select(&mut self, anchor: u64, caret: u64);
    fn line_at(&self, place: u64) -> Option<usize>;
    fn line_place(&self, line: usize) -> Option<u64>;
    fn searching(&mut self, percent: u32) -> bool;
    /// `find` is given text, where to look from, and whether more comes after it.
    fn replace_all(&mut self, from: u64, to: u64, find: &mut dyn FnMut(&[u16], usize, bool) -> Hit) -> Option<(u64, u64)>;
}

/// What the `find` of `Doc::replace_all` says.
pub enum Hit {
    /// A match, and what to put there.
    At(usize, usize, Vec<u16>),
    /// None starts before that.
    More(usize),
    No,
}

/// A bit more than asked for, as a command looks at what is next to it too.
const MARGIN: u64 = if cfg!(test) { 6 } else { 1024 };
/// How much is searched at a time.
const CHUNK: u64 = if cfg!(test) { 12 } else { 1 << 20 };
/// How far back the start of a line is looked for.
const LINE: u64 = 1 << 20;

const UNCOUNTED: &str = "The file's lines are still being counted: try again in a moment";

/// Visual mode in such a document.
#[derive(Default)]
pub struct Far {
    /// Where `Vim::anchor` and `Vim::cur` are.
    anchor: u64,
    cur: u64,
    /// `Vim::last_visual`.
    last: (u64, u64),
    /// The selection that shows them. If the host has another, that counts:
    /// the mouse, or another plugin, has changed it.
    shown: Option<(u64, u64)>,
    /// Where the last command put the caret, so where `Vim::rep_at` is.
    caret: Option<u64>,
}

fn visual(v: &Vim) -> bool { matches!(v.mode, Mode::Visual | Mode::VisualLine) }

impl Far {
    /// `Vim::feed`, with whatever text the key needs.
    pub fn feed(&mut self, v: &mut Vim, d: &mut impl Doc, k: u16, nl: &[u16], page: usize, clip: &dyn Fn() -> Vec<u16>) -> Out {
        let w = d.places();
        if visual(v) { self.adopt(d, (w.anchor, w.caret)); }
        let at = if visual(v) { self.cur } else { w.caret };
        let mut found = None;
        let mut there = holds(&d.places(), at) || around(d, at);
        while there {
            let w = d.places();
            v.far = visual(v) && !holds(&w, self.anchor);
            if visual(v) { (v.anchor, v.cur) = (d.index_at(self.anchor), d.index_at(self.cur)); }
            v.marked = false;
            v.rep_at = if self.caret == Some(w.caret) { d.index_at(w.caret) } else { usize::MAX };
            v.found = found.map(|f: Option<(u64, bool)>| f.map(|(at, wrapped)| (d.index_at(at), wrapped)));
            let line = |at| d.line_at(match at {
                engine::At::First => w.from,
                engine::At::Caret => w.caret,
                engine::At::Last => w.end,
                engine::At::From => self.last.0,
                engine::At::To => self.last.1,
            });
            let part = Part::new(w.from > w.start, w.to < w.end, &line);
            let out = v.feed(k, &Ctx { t: Text::part(d.text(), &part), caret: d.index_at(w.caret), nl, page, clip });
            let Some(need) = out.need else {
                self.mark(v);
                if !visual(v) { self.shown = None; }
                return out;
            };
            let (from, to) = match need {
                Need::More(before, after) => { there = more(d, before, after); continue }
                Need::Selection => (self.anchor.min(self.cur), self.anchor.max(self.cur)),
                Need::Lines(a, b) => match (d.line_place(a), line_end(d, b)) {
                    (Some(a), Some(b)) => (a, b),
                    _ => { v.msg = UNCOUNTED.into(); break }
                },
                Need::Count => { v.msg = UNCOUNTED.into(); break }
                Need::Find(f) => {
                    let Some(m) = search(v, d, f) else { break };
                    found = Some(m);
                    let at = m.map_or(w.caret, |m| m.0);
                    (at.min(w.caret), at.max(w.caret))
                }
            };
            there = d.reach(from.saturating_sub(MARGIN).max(w.start), to.saturating_add(MARGIN).min(w.end));
        }
        v.cancel();
        Out { effects: Vec::new(), pass: false, need: None }
    }

    /// Carry out one of the effects that are only for this; gives back another.
    pub fn apply(&mut self, v: &mut Vim, d: &mut impl Doc, e: Effect) -> Option<Effect> {
        match e {
            Effect::Show => {
                if !v.far { self.anchor = d.place_at(v.anchor); }
                self.cur = d.place_at(v.cur);
                self.mark(v);
                self.show(v, d);
            }
            Effect::Swap => {
                core::mem::swap(&mut self.anchor, &mut self.cur);
                self.show(v, d);
            }
            Effect::Line(n) => {
                // The last line is found without its number too.
                let end = d.places().end;
                let at = d.line_place(n).or_else(|| if n == usize::MAX { line_start(d, end) } else { None });
                let Some(at) = at else { v.msg = UNCOUNTED.into(); return None };
                let at = match with(d, at, |t, i| v.on_line(t, i)) { Some(i) => d.place_at(i), None => at };
                self.go(v, d, at);
            }
            Effect::Find(f) => if let Some(m) = search(v, d, f) {
                v.say_found(m.map(|m| m.1), f.fwd);
                if let Some((at, _)) = m { self.go(v, d, at); }
            },
            Effect::Substitute { first, last, with, all } => self.substitute(v, d, first, last, with, all),
            e => {
                if let Effect::Select(_, i) = e { self.caret = Some(d.place_at(i)); }
                return Some(e);
            }
        }
        None
    }

    fn mark(&mut self, v: &Vim) { if v.marked { self.last = (self.anchor.min(self.cur), self.anchor.max(self.cur)); } }

    /// The cursor to `at`, with the selection in Visual mode.
    fn go(&mut self, v: &mut Vim, d: &mut impl Doc, at: u64) {
        if visual(v) { self.cur = at; self.show(v, d); } else { d.select(at, at); }
    }

    /// Select what Visual mode has selected.
    fn show(&mut self, v: &mut Vim, d: &mut impl Doc) {
        self.shown = None;
        let (Some(a), Some(c)) = (ends(v, d, self.anchor), ends(v, d, self.cur)) else { return };
        let (anchor, caret) = if self.cur >= self.anchor { (a.0, c.1) } else { (a.1, c.0) };
        d.select(anchor, caret);
        let w = d.places();
        self.shown = Some((w.anchor, w.caret));
    }

    /// If the selection is another than Visual mode last showed, go on from that.
    fn adopt(&mut self, d: &mut impl Doc, sel: (u64, u64)) {
        if self.shown == Some(sel) { return; }
        (self.anchor, self.cur) = if sel.1 > sel.0 { (sel.0, char_before(d, sel.1)) } else if sel.1 < sel.0 { (char_before(d, sel.0), sel.1) } else { sel };
        self.shown = Some(sel);
    }

    /// `:s`, however many lines and matches: the host replaces them.
    fn substitute(&mut self, v: &mut Vim, d: &mut impl Doc, first: usize, last: usize, with: Vec<u16>, all: bool) {
        let (Some(from), Some(to)) = (d.line_place(first), line_end(d, last)) else { v.msg = UNCOUNTED.into(); return };
        // The rest of a line that has had its match; the last match's line hasn't ended yet.
        let (mut skip, mut same, mut lines) = (false, false, 0usize);
        let done = {
            let v = &*v;
            d.replace_all(from, to, &mut |t, from, more| {
                let mut i = from;
                let on = |at: usize| if more { Hit::More(at) } else { Hit::No };
                if skip {
                    let Some(k) = t[i..].iter().position(|&c| engine::is_nl(c)) else { return on(t.len()) };
                    (skip, i) = (false, i + k);
                }
                let hit = v.next_match(t.into(), i, true);
                // The end may cut one.
                let end = hit.unwrap_or(if more { i.max((t.len() + 1).saturating_sub(v.match_len())) } else { t.len() });
                if t[from..end].iter().any(|&c| engine::is_nl(c)) { same = false; }
                if hit.is_none() { return on(end); }
                if !same { lines += 1; }
                (same, skip) = (true, !all);
                Hit::At(end, end + v.match_len(), with.clone())
            })
        };
        let Some((n, at)) = done else { return };
        if n == 0 { return v.say_found(None, true); }
        // To the start of the last line changed.
        let at = line_start(d, at).unwrap_or(at);
        d.select(at, at);
        v.say_replaced(n as usize, lines);
    }
}

/// Whether the text there is has the character at `at`.
fn holds(w: &Places, at: u64) -> bool { at >= w.from && (at < w.to || at == w.end && at == w.to) }

/// Have the text around `at`, with its whole line.
fn around(d: &mut impl Doc, at: u64) -> bool {
    let w = d.places();
    d.reach(at.saturating_sub(MARGIN).max(w.start), at.saturating_add(MARGIN).min(w.end))
}

/// Have twice the text there is, going on before or after it.
/// shortcut: so a command that needs a bit less than the host's limit can be refused, reach the limit itself if anyone meets it.
fn more(d: &mut impl Doc, before: bool, after: bool) -> bool {
    let w = d.places();
    let more = (w.to - w.from).max(MARGIN);
    d.reach(if before { w.from.saturating_sub(more).max(w.start) } else { w.from }, if after { w.to.saturating_add(more).min(w.end) } else { w.to })
}

/// `f` of the text around `at` and where in it that is, with all it needs.
/// None if that is refused.
fn with<R>(d: &mut impl Doc, at: u64, f: impl Fn(Text, usize) -> R) -> Option<R> {
    let mut there = holds(&d.places(), at) || around(d, at);
    while there {
        let w = d.places();
        let part = Part::new(w.from > w.start, w.to < w.end, &|_| None);
        let r = f(Text::part(d.text(), &part), d.index_at(at));
        let Some((before, after)) = part.hit() else { return Some(r) };
        there = more(d, before, after);
    }
    None
}

/// Where what Visual mode selects of the character (or line) at `at` starts and ends.
fn ends(v: &Vim, d: &mut impl Doc, at: u64) -> Option<(u64, u64)> {
    let (s, e) = with(d, at, |t, i| v.ends(t, i, i))?;
    Some((d.place_at(s), d.place_at(e)))
}

/// Where the line that `at` is in starts, if that isn't too far.
fn line_start(d: &mut impl Doc, at: u64) -> Option<u64> {
    let w = d.places();
    if !d.reach(at.saturating_sub(LINE).max(w.start), at) { return None; }
    let i = engine::line_start(d.text().into(), d.index_at(at));
    (i > 0 || d.places().from == w.start).then(|| d.place_at(i))
}

/// The place of the character before `at`.
fn char_before(d: &mut impl Doc, at: u64) -> u64 {
    let w = d.places();
    if (at <= w.from || at > w.to) && at > w.start && !around(d, at) { return at; }
    d.place_at(engine::prev_char(d.text().into(), d.index_at(at)))
}

/// Where line `n` ends, its line break included.
fn line_end(d: &impl Doc, n: usize) -> Option<u64> {
    if n == usize::MAX { return Some(d.places().end); }
    let next = d.line_place(n + 1)?;
    // Past the last line, that is the last one's start.
    Some(if d.line_at(next)? > n { next } else { d.places().end })
}

/// Look for `f`, a match of the search, through all of the document, round its
/// end if need be. Some(None) if there is none, Some(true) with one if it went
/// round. None if the user stopped it, or the text can't be read.
fn search(v: &mut Vim, d: &mut impl Doc, f: Find) -> Option<Option<(u64, bool)>> {
    let (mut at, mut first, mut round) = (d.place_at(f.from), None, false);
    for _ in 0..f.count {
        let Some((next, wrapped)) = next_match(v, d, at, f.fwd)? else { return Some(None) };
        round |= wrapped;
        // As in the engine: a count above the number of matches stops on the first one.
        if first.is_some_and(|x| x == next) { return Some(Some((next, round))); }
        first = first.or(Some(next));
        at = next;
    }
    Some(Some((at, round)))
}

fn next_match(v: &mut Vim, d: &mut impl Doc, from: u64, fwd: bool) -> Option<Option<(u64, bool)>> {
    let Places { start, end, .. } = d.places();
    // A match that starts this near an end of the text may not be all there, nor the character next to it.
    let near = v.match_len() + 1;
    let chunk = CHUNK.max(near as u64 * 16);
    // Matches after `at` count (before it, backwards); going round, one at the very start too.
    let (mut at, mut top, mut round, mut here, mut done, mut said) = (from, false, false, true, 0, 0);
    loop {
        let w = d.places();
        let (i, n) = (d.index_at(at), d.text().len());
        // The text there is already will do, once.
        let enough = here && at >= w.from && at <= w.to && if fwd { n - i > near || w.to == end } else { (i > 0 || w.from == start) && (n - i > near || w.to == end) };
        if !enough {
            let (a, b) = if fwd { (at, at.saturating_add(chunk)) } else { (at.saturating_sub(chunk), at.saturating_add(near as u64 * 4)) };
            if !d.reach(a.max(start), b.min(end)) { return None; }
        }
        here = false;
        let w = d.places();
        let (i, n) = (d.index_at(at), d.text().len());
        let i = if fwd && !top { i + 1 } else { i };
        let part = Part::new(w.from > start, w.to < end, &|_| None);
        if let Some(m) = v.next_match(Text::part(d.text(), &part), i, fwd) { return Some(Some((d.place_at(m), round))); }
        let last = if fwd { w.to == end } else { w.from == start };
        if round && (last || if fwd { d.index_at(from) + near < n && w.to > from } else { w.from < from }) { return Some(None); }
        if last {
            (at, top, round) = (if fwd { start } else { end }, true, true);
        } else {
            (at, top) = (d.place_at(if fwd { n - near.min(n) } else { near.min(i) }), false);
        }
        done += w.to - w.from;
        let percent = (done * 100 / (end - start).max(1)).min(99) as u32;
        if percent != said {
            said = percent;
            if !d.searching(percent) { v.msg = "Stopped".into(); return None; }
        }
    }
}

#[cfg(test)]
mod tests;
