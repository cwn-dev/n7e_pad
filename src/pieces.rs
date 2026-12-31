//! The text of a document shown a section at a time (v2, issue 4), with the
//! edits made to it, and no window state. It is a list of pieces, each a run
//! of the base (the file, or a text held in memory) or of text added since,
//! so only what was added takes memory. It reads as the bytes Save would
//! write, so `sections.rs` works on it as it does on a file.
//!
//! Places are byte offsets in the document as Save would write it now. Text
//! goes in and out in *elements*: the file's bytes, one to a `u16`, or in
//! UTF-16 its code units. From `LOST` on, an element of an 8-bit encoding is a
//! character that has no byte there: it stays what was typed on the screen,
//! in Find and for undo, and is `?` in the bytes. So the undo history can
//! hold elements, and gives back bytes that aren't text (a NUL, say) too.

use crate::sections::{breaks, unit, units, width, Index, Read};
use crate::text::{self, Encoding};
use std::sync::atomic::{AtomicU32, Ordering};

/// Element `LOST + i` stands for `Pieces::lost[i]`.
const LOST: u16 = 0x100;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Piece {
    /// Where it starts in the document (`push` and `replace` see to it).
    start: u64,
    /// A run of the base, else of `added`.
    base: bool,
    /// Where it starts there and its length, in bytes.
    at: u64,
    len: u64,
    /// For a run of the base: how many more line breaks come before a place
    /// inside it than come before that place in the base by itself.
    shift: i64,
}

impl Piece {
    fn end(&self) -> u64 { self.start + self.len }

    /// What of it is between two places in the document.
    fn cut(self, from: u64, to: u64) -> Piece {
        let start = self.start.max(from);
        Piece { start, at: self.at + (start - self.start), len: self.end().min(to).saturating_sub(start), ..self }
    }
}

pub struct Pieces {
    enc: Encoding,
    base_len: u64,
    len: u64,
    list: Vec<Piece>,
    added: Vec<u16>,
    /// Characters the encoding can't hold, in the order first added.
    lost: Vec<u16>,
    /// How many more line breaks there are than in the base.
    more: i64,
    /// Which base it is: `State`s of another don't fit.
    id: u32,
    /// Another number after each change, and in each document, for `Draft::is_of`.
    now: u32,
}

fn new_number() -> u32 {
    static LAST: AtomicU32 = AtomicU32::new(0);
    LAST.fetch_add(1, Ordering::Relaxed)
}

/// Add `p` to the end of `list`, joined to the last piece if it carries straight on.
fn push(list: &mut Vec<Piece>, p: Piece) {
    if p.len == 0 { return; }
    match list.last_mut() {
        Some(q) if q.base == p.base && q.shift == p.shift && q.at + q.len == p.at => q.len += p.len,
        _ => list.push(Piece { start: list.last().map_or(0, Piece::end), ..p }),
    }
}

/// The document as it was before a change too big to keep its text, or after
/// it once that is undone: the pieces it was made of.
#[derive(Debug)]
pub struct State { list: Vec<Piece>, added: Vec<u16>, len: u64, more: i64, id: u32 }

/// The memory a `State` may take, in code units (256 MB): then Replace All
/// and `carry` give up. It is some three million matches.
const MOST: usize = if cfg!(test) { 64 << 10 } else { 128 << 20 };

impl State {
    pub fn len(&self) -> u64 { self.len }
    /// The memory it takes, in code units.
    pub fn units(&self) -> usize { self.list.len() * (core::mem::size_of::<Piece>() / 2) + self.added.len() }
}

/// The elements of `b`, which starts and ends between two.
pub fn elements(b: &[u8], enc: Encoding) -> impl Iterator<Item = u16> + '_ {
    let w = width(enc);
    (0..b.len() / w).map(move |i| unit(b, i * w, enc).unwrap_or(0))
}

/// An empty vector with room for `n`, if there is the memory.
fn room<T>(n: usize) -> Option<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).ok()?;
    Some(v)
}

/// Room for `n` more, and a quarter: `Vec` itself would double, and for a
/// moment have three times what a long list takes.
fn grow<T>(v: &mut Vec<T>, n: usize) -> Option<()> {
    if v.capacity() - v.len() < n { v.try_reserve_exact(n.max(v.len() / 4).max(16)).ok()?; }
    Some(())
}

fn copy<T: Copy>(t: &[T]) -> Option<Vec<T>> {
    let mut v = room(t.len())?;
    v.extend_from_slice(t);
    Some(v)
}

/// The line breaks in some elements: LFs, and CRs with no LF after them.
fn breaks_in(e: impl Iterator<Item = u16>) -> i64 {
    let (mut n, mut was_cr) = (0, false);
    for c in e {
        n += (c == 13 || c == 10 && !was_cr) as i64;
        was_cr = c == 13;
    }
    n
}

impl Pieces {
    /// The base as it is, `len` bytes long.
    pub fn new(enc: Encoding, len: u64) -> Pieces {
        let mut list = Vec::new();
        push(&mut list, Piece { start: 0, base: true, at: 0, len, shift: 0 });
        Pieces { enc, base_len: len, len, list, added: Vec::new(), lost: Vec::new(), more: 0, id: 0, now: new_number() }
    }

    /// The document as it is now is the base, `len` bytes in `enc`. The
    /// undo history can still hold characters the encoding can't.
    pub fn rebase(&mut self, enc: Encoding, len: u64) {
        let lost = if enc == self.enc { core::mem::take(&mut self.lost) } else { Vec::new() };
        *self = Pieces { lost, id: self.id + 1, ..Pieces::new(enc, len) };
    }

    pub fn len(&self) -> u64 { self.len }
    /// Another number after each `rebase`.
    pub fn id(&self) -> u32 { self.id }
    pub fn base_len(&self) -> u64 { self.base_len }
    /// Nothing differs from the base.
    pub fn whole(&self) -> bool { self.len == self.base_len && self.list.iter().all(|p| p.base) && self.list.len() <= 1 }

    /// Where the document first differs from the base, and where it last
    /// does: its end, if its length has changed.
    pub fn changed(&self) -> (u64, u64) {
        let (mut first, mut last) = (0, self.len);
        for p in &self.list {
            if !p.base || p.at != first { break; }
            first += p.len;
        }
        if self.len == self.base_len {
            for p in self.list.iter().rev() {
                if !p.base || p.at + p.len != last { break; }
                last = p.at;
            }
        }
        (first, last)
    }

    /// Some text would be lost by saving it in its encoding.
    pub fn loses(&self) -> bool { self.list.iter().any(|&p| !p.base && self.elements_of(p).iter().any(|&e| self.is_lost(e))) }

    /// Some added text isn't ASCII, so it depends on the encoding.
    pub fn depends(&self) -> bool { self.list.iter().any(|&p| !p.base && self.elements_of(p).iter().any(|&e| e >= 0x80)) }

    fn is_lost(&self, e: u16) -> bool { width(self.enc) == 1 && e >= LOST }

    /// The pieces between two places, cut to them.
    fn between(&self, from: u64, to: u64) -> impl Iterator<Item = Piece> + '_ {
        let i = self.list.partition_point(|p| p.end() <= from);
        self.list[i..].iter().take_while(move |p| p.start < to).map(move |p| p.cut(from, to)).filter(|p| p.len > 0)
    }

    /// An added piece's elements.
    fn elements_of(&self, p: Piece) -> &[u16] {
        let w = width(self.enc) as u64;
        &self.added[(p.at / w) as usize..((p.at + p.len) / w) as usize]
    }

    /// Add `e`'s bytes to `v`.
    pub fn bytes(&self, e: &[u16], v: &mut Vec<u8>) {
        match self.enc {
            Encoding::Utf16Le => v.extend(e.iter().flat_map(|c| c.to_le_bytes())),
            Encoding::Utf16Be => v.extend(e.iter().flat_map(|c| c.to_be_bytes())),
            _ => v.extend(e.iter().map(|&c| if c >= LOST { b'?' } else { c as u8 })),
        }
    }

    /// `Read` for the document, whose base `base` reads.
    pub fn read(&self, base: Read, at: u64, n: usize) -> Option<Vec<u8>> {
        if width(self.enc) == 2 && (at | n as u64) & 1 == 1 {
            // Half elements at the ends.
            let mut b = self.read(base, at & !1, (n + (at & 1) as usize + 1) & !1)?;
            b.truncate((at & 1) as usize + n);
            b.drain(..(at & 1) as usize);
            return Some(b);
        }
        if self.whole() { return base(at, n); }
        let mut v = room(n)?;
        for p in self.between(at, at.saturating_add(n as u64)) {
            if !p.base { self.bytes(self.elements_of(p), &mut v); continue; }
            let b = base(p.at, p.len as usize)?;
            v.extend_from_slice(&b);
            // The file has become shorter.
            if (b.len() as u64) < p.len { break; }
        }
        Some(v)
    }

    /// The elements of `n` bytes from `at`; None if they can't all be read.
    pub fn elements(&self, base: Read, at: u64, n: u64) -> Option<Vec<u16>> {
        let mut v = room(n as usize / width(self.enc))?;
        for p in self.between(at, at + n) {
            if !p.base { v.extend_from_slice(self.elements_of(p)); continue; }
            let b = base(p.at, p.len as usize).filter(|b| b.len() as u64 == p.len)?;
            v.extend(elements(&b, self.enc));
        }
        Some(v)
    }

    /// The text of `b`, which was read from `at`.
    pub fn text(&self, at: u64, b: &[u8]) -> Vec<u16> {
        let mut t = text::decode_part(b, self.enc);
        if self.lost.is_empty() { return t; }
        let (mut i, mut u) = (0, 0);
        for p in self.between(at, at + b.len() as u64).filter(|p| !p.base) {
            for (k, &e) in self.elements_of(p).iter().enumerate().filter(|x| *x.1 >= LOST) {
                let j = (p.start - at) as usize + k;
                u += units(&b[i..j], self.enc);
                i = j;
                if let Some(c) = t.get_mut(u) { *c = self.lost[(e - LOST) as usize]; }
            }
        }
        t
    }

    /// The text that elements `e` stand for.
    pub fn decode(&self, e: &[u16]) -> Vec<u16> {
        let mut b = Vec::new();
        self.bytes(e, &mut b);
        let mut t = text::decode_part(&b, self.enc);
        for (i, &c) in e.iter().enumerate().filter(|x| self.is_lost(*x.1)) {
            if let Some(x) = t.get_mut(units(&b[..i], self.enc)) { *x = self.lost[(c - LOST) as usize]; }
        }
        t
    }

    /// Text `t` as elements; None if there isn't the memory for them.
    pub fn encode(&mut self, t: &[u16]) -> Option<Vec<u16>> {
        if width(self.enc) == 2 {
            let mut v = room(t.len())?;
            v.extend_from_slice(t);
            return Some(v);
        }
        // Without the byte order mark, which only starts a file.
        let enc = if self.enc == Encoding::Ansi { Encoding::Ansi } else { Encoding::Utf8 };
        let (b, lost) = text::encode(t, enc)?;
        let mut v = room(b.len().max(t.len()))?;
        if !lost {
            v.extend(b.iter().map(|&c| c as u16));
            return Some(v);
        }
        let mut i = 0;
        while i < t.len() {
            let n = if char::decode_utf16(t[i..].iter().copied().take(2)).next().is_some_and(|c| c.is_ok_and(|c| c.len_utf16() == 2)) { 2 } else { 1 };
            let (b, lost) = text::encode(&t[i..i + n], enc)?;
            if lost {
                for &c in &t[i..i + n] {
                    let k = self.lost.iter().position(|&x| x == c).unwrap_or(self.lost.len());
                    if k == self.lost.len() { self.lost.push(c); }
                    // There are fewer such characters than elements to stand for them.
                    v.push(LOST + k as u16);
                }
            } else { v.extend(b.iter().map(|&c| c as u16)); }
            i += n;
        }
        Some(v)
    }

    /// Put `new` in place of the `cut` bytes at `at`. None, with nothing
    /// changed, if the text there can't be read or there isn't the memory.
    /// `i` counts the base's lines: a long cut isn't read where it has got.
    pub fn replace(&mut self, base: Read, i: &Index, at: u64, cut: u64, new: &[u16]) -> Option<()> {
        let more = self.more_breaks(base, i, at, cut, new)?;
        let (w, end) = (width(self.enc) as u64, at + cut);
        grow(&mut self.added, new.len())?;
        grow(&mut self.list, 2)?;
        // The pieces it cuts into, and those that end or start at its ends, which may join on.
        let (i, j) = (self.list.partition_point(|p| p.end() < at), self.list.partition_point(|p| p.start <= end));
        let (left, right) = if i < j { (self.list[i].cut(0, at), self.list[j - 1].cut(end, self.len)) } else { Default::default() };
        // Added text at the end of `added` that nothing uses any more goes, so
        // that typing on after a Backspace carries straight on from it.
        let used = |p: &Piece| if p.base { 0 } else { ((p.at + p.len) / w) as usize };
        let last = self.added.len();
        let freed = used(&left) < last && used(&right) < last && self.list[i..j].iter().any(|p| used(p) == last);
        let keep = if freed { self.list[..i].iter().chain(&self.list[j..]).chain([&left, &right]).map(used).max().unwrap_or(0) } else { last };
        self.added.truncate(keep);
        self.added.extend_from_slice(new);

        let mid = Piece { start: at, base: false, at: keep as u64 * w, len: new.len() as u64 * w, shift: 0 };
        for p in &mut self.list[j..] {
            p.start = p.start - cut + mid.len;
            if p.base { p.shift += more; }
        }
        self.join(i, j, [left, mid, Piece { shift: if right.base { right.shift + more } else { 0 }, ..right }]);
        self.len = self.len - cut + mid.len;
        self.more += more;
        self.now = new_number();
        self.heal(base, at);
        self.compact();
        Some(())
    }

    /// Have `new` in place of the pieces `i..j`, each joined to the one before it if it carries straight on.
    fn join(&mut self, i: usize, j: usize, new: [Piece; 3]) {
        let start = i.checked_sub(1).map_or(0, |k| self.list[k].end());
        let mut list = Vec::with_capacity(3);
        for p in new {
            push(&mut list, p);
            if let [first] = &mut list[..] { first.start = start; }
        }
        self.list.splice(i..j, list);
    }

    /// How many more line breaks there are with `new` in place of the `cut` bytes at `at`.
    fn more_breaks(&self, base: Read, i: &Index, at: u64, cut: u64, new: &[u16]) -> Option<i64> {
        // It takes in the elements on either side: a CR and an LF may come apart or together.
        let (w, end) = (width(self.enc) as u64, at + cut);
        let (a, z) = (at - w.min(at), (end + w).min(self.len));
        let (before, after) = (self.elements(base, a, at - a)?, self.elements(base, end, z - end)?);
        let is = breaks_in(before.into_iter().chain(new.iter().copied()).chain(after));
        Some(is - self.breaks(base, i, a, z)? as i64)
    }

    /// The line breaks in the bytes `from..to`.
    fn breaks(&self, base: Read, i: &Index, from: u64, to: u64) -> Option<u64> {
        let w = width(self.enc) as u64;
        let read = |from: u64, to: u64| self.read(base, from, (to - from) as usize).filter(|b| b.len() as u64 == to - from);
        if to - from <= 2 * i.step as u64 { return Some(breaks(&read(from, to)?, self.enc)); }
        // Just inside, where it isn't between a CR and its LF, `i` can tell.
        let is_cr = |at: u64| Some(unit(&read(at, at + w)?, 0, self.enc) == Some(13));
        let a = if is_cr(from)? { from } else { from + w };
        let z = to - if is_cr(to - 2 * w)? { 2 * w } else { w };
        let mut n = breaks(&read(from, a)?, self.enc) + breaks(&read(z, to)?, self.enc);
        if let Some((a, z)) = self.line_of(base, i, 0, a).zip(self.line_of(base, i, 0, z)) { return Some(n + z - a); }
        // shortcut: the window waits while this reads it all, if the lines are still being counted; refuse it instead if that is ever noticed.
        let (mut at, mut was_cr) = (a, false);
        while at < z {
            let b = read(at, (at + i.step as u64).min(z))?;
            n += breaks(&b, self.enc);
            n -= (was_cr && unit(&b, 0, self.enc) == Some(10)) as u64;
            was_cr = unit(&b, b.len() - w as usize, self.enc) == Some(13);
            at += b.len() as u64;
        }
        Some(n)
    }

    /// If the added text around `at` is what the base has between the runs of
    /// it on either side (an edit undone, say), take it from the base again:
    /// then `changed` no longer counts it.
    fn heal(&mut self, base: Read, at: u64) {
        // The pieces i..j: the run of added ones there, between two of the base.
        let k = self.list.partition_point(|p| p.end() < at || p.base && p.end() == at);
        let i = self.list[..k].iter().rposition(|p| p.base).map_or(0, |i| i + 1);
        let j = k + self.list[k..].iter().take_while(|p| !p.base).count();
        if i >= j { return; }
        let n = self.list[j - 1].end() - self.list[i].start;
        let (from, shift) = i.checked_sub(1).map_or((0, 0), |k| (self.list[k].at + self.list[k].len, self.list[k].shift));
        let to = self.list.get(j).map_or(self.base_len, |p| p.at);
        // Not at every key inside a very long run.
        if to < from || to - from != n || n > 32 << 20 { return; }
        let same = base(from, n as usize).filter(|b| b.len() as u64 == n)
            .is_some_and(|b| self.list[i..j].iter().flat_map(|&p| self.elements_of(p)).copied().eq(elements(&b, self.enc)));
        if !same { return; }
        // With the runs on either side, which it may join.
        let (a, z) = (i.saturating_sub(1), (j + 1).min(self.list.len()));
        let (left, right) = (if a < i { self.list[a] } else { Piece::default() }, if j < z { self.list[j] } else { Piece::default() });
        self.join(a, z, [left, Piece { start: 0, base: true, at: from, len: n, shift }, right]);
    }

    /// Drop added text that nothing uses, once that is most of it.
    fn compact(&mut self) {
        if self.added.len() < 1 << 20 { return; }
        let w = width(self.enc) as u64;
        let used: u64 = self.list.iter().filter(|p| !p.base).map(|p| p.len).sum::<u64>() / w;
        if used * 2 > self.added.len() as u64 { return; }
        let Some(mut added) = room(used as usize) else { return };
        for i in 0..self.list.len() {
            if self.list[i].base { continue; }
            let at = added.len() as u64 * w;
            added.extend_from_slice(self.elements_of(self.list[i]));
            self.list[i].at = at;
        }
        self.added = added;
    }

    // ------------------------------------------------------------ states

    /// The document as it is now; None if there isn't the memory.
    pub fn state(&self) -> Option<State> {
        Some(State { list: copy(&self.list)?, added: copy(&self.added)?, len: self.len, more: self.more, id: self.id })
    }

    /// Make the document what `s` holds, and `s` what it was. False, with
    /// nothing changed, if that is of another base.
    pub fn swap(&mut self, s: &mut State) -> bool {
        if s.id != self.id { return false; }
        core::mem::swap(&mut self.list, &mut s.list);
        core::mem::swap(&mut self.added, &mut s.added);
        core::mem::swap(&mut self.len, &mut s.len);
        core::mem::swap(&mut self.more, &mut s.more);
        self.now = new_number();
        true
    }

    /// What `s` will be once the document as it is now is the base (`rebase`):
    /// what it has of the old base that is in the new one too is taken from
    /// there, and the rest, read before it goes, is added text. None if that
    /// is more than `most` elements, or can't be read.
    pub fn carry(&self, base: Read, s: &State, most: usize) -> Option<State> {
        let w = width(self.enc);
        let mut to = State { list: Vec::new(), added: copy(&s.added)?, len: s.len, more: s.more - self.more, id: self.id + 1 };
        // Both have the base's runs in its order. What is read is read ahead: there may be millions of short ones.
        let mut runs = self.list.iter().filter(|p| p.base).peekable();
        let (mut b, mut b_at) = (Vec::new(), 0);
        for &p in &s.list {
            if to.units() > MOST { return None; }
            grow(&mut to.list, 1)?;
            if !p.base { push(&mut to.list, p); continue; }
            let (mut at, end) = (p.at, p.at + p.len);
            while at < end {
                while runs.next_if(|r| r.at + r.len <= at).is_some() {}
                grow(&mut to.list, 1)?;
                match runs.peek() {
                    Some(r) if r.at <= at => {
                        let len = end.min(r.at + r.len) - at;
                        push(&mut to.list, Piece { start: 0, base: true, at: r.start + (at - r.at), len, shift: p.shift - r.shift });
                        at += len;
                    }
                    next => {
                        let len = next.map_or(end, |r| end.min(r.at)) - at;
                        let n = len as usize;
                        if n / w + to.added.len() - s.added.len() > most { return None; }
                        if at < b_at || at + len > b_at + b.len() as u64 { (b, b_at) = (base(at, n.max(64 * 1024))?, at); }
                        let text = b.get((at - b_at) as usize..)?.get(..n)?;
                        grow(&mut to.added, n / w)?;
                        push(&mut to.list, Piece { start: 0, base: false, at: (to.added.len() * w) as u64, len, shift: 0 });
                        to.added.extend(elements(text, self.enc));
                        at += len;
                    }
                }
            }
        }
        Some(to)
    }

    /// The base turned out to be in `enc`: put the added text in that too.
    pub fn recode(&mut self, enc: Encoding) -> Option<()> {
        let mut to = Pieces { enc, base_len: self.base_len, len: 0, list: Vec::new(), added: Vec::new(), lost: Vec::new(), more: self.more, id: self.id + 1, now: new_number() };
        for &p in &self.list {
            let mut p = p;
            if !p.base {
                let e = to.encode(&self.decode(self.elements_of(p)))?;
                (p.at, p.len) = ((to.added.len() * width(enc)) as u64, (e.len() * width(enc)) as u64);
                to.added.extend_from_slice(&e);
            }
            to.len += p.len;
            push(&mut to.list, p);
        }
        *self = to;
        Some(())
    }

    // ------------------------------------------------------------ lines
    //
    // `Index` counts the base's line breaks. A mark of it that is inside a
    // piece, so with the same text on both sides, holds for the document
    // too, moved by the piece's `shift`; from there the text is read.

    /// The last place, of those with a known number of line breaks before it,
    /// for which `ok(place, breaks)` holds; it must hold up to some place and not after it.
    fn known(&self, i: &Index, body: u64, ok: impl Fn(u64, u64) -> bool) -> (u64, u64) {
        let (mut best, step) = ((body, 0), i.step as u64);
        for p in self.list.iter().filter(|p| p.base) {
            let (first, end) = (p.at / step + 1, ((p.at + p.len - 1) / step + 1).min(i.marks.len() as u64));
            let mark = |k: u64| (p.start + (k * step - p.at), (i.marks[k as usize] as i64 + p.shift).max(0) as u64);
            // The marks first..end: how many of them are ok.
            let (mut lo, mut hi) = (first, end.max(first));
            while lo < hi {
                let k = (lo + hi) / 2;
                let (at, n) = mark(k);
                if ok(at, n) { lo = k + 1 } else { hi = k }
            }
            if lo > first { best = mark(lo - 1); }
        }
        best
    }

    /// How far into the document `Index` has got.
    fn counted_to(&self, i: &Index) -> u64 {
        if i.total.is_some() { return self.len; }
        let got = i.marks.len() as u64 * i.step as u64;
        self.list.iter().find(|p| p.base && p.at + p.len > got).map_or(self.len, |p| p.start + got.saturating_sub(p.at))
    }

    /// The lines counted so far.
    pub fn lines(&self, i: &Index) -> u64 { (i.breaks() as i64 + self.more).max(0) as u64 + 1 }

    /// How many line breaks come before `at`; between a CR and its LF, that
    /// one isn't yet. None if `Index` hasn't got there.
    pub fn line_of(&self, base: Read, i: &Index, body: u64, at: u64) -> Option<u64> {
        if at == self.len { return i.total.map(|_| self.lines(i) - 1); }
        if at >= self.counted_to(i) { return None; }
        let (from, n) = self.known(i, body, |p, _| p <= at);
        let (len, w) = ((at - from) as usize, width(self.enc));
        let b = self.read(base, from, len + w)?;
        let cut = len >= w && unit(&b, len - w, self.enc) == Some(13) && unit(&b, len, self.enc) == Some(10);
        Some(n + breaks(b.get(..len)?, self.enc) - cut as u64)
    }

    /// Where line `n` (from 0) starts; None if there is none that far as yet.
    pub fn line_start(&self, base: Read, i: &Index, body: u64, n: u64) -> Option<u64> {
        if n == 0 { return Some(body); }
        let (mut at, before) = self.known(i, body, |_, b| b < n);
        let (mut left, w, end) = (n - before, width(self.enc), self.counted_to(i));
        while at < end {
            let b = self.read(base, at, i.step + w)?;
            let mut k = 0;
            while let Some(c) = unit(&b, k, self.enc).filter(|_| k < i.step) {
                k += w;
                if c == 10 || c == 13 && unit(&b, k, self.enc) != Some(10) { left -= 1; }
                if left == 0 { return Some(at + k as u64); }
            }
            if k == 0 { return None; }
            at += k as u64;
        }
        None
    }
}

/// A gap between two replacements up to this many elements long is copied as
/// text, which takes less memory than another two pieces.
const SHORT: usize = 32;

/// The document with any number of replacements, made beside it from start to
/// end: it stays as it is until `Pieces::swap` has what `finish` gives.
pub struct Draft {
    s: State,
    /// How far into the document, and its list, this has got.
    at: u64,
    k: usize,
    /// The last element so far, if a replacement ended there.
    prev: Option<u16>,
    /// Where in `added` the last replacement's text is: the next is often the same.
    last: core::ops::Range<usize>,
    /// How many more line breaks there are so far than in the document.
    more: i64,
    /// `Pieces::now` when it began.
    of: u32,
}

impl Draft {
    pub fn new(p: &Pieces) -> Option<Draft> {
        Some(Draft { of: p.now, s: State { list: Vec::new(), added: copy(&p.added)?, len: 0, more: 0, id: p.id }, at: 0, k: 0, prev: None, last: 0..0, more: 0 })
    }

    /// The document is still as it was.
    pub fn is_of(&self, p: &Pieces) -> bool { self.of == p.now }

    /// Take the document over as it is up to `to`: as text, if `short` has its bytes.
    fn keep(&mut self, p: &Pieces, to: u64, short: Option<&[u8]>) -> Option<()> {
        let (from, w) = (self.at, width(p.enc));
        while self.at < to {
            let whole = p.list[self.k];
            let part = whole.cut(self.at, to);
            match short {
                None => {
                    grow(&mut self.s.list, 1)?;
                    push(&mut self.s.list, Piece { shift: if part.base { part.shift + self.more } else { 0 }, ..part });
                }
                Some(b) if part.base => {
                    grow(&mut self.s.added, b.len() / w)?;
                    self.s.added.extend(elements(&b[(self.at - from) as usize..][..part.len as usize], p.enc));
                }
                Some(_) => {
                    let e = p.elements_of(part);
                    grow(&mut self.s.added, e.len())?;
                    self.s.added.extend_from_slice(e);
                }
            }
            self.at = part.end();
            if self.at == whole.end() { self.k += 1; }
        }
        if short.is_some() { self.text(to - from, w)?; }
        Some(())
    }

    /// The last `len` bytes of `added` come next in the document.
    fn text(&mut self, len: u64, w: usize) -> Option<()> {
        grow(&mut self.s.list, 1)?;
        push(&mut self.s.list, Piece { start: 0, base: false, at: (self.s.added.len() * w) as u64 - len, len, shift: 0 });
        Some(())
    }

    /// Put `new` in place of the document's `cut` bytes at `at`, no earlier
    /// than the last ones. `b` are the document's bytes from `b_at` on, from
    /// the element before `at` to the one after what is cut, if there are
    /// any. None if this takes too much memory.
    pub fn put(&mut self, p: &Pieces, (b_at, b): (u64, &[u8]), at: u64, cut: u64, new: &[u16]) -> Option<()> {
        let w = width(p.enc);
        let i = |at: u64| (at - b_at) as usize;
        let again = !new.is_empty() && self.s.added[self.last.clone()] == *new;
        let near = (at - self.at) as usize / w + if again { new.len() } else { 0 } <= SHORT && self.at >= b_at
            && self.s.list.last().is_some_and(|q| !q.base && q.at + q.len == (self.s.added.len() * w) as u64);
        let before = if at > self.at { i(at).checked_sub(w).and_then(|k| unit(b, k, p.enc)) } else { self.prev };
        if at > self.at { self.keep(p, at, if near { Some(&b[i(self.at)..i(at)]) } else { None })?; }

        let after = unit(b, i(at + cut), p.enc);
        let old = elements(&b[i(at)..i(at + cut)], p.enc);
        self.more += breaks_in(before.into_iter().chain(new.iter().copied()).chain(after)) - breaks_in(before.into_iter().chain(old).chain(after));

        if !near && again {
            grow(&mut self.s.list, 1)?;
            push(&mut self.s.list, Piece { start: 0, base: false, at: (self.last.start * w) as u64, len: (new.len() * w) as u64, shift: 0 });
        } else {
            grow(&mut self.s.added, new.len())?;
            self.s.added.extend_from_slice(new);
            self.last = self.s.added.len() - new.len()..self.s.added.len();
            self.text((new.len() * w) as u64, w)?;
        }
        // Past what is cut.
        self.at = at + cut;
        while p.list.get(self.k).is_some_and(|q| q.end() <= self.at) { self.k += 1; }
        self.prev = new.last().copied().or(before);
        (self.s.units() <= MOST).then_some(())
    }

    pub fn finish(mut self, p: &Pieces) -> Option<State> {
        if !self.is_of(p) { return None; }
        self.keep(p, p.len, None)?;
        self.s.len = self.s.list.last().map_or(0, Piece::end);
        self.s.more = p.more + self.more;
        Some(self.s)
    }
}

#[cfg(test)]
impl Pieces {
    /// The added text kept, and how many pieces.
    pub fn size(&self) -> (usize, usize) { (self.added.len(), self.list.len()) }
}
