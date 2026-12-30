//! Replace All through a document shown a section at a time (v2, issue 4), a
//! stretch of it after another, with no window state. The result is made
//! beside the document (`pieces::Draft`), which stays as it is until
//! `Document::finish` puts it in place. So stopping or failing halfway needs
//! no undoing.
//!
//! What is found must be what a search of the whole text would find. A match
//! that would depend on what comes after the stretch is left for the next
//! one, which starts there.

use crate::document::Document;
use crate::logic;
use crate::pieces::Draft;
use crate::sections::{boundary, byte_at, char_start, units, width};

/// What `find` says of the text it was given, from the place it was given.
pub enum Hit {
    /// The first match, and what to put there.
    At(usize, usize, Vec<u16>),
    /// No match starts before this place. Whether one does there takes the text after the end.
    More(usize),
    No,
}

#[derive(Debug, PartialEq)]
pub enum Went {
    On,
    Done,
    /// It takes more memory than there is for it.
    TooMany,
    /// A match goes on for too long to have in one stretch.
    TooLong,
    Unreadable,
    /// The document has changed since `All::new`.
    Stale,
}

impl Went {
    pub fn why(&self) -> &'static str {
        match self {
            Went::TooMany => "There are too many matches to replace them all at once. Nothing was replaced.",
            Went::TooLong => "A match goes on for too long to replace it in a file of which only a part is loaded. Nothing was replaced.",
            Went::Unreadable => "The file can't be read: it has changed or can't be reached. Nothing was replaced.",
            _ => "The text was changed meanwhile. Nothing was replaced.",
        }
    }
}

/// The longest stretch, in elements.
const LONGEST: usize = 4 << 20;

/// `find` of `All::step` for a plain search: `p`, with `r` in its place.
pub fn plain<'a>(p: &'a [u16], r: &'a [u16], fold: Option<&'a [u16]>) -> impl FnMut(&[u16], usize, bool, bool) -> Hit + 'a {
    move |t, from, _, _| match logic::find_in(t, p, from, true, fold) {
        Some(i) => Hit::At(i, i + p.len(), r.to_vec()),
        // The end may cut one.
        None => Hit::More(from.max((t.len() + 1).saturating_sub(p.len()))),
    }
}

pub struct All {
    pub draft: Draft,
    /// Everything before this is done.
    pub at: u64,
    /// Where it began, and where to stop.
    first: u64,
    to: u64,
    /// How long a stretch is, and the next one.
    size: usize,
    next: usize,
    /// The last match ended at `at`: an empty one there doesn't count.
    after: bool,
    pub count: u64,
    /// From the first replacement to the end of the last.
    pub span: (u64, u64),
    /// The last text put in, as `find` gave it and as elements: the next is often the same.
    last: (Vec<u16>, Vec<u16>),
}

impl All {
    /// Of what is between two places of `doc`. None if there isn't the memory.
    pub fn new(doc: &Document, from: u64, to: u64, size: usize) -> Option<All> {
        Some(All { draft: Draft::new(&doc.pieces)?, at: from, first: from, to, size, next: size, after: false, count: 0, span: (from, from), last: Default::default() })
    }

    /// How much is done, in percent.
    pub fn percent(&self) -> u64 { (self.at - self.first) * 100 / (self.to - self.first).max(1) }

    /// Replace in the next stretch. `find(text, from, not_empty, end)`: `end` if
    /// nothing comes after `text`, so that it never needs more; `not_empty` to
    /// skip an empty match at `from`.
    pub fn step(&mut self, doc: &mut Document, find: &mut dyn FnMut(&[u16], usize, bool, bool) -> Hit) -> Went {
        if !self.draft.is_of(&doc.pieces) { return Went::Stale; }
        let (enc, w, body) = (doc.s.enc, width(doc.s.enc), doc.s.body);
        let hi = self.to.min(self.at + (self.next * w) as u64);
        // With the character before, for `^` and `\b`, and one after, to see whether the end cuts one.
        let Some(b_at) = boundary(&doc.read(), doc.s, self.at.saturating_sub(8).max(body)) else { return Went::Unreadable };
        let n = ((hi + 8).min(doc.s.len) - b_at) as usize;
        let Some(b) = doc.read()(b_at, n).filter(|b| b.len() == n) else { return Went::Unreadable };
        let rel = |x: u64| (x - b_at) as usize;
        let end = hi == self.to;
        let to = if end { rel(hi) } else { char_start(&b, rel(hi), enc) };
        let from = if self.at == body { 0 } else { char_start(&b, rel(self.at) - w, enc) };
        let t = doc.pieces.text(b_at + from as u64, &b[from..to]);
        // A place in the text and its byte, moving on together.
        let (mut u, mut i) = (units(&b[from..rel(self.at)], enc), rel(self.at));
        loop {
            match find(&t, u, self.after, end) {
                Hit::At(s, e, new) => {
                    let x = i + byte_at(&b[i..to], s - u, enc);
                    let y = x + byte_at(&b[x..to], e - s, enc);
                    if new != self.last.0 || self.count == 0 {
                        let Some(e) = doc.pieces.encode(&new) else { return Went::TooMany };
                        self.last = (new, e);
                    }
                    let at = b_at + x as u64;
                    if self.draft.put(&doc.pieces, (b_at, &b), at, (y - x) as u64, &self.last.1).is_none() { return Went::TooMany; }
                    if self.count == 0 { self.span.0 = at; }
                    self.count += 1;
                    (u, i, self.after, self.next) = (e, y, true, self.size);
                    self.at = b_at + y as u64;
                    self.span.1 = self.at;
                }
                Hit::More(s) if !end => {
                    let on = byte_at(&b[i..to], s - u, enc);
                    if on > 0 { (self.at, self.after, self.next) = (self.at + on as u64, false, self.size); return Went::On; }
                    if self.next >= LONGEST { return Went::TooLong; }
                    self.next *= 2;
                    return Went::On;
                }
                _ => { self.at = self.to; return Went::Done; }
            }
        }
    }
}
