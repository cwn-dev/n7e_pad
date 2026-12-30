//! Large files (v2, issue 4), the part with no window state: which bytes of
//! the file go in the edit control (a section), what a place in its text is
//! in the file and back, how many lines the file has (`Index`) and searching
//! it a piece at a time (`Hunt`). `large.rs` puts it to work. With edits, the
//! file is what `Pieces` reads as.
//!
//! Places in the file are byte offsets. A section, and a piece of a search,
//! starts and ends between two characters, never between a CR and its LF,
//! and at the start of a line where there is one near enough.

use crate::text::{self, Encoding};
use core::str::from_utf8;
use std::sync::Mutex;

/// Reads `n` bytes from a place in the file, fewer only at its end; None if
/// it can't be read.
pub type Read<'a> = &'a dyn Fn(u64, usize) -> Option<Vec<u8>>;

/// The text of some bytes read from a place in the file.
pub type Decode<'a> = &'a dyn Fn(u64, &[u8]) -> Vec<u16>;

const LF: u16 = 10;
const CR: u16 = 13;

/// The file as a search or a section sees it: its text runs from byte `body`
/// (past the byte order mark) to `len`.
#[derive(Clone, Copy)]
pub struct Shape { pub enc: Encoding, pub body: u64, pub len: u64 }

/// Bytes to a code unit.
pub fn width(enc: Encoding) -> usize { if matches!(enc, Encoding::Utf16Le | Encoding::Utf16Be) { 2 } else { 1 } }

/// The code unit at byte `i` of `b`.
pub fn unit(b: &[u8], i: usize, enc: Encoding) -> Option<u16> {
    match enc {
        Encoding::Utf16Le => Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])),
        Encoding::Utf16Be => Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?])),
        _ => b.get(i).map(|&c| c as u16),
    }
}

/// Whether a line starts at byte `i` of `b` (not 0), after an LF, or a CR
/// with no LF after it. Not known to, if the CR ends `b`.
fn starts_line(b: &[u8], i: usize, enc: Encoding) -> bool {
    match unit(b, i - width(enc), enc) {
        Some(LF) => true,
        Some(CR) => unit(b, i, enc).is_some_and(|c| c != LF),
        _ => false,
    }
}

/// The last line start of `b` in `from..=to` (`from` not 0).
fn last_line_start(b: &[u8], from: usize, to: usize, enc: Encoding) -> Option<usize> {
    let w = width(enc);
    (from.div_ceil(w)..=to / w).rev().map(|k| k * w).find(|&i| starts_line(b, i, enc))
}

/// `i`, or the byte before it if that is the first half of a double-byte ANSI
/// character (Japanese, Chinese or Korean Windows) that `i` is the other half
/// of; `b` starts with a whole one. Many bytes can be either half. But one that
/// can't be a first half ends a character, and those between it and `i` go in pairs.
fn pair_start(b: &[u8], i: usize) -> usize { if is_half(b.get(i)) { i - (firsts(&b[..i]) & 1) } else { i } }

/// Whether `c` is the second half of a character if a first half is before it: Windows takes any byte but a NUL for one.
fn is_half(c: Option<&u8>) -> bool { c.is_some_and(|&c| c != 0) }

/// How many bytes at the end of `b` could all be first halves.
fn firsts(b: &[u8]) -> usize { b.iter().rev().take_while(|&&c| text::is_lead_byte(c)).count() }

/// `at`, or the byte before it, so that no character is cut there: where to
/// read from for a `b` that `char_start` can work with. (In other encodings
/// than ANSI it needs no such start.) None if the file can't be read.
/// shortcut: Chinese or Korean text with no line break, space or ASCII is read
/// back to its start each time; remember the last boundary if one of hundreds
/// of MB ever turns up.
pub fn boundary(read: Read, s: Shape, at: u64) -> Option<u64> {
    if s.enc != Encoding::Ansi || !is_half(read(at, 1)?.first()) { return Some(at); }
    let (mut lo, mut most) = (at, 64);
    while lo > s.body {
        let n = most.min(lo - s.body);
        let k = firsts(&read(lo - n, n as usize).filter(|b| b.len() as u64 == n)?) as u64;
        lo -= k;
        if k < n { break; }
        most = (most * 4).min(1 << 20);
    }
    Some(at - ((at - lo) & 1))
}

/// `i`, or the start of the character (or CR LF pair) it is inside of. In
/// ANSI, `b` starts at a `boundary`.
pub fn char_start(b: &[u8], i: usize, enc: Encoding) -> usize {
    let enc = if enc == Encoding::Ansi && text::acp_is_utf8() { Encoding::Utf8 } else { enc };
    let w = width(enc);
    let mut i = i / w * w;
    let at = |i: usize| unit(b, i, enc);
    match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => for _ in 0..3 {
            if i > 0 && at(i).is_some_and(|c| c & 0xC0 == 0x80) { i -= 1; }
        },
        Encoding::Ansi => i = pair_start(b, i),
        _ => if i > 0 && at(i).is_some_and(|c| c & 0xFC00 == 0xDC00) && at(i - w).is_some_and(|c| c & 0xFC00 == 0xD800) { i -= w; },
    }
    // A CR after a first half is the rest of a character, if not a valid one.
    if i > 0 && at(i) == Some(LF) && at(i - w) == Some(CR) && (enc != Encoding::Ansi || pair_start(b, i - w) == i - w) { i -= w; }
    i
}

/// How many UTF-16 code units `b`'s text has.
pub fn units(b: &[u8], enc: Encoding) -> usize {
    if width(enc) == 2 { b.len() / 2 } else if b.is_ascii() { b.len() } else { text::decode_part(b, enc).len() }
}

/// The byte of `b` where unit `u` of its text starts (or the character it is
/// the second half of).
pub fn byte_at(b: &[u8], u: usize, enc: Encoding) -> usize {
    if width(enc) == 2 { return (u * 2).min(b.len()); }
    if b[..u.min(b.len())].is_ascii() { return u.min(b.len()); }
    // A unit is 3 bytes at most. Without this the loop below checks all of `b`, whatever `u` is.
    let b = &b[..b.len().min(u * 3 + 4)];
    let (mut i, mut n) = (0, 0);
    if enc == Encoding::Ansi && !text::acp_is_utf8() {
        while n < u && i < b.len() {
            i += if text::is_lead_byte(b[i]) && is_half(b.get(i + 1)) { 2 } else { 1 };
            n += 1;
        }
        return i;
    }
    let mut bad: &[u8] = &[];
    for c in b.utf8_chunks() {
        // Windows takes one of these with any continuation byte after it as one fault, Rust as two.
        if matches!(bad, [0xE0 | 0xED | 0xF0 | 0xF4]) && c.valid().is_empty() && matches!(c.invalid(), [0x80..=0xBF]) {
            (bad, i) = (&[], i + 1);
            continue;
        }
        bad = c.invalid();
        for ch in c.valid().chars() {
            if n + ch.len_utf16() > u { return i; }
            n += ch.len_utf16();
            i += ch.len_utf8();
        }
        // Bytes that aren't UTF-8 show as one U+FFFD.
        if !c.invalid().is_empty() {
            if n >= u { return i; }
            n += 1;
            i += c.invalid().len();
        }
    }
    b.len()
}

/// The encoding, from the start of the file: `text::detect`, but a character
/// cut off at the end isn't held against UTF-8.
pub fn detect(head: &[u8]) -> Encoding {
    match text::detect(head) {
        Encoding::Ansi if from_utf8(head).is_err_and(|e| e.error_len().is_none()) => Encoding::Utf8,
        enc => enc,
    }
}

/// How far to look back for a line start to cut the file at.
pub const LINE: usize = 16 * 1024;

/// The section of about `size` bytes around byte `at`: where it starts, and
/// its bytes. It ends well past `at`, or with the file. `line` is `LINE`, at
/// most a quarter of `size`. None if the file can't be read, or has become
/// shorter.
pub fn section(read: Read, s: Shape, at: u64, size: usize, line: usize) -> Option<(u64, Vec<u8>)> {
    let lo = at.saturating_sub(size as u64 / 2).max(s.body);
    let hi = (lo + size as u64).min(s.len);
    let (base, b) = around(read, s, lo, hi, line)?;
    let rel = |x: u64| (x - base) as usize;
    let from = start(&b, base, rel(lo), s);
    let to = if hi == s.len { rel(hi) } else {
        last_line_start(&b, rel(hi) - line, rel(hi), s.enc).unwrap_or_else(|| char_start(&b, rel(hi), s.enc))
    };
    Some((base + from as u64, b[from..to].to_vec()))
}

/// Of a section, only the line that byte `at` is in, `before` lines above it
/// and `after` below.
pub fn trim((from, mut b): (u64, Vec<u8>), at: u64, before: usize, after: usize, enc: Encoding) -> (u64, Vec<u8>) {
    let (w, at) = (width(enc), (at.saturating_sub(from) as usize).min(b.len()));
    let start = |i: &usize| starts_line(&b, *i, enc);
    let lo = (w..=at / w * w).rev().step_by(w).filter(start).nth(before).unwrap_or(0);
    let hi = (at / w * w + w..b.len()).step_by(w).filter(start).nth(after).unwrap_or(b.len());
    b.truncate(hi);
    b.drain(..lo);
    (from + lo as u64, b)
}

/// `lo..hi` with up to `more` bytes either side, and where that starts.
fn around(read: Read, s: Shape, lo: u64, hi: u64, more: usize) -> Option<(u64, Vec<u8>)> {
    // Even for UTF-16, as `body` is: 0 or its byte order mark's 2.
    let base = boundary(read, s, (lo.saturating_sub(more as u64) & !1).max(s.body))?;
    // 4: at least a character past `hi`, to see whether it cuts one.
    let n = ((hi + more as u64 + 4).min(s.len) - base) as usize;
    let b = read(base, n)?;
    (b.len() == n).then_some((base, b))
}

/// Where to start the text in `b` (the file from byte `base`) so that it
/// holds byte `lo` of it: the line start before it, else as near as may be.
fn start(b: &[u8], base: u64, lo: usize, s: Shape) -> usize {
    if let Some(i) = last_line_start(b, 1, lo, s.enc) { return i; }
    if base == s.body { 0 } else { char_start(b, lo, s.enc) }
}

// ---------------------------------------------------------------- lines

/// The line breaks in `b`: LFs, and CRs with no LF after them.
pub fn breaks(b: &[u8], enc: Encoding) -> u64 {
    if width(enc) == 1 {
        let count = |c: u8| b.iter().filter(|&&x| x == c).count();
        let cr = count(b'\r');
        let pairs = if cr == 0 { 0 } else { b.windows(2).filter(|p| *p == b"\r\n").count() };
        return (count(b'\n') + cr - pairs) as u64;
    }
    let (cr, lf) = if enc == Encoding::Utf16Le { ([13, 0], [10, 0]) } else { ([0, 13], [0, 10]) };
    let (mut n, mut was_cr) = (0, false);
    for u in b.chunks_exact(2) {
        n += (u == cr || u == lf && !was_cr) as u64;
        was_cr = u == cr;
    }
    n
}

/// The line breaks before each `step` bytes of the file, as far as `scan` has
/// got. `Pieces` finds lines with it.
pub struct Index {
    pub step: usize,
    /// `marks[k]`: the breaks before byte `k * step`. A CR LF across it isn't counted yet.
    pub marks: Vec<u64>,
    /// All the breaks, once the whole file has been scanned.
    pub total: Option<u64>,
    /// The file isn't UTF-8 after all.
    pub bad_utf8: bool,
}

impl Index {
    pub fn new(step: usize) -> Index { Index { step, marks: Vec::new(), total: None, bad_utf8: false } }

    /// The breaks counted so far.
    pub fn breaks(&self) -> u64 { self.total.or(self.marks.last().copied()).unwrap_or(0) }

    /// What still holds for a file that is the same as this one before byte `at`: `scan` goes on from there.
    pub fn up_to(&self, at: u64) -> Index {
        let n = at.div_ceil(self.step as u64).min(self.marks.len() as u64) as usize;
        Index { marks: self.marks[..n].to_vec(), ..Index::new(self.step) }
    }
}

/// What `scan` makes of a text held in memory, many times as fast.
pub fn index_of(t: &[u16], step: usize) -> Index {
    let (mut i, mut total) = (Index::new(step), 0);
    for from in (0..t.len()).step_by(step / 2) {
        i.marks.push(total);
        let to = (from + step / 2).min(t.len());
        // Sums of 16 bits, over few enough not to overflow, are what the compiler does many at a time.
        for a in (from..to).step_by(1 << 15) {
            let b = (a + (1 << 15)).min(to);
            // A CR before an LF is counted with that.
            let after = &t[a + 1..(b + 1).min(t.len())];
            total += t[a..b].iter().map(|&c| (c == LF) as u16).sum::<u16>() as u64;
            total += t[a..b].iter().zip(after).map(|(&c, &n)| ((c == CR) & (n != LF)) as u16).sum::<u16>() as u64;
        }
    }
    total += (t.last() == Some(&CR)) as u64;
    i.total = Some(total);
    i
}

/// Read the whole file, `step` bytes at a time (an even number), into
/// `index`, or what is missing there; with `check`, note there if it isn't
/// UTF-8 (`index` must then be a new one). `go_on` is called
/// after each step and stops the scan by returning false. Ends early if the
/// file can't be read or has become shorter.
pub fn scan(read: Read, s: Shape, check: bool, index: &Mutex<Index>, go_on: &mut dyn FnMut() -> bool) {
    let (step, mut total, mut at) = {
        let mut i = index.lock().unwrap();
        // From the last mark on: its own is added again below.
        let last = i.marks.pop().unwrap_or(0);
        (i.step, last, (i.marks.len() * i.step) as u64)
    };
    let w = width(s.enc);
    let (mut was_cr, mut utf8, mut tail) = (false, check, Vec::new());
    while at < s.len {
        let n = ((s.len - at) as usize).min(step);
        let Some(b) = read(at, n).filter(|b| b.len() == n) else { return };
        let split = was_cr && unit(&b, 0, s.enc) == Some(LF);
        // The CR that ended the last step was counted, and its LF is about to be.
        total -= split as u64;
        utf8 = utf8 && goes_on(&mut tail, &b);
        {
            let mut i = index.lock().unwrap();
            i.marks.push(total);
            i.bad_utf8 = check && !utf8;
        }
        total += breaks(&b, s.enc);
        was_cr = n >= w && unit(&b, n - w, s.enc) == Some(CR);
        at += n as u64;
        if at < s.len && !go_on() { return; }
    }
    {
        let mut i = index.lock().unwrap();
        i.total = Some(total);
        i.bad_utf8 = check && !(utf8 && tail.is_empty());
    }
    go_on();
}

/// Whether `b` is valid UTF-8 after `tail`, the start of a character the
/// bytes before it ended in; leaves there what `b` ends in.
fn goes_on(tail: &mut Vec<u8>, b: &[u8]) -> bool {
    let mut b = b;
    while !tail.is_empty() {
        let Some((&c, rest)) = b.split_first() else { return true };
        tail.push(c);
        b = rest;
        match from_utf8(tail) {
            Ok(_) => tail.clear(),
            Err(e) if e.error_len().is_none() => {}
            Err(_) => return false,
        }
    }
    let Err(e) = from_utf8(b) else { return true };
    if e.error_len().is_some() { return false; }
    tail.extend_from_slice(&b[e.valid_up_to()..]);
    true
}

// ---------------------------------------------------------------- find

/// A search through the file from `origin`, a piece at a time.
pub struct Hunt {
    pub down: bool,
    wrap: bool,
    pub origin: u64,
    /// Where the next piece starts (down) or ends (up).
    at: u64,
    wrapped: bool,
    fresh: bool,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    More,
    /// The match's first and end bytes, and whether the search had wrapped round.
    Found(u64, u64, bool),
    Missing,
    Unreadable,
}

impl Hunt {
    /// Down for the first match starting at `origin` or later, or up for the
    /// last one starting before it; with `wrap`, then the rest of the file.
    pub fn new(down: bool, wrap: bool, origin: u64) -> Hunt { Hunt { down, wrap, origin, at: origin, wrapped: false, fresh: true } }

    /// How much of the file has been searched, in percent.
    pub fn percent(&self, s: Shape) -> u64 {
        let one = |from: u64, to: u64| if self.down { to.saturating_sub(from) } else { from.saturating_sub(to) };
        let (first, last) = if self.down { (s.body, s.len) } else { (s.len, s.body) };
        let done = if self.wrapped { one(self.origin, last) + one(first, self.at) } else { one(self.origin, self.at) };
        (done as f64 * 100.0 / s.len.max(1) as f64).min(100.0) as u64
    }

    /// Search the next piece, of about `size` bytes. `find(text, from, fresh)`
    /// gives the first match in `text` starting at `from` or later, or for a
    /// search up the last one starting before it (`from` may be one past the
    /// text's length, so that an empty match at the end counts); `fresh` on
    /// the first call. Matches up to `more` bytes long are found whole, one
    /// longer than that may come out cut short.
    pub fn step(&mut self, read: Read, decode: Decode, s: Shape, size: usize, more: usize,
                find: &mut dyn FnMut(&[u16], usize, bool) -> Option<(usize, usize)>) -> Step {
        let (lo, hi) = if self.down { (self.at, (self.at + size as u64).min(s.len)) }
                       else { (self.at.saturating_sub(size as u64).max(s.body), self.at) };
        let Some((base, b)) = around(read, s, lo, hi, more) else { return Step::Unreadable };
        let rel = |x: u64| (x - base) as usize;
        let (mut lo, mut hi) = (rel(lo), rel(hi));
        if self.down && base + (hi as u64) < s.len { hi = char_start(&b, hi, s.enc); }
        if !self.down && base + lo as u64 > s.body { lo = char_start(&b, lo, s.enc); }
        // Text before `lo`, to its line's start if near, so that `^` and `\b` see it;
        // text after `hi`, for a match that starts before it.
        let from = start(&b, base, lo.saturating_sub(1), s).min(lo);
        let to = if base + b.len() as u64 == s.len { b.len() } else { char_start(&b, b.len() - 4, s.enc).max(hi) };
        let text = decode(base + from as u64, &b[from..to]);
        let first = units(&b[from..lo], s.enc);
        let last = text.len() - units(&b[hi..to], s.enc);
        let (at_top, at_end) = (base + lo as u64 <= s.body, base + hi as u64 >= s.len);
        let begin = if self.down { first } else if at_end && self.wrapped { text.len() + 1 } else { last };
        if let Some((i, j)) = find(&text, begin, core::mem::take(&mut self.fresh)) {
            // One starting further on belongs to the next piece, which sees more of it.
            if if self.down { i < last || at_end } else { i >= first } {
                let byte = |u: usize| base + (from + byte_at(&b[from..to], u, s.enc)) as u64;
                return Step::Found(byte(i), byte(j), self.wrapped);
            }
        }
        self.at = base + if self.down { hi } else { lo } as u64;
        if if self.down { at_end } else { at_top } {
            if self.wrapped || !self.wrap { return Step::Missing; }
            self.wrapped = true;
            self.at = if self.down { s.body } else { s.len };
        } else if self.wrapped && if self.down { self.at > self.origin } else { self.at < self.origin } {
            return Step::Missing;
        }
        Step::More
    }
}
