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

/// Element `LOST + i` stands for `Pieces::lost[i]`.
const LOST: u16 = 0x100;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Piece {
    /// A run of the base, else of `added`.
    base: bool,
    /// Where it starts there and its length, in bytes.
    at: u64,
    len: u64,
    /// For a run of the base: how many more line breaks come before a place
    /// inside it than come before that place in the base by itself.
    shift: i64,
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
}

/// Add `p` to `list`, joined to the last piece if it carries straight on.
fn push(list: &mut Vec<Piece>, p: Piece) {
    if p.len == 0 { return; }
    match list.last_mut() {
        Some(q) if q.base == p.base && q.shift == p.shift && q.at + q.len == p.at => q.len += p.len,
        _ => list.push(p),
    }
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

impl Pieces {
    /// The base as it is, `len` bytes long.
    pub fn new(enc: Encoding, len: u64) -> Pieces {
        let mut list = Vec::new();
        push(&mut list, Piece { base: true, at: 0, len, shift: 0 });
        Pieces { enc, base_len: len, len, list, added: Vec::new(), lost: Vec::new(), more: 0 }
    }

    /// The document as it is now is the base, `len` bytes in `enc`. The
    /// undo history can still hold characters the encoding can't.
    pub fn rebase(&mut self, enc: Encoding, len: u64) {
        let lost = if enc == self.enc { core::mem::take(&mut self.lost) } else { Vec::new() };
        *self = Pieces { lost, ..Pieces::new(enc, len) };
    }

    pub fn len(&self) -> u64 { self.len }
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

    /// The pieces between two places, cut to them, each with where it starts.
    fn between(&self, from: u64, to: u64) -> impl Iterator<Item = (u64, Piece)> + '_ {
        let mut end = 0;
        self.list.iter().filter_map(move |&p| {
            let start = end;
            end += p.len;
            let (a, b) = (start.max(from), end.min(to));
            (a < b).then(|| (a, Piece { at: p.at + (a - start), len: b - a, ..p }))
        })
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
        for (_, p) in self.between(at, at.saturating_add(n as u64)) {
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
        for (_, p) in self.between(at, at + n) {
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
        for (start, p) in self.between(at, at + b.len() as u64).filter(|x| !x.1.base) {
            for (k, &e) in self.elements_of(p).iter().enumerate().filter(|x| *x.1 >= LOST) {
                let j = (start - at) as usize + k;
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
    pub fn replace(&mut self, base: Read, at: u64, cut: u64, new: &[u16]) -> Option<()> {
        // What it does to the number of line breaks takes in the elements on
        // either side: a CR and an LF may come apart or together.
        let w = width(self.enc) as u64;
        let (a, z) = (at - w.min(at), (at + cut + w).min(self.len));
        let was = self.read(base, a, (z - a) as usize).filter(|b| b.len() as u64 == z - a)?;
        let (before, after) = (&was[..(at - a) as usize], &was[(at + cut - a) as usize..]);
        let mut is = room(before.len() + new.len() * w as usize + after.len())?;
        is.extend_from_slice(before);
        self.bytes(new, &mut is);
        is.extend_from_slice(after);
        let more = breaks(&is, self.enc) as i64 - breaks(&was, self.enc) as i64;

        let mut list = room(self.list.len() + 3)?;
        self.added.try_reserve(new.len()).ok()?;
        for (_, p) in self.between(0, at) { push(&mut list, p); }
        // Added text at the end of `added` that nothing uses any more goes, so
        // that typing on after a Backspace carries straight on from it.
        let used = |p: &Piece| if p.base { 0 } else { (p.at + p.len) / w };
        let end = list.iter().map(used).chain(self.between(at + cut, self.len).map(|x| used(&x.1))).max().unwrap_or(0);
        let mid = Piece { base: false, at: end * w, len: new.len() as u64 * w, shift: 0 };
        push(&mut list, mid);
        for (_, p) in self.between(at + cut, self.len) { push(&mut list, Piece { shift: if p.base { p.shift + more } else { 0 }, ..p }); }
        self.added.truncate(end as usize);
        self.added.extend_from_slice(new);
        self.list = list;
        self.len = self.len - cut + mid.len;
        self.more += more;
        self.heal(base, at);
        self.compact();
        Some(())
    }

    /// If the added text around `at` is what the base has between the runs of
    /// it on either side (an edit undone, say), take it from the base again:
    /// then `changed` no longer counts it.
    fn heal(&mut self, base: Read, at: u64) {
        // The runs of added pieces, one (maybe empty) before each run of the base and one at the end.
        let (mut i, mut start) = (0, 0);
        let (j, n) = loop {
            let j = i + self.list[i..].iter().take_while(|p| !p.base).count();
            let n: u64 = self.list[i..j].iter().map(|p| p.len).sum();
            if start + n >= at || j == self.list.len() { break (j, n); }
            start += n + self.list[j].len;
            i = j + 1;
        };
        let (from, shift) = i.checked_sub(1).map_or((0, 0), |k| (self.list[k].at + self.list[k].len, self.list[k].shift));
        let to = self.list.get(j).map_or(self.base_len, |p| p.at);
        if n == 0 || to < from || to - from != n { return; }
        let same = base(from, n as usize).filter(|b| b.len() as u64 == n)
            .is_some_and(|b| self.list[i..j].iter().flat_map(|&p| self.elements_of(p)).copied().eq(elements(&b, self.enc)));
        if !same { return; }
        let mut list = self.list[..i].to_vec();
        push(&mut list, Piece { base: true, at: from, len: n, shift });
        for &p in &self.list[j..] { push(&mut list, p); }
        self.list = list;
    }

    /// Drop added text that nothing uses, once that is most of it.
    fn compact(&mut self) {
        let used: u64 = self.list.iter().filter(|p| !p.base).map(|p| p.len).sum::<u64>() / width(self.enc) as u64;
        if self.added.len() < 1 << 20 || used * 2 > self.added.len() as u64 { return; }
        let Some(mut added) = room(used as usize) else { return };
        let w = width(self.enc) as u64;
        for i in 0..self.list.len() {
            if self.list[i].base { continue; }
            let at = added.len() as u64 * w;
            added.extend_from_slice(self.elements_of(self.list[i]));
            self.list[i].at = at;
        }
        self.added = added;
    }

    /// The base turned out to be in `enc`: put the added text in that too.
    pub fn recode(&mut self, enc: Encoding) -> Option<()> {
        let mut to = Pieces { enc, base_len: self.base_len, len: 0, list: Vec::new(), added: Vec::new(), lost: Vec::new(), more: self.more };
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
        let (mut best, mut start, step) = ((body, 0), 0, i.step as u64);
        for p in &self.list {
            if p.base {
                let (first, end) = (p.at / step + 1, ((p.at + p.len - 1) / step + 1).min(i.marks.len() as u64));
                let mark = |k: u64| (start + (k * step - p.at), (i.marks[k as usize] as i64 + p.shift).max(0) as u64);
                // The marks first..end: how many of them are ok.
                let (mut lo, mut hi) = (first, end.max(first));
                while lo < hi {
                    let k = (lo + hi) / 2;
                    let (at, n) = mark(k);
                    if ok(at, n) { lo = k + 1 } else { hi = k }
                }
                if lo > first { best = mark(lo - 1); }
            }
            start += p.len;
        }
        best
    }

    /// How far into the document `Index` has got.
    fn counted_to(&self, i: &Index) -> u64 {
        if i.total.is_some() { return self.len; }
        let (got, mut start) = (i.marks.len() as u64 * i.step as u64, 0);
        for p in &self.list {
            if p.base && p.at + p.len > got { return start + got.saturating_sub(p.at); }
            start += p.len;
        }
        start
    }

    /// The lines counted so far.
    pub fn lines(&self, i: &Index) -> u64 { (i.breaks() as i64 + self.more).max(0) as u64 + 1 }

    /// How many line breaks come before `at`, which isn't between a CR and
    /// its LF. None if `Index` hasn't got there.
    pub fn line_of(&self, base: Read, i: &Index, body: u64, at: u64) -> Option<u64> {
        if at == self.len { return i.total.map(|_| self.lines(i) - 1); }
        if at >= self.counted_to(i) { return None; }
        let (from, n) = self.known(i, body, |p, _| p <= at);
        let b = self.read(base, from, (at - from) as usize)?;
        (b.len() as u64 == at - from).then(|| n + breaks(&b, self.enc))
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

#[cfg(test)]
impl Pieces {
    /// The added text kept, and how many pieces.
    pub fn size(&self) -> (usize, usize) { (self.added.len(), self.list.len()) }
}
