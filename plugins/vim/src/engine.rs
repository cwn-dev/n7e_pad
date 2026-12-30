//! The Vim engine: modal editing as a pure state machine.
//!
//! This module is pure: it gets one key at a time plus a borrowed view of the
//! text and the caret, and returns a list of `Effect`s for `lib.rs` to carry out
//! through the host API. It never touches Win32, so it can be unit-tested with a
//! plain buffer (see the tests at the bottom).
//!
//! Positions are UTF-16 indices into the edit control's text. In Normal mode the
//! caret index `i` means "the cursor is on character `t[i]`". Lines may end in
//! CRLF, LF or CR, because the edit control keeps line endings as they are.
//!
//! Rules that keep it safe in a big file (a panic or a hang takes the editor,
//! and any unsaved work, down with it):
//! - Commands step by characters, not UTF-16 units (`next_char`, `prev_char`),
//!   so a surrogate pair is never split.
//! - Work per key stays near the cursor: count lines from the cursor's line
//!   (`line_down`, `line_up`, `breaks`), never from the top of the document,
//!   except for absolute line numbers (`5G`, `:5`).
//! - Counts are capped at `MAX_COUNT`, and repeated motions stop once they
//!   stop moving.
//!
//! Of a large file the text is only a part (`Part`). What a command finds at
//! an end of that isn't an end of the document, or of a line. So whatever
//! looks at one says so (`Text::needs`), and `feed` then does nothing but ask
//! for more of the document (`Out::need`): `far.rs` gets it and feeds the key again.
//! **A new command, or a new way of looking through the text, must do the same**;
//! `far.rs`'s tests compare what is done in parts with what is done in the whole.

use core::cell::{Cell, OnceCell};
use std::rc::Rc;

pub const ESC: u16 = 0x1B;
const BS: u16 = 0x08;
const CR: u16 = 13;
const LF: u16 = 10;
const TAB: u16 = 9;
const SP: u16 = 32;

// Non-character keys are passed in as Private Use Area code points.
pub const K_LEFT: u16 = 0xF700;
pub const K_RIGHT: u16 = 0xF701;
pub const K_UP: u16 = 0xF702;
pub const K_DOWN: u16 = 0xF703;
pub const K_HOME: u16 = 0xF704;
pub const K_END: u16 = 0xF705;

const fn ctrl(c: u8) -> u16 { (c & 0x1F) as u16 }

/// The largest count a command takes (`3dw` multiplies its two counts).
const MAX_COUNT: usize = 1_000_000;
/// `u` and `Ctrl+R` with a count step at most this far: the host keeps no
/// more steps than this (`MAX_STEPS` in n7e pad's `undo.rs`).
const MAX_UNDO: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode { Normal, Insert, Replace, Visual, VisualLine }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scroll { Lines(isize), Center, Top, Bottom }

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Replace `[s, e)` with the text, as one undoable step.
    Edit(usize, usize, Vec<u16>),
    /// Set the selection: (anchor, caret). Equal values place the caret.
    Select(usize, usize),
    Undo,
    Redo,
    Save,
    /// Close the window; `true` discards unsaved changes (`:q!`).
    Quit(bool),
    SaveQuit,
    Scroll(Scroll),
    /// Feed these keys again (the `.` command).
    Replay(Vec<u16>),
    Wrap(bool),
    /// Line numbers: 'number', 'relativenumber'.
    Numbers(bool, bool),
    /// In a part of a document, for `far.rs` (as are the three below): go to
    /// this line of all of it, from 0 (`usize::MAX`: the last).
    Line(usize),
    /// Go to this match of the search.
    Find(Find),
    /// Select from `Vim::anchor` to `Vim::cur`, in Visual mode.
    Show,
    /// Have those two change places.
    Swap,
    /// `:s` on these lines, with `Vim::search`: put this in place of a line's first match, or of all.
    Substitute { first: usize, last: usize, with: Vec<u16>, all: bool },
    /// Put this text on the Windows clipboard (`"+y`, `"+d`; Ctrl+C and Ctrl+X in Visual mode).
    Clip(Vec<u16>),
}

pub struct Out {
    pub effects: Vec<Effect>,
    /// Let the edit control handle the key itself (typing in Insert mode).
    pub pass: bool,
    /// Nothing is done yet: the key needs this first, and then to be fed again.
    pub need: Option<Need>,
}

/// What a key needs that the part of the document it was given doesn't have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Need {
    /// More text before it, after it, or both.
    More(bool, bool),
    /// These lines, from 0.
    Lines(usize, usize),
    /// All of Visual mode's selection.
    Selection,
    /// A match (`Vim::found`), and the text up to there.
    Find(Find),
    /// The number of a line that hasn't been counted yet.
    Count,
}

/// The `count`th match of the search from position `from`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Find { pub from: usize, pub fwd: bool, pub count: usize }

/// A line that `Part::line` tells the number of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    /// The first of the part.
    First,
    Caret,
    /// The document's last.
    Last,
    /// The last Visual selection's first and last.
    From, To,
}

/// What the text is, if it isn't all of the document.
pub struct Part<'a> {
    /// The document goes on before it, and after it.
    pub before: bool,
    pub after: bool,
    /// Lines of the document, from 0; None if they aren't counted yet.
    pub line: &'a dyn Fn(At) -> Option<usize>,
    /// What the key fed turned out to need of that.
    hit: Cell<(bool, bool)>,
    uncounted: Cell<bool>,
}

impl<'a> Part<'a> {
    pub fn new(before: bool, after: bool, line: &'a dyn Fn(At) -> Option<usize>) -> Part<'a> {
        Part { before, after, line, hit: Cell::new((false, false)), uncounted: Cell::new(false) }
    }
    pub fn hit(&self) -> Option<(bool, bool)> { Some(self.hit.get()).filter(|h| h.0 || h.1) }
    fn line(&self, at: At) -> usize { (self.line)(at).unwrap_or_else(|| { self.uncounted.set(true); 0 }) }
}

/// The document's text, or a part of it.
#[derive(Clone, Copy)]
pub struct Text<'a> { t: &'a [u16], pub part: Option<&'a Part<'a>> }

impl core::ops::Deref for Text<'_> {
    type Target = [u16];
    fn deref(&self) -> &[u16] { self.t }
}
impl<'a> From<&'a [u16]> for Text<'a> { fn from(t: &'a [u16]) -> Self { Text { t, part: None } } }
impl<'a> From<&'a Vec<u16>> for Text<'a> { fn from(t: &'a Vec<u16>) -> Self { t[..].into() } }
impl<'a> Text<'a> {
    pub fn part(t: &'a [u16], part: &'a Part<'a>) -> Self { Text { t, part: Some(part) } }
    /// What is at `i` counts: if that is an end of the part, where the
    /// document goes on, that has to be known first.
    pub fn needs(&self, i: usize) {
        let Some(p) = self.part else { return };
        let (a, b) = p.hit.get();
        p.hit.set((a || i == 0 && p.before, b || i >= self.t.len() && p.after));
    }
}

/// What the engine sees of the document for one key.
pub struct Ctx<'a> {
    pub t: Text<'a>,
    pub caret: usize,
    /// The document's line ending, used when a command inserts a new line.
    pub nl: &'a [u16],
    /// Number of lines visible in the window (for Ctrl+D / Ctrl+U / Ctrl+B).
    pub page: usize,
    /// Reads the Windows clipboard's text, for `"+p` (and Ctrl+V in Visual mode). Called only then.
    pub clip: &'a dyn Fn() -> Vec<u16>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op { Delete, Change, Yank, Indent, Outdent, Toggle, Lower, Upper }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind { Excl, Incl, Line }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Motion {
    Left, Right, Up, Down,
    WordFwd(bool), WordBack(bool), WordEnd(bool),
    Col0, FirstNonBlank, LineEnd,
    LastLine, FirstLine,
    ParaFwd, ParaBack,
    /// `ch` is a code point (see `char_at`).
    Find { ch: u32, fwd: bool, till: bool },
    RepeatFind(bool),
    Match,
    DownFirst, UpFirst,
    SearchNext(bool),
    Star(bool),
    Object { inner: bool, ch: u32 },
}

enum Parse<T> { More, Bad, Done(T, usize) }

/// A register's text; whole lines (`yy`) always end in a line break.
#[derive(Clone, Default)]
struct Reg { text: Rc<Vec<u16>>, line: bool }

/// Register slots: "0-"9 are 0-9, "a-"z 10-35, then these.
const MINUS: usize = 36;
/// "+ and "*: the Windows clipboard.
const CLIP: usize = 37;
/// "_ is never written, so it reads empty.
const HOLE: usize = 38;

/// The slot of register `r` (`A`-`Z` append to `a`-`z`), or None if it isn't one.
fn slot(r: u16) -> Option<usize> {
    let c = u8::try_from(r).ok()?;
    Some(match c {
        b'0'..=b'9' => (c - b'0') as usize,
        b'a'..=b'z' => (c - b'a') as usize + 10,
        b'A'..=b'Z' => (c - b'A') as usize + 10,
        b'-' => MINUS,
        b'+' | b'*' => CLIP,
        b'_' => HOLE,
        _ => return None,
    })
}

#[derive(Clone)]
pub struct Vim {
    pub mode: Mode,
    keys: Vec<u16>,
    /// Visual mode's two ends: the characters there are both selected.
    pub anchor: usize,
    pub cur: usize,
    /// The anchor isn't in this part of the document, but before or after it.
    pub far: bool,
    want_col: Option<usize>,
    /// Registers, by `slot`.
    regs: Vec<Reg>,
    /// The slot `""` reads: the register written last, as in Vim.
    unnamed: usize,
    /// The register named with `"x` for the command being run; 0 for none.
    r: u16,
    last_find: Option<(u32, bool, bool)>,
    search: Vec<u16>,
    search_fwd: bool,
    search_word: bool,
    /// Command line being typed: prefix (`:`, `/` or `?`) and its text.
    pub cmdline: Option<(u16, Vec<u16>)>,
    /// Operator waiting for a `/` or `?` search to finish (`d/foo`).
    cmd_op: Option<(Op, usize)>,
    pub msg: String,
    rec: Option<Vec<u16>>,
    last_change: Vec<u16>,
    pub replaying: bool,
    last_visual: (usize, usize),
    /// That has just been set.
    pub marked: bool,
    /// Replace mode (`R`): each typed character's text and the text it took
    /// the place of, for Backspace to put back.
    rep: Vec<(Vec<u16>, Vec<u16>)>,
    /// Where the caret is after the last Replace-mode key; a caret moved
    /// elsewhere (arrow keys, a click) starts `rep` again.
    pub rep_at: usize,
    /// `R`'s count: the typed text goes in this many times in all.
    rep_count: usize,
    /// The first half of a surrogate pair typed in Replace mode.
    rep_high: u16,
    /// `:set` options, all off to begin with, as in Vim.
    number: bool,
    relative: bool,
    ignorecase: bool,
    smartcase: bool,
    /// Vim's 'expandtab': `>` indents with spaces. Not a `:set` option: the
    /// adapter sets it from the host's `tabs_to_spaces` preference, which the
    /// host's own Tab (Insert mode's) follows too.
    pub expandtab: bool,
    /// The match a key needed (`Need::Find`), and whether the search went round
    /// the end to it; Some(None) if there is none.
    pub found: Option<Option<(usize, bool)>>,
    need: Option<Need>,
}

// ---------------------------------------------------------------- text helpers

pub fn is_nl(c: u16) -> bool { c == CR || c == LF }
fn is_blank(c: u16) -> bool { c == SP || c == TAB }
fn is_word(c: u16) -> bool {
    c > 127 || (c as u8).is_ascii_alphanumeric() || c == b'_' as u16
}
/// 0 = blank or line break, 1 = punctuation, 2 = word character.
fn class(c: u16, big: bool) -> u8 {
    if is_blank(c) || is_nl(c) { 0 } else if big || is_word(c) { 2 } else { 1 }
}

pub fn line_start(t: Text, i: usize) -> usize {
    let mut j = i.min(t.len());
    while j > 0 && !is_nl(t[j - 1]) { j -= 1; }
    j
}
fn line_end(t: Text, i: usize) -> usize {
    let mut j = i.min(t.len());
    while j < t.len() && !is_nl(t[j]) { j += 1; }
    j
}
/// Index just past the line break at `e` (which must be a line end).
fn skip_nl(t: Text, e: usize) -> usize {
    if e >= t.len() { e } else if t[e] == CR && e + 1 < t.len() && t[e + 1] == LF { e + 2 } else { e + 1 }
}
fn next_line(t: Text, i: usize) -> Option<usize> {
    let e = line_end(t, i);
    if e >= t.len() { t.needs(e); None } else { Some(skip_nl(t, e)) }
}
fn prev_line(t: Text, i: usize) -> Option<usize> {
    let s = line_start(t, i);
    if s == 0 { t.needs(0); return None; }
    let mut p = s - 1;
    if t[p] == LF && p > 0 && t[p - 1] == CR { p -= 1; }
    Some(line_start(t, p))
}
/// Line breaks in `[a, b)` (a CRLF counts once): how many lines further
/// down `b` is than `a`.
fn breaks(t: Text, a: usize, b: usize) -> usize {
    (a..b.min(t.len())).filter(|&j| t[j] == LF || (t[j] == CR && t.get(j + 1) != Some(&LF))).count()
}
/// 0-based line number of `i`. Scans from the top: only for absolute line numbers.
fn line_of(t: Text, i: usize) -> usize { breaks(t, 0, i) }
fn line_count(t: Text) -> usize { line_of(t, t.len()) + 1 }
/// Start of the line `n` lines below the one holding `i`, or of the last line.
fn line_down(t: Text, i: usize, n: usize) -> usize {
    let mut s = line_start(t, i);
    for _ in 0..n {
        match next_line(t, s) { Some(x) => s = x, None => break }
    }
    s
}
/// Start of the line `n` lines above the one holding `i`, or of the first line.
fn line_up(t: Text, i: usize, n: usize) -> usize {
    let mut s = line_start(t, i);
    for _ in 0..n {
        match prev_line(t, s) { Some(x) => s = x, None => break }
    }
    s
}
/// Start of 0-based line `n` of the document, or of the last line if there are fewer.
fn line_index(t: Text, n: usize) -> usize {
    let first = t.part.map_or(0, |p| p.line(At::First));
    if n < first { t.needs(0); }
    line_down(t, 0, n.saturating_sub(first))
}
fn first_nonblank(t: Text, i: usize) -> usize {
    let s = line_start(t, i);
    let e = line_end(t, i);
    let mut j = s;
    while j < e && is_blank(t[j]) { j += 1; }
    t.needs(s);
    t.needs(j);
    if j == e && e > s { e - 1 } else { j }
}
/// Keep a Normal-mode cursor on a character: not on the line break of a
/// non-empty line, and not on the second half of a surrogate pair.
pub fn clamp(t: Text, i: usize) -> usize {
    let i = i.min(t.len());
    if i == t.len() || is_nl(t[i]) { t.needs(i); }
    let s = line_start(t, i);
    let e = line_end(t, i);
    let i = if e > s && i >= e { e - 1 } else { i };
    if i > s && i < t.len() && is_low(t[i]) && is_high(t[i - 1]) { i - 1 } else { i }
}

fn is_high(c: u16) -> bool { (0xD800..0xDC00).contains(&c) }
fn is_low(c: u16) -> bool { (0xDC00..0xE000).contains(&c) }
/// Start of the character after the one at `i` (a surrogate pair is one character).
fn next_char(t: Text, i: usize) -> usize {
    if i + 1 < t.len() && is_high(t[i]) && is_low(t[i + 1]) { i + 2 } else { (i + 1).min(t.len()) }
}
/// Start of the character before `i` (`i <= t.len()`).
pub fn prev_char(t: Text, i: usize) -> usize {
    if i >= 2 && is_low(t[i - 1]) && is_high(t[i - 2]) { i - 2 } else { i.saturating_sub(1) }
}
/// `n` characters on from `i`, stopping at `lim`.
fn chars_fwd(t: Text, mut i: usize, n: usize, lim: usize) -> usize {
    for _ in 0..n {
        if i >= lim { break; }
        i = next_char(t, i);
    }
    i.min(lim)
}
/// `n` characters back from `i`, stopping at `lim`.
fn chars_back(t: Text, mut i: usize, n: usize, lim: usize) -> usize {
    for _ in 0..n {
        if i <= lim { break; }
        i = prev_char(t, i);
    }
    i.max(lim)
}
/// The code point at `i`; a lone surrogate stands for itself.
fn char_at(t: Text, i: usize) -> u32 {
    let c = t[i] as u32;
    if i + 1 < t.len() && is_high(t[i]) && is_low(t[i + 1]) { 0x10000 + ((c - 0xD800) << 10) + (t[i + 1] as u32 - 0xDC00) } else { c }
}
/// The UTF-16 for a code point from `char_at`.
fn units(ch: u32) -> Vec<u16> {
    if ch < 0x10000 { vec![ch as u16] } else { vec![0xD800 + ((ch - 0x10000) >> 10) as u16, 0xDC00 + (ch & 0x3FF) as u16] }
}
/// Spaces from `i` to the next 4-column tab stop, as the host's Tab types
/// them (`logic::spaces_to_tab_stop`): a tab to its stop, `columns` for the rest.
fn spaces_to_tab_stop(t: Text, i: usize) -> usize {
    let s = line_start(t, i);
    t.needs(s);
    let col = char::decode_utf16(t[s..i].iter().copied()).fold(0, |col, c| match c {
        Ok('\t') => col + 4 - col % 4,
        Ok(c) => col + columns(c as u32),
        Err(_) => col + 1,
    });
    4 - col % 4
}
// The host's column table, shared as a source file (no crate between them).
#[path = "../../../src/columns.rs"]
mod columns;
use columns::columns;
/// Where Esc leaves the cursor: one left of the caret, within its line.
fn esc_caret(t: Text, i: usize) -> usize {
    let i = i.min(t.len());
    clamp(t, if i > line_start(t, i) { i - 1 } else { i })
}
/// The end of what typing `typed` at `p` overwrites in Replace mode: a
/// character for each one typed, never a line break; a typed line break
/// overwrites nothing.
fn overwritten(t: Text, mut p: usize, typed: &[u16]) -> usize {
    let mut i = 0;
    while i < typed.len() {
        if !is_nl(typed[i]) && p < t.len() && !is_nl(t[p]) { p = next_char(t, p); }
        i = next_char(typed.into(), i);
    }
    p
}
/// Every character of `src` but line breaks replaced by `with` (`r`).
fn replace_chars(src: &[u16], with: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        if is_nl(src[i]) { out.push(src[i]); } else { out.extend_from_slice(with); }
        i = next_char(src.into(), i);
    }
    out
}
/// `src` with every line break (CRLF, LF or CR) made `nl`.
fn with_nl(src: &[u16], nl: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        if is_nl(src[i]) { out.extend_from_slice(nl); i = skip_nl(src.into(), i); } else { out.push(src[i]); i += 1; }
    }
    out
}
/// Take `step` up to `n` times, stopping early once it stops moving.
fn repeat(n: usize, mut i: usize, step: impl Fn(usize) -> usize) -> usize {
    for _ in 0..n {
        let j = step(i);
        if j == i { break; }
        i = j;
    }
    i
}

fn word_fwd(t: Text, i: usize, big: bool) -> usize {
    let n = t.len();
    if i >= n { t.needs(n); return n; }
    let mut j = i;
    let c = class(t[j], big);
    if c != 0 { while j < n && class(t[j], big) == c { j += 1; } }
    while j < n {
        if is_nl(t[j]) {
            j = skip_nl(t, j);
            if j < n && is_nl(t[j]) { return j; } // stop on an empty line
            continue;
        }
        if is_blank(t[j]) { j += 1; continue; }
        break;
    }
    t.needs(j);
    j
}
fn word_back(t: Text, i: usize, big: bool) -> usize {
    let mut j = i.min(t.len());
    loop {
        if j == 0 { t.needs(0); return 0; }
        let ch = t[j - 1];
        if is_nl(ch) {
            j -= 1;
            if ch == LF && j > 0 && t[j - 1] == CR { j -= 1; }
            if line_start(t, j) == j { t.needs(j); return j; } // empty line
            continue;
        }
        if is_blank(ch) { j -= 1; continue; }
        break;
    }
    let c = class(t[j - 1], big);
    while j > 0 && class(t[j - 1], big) == c { j -= 1; }
    t.needs(j);
    j
}
/// The next (`fwd`) or previous empty line from line start `s`, or the end
/// (start) of the text: one `}` (`{`).
fn para(t: Text, mut s: usize, fwd: bool) -> usize {
    loop {
        match if fwd { next_line(t, s) } else { prev_line(t, s) } {
            None => return if fwd { t.len() } else { 0 },
            Some(x) => {
                s = x;
                if line_end(t, s) == s && !(fwd && s == t.len()) { return s; }
            }
        }
    }
}
fn word_end(t: Text, i: usize, big: bool) -> usize {
    let n = t.len();
    if n == 0 { return 0; }
    let mut j = i + 1;
    while j < n && class(t[j], big) == 0 { j += 1; }
    if j >= n { t.needs(n); return n - 1; }
    let c = class(t[j], big);
    while j + 1 < n && class(t[j + 1], big) == c { j += 1; }
    t.needs(j + 1);
    j
}

fn find_lit(t: Text, p: &[u16], from: usize, fwd: bool, whole: bool, icase: bool) -> Option<usize> {
    if p.is_empty() || p.len() > t.len() { return None; }
    let last = t.len() - p.len();
    let folded: Vec<u16>;
    let p = if icase { folded = p.iter().map(|&c| fold(c)).collect(); &folded } else { p };
    let same = |i: usize| if icase {
        fold(t[i]) == p[0] && t[i..i + p.len()].iter().zip(p).all(|(&a, &b)| fold(a) == b)
    } else {
        t[i] == p[0] && &t[i..i + p.len()] == p
    };
    let hit = |i: usize| {
        same(i)
            && (!whole || ((i == 0 || !is_word(t[i - 1])) && (i + p.len() >= t.len() || !is_word(t[i + p.len()]))))
    };
    if fwd {
        (from.min(last + 1)..=last).find(|&i| hit(i))
    } else {
        (0..from.min(last + 1)).rev().find(|&i| hit(i))
    }
}

/// `c` lowercased, for 'ignorecase'; left as it is where that would take more
/// or fewer code units, so a match is as long as the pattern.
/// shortcut: letters outside the BMP (Deseret, Osage, ...) match only their own case.
fn fold(c: u16) -> u16 {
    if c < 128 { return (c as u8).to_ascii_lowercase() as u16; }
    let Some(ch) = char::from_u32(c as u32) else { return c };
    let mut l = ch.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) if (x as u32) < 0x10000 => x as u16,
        _ => c,
    }
}

fn to_s(v: &[u16]) -> String { String::from_utf16_lossy(v) }

/// `:set`'s arguments without a `"` comment.
fn comment_off(arg: &str) -> &str { arg.split('"').next().unwrap_or("") }

fn map_case(v: &[u16], op: Op) -> Vec<u16> {
    let s = to_s(v);
    let out: String = match op {
        Op::Lower => s.to_lowercase(),
        Op::Upper => s.to_uppercase(),
        _ => s.chars().map(|c| if c.is_lowercase() { c.to_uppercase().collect::<String>() } else { c.to_lowercase().collect() }).collect(),
    };
    out.encode_utf16().collect()
}

// ---------------------------------------------------------------- parsing

fn parse_count(k: &[u16], i: &mut usize) -> Option<usize> {
    if *i < k.len() && (b'1' as u16..=b'9' as u16).contains(&k[*i]) {
        let mut n = 0usize;
        while *i < k.len() && (b'0' as u16..=b'9' as u16).contains(&k[*i]) {
            n = n.saturating_mul(10).saturating_add((k[*i] - b'0' as u16) as usize);
            *i += 1;
        }
        Some(n.min(MAX_COUNT))
    } else { None }
}

/// The line of the whole file that `G` or `gg` goes to, from 0; None for any
/// other motion. `count` stops at `MAX_COUNT`, which a large file can have
/// more lines than, so the digits that begin `k` count for themselves.
fn file_line(m: Motion, k: &[u16], count: Option<usize>) -> Option<usize> {
    if !matches!(m, Motion::FirstLine | Motion::LastLine) { return None; }
    let typed = k.iter().take_while(|&&c| (b'0' as u16..=b'9' as u16).contains(&c))
        .fold(0usize, |n, &c| n.saturating_mul(10).saturating_add((c - b'0' as u16) as usize));
    Some(match count {
        Some(n) => n.max(typed).saturating_sub(1),
        None => if m == Motion::LastLine { usize::MAX } else { 0 },
    })
}

/// The character typed at `k[i]` as a code point, and the index after it;
/// None until both halves of a surrogate pair have arrived.
fn key_char(k: &[u16], i: usize) -> Option<(u32, usize)> {
    if i >= k.len() || (is_high(k[i]) && i + 1 == k.len()) { return None; }
    let ch = char_at(k.into(), i);
    Some((ch, if ch > 0xFFFF { i + 2 } else { i + 1 }))
}

fn parse_motion(k: &[u16], i: usize, objects: bool) -> Parse<Motion> {
    if i >= k.len() { return Parse::More; }
    let c = k[i];
    let one = |m| Parse::Done(m, i + 1);
    let need = |f: &dyn Fn(u32) -> Motion| match key_char(k, i + 1) { Some((ch, j)) => Parse::Done(f(ch), j), None => Parse::More };
    match c {
        K_LEFT | BS => one(Motion::Left),
        K_RIGHT | SP => one(Motion::Right),
        K_UP => one(Motion::Up),
        K_DOWN => one(Motion::Down),
        K_HOME => one(Motion::Col0),
        K_END => one(Motion::LineEnd),
        CR => one(Motion::DownFirst),
        _ if c > 127 => Parse::Bad,
        _ => match c as u8 {
            b'h' => one(Motion::Left),
            b'l' => one(Motion::Right),
            b'j' => one(Motion::Down),
            b'k' => one(Motion::Up),
            b'w' => one(Motion::WordFwd(false)),
            b'W' => one(Motion::WordFwd(true)),
            b'b' => one(Motion::WordBack(false)),
            b'B' => one(Motion::WordBack(true)),
            b'e' => one(Motion::WordEnd(false)),
            b'E' => one(Motion::WordEnd(true)),
            b'0' => one(Motion::Col0),
            b'^' => one(Motion::FirstNonBlank),
            b'$' => one(Motion::LineEnd),
            b'G' => one(Motion::LastLine),
            b'}' => one(Motion::ParaFwd),
            b'{' => one(Motion::ParaBack),
            b'%' => one(Motion::Match),
            b'+' => one(Motion::DownFirst),
            b'-' => one(Motion::UpFirst),
            b';' => one(Motion::RepeatFind(false)),
            b',' => one(Motion::RepeatFind(true)),
            b'n' => one(Motion::SearchNext(false)),
            b'N' => one(Motion::SearchNext(true)),
            b'*' => one(Motion::Star(true)),
            b'#' => one(Motion::Star(false)),
            b'f' => need(&|ch| Motion::Find { ch, fwd: true, till: false }),
            b'F' => need(&|ch| Motion::Find { ch, fwd: false, till: false }),
            b't' => need(&|ch| Motion::Find { ch, fwd: true, till: true }),
            b'T' => need(&|ch| Motion::Find { ch, fwd: false, till: true }),
            b'g' => match k.get(i + 1) {
                None => Parse::More,
                Some(&x) if x == b'g' as u16 => Parse::Done(Motion::FirstLine, i + 2),
                _ => Parse::Bad,
            },
            b'i' | b'a' if objects => need(&|ch| Motion::Object { inner: c == b'i' as u16, ch }),
            _ => Parse::Bad,
        },
    }
}

fn op_of(k: &[u16], i: usize) -> Parse<Op> {
    let Some(&c) = k.get(i) else { return Parse::More };
    let op = match c {
        x if x == b'd' as u16 => Op::Delete,
        x if x == b'c' as u16 => Op::Change,
        x if x == b'y' as u16 => Op::Yank,
        x if x == b'>' as u16 => Op::Indent,
        x if x == b'<' as u16 => Op::Outdent,
        x if x == b'g' as u16 => {
            return match k.get(i + 1) {
                None => Parse::More,
                Some(&x) if x == b'~' as u16 => Parse::Done(Op::Toggle, i + 2),
                Some(&x) if x == b'u' as u16 => Parse::Done(Op::Lower, i + 2),
                Some(&x) if x == b'U' as u16 => Parse::Done(Op::Upper, i + 2),
                _ => Parse::Bad,
            };
        }
        _ => return Parse::Bad,
    };
    Parse::Done(op, i + 1)
}

// ---------------------------------------------------------------- engine

impl Default for Vim { fn default() -> Self { Self::new() } }

impl Vim {
    pub fn new() -> Vim {
        Vim {
            mode: Mode::Normal, keys: Vec::new(), anchor: 0, cur: 0, far: false, want_col: None,
            regs: vec![Reg::default(); HOLE + 1], unnamed: 0, r: 0, last_find: None, search: Vec::new(), search_fwd: true,
            search_word: false, cmdline: None, cmd_op: None, msg: String::new(), rec: None,
            last_change: Vec::new(), replaying: false, last_visual: (0, 0), marked: false,
            rep: Vec::new(), rep_at: 0, rep_count: 1, rep_high: 0,
            number: false, relative: false, ignorecase: false, smartcase: false, expandtab: false,
            found: None, need: None,
        }
    }

    /// Run a vimrc's `set` lines (call it with "" for none). Everything else in
    /// it is ignored, and so are options n7e pad doesn't have: a vimrc made for
    /// Vim holds plenty of both.
    /// shortcut: `if` blocks aren't followed, so a `set` inside one always runs.
    pub fn source(&mut self, vimrc: &str) -> Vec<Effect> {
        let mut args = String::new();
        for l in vimrc.lines() {
            let l = l.trim_start().trim_start_matches(':');
            let (cmd, arg) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
            if matches!(cmd, "set" | "se") { args = args + comment_off(arg) + " "; }
        }
        // As one `:set`, so it gives one Numbers, first (see `set`).
        let mut out = Out { effects: Vec::new(), pass: false, need: None };
        self.set(&args, &mut out);
        // Even unchanged: plugins\lines.dll numbers lines until told otherwise.
        if !matches!(out.effects.first(), Some(Effect::Numbers(..))) { out.effects.insert(0, Effect::Numbers(self.number, self.relative)); }
        self.msg.clear();
        out.effects
    }

    /// `:set` with any number of on/off options: `name` or `noname`.
    fn set(&mut self, arg: &str, out: &mut Out) {
        let numbers = (self.number, self.relative);
        let first = out.effects.len();
        for a in comment_off(arg).split_whitespace() {
            let (name, on) = match a.strip_prefix("no") { Some(n) => (n, false), None => (a, true) };
            match name {
                "wrap" => out.effects.push(Effect::Wrap(on)),
                "number" | "nu" => self.number = on,
                "relativenumber" | "rnu" => self.relative = on,
                "ignorecase" | "ic" => self.ignorecase = on,
                "smartcase" | "scs" => self.smartcase = on,
                _ => self.msg = format!("E518: Unknown option: {}", a),
            }
        }
        // Before a Wrap, which replaces the edit control: the plugin showing the
        // numbers hears of them through the control, and only once it has seen
        // the new one.
        if (self.number, self.relative) != numbers { out.effects.insert(first, Effect::Numbers(self.number, self.relative)); }
    }

    /// Whether searching for `p` ignores case: with 'ignorecase', unless
    /// 'smartcase' is on and a typed pattern has a capital (`*` and `#` ignore
    /// 'smartcase', as in Vim).
    fn icase(&self, p: &[u16]) -> bool {
        self.ignorecase && !(self.smartcase && !self.search_word && char::decode_utf16(p.iter().copied()).any(|c| c.is_ok_and(char::is_uppercase)))
    }

    /// Text for the status bar's first part.
    pub fn status(&self) -> String {
        if let Some((p, b)) = &self.cmdline {
            return format!("{}{}", char::from_u32(*p as u32).unwrap_or(':'), to_s(b));
        }
        if !self.msg.is_empty() { return self.msg.clone(); }
        let pending = to_s(&self.keys);
        let label = match self.mode {
            Mode::Normal => "",
            Mode::Insert => "-- INSERT --",
            Mode::Replace => "-- REPLACE --",
            Mode::Visual => "-- VISUAL --",
            Mode::VisualLine => "-- VISUAL LINE --",
        };
        if pending.is_empty() { label.into() } else if label.is_empty() { pending } else { format!("{}  {}", label, pending) }
    }

    pub fn reset(&mut self) {
        self.mode = Mode::Normal;
        self.keys.clear();
        self.cmdline = None;
        self.cmd_op = None;
        self.rec = None;
        self.want_col = None;
        self.msg.clear();
    }

    /// The user dragged out a selection with the mouse: continue it in Visual mode.
    pub fn mouse_select(&mut self, anchor: usize, caret: usize) {
        if self.mode != Mode::Normal || anchor == caret { return; }
        self.mode = Mode::Visual;
        self.keys.clear();
        if caret > anchor { self.anchor = anchor; self.cur = caret - 1; } else { self.anchor = anchor - 1; self.cur = caret; }
    }

    /// The user clicked: drop out of Visual mode.
    pub fn mouse_click(&mut self) {
        if matches!(self.mode, Mode::Visual | Mode::VisualLine) { self.mode = Mode::Normal; }
        self.keys.clear();
    }

    /// In Visual mode, the selection is now (anchor, caret) in `t`: if that
    /// isn't what Visual mode last showed, something else changed it (another
    /// plugin moving the lines, Find), so carry on from it rather than from
    /// stale positions that `d` would delete.
    pub fn follow_selection(&mut self, t: Text, anchor: usize, caret: usize) {
        if !matches!(self.mode, Mode::Visual | Mode::VisualLine) || anchor == caret { return; }
        let (s, e) = self.vrange(t);
        if (if self.cur >= self.anchor { (s, e) } else { (e, s) }) == (anchor, caret) { return; }
        if caret > anchor { self.anchor = anchor; self.cur = prev_char(t, caret); } else { self.anchor = prev_char(t, anchor); self.cur = caret; }
    }

    /// Drop the command being typed, in whichever mode.
    pub fn cancel(&mut self) {
        self.keys.clear();
        self.cmdline = None;
        self.cmd_op = None;
    }

    /// A line has been gone to: where the cursor is on it, `at` being its start.
    pub fn on_line(&self, t: Text, at: usize) -> usize {
        clamp(t, first_nonblank(t, at))
    }

    /// The next match of the search from `from` on, or the last one that starts
    /// before it. None too for a word that may be longer, cut at an end of the part.
    pub fn next_match(&self, t: Text, from: usize, fwd: bool) -> Option<usize> {
        let n = self.search.len();
        let i = find_lit(t, &self.search, from, fwd, self.search_word, self.icase(&self.search))?;
        let cut = |p: &Part| self.search_word && (i == 0 && p.before || i + n == t.len() && p.after);
        if t.part.is_some_and(cut) { None } else { Some(i) }
    }
    /// How long a match is.
    pub fn match_len(&self) -> usize { self.search.len() }

    /// One key. In a part of the document, nothing is done if it needs more (`Out::need`).
    pub fn feed(&mut self, k: u16, c: &Ctx) -> Out {
        let Some(p) = c.t.part else { return self.run(k, c) };
        let was = self.clone();
        let mut out = self.run(k, c);
        // An edit or the cursor at an end, too: what is next to it would tell more.
        let mut n = c.t.len();
        for e in &out.effects {
            match e {
                Effect::Edit(s, e, with) => {
                    if *s == 0 { c.t.needs(0); }
                    if *e == n { c.t.needs(c.t.len()); }
                    n = n - (e - s) + with.len();
                }
                Effect::Select(_, i) => {
                    if *i == 0 { c.t.needs(0); }
                    if *i == n { c.t.needs(c.t.len()); }
                }
                _ => {}
            }
        }
        let more = p.hit().map(|(before, after)| Need::More(before, after));
        // More first: the search may be for a word, or from a place, that turns out otherwise.
        let need = if matches!(self.need, Some(Need::Find(_))) { more.or(self.need.take()) } else { self.need.take().or(more) };
        out.need = if p.uncounted.get() { Some(Need::Count) } else { need };
        if out.need.is_some() {
            // The search is kept: it is what `Need::Find` is to look for.
            let was = Vim { search: core::mem::take(&mut self.search), search_fwd: self.search_fwd, search_word: self.search_word, ..was };
            *self = was;
            out.effects.clear();
        }
        self.found = None;
        out
    }

    fn run(&mut self, k: u16, c: &Ctx) -> Out {
        let mut out = Out { effects: Vec::new(), pass: false, need: None };
        if self.cmdline.is_some() {
            self.cmdline_key(k, c, &mut out);
            return out;
        }
        match self.mode {
            Mode::Insert => {
                if k == ESC {
                    self.mode = Mode::Normal;
                    if let Some(mut r) = self.rec.take() {
                        r.push(ESC);
                        if !self.replaying { self.last_change = r; }
                    }
                    let p = esc_caret(c.t, c.caret);
                    out.effects.push(Effect::Select(p, p));
                } else if k >= 0xF700 && k <= K_END {
                    // Arrow keys arrive here only when the host maps them; let the control move.
                    out.pass = true;
                } else {
                    if let Some(r) = self.rec.as_mut() { r.push(k); }
                    out.pass = true;
                }
            }
            Mode::Replace => self.replace_key(k, c, &mut out),
            _ => {
                self.msg.clear();
                // Ctrl+C, Ctrl+X, Ctrl+V and Ctrl+Z keep their Windows meaning. Normal
                // mode leaves them to the edit control. Visual mode runs `"+y`, `"+d`
                // and `"+p` on the selection, as Vim's own Windows mappings (mswin.vim)
                // do, and leaves Ctrl+Z to the host's undo, which gives back the
                // selection from before the change (PR 83); each returns to Normal mode.
                if self.keys.is_empty() && matches!(k, 0x03 | 0x16 | 0x18 | 0x1A) {
                    match (self.mode, k) {
                        (Mode::Normal, _) => out.pass = true,
                        (_, 0x1A) => { self.leave_visual(c, &mut out); out.pass = true; }
                        _ => {
                            let cmd = match k { 0x03 => b'y', 0x18 => b'd', _ => b'p' };
                            self.visual(&[b'"' as u16, b'+' as u16, cmd as u16], c, &mut out);
                        }
                    }
                    return out;
                }
                if k == ESC {
                    if self.keys.is_empty() && self.mode != Mode::Normal {
                        self.leave_visual(c, &mut out);
                    }
                    self.keys.clear();
                    return out;
                }
                self.keys.push(k);
                let keys = core::mem::take(&mut self.keys);
                let done = if self.mode == Mode::Normal { self.normal(&keys, c, &mut out) } else { self.visual(&keys, c, &mut out) };
                match done {
                    None => self.keys = keys, // incomplete: keep collecting
                    Some(change) => {
                        if change && !self.replaying {
                            if matches!(self.mode, Mode::Insert | Mode::Replace) { self.rec = Some(keys); } else { self.last_change = keys; }
                        }
                    }
                }
            }
        }
        out
    }

    // ------------------------------------------------------------ Replace mode

    /// One key in Replace mode (`R`): a typed character takes the place of the
    /// one under the cursor, or is added at a line's end; Enter adds a line
    /// break; Backspace puts back what the last one took the place of.
    fn replace_key(&mut self, k: u16, c: &Ctx, out: &mut Out) {
        let t = c.t;
        let p = c.caret.min(t.len());
        // shortcut: a moved caret also drops the text a count repeats (Vim keeps it); keep it apart from `rep` if anyone misses it.
        if p != self.rep_at { self.rep.clear(); }
        if self.rep.last().is_some_and(|r| r.0.len() > p) { t.needs(0); }
        // Arrow keys arrive here only when the host maps them; let the control move.
        if (0xF700..=K_END).contains(&k) { out.pass = true; return; }
        if let Some(r) = self.rec.as_mut() { r.push(k); }
        if k == ESC {
            self.mode = Mode::Normal;
            if let Some(r) = self.rec.take() { if !self.replaying { self.last_change = r; } }
            let typed: Vec<u16> = self.rep.drain(..).flat_map(|(n, _)| n).collect();
            let n = self.rep_count - 1;
            let mut more = Vec::new();
            if n == 0 || typed.is_empty() || typed.len().checked_mul(n).map_or(true, |x| more.try_reserve_exact(x).is_err()) {
                if n > 0 && !typed.is_empty() { self.msg = "E342: Out of memory!".into(); }
                let q = esc_caret(t, p);
                out.effects.push(Effect::Select(q, q));
                return;
            }
            // `3Rab<Esc>`: the typed text twice more, overwriting as it goes.
            for _ in 0..n { more.extend_from_slice(&typed); }
            let e = overwritten(t, p, &more);
            // One left of the end, unless the text ends in a line break.
            let q = if is_nl(more[more.len() - 1]) { p + more.len() } else { p + prev_char((&more).into(), more.len()) };
            out.effects.push(Effect::Edit(p, e, more));
            out.effects.push(Effect::Select(q, q));
            return;
        }
        let hi = core::mem::take(&mut self.rep_high);
        let typed = match k {
            BS => {
                let s = match self.rep.pop() {
                    Some((typed, orig)) if p >= typed.len() && t[p - typed.len()..p] == typed[..] => {
                        let s = p - typed.len();
                        out.effects.push(Effect::Edit(s, p, orig));
                        s
                    }
                    // Over text from before `R` (or changed since): only move left.
                    _ => { self.rep.clear(); if p > line_start(t, p) { prev_char(t, p) } else { p } }
                };
                out.effects.push(Effect::Select(s, s));
                self.rep_at = s;
                return;
            }
            CR => c.nl.to_vec(),
            TAB if self.expandtab => vec![SP; spaces_to_tab_stop(t, p)],
            _ if is_high(k) => { self.rep_high = k; return; }
            _ if is_low(k) => if hi != 0 { vec![hi, k] } else { return },
            // Other control keys (Ctrl+V, Ctrl+Z, ...) do nothing here.
            _ if (k < SP && k != TAB) || k == 0x7F => return,
            _ => vec![k],
        };
        let e = overwritten(t, p, &typed);
        let q = p + typed.len();
        self.rep.push((typed.clone(), t[p..e].to_vec()));
        out.effects.push(Effect::Edit(p, e, typed));
        out.effects.push(Effect::Select(q, q));
        self.rep_at = q;
    }

    // ------------------------------------------------------------ Normal mode

    /// A `"x` at `k[*i]` names the register for this command (`self.r`; 0 for
    /// none or `""`). A count after it multiplies the one before (`2"a3yy`).
    /// Err is what `normal` or `visual` returns: more keys needed, or a bad name.
    fn reg_prefix(&mut self, k: &[u16], i: &mut usize, count: &mut Option<usize>) -> Result<(), Option<bool>> {
        self.r = 0;
        if k.get(*i) != Some(&(b'"' as u16)) { return Ok(()); }
        let &r = k.get(*i + 1).ok_or(None)?;
        if r != b'"' as u16 {
            slot(r).ok_or(Some(false))?;
            self.r = r;
        }
        *i += 2;
        if let Some(n) = parse_count(k, i) { *count = Some(count.unwrap_or(1).saturating_mul(n).min(MAX_COUNT)); }
        Ok(())
    }

    /// Returns None if more keys are needed, Some(is_change) when finished.
    fn normal(&mut self, k: &[u16], c: &Ctx, out: &mut Out) -> Option<bool> {
        let t = c.t;
        let cur = clamp(t, c.caret);
        let mut i = 0;
        let mut count1 = parse_count(k, &mut i);
        if let Err(r) = self.reg_prefix(k, &mut i, &mut count1) { return r; }
        if i >= k.len() { return None; }
        let key = k[i];

        // Operator + motion.
        match op_of(k, i) {
            Parse::More => return None,
            Parse::Done(op, j) => {
                let mut j = j;
                let count2 = parse_count(k, &mut j);
                let count = count1.unwrap_or(1).saturating_mul(count2.unwrap_or(1)).min(MAX_COUNT);
                let explicit = count1.is_some() || count2.is_some();
                if j >= k.len() { return None; }
                // dd, cc, yy, >>, <<, g~~, guu, gUU: whole lines.
                let doubled = k[j] == k[i] || (k[i] == b'g' as u16 && (k[j] == k[i + 1] || (k[j] == b'g' as u16 && k.get(j + 1).is_none())));
                if doubled && k[i] == b'g' as u16 && k[j] == b'g' as u16 {
                    // g~g~ etc.: need one more key.
                    match k.get(j + 1) {
                        None => return None,
                        Some(&x) if x == k[i + 1] => {}
                        _ => return Some(false),
                    }
                }
                if doubled {
                    let last = line_down(t, cur, count - 1);
                    self.apply(op, cur, last, Kind::Line, c, out);
                    return Some(op != Op::Yank);
                }
                if k[j] == b'/' as u16 || k[j] == b'?' as u16 {
                    self.cmd_op = Some((op, count));
                    self.cmdline = Some((k[j], Vec::new()));
                    return Some(false);
                }
                return match parse_motion(k, j, true) {
                    Parse::More => None,
                    Parse::Bad => Some(false),
                    Parse::Done(m, _) => {
                        let m = if op == Op::Change && m == Motion::WordFwd(false) && cur < t.len() && class(t[cur], false) != 0 { Motion::WordEnd(false) }
                            else if op == Op::Change && m == Motion::WordFwd(true) && cur < t.len() && class(t[cur], true) != 0 { Motion::WordEnd(true) }
                            else { m };
                        if let Some((a, b, kind)) = self.motion(m, t, cur, count, explicit.then_some(count), true) {
                            let (a, b) = if let Motion::WordFwd(_) = m { (a, Self::w_for_op(t, a, b)) } else { (a, b) };
                            self.apply(op, a, b, kind, c, out);
                        }
                        Some(op != Op::Yank)
                    }
                };
            }
            Parse::Bad => {}
        }

        // Plain motion.
        match parse_motion(k, i, false) {
            Parse::More => return None,
            Parse::Done(m, _) => {
                if let Some(n) = file_line(m, k, count1).filter(|_| t.part.is_some()) {
                    self.want_col = None;
                    out.effects.push(Effect::Line(n));
                    return Some(false);
                }
                let count = count1.unwrap_or(1);
                if let Some((_, b, _)) = self.motion(m, t, cur, count, count1, false) {
                    let p = clamp(t, b);
                    out.effects.push(Effect::Select(p, p));
                }
                self.go_find(out);
                return Some(false);
            }
            Parse::Bad => {}
        }

        let n = count1.unwrap_or(1);
        let ch = |x: u8| key == x as u16;
        let sel = |out: &mut Out, p: usize| out.effects.push(Effect::Select(p, p));
        let ls = line_start(t, cur);
        let le = line_end(t, cur);
        if key == ctrl(b'D') || key == ctrl(b'U') || key == ctrl(b'B') {
            let lines = if key == ctrl(b'B') { c.page.max(2) - 1 } else { (c.page / 2).max(1) };
            let down = key == ctrl(b'D');
            let p = first_nonblank(t, if down { line_down(t, cur, lines) } else { line_up(t, cur, lines) });
            sel(out, p);
            out.effects.push(Effect::Scroll(Scroll::Lines(if down { lines as isize } else { -(lines as isize) })));
            return Some(false);
        }
        if key == ctrl(b'R') {
            out.effects.extend(core::iter::repeat_with(|| Effect::Redo).take(n.min(MAX_UNDO)));
            return Some(false);
        }
        if key > 127 { return Some(false); }
        match key as u8 {
            b'i' => { self.mode = Mode::Insert; sel(out, cur); }
            b'a' => { self.mode = Mode::Insert; sel(out, if cur < le { next_char(t, cur) } else { cur }); }
            b'I' => { self.mode = Mode::Insert; let p = first_nonblank(t, cur); sel(out, if p < le && is_blank(t[p]) { le } else { p }); }
            b'A' => { self.mode = Mode::Insert; sel(out, le); }
            b'R' => {
                self.mode = Mode::Replace;
                self.rep.clear();
                self.rep_count = n;
                self.rep_at = cur;
                self.rep_high = 0;
                sel(out, cur);
            }
            b'o' => {
                self.mode = Mode::Insert;
                out.effects.push(Effect::Edit(le, le, c.nl.to_vec()));
                sel(out, le + c.nl.len());
            }
            b'O' => {
                self.mode = Mode::Insert;
                // Break the line above at its end rather than this one at its
                // start, as `o` does. (The host's undo group makes the line
                // break and the typing one step either way.)
                match prev_line(t, cur) {
                    Some(p) => {
                        let e = line_end(t, p);
                        out.effects.push(Effect::Edit(e, e, c.nl.to_vec()));
                        sel(out, e + c.nl.len());
                    }
                    None => {
                        out.effects.push(Effect::Edit(ls, ls, c.nl.to_vec()));
                        sel(out, ls);
                    }
                }
            }
            b'x' => { if cur < le { let e = chars_fwd(t, cur, n, le); self.apply(Op::Delete, cur, e, Kind::Excl, c, out); } }
            b'X' => { t.needs(cur); if cur > ls { let s = chars_back(t, cur, n, ls); self.apply(Op::Delete, s, cur, Kind::Excl, c, out); } }
            b's' => { let e = chars_fwd(t, cur, n, le); self.apply(Op::Change, cur, e, Kind::Excl, c, out); }
            b'S' => { let last = line_down(t, cur, n - 1); self.apply(Op::Change, cur, last, Kind::Line, c, out); }
            b'D' | b'C' => {
                let e = line_end(t, line_down(t, cur, n - 1));
                self.apply(if ch(b'D') { Op::Delete } else { Op::Change }, cur, e, Kind::Excl, c, out);
            }
            b'Y' => { let last = line_down(t, cur, n - 1); self.apply(Op::Yank, cur, last, Kind::Line, c, out); return Some(false); }
            b'p' | b'P' => { self.put(ch(b'p'), n, cur, c, out); }
            b'J' => { self.join(cur, n.max(2) - 1, c, out); }
            b'~' => {
                if cur < le {
                    let e = chars_fwd(t, cur, n, le);
                    let new = map_case(&t[cur..e], Op::Toggle);
                    // On to the next character, or stay on the last one; the case
                    // change may have altered the length (ß -> SS).
                    let p = cur + if e < le { new.len() } else { prev_char((&new).into(), new.len()) };
                    out.effects.push(Effect::Edit(cur, e, new));
                    sel(out, p);
                }
            }
            b'r' => {
                let Some((r, _)) = key_char(k, i + 1) else { return None };
                if r == ESC as u32 { return Some(false); }
                let mut e = cur;
                for _ in 0..n {
                    if e >= le { t.needs(le); return Some(false); } // fewer than n characters left
                    e = next_char(t, e);
                }
                if r == CR as u32 {
                    out.effects.push(Effect::Edit(cur, e, c.nl.to_vec()));
                    sel(out, cur + c.nl.len());
                } else if r == TAB as u32 && self.expandtab {
                    // Vim's `R<Tab><Esc>`: each character becomes spaces to the next tab stop.
                    let sp = spaces_to_tab_stop(t, cur) + 4 * (n - 1);
                    out.effects.push(Effect::Edit(cur, e, vec![SP; sp]));
                    sel(out, cur + sp - 1);
                } else {
                    let with = units(r);
                    let new = replace_chars(&t[cur..e], &with);
                    let p = cur + new.len() - with.len();
                    out.effects.push(Effect::Edit(cur, e, new));
                    sel(out, p);
                }
            }
            b'u' => {
                out.effects.extend(core::iter::repeat_with(|| Effect::Undo).take(n.min(MAX_UNDO)));
                return Some(false);
            }
            b'.' => {
                if self.last_change.is_empty() { return Some(false); }
                let mut keys = Vec::new();
                if let Some(n) = count1 {
                    keys.extend(n.to_string().encode_utf16());
                    let skip = self.last_change.iter().take_while(|&&d| (b'0' as u16..=b'9' as u16).contains(&d)).count();
                    keys.extend_from_slice(&self.last_change[skip..]);
                } else {
                    keys.extend_from_slice(&self.last_change);
                }
                out.effects.push(Effect::Replay(keys));
                return Some(false);
            }
            b'v' => { self.mode = Mode::Visual; self.anchor = cur; self.cur = cur; self.show_visual(t, out); return Some(false); }
            b'V' => { self.mode = Mode::VisualLine; self.anchor = cur; self.cur = cur; self.show_visual(t, out); return Some(false); }
            b':' => { self.cmdline = Some((key, match count1 { Some(n) => format!(".,.+{}", n - 1).encode_utf16().collect(), None => Vec::new() })); return Some(false); }
            b'/' | b'?' => { self.cmdline = Some((key, Vec::new())); return Some(false); }
            b'z' => {
                let Some(&z) = k.get(i + 1) else { return None };
                let s = match z {
                    x if x == b'z' as u16 || x == b'.' as u16 => Some(Scroll::Center),
                    x if x == b't' as u16 || x == CR => Some(Scroll::Top),
                    x if x == b'b' as u16 || x == b'-' as u16 => Some(Scroll::Bottom),
                    _ => None,
                };
                if let Some(s) = s { out.effects.push(Effect::Scroll(s)); }
                return Some(false);
            }
            _ => return Some(false),
        }
        Some(true)
    }

    /// `dw` on the last word of a line stops at the line end rather than
    /// eating the line break (Vim's special case for `w` under an operator).
    fn w_for_op(t: Text, a: usize, b: usize) -> usize {
        let mut j = b;
        while j > a && (is_blank(t[j - 1]) || is_nl(t[j - 1])) { j -= 1; }
        if t[j..b].iter().any(|&x| is_nl(x)) { line_end(t, j) } else { b }
    }

    // ------------------------------------------------------------ motions

    /// Returns (from, to, kind). `count` is the repeat; `explicit` is the count
    /// as typed (G and gg use it as a line number).
    fn motion(&mut self, m: Motion, t: Text, cur: usize, count: usize, explicit: Option<usize>, for_op: bool) -> Option<(usize, usize, Kind)> {
        let ls = line_start(t, cur);
        let le = line_end(t, cur);
        let keep_col = matches!(m, Motion::Up | Motion::Down);
        if !keep_col { self.want_col = None; }
        let r = match m {
            Motion::Left => (cur, chars_back(t, cur, count, ls), Kind::Excl),
            Motion::Right => {
                // A Normal-mode cursor stops on the last character; an operator reaches the line end.
                let lim = if for_op { le } else { prev_char(t, le).max(ls) };
                let to = chars_fwd(t, cur, count, lim.max(cur));
                if to >= lim { t.needs(le); }
                (cur, to, Kind::Excl)
            }
            Motion::Up | Motion::Down => {
                t.needs(ls);
                let col = *self.want_col.get_or_insert(cur - ls);
                let s = if m == Motion::Down { line_down(t, cur, count) } else { line_up(t, cur, count) };
                if s == ls && !for_op { return None; }
                let e = line_end(t, s);
                let p = s.saturating_add(col).min(e);
                t.needs(s);
                t.needs(e);
                (cur, if !for_op && p == e && e > s { e - 1 } else { p }, Kind::Line)
            }
            Motion::WordFwd(big) => (cur, repeat(count, cur, |j| word_fwd(t, j, big)), Kind::Excl),
            Motion::WordBack(big) => (cur, repeat(count, cur, |j| word_back(t, j, big)), Kind::Excl),
            Motion::WordEnd(big) => (cur, repeat(count, cur, |j| word_end(t, j, big)), Kind::Incl),
            Motion::Col0 => (cur, ls, Kind::Excl),
            Motion::FirstNonBlank => (cur, first_nonblank(t, cur), Kind::Excl),
            Motion::LineEnd => {
                let target = line_down(t, cur, count - 1);
                let e = line_end(t, target);
                t.needs(e);
                self.want_col = Some(usize::MAX);
                (cur, if e > target && !for_op { e - 1 } else { e }, if for_op { Kind::Excl } else { Kind::Incl })
            }
            Motion::LastLine | Motion::FirstLine => {
                let s = match (m, explicit) {
                    (_, Some(n)) => line_index(t, n.saturating_sub(1)),
                    (Motion::LastLine, None) => { t.needs(t.len()); line_start(t, t.len()) }
                    _ => { t.needs(0); 0 }
                };
                (cur, first_nonblank(t, s), Kind::Line)
            }
            Motion::ParaFwd | Motion::ParaBack => (cur, repeat(count, ls, |s| para(t, s, m == Motion::ParaFwd)), Kind::Excl),
            Motion::Find { ch, fwd, till } => {
                self.last_find = Some((ch, fwd, till));
                (cur, self.find_char(t, cur, ch, fwd, till, count, false)?, if fwd { Kind::Incl } else { Kind::Excl })
            }
            Motion::RepeatFind(rev) => {
                let (ch, fwd, till) = self.last_find?;
                let fwd = fwd != rev;
                (cur, self.find_char(t, cur, ch, fwd, till, count, true)?, if fwd { Kind::Incl } else { Kind::Excl })
            }
            Motion::Match => {
                let open = b"([{";
                let close = b")]}";
                let Some(start) = (cur..le).find(|&j| t[j] < 128 && (open.contains(&(t[j] as u8)) || close.contains(&(t[j] as u8)))) else { t.needs(le); return None };
                let b = t[start] as u8;
                let (o, cl, fwd) = match open.iter().position(|&x| x == b) {
                    Some(p) => (b, close[p], true),
                    None => { let p = close.iter().position(|&x| x == b)?; (open[p], b, false) }
                };
                let mut depth = 0i32;
                let mut j = start;
                loop {
                    let x = t[j];
                    if x == o as u16 { depth += if fwd { 1 } else { -1 }; }
                    if x == cl as u16 { depth += if fwd { -1 } else { 1 }; }
                    if depth == 0 { break; }
                    if fwd { j += 1; if j >= t.len() { t.needs(j); return None; } } else { if j == 0 { t.needs(0); return None; } j -= 1; }
                }
                (cur, j, Kind::Incl)
            }
            Motion::DownFirst => (cur, first_nonblank(t, line_down(t, cur, count)), Kind::Line),
            Motion::UpFirst => (cur, first_nonblank(t, line_up(t, cur, count)), Kind::Line),
            Motion::SearchNext(rev) => {
                if self.search.is_empty() { self.msg = "E35: No previous regular expression".into(); return None; }
                let fwd = self.search_fwd != rev;
                (cur, self.search_n(t, cur, fwd, count)?, Kind::Excl)
            }
            Motion::Star(fwd) => {
                let mut s = cur;
                while s < le && !is_word(t[s]) { s += 1; }
                if s >= le { t.needs(le); self.msg = "E348: No string under cursor".into(); return None; }
                let mut a = s;
                while a > ls && is_word(t[a - 1]) { a -= 1; }
                let mut e = s;
                while e < le && is_word(t[e]) { e += 1; }
                t.needs(a);
                t.needs(e);
                self.search = t[a..e].to_vec();
                self.search_fwd = fwd;
                self.search_word = true;
                (cur, self.search_n(t, a, fwd, count)?, Kind::Excl)
            }
            Motion::Object { inner, ch } => { let (s, e) = self.object(t, cur, inner, ch)?; (s, e, Kind::Excl) }
        };
        Some(r)
    }

    fn find_char(&self, t: Text, cur: usize, ch: u32, fwd: bool, till: bool, count: usize, repeat: bool) -> Option<usize> {
        let ls = line_start(t, cur);
        let le = line_end(t, cur);
        let mut j = cur;
        let none = || { t.needs(if fwd { le } else { ls }); None };
        for n in 0..count {
            // Repeating `t`/`T` must not get stuck on the character right next to the cursor.
            let skip = till && repeat && n == 0;
            j = if fwd {
                let from = next_char(t, if skip { next_char(t, j) } else { j });
                (from..le).find(|&x| char_at(t, x) == ch).or_else(none)?
            } else {
                (ls..if skip { prev_char(t, j) } else { j }).rev().find(|&x| char_at(t, x) == ch).or_else(none)?
            };
        }
        Some(if till { if fwd { prev_char(t, j) } else { next_char(t, j) } } else { j })
    }

    /// A search from here that found nothing in this part of the document goes on in the rest of it.
    fn go_find(&mut self, out: &mut Out) {
        if let Some(Need::Find(f)) = self.need { self.need = None; out.effects.push(Effect::Find(f)); }
    }

    /// What the status says of a search that went round the end, or found nothing.
    pub fn say_found(&mut self, wrapped: Option<bool>, fwd: bool) {
        match wrapped {
            Some(false) => {}
            Some(true) => self.msg = if fwd { "search hit BOTTOM, continuing at TOP" } else { "search hit TOP, continuing at BOTTOM" }.into(),
            None => self.msg = format!("E486: Pattern not found: {}", to_s(&self.search)),
        }
    }

    /// The `count`th match of the search pattern from `from`.
    fn search_n(&mut self, t: Text, from: usize, fwd: bool, count: usize) -> Option<usize> {
        if let Some(found) = self.found.take() {
            self.say_found(found.map(|f| f.1), fwd);
            return found.map(|f| f.0);
        }
        if let Some(p) = t.part {
            let mut j = from;
            for _ in 0..count {
                // Backwards, a match may go on past the end from before the cursor.
                let next = if fwd { self.next_match(t, j + 1, true) } else if p.after && j + self.search.len() > t.len() { None } else { self.next_match(t, j, false) };
                let Some(i) = next else { self.need = Some(Need::Find(Find { from, fwd, count })); return None };
                j = i;
            }
            return Some(j);
        }
        let first = self.do_search(t, from, fwd)?;
        let mut j = first;
        for _ in 1..count {
            j = self.do_search(t, j, fwd)?;
            // shortcut: a count above the number of matches stops on the first one
            // instead of going round again (Vim's way); count the lap if that matters.
            if j == first { break; }
        }
        Some(j)
    }

    fn do_search(&mut self, t: Text, from: usize, fwd: bool) -> Option<usize> {
        let (p, word, ic) = (&self.search[..], self.search_word, self.icase(&self.search));
        let r = if fwd { find_lit(t, p, from + 1, true, word, ic) } else { find_lit(t, p, from, false, word, ic) };
        if r.is_some() { return r; }
        let r = if fwd { find_lit(t, p, 0, true, word, ic) } else { find_lit(t, p, t.len(), false, word, ic) };
        self.say_found(r.map(|_| true), fwd);
        r
    }

    /// Text objects: iw aw iW aW, quotes, and brackets. Returns [s, e).
    fn object(&self, t: Text, cur: usize, inner: bool, ch: u32) -> Option<(usize, usize)> {
        let ls = line_start(t, cur);
        let le = line_end(t, cur);
        if ch > 127 { return None; }
        let ch = ch as u16;
        match ch as u8 {
            b'w' | b'W' => {
                if cur >= le { return None; }
                let big = ch == b'W' as u16;
                let c = class(t[cur], big);
                let mut s = cur;
                while s > ls && class(t[s - 1], big) == c { s -= 1; }
                let mut e = cur;
                while e < le && class(t[e], big) == c { e += 1; }
                if !inner {
                    if c == 0 {
                        let c2 = if e < le { class(t[e], big) } else { 0 };
                        while e < le && class(t[e], big) == c2 && c2 != 0 { e += 1; }
                    } else {
                        let e0 = e;
                        while e < le && is_blank(t[e]) { e += 1; }
                        if e == e0 { while s > ls && is_blank(t[s - 1]) { s -= 1; } }
                    }
                }
                t.needs(s);
                t.needs(e);
                Some((s, e))
            }
            b'"' | b'\'' | b'`' => {
                let qs: Vec<usize> = (ls..le).filter(|&j| t[j] == ch).collect();
                t.needs(ls);
                let Some(pair) = qs.chunks(2).filter(|p| p.len() == 2).find(|p| cur <= p[1]) else { t.needs(le); return None };
                let (a, b) = (pair[0], pair[1]);
                if inner { Some((a + 1, b)) } else {
                    let mut e = b + 1;
                    while e < le && is_blank(t[e]) { e += 1; }
                    t.needs(e);
                    Some((a, e))
                }
            }
            b'(' | b')' | b'b' | b'[' | b']' | b'{' | b'}' | b'B' | b'<' | b'>' => {
                let (o, c) = match ch as u8 {
                    b'(' | b')' | b'b' => (b'(', b')'),
                    b'[' | b']' => (b'[', b']'),
                    b'<' | b'>' => (b'<', b'>'),
                    _ => (b'{', b'}'),
                };
                let (o, c) = (o as u16, c as u16);
                // Find the unmatched opener at or before the cursor.
                let mut depth = 0;
                let mut a = cur.min(t.len());
                if a < t.len() && t[a] == c { depth = 1; }
                let open = loop {
                    if a < t.len() && t[a] == o { if depth == 0 { break a; } depth -= 1; }
                    if a < t.len() && t[a] == c && !(a == cur && depth == 1) { depth += 1; }
                    if a == 0 { t.needs(0); return None; }
                    a -= 1;
                };
                let mut depth = 0;
                let mut b = open + 1;
                let close = loop {
                    if b >= t.len() { t.needs(b); return None; }
                    if t[b] == o { depth += 1; }
                    if t[b] == c { if depth == 0 { break b; } depth -= 1; }
                    b += 1;
                };
                if !inner { return Some((open, close + 1)); }
                let mut s = open + 1;
                let mut e = close;
                // A block spanning lines: keep the line breaks after `{` and before `}`.
                if s < e && is_nl(t[s]) {
                    s = skip_nl(t, s);
                    let cl = line_start(t, close);
                    if t[cl..close].iter().all(|&x| is_blank(x)) && cl >= s { e = cl; }
                }
                Some((s, e.max(s)))
            }
            _ => None,
        }
    }

    // ------------------------------------------------------------ operators

    /// Keep yanked or deleted (`del`) text in the register named with `"x`
    /// (`"A`-`"Z` append, `"_` keeps nothing). Without one, a yank goes to "0,
    /// a delete of a line or more to "1 (moving "1-"8 on to "2-"9) and a
    /// smaller one to "-. `""` then reads that register.
    fn store(&mut self, text: Vec<u16>, line: bool, del: bool, c: &Ctx, out: &mut Out) {
        if text.is_empty() { return; } // an empty change (`s` on an empty line) keeps the registers
        // shortcut: Vim also puts a delete within a line into "1 when its motion is % / ? n N { or };
        // add a flag from the motion if anyone relies on it.
        let s = match slot(self.r) {
            Some(HOLE) => return,
            Some(s) => s,
            None if !del => 0,
            None if line || text.iter().any(|&x| is_nl(x)) => { self.regs[1..=9].rotate_right(1); 1 }
            None => MINUS,
        };
        let reg = &mut self.regs[s];
        if (b'A' as u16..=b'Z' as u16).contains(&self.r) && !reg.text.is_empty() {
            // As in Vim: lines win, and lines and characters added to each other
            // keep a line break between them.
            let old = Rc::make_mut(&mut reg.text);
            if line && !reg.line { old.extend_from_slice(c.nl); }
            old.extend_from_slice(&text);
            if reg.line && !line { old.extend_from_slice(c.nl); }
            reg.line |= line;
        } else {
            *reg = Reg { text: Rc::new(text), line };
        }
        if s == CLIP { out.effects.push(Effect::Clip(with_nl(&reg.text, &[CR, LF]))); }
        self.unnamed = s;
    }

    /// The slot to put from: the register named with `"x`, else `""`. `"+`
    /// and `"*` read the clipboard, with the document's line breaks; text that
    /// ends in one goes in as whole lines, as in Vim.
    fn fetch(&mut self, c: &Ctx) -> usize {
        let s = slot(self.r).unwrap_or(self.unnamed);
        if s == CLIP && self.r != 0 {
            // shortcut: our own `"+y` of characters ending in a line break comes back as lines;
            // Vim keeps the kind in a private clipboard format.
            let text = with_nl(&(c.clip)(), c.nl);
            let line = text.last().map_or(false, |&x| is_nl(x));
            self.regs[CLIP] = Reg { text: Rc::new(text), line };
        }
        s
    }

    fn apply(&mut self, op: Op, a: usize, b: usize, kind: Kind, c: &Ctx, out: &mut Out) {
        let t = c.t;
        let (mut s, mut e) = (a.min(b), a.max(b));
        if kind == Kind::Line {
            let first = line_start(t, s);
            let last = e;
            let next = next_line(t, last); // start of the line after the range
            let e2 = next.unwrap_or(t.len());
            s = first;
            t.needs(s);
            t.needs(e2);
            if matches!(op, Op::Delete | Op::Change | Op::Yank) {
                // A linewise register always ends in a line break.
                let mut text = t[s..e2].to_vec();
                if next.is_none() { text.extend_from_slice(c.nl); }
                self.store(text, true, op != Op::Yank, c, out);
            }
            match op {
                Op::Delete => {
                    let mut cursor_line = s;
                    if next.is_none() && s > 0 {
                        // Deleting the last lines also removes the line break before them.
                        let mut p = s - 1;
                        if t[p] == LF && p > 0 && t[p - 1] == CR { p -= 1; }
                        s = p;
                        cursor_line = line_start(t, p);
                        t.needs(cursor_line);
                    }
                    out.effects.push(Effect::Edit(s, e2, Vec::new()));
                    // First non-blank of the line now at cursor_line.
                    let rest: &[u16] = if cursor_line == s { &t[e2..] } else { &t[cursor_line..s] };
                    let lead = rest.iter().take_while(|&&x| is_blank(x)).count();
                    let len = rest.iter().take_while(|&&x| !is_nl(x)).count();
                    if cursor_line == s { t.needs(e2 + len); }
                    let p = cursor_line + if lead >= len && len > 0 { len - 1 } else { lead };
                    out.effects.push(Effect::Select(p, p));
                    let n = breaks(t, first, last) + 1;
                    if n >= 3 { self.msg = format!("{} fewer lines", n); }
                }
                Op::Change => {
                    out.effects.push(Effect::Edit(s, line_end(t, last), Vec::new()));
                    out.effects.push(Effect::Select(s, s));
                    self.mode = Mode::Insert;
                }
                Op::Yank => {
                    let p = if line_start(t, c.caret) == first { clamp(t, c.caret) } else { clamp(t, a.min(b)) };
                    out.effects.push(Effect::Select(p, p));
                    let n = breaks(t, first, last) + 1;
                    if n >= 3 { self.msg = format!("{} lines yanked", n); }
                }
                Op::Indent | Op::Outdent | Op::Toggle | Op::Lower | Op::Upper => {
                    let e2 = line_end(t, last);
                    let src = &t[s..e2];
                    let new = if matches!(op, Op::Indent | Op::Outdent) { shift(src, op == Op::Indent, self.expandtab) } else { map_case(src, op) };
                    out.effects.push(Effect::Edit(s, e2, new));
                    let p = if matches!(op, Op::Indent | Op::Outdent) {
                        // First non-blank of the first line, as it reads after the shift.
                        let first_line = shift(&t[s..line_end(t, s)], op == Op::Indent, self.expandtab);
                        let l = first_line.iter().take_while(|&&x| is_blank(x)).count();
                        s + if l >= first_line.len() && !first_line.is_empty() { first_line.len() - 1 } else { l }
                    } else {
                        // The same character as before, which the case change may
                        // have moved (ß -> SS earlier in the line).
                        s + map_case(&t[s..clamp(t, a.min(b))], op).len()
                    };
                    out.effects.push(Effect::Select(p, p));
                }
            }
            return;
        }
        if kind == Kind::Incl && e < t.len() && !is_nl(t[e]) { e = next_char(t, e); }
        e = e.min(t.len());
        s = s.min(e);
        t.needs(s);
        t.needs(e);
        match op {
            Op::Delete | Op::Change => {
                self.store(t[s..e].to_vec(), false, true, c, out);
                out.effects.push(Effect::Edit(s, e, Vec::new()));
                if op == Op::Change {
                    self.mode = Mode::Insert;
                    out.effects.push(Effect::Select(s, s));
                } else {
                    // After the delete, keep the cursor on a character of the same line.
                    let at_end = e >= t.len() || is_nl(t[e]);
                    let p = if at_end && s > line_start(t, s) { prev_char(t, s) } else { s };
                    out.effects.push(Effect::Select(p, p));
                }
            }
            Op::Yank => {
                self.store(t[s..e].to_vec(), false, false, c, out);
                let p = clamp(t, s);
                out.effects.push(Effect::Select(p, p));
            }
            Op::Indent | Op::Outdent => {
                let ls = line_start(t, s);
                let le = line_end(t, e.saturating_sub(1).max(s));
                out.effects.push(Effect::Edit(ls, le, shift(&t[ls..le], op == Op::Indent, self.expandtab)));
                out.effects.push(Effect::Select(ls, ls));
            }
            Op::Toggle | Op::Lower | Op::Upper => {
                out.effects.push(Effect::Edit(s, e, map_case(&t[s..e], op)));
                let p = clamp(t, s);
                out.effects.push(Effect::Select(p, p));
            }
        }
    }

    fn put(&mut self, after: bool, n: usize, cur: usize, c: &Ctx, out: &mut Out) {
        let t = c.t;
        let s = self.fetch(c);
        let reg = &self.regs[s];
        if reg.text.is_empty() {
            self.msg = format!("E353: Nothing in register {}", if self.r == 0 { '"' } else { self.r as u8 as char });
            return;
        }
        // Lines put after a last line that has no line break get one in front
        // (and lose their trailing one).
        let at_end = reg.line && after && next_line(t, cur).is_none();
        // Refuse a paste too big to allocate (`999999p`) rather than abort the editor.
        let mut text = Vec::new();
        let size = reg.text.len().checked_mul(n).and_then(|x| x.checked_add(c.nl.len()));
        if size.map_or(true, |x| text.try_reserve_exact(x).is_err()) {
            self.msg = "E342: Out of memory!".into();
            return;
        }
        if at_end { text.extend_from_slice(c.nl); }
        for _ in 0..n { text.extend_from_slice(&reg.text); }
        if at_end {
            if text.ends_with(c.nl) { text.truncate(text.len() - c.nl.len()); }
            else if text.last().map_or(false, |&x| is_nl(x)) { text.pop(); }
        }
        if reg.line {
            let pos = if at_end { t.len() } else if after { next_line(t, cur).unwrap_or(t.len()) } else { line_start(t, cur) };
            // The cursor goes to the first non-blank of the first new line.
            let line_at = if at_end { pos + c.nl.len() } else { pos };
            let lead = text[line_at - pos..].iter().take_while(|&&x| is_blank(x)).count();
            out.effects.push(Effect::Edit(pos, pos, text));
            out.effects.push(Effect::Select(line_at + lead, line_at + lead));
        } else {
            let pos = if after && cur < line_end(t, cur) { next_char(t, cur) } else { cur };
            // On the last character put: the start of a pair if it ends in one.
            let p = pos + prev_char((&text).into(), text.len());
            out.effects.push(Effect::Edit(pos, pos, text));
            out.effects.push(Effect::Select(p, p));
        }
    }

    /// Join `joins` following lines onto the cursor's line, Vim style: leading
    /// blanks of each joined line become one space (none before `)`, after a
    /// trailing blank, or around an empty line).
    fn join(&mut self, cur: usize, joins: usize, c: &Ctx, out: &mut Out) {
        let t = c.t;
        let start = line_end(t, cur);
        let (mut ps, mut pe) = (line_start(t, cur), start); // previous line's kept content
        let mut new: Vec<u16> = Vec::new();
        let mut cursor = start;
        for n in 0..joins {
            let Some(nx) = next_line(t, ps) else { break };
            let ne = line_end(t, nx);
            let mut body = nx;
            while body < ne && is_blank(t[body]) { body += 1; }
            if n > 0 { new.extend_from_slice(&t[ps..pe]); }
            let prev_empty = pe == ps;
            let prev_blank = !prev_empty && is_blank(t[pe - 1]);
            let space = body < ne && t[body] != b')' as u16 && !prev_blank && !prev_empty;
            cursor = start + new.len();
            if space { new.push(SP); }
            ps = body;
            pe = ne;
        }
        if pe == start { return; }
        new.extend_from_slice(&t[ps..pe]);
        out.effects.push(Effect::Edit(start, pe, new));
        out.effects.push(Effect::Select(cursor, cursor));
    }

    // ------------------------------------------------------------ Visual mode

    fn vrange(&self, t: Text) -> (usize, usize) { self.ends(t, self.anchor.min(self.cur), self.anchor.max(self.cur)) }

    /// What Visual mode has selected if its ends are on the characters at `a` and `b`.
    pub fn ends(&self, t: Text, a: usize, b: usize) -> (usize, usize) {
        t.needs(b);
        if self.mode == Mode::VisualLine {
            let (s, e) = (line_start(t, a), next_line(t, b).unwrap_or(t.len()));
            t.needs(s);
            (s, e)
        } else {
            let e = if b < t.len() { if is_nl(t[b]) { skip_nl(t, b) } else { next_char(t, b) } } else { t.len() };
            (a, e)
        }
    }

    fn show_visual(&self, t: Text, out: &mut Out) {
        if t.part.is_some() { out.effects.push(Effect::Show); return; }
        let (s, e) = self.vrange(t);
        if self.cur >= self.anchor { out.effects.push(Effect::Select(s, e)); } else { out.effects.push(Effect::Select(e, s)); }
    }

    /// `'<` and `'>`, for the command line.
    fn mark(&mut self) {
        self.last_visual = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        self.marked = true;
    }

    fn leave_visual(&mut self, c: &Ctx, out: &mut Out) {
        let t = c.t;
        self.mark();
        self.mode = Mode::Normal;
        let p = clamp(t, self.cur);
        out.effects.push(Effect::Select(p, p));
    }

    /// `>` or `<`: shift the selection's lines and, unlike Vim, stay in Visual
    /// mode with the same text selected, so the key can be repeated.
    fn shift_visual(&mut self, indent: bool, t: Text, out: &mut Out) {
        let (a, b) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        let (s, e) = (line_start(t, a), next_line(t, b).unwrap_or(t.len()));
        let spaces = self.expandtab;
        // Only a line's start changes, so a position keeps its distance from the
        // line's end, or goes to the line's start if its character was removed.
        let moved = |p: usize| {
            let le = line_end(t, p);
            let start = shift(&t[s..line_start(t, p)], indent, spaces).len();
            shift(&t[s..le], indent, spaces).len().saturating_sub(le - p).max(start)
        };
        let new = shift(&t[s..e], indent, spaces);
        (self.anchor, self.cur) = (moved(self.anchor), moved(self.cur));
        // Whole lines, so they are all `vrange` needs to see.
        let (x, y) = self.vrange((&new).into());
        self.anchor += s;
        self.cur += s;
        self.want_col = None;
        self.mark();
        out.effects.push(Effect::Edit(s, e, new));
        if t.part.is_some() { out.effects.push(Effect::Show); return; }
        out.effects.push(if self.cur >= self.anchor { Effect::Select(s + x, s + y) } else { Effect::Select(s + y, s + x) });
    }

    fn visual(&mut self, k: &[u16], c: &Ctx, out: &mut Out) -> Option<bool> {
        let t = c.t;
        let mut i = 0;
        let mut count = parse_count(k, &mut i);
        if let Err(r) = self.reg_prefix(k, &mut i, &mut count) { return r; }
        if i >= k.len() { return None; }
        let key = k[i];
        let n = count.unwrap_or(1);
        self.cur = self.cur.min(t.len());
        self.anchor = self.anchor.min(t.len());

        // Text object selects it.
        if key == b'i' as u16 || key == b'a' as u16 {
            let Some(&ch) = k.get(i + 1) else { return None };
            if let Some((s, e)) = self.object(t, self.cur, key == b'i' as u16, ch as u32) {
                if e > s { (self.anchor, self.cur, self.far) = (s, prev_char(t, e), false); }
            }
            self.show_visual(t, out);
            return Some(false);
        }
        match parse_motion(k, i, false) {
            Parse::More => return None,
            Parse::Done(m, _) => {
                if let Some(n) = file_line(m, k, count).filter(|_| t.part.is_some()) {
                    self.want_col = None;
                    out.effects.push(Effect::Line(n));
                    return Some(false);
                }
                if let Some((_, b, _)) = self.motion(m, t, self.cur, n, count, false) { self.cur = clamp(t, b); t.needs(self.cur); }
                if self.need.is_some() { self.go_find(out); return Some(false); }
                self.show_visual(t, out);
                return Some(false);
            }
            Parse::Bad => {}
        }
        if key > 127 { return Some(false); }
        if self.far && b"dDxXcCsSRyYuU~><JpPr".contains(&(key as u8)) { self.need = Some(Need::Selection); }
        let (a, b) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        let line = self.mode == Mode::VisualLine;
        let kind = if line { Kind::Line } else { Kind::Incl };
        let op = match key as u8 {
            b'd' | b'x' => Some(Op::Delete),
            b'c' | b's' => Some(Op::Change),
            b'y' => Some(Op::Yank),
            b'~' => Some(Op::Toggle),
            b'u' => Some(Op::Lower),
            b'U' => Some(Op::Upper),
            _ => None,
        };
        if let Some(op) = op {
            self.mark();
            self.mode = Mode::Normal;
            self.apply(op, a, b, kind, c, out);
            return Some(false);
        }
        match key as u8 {
            b'D' | b'X' | b'Y' | b'C' | b'S' | b'R' => {
                let op = match key as u8 { b'Y' => Op::Yank, b'D' | b'X' => Op::Delete, _ => Op::Change };
                self.mark();
                self.mode = Mode::Normal;
                self.apply(op, a, b, Kind::Line, c, out);
            }
            b'>' | b'<' => self.shift_visual(key == b'>' as u16, t, out),
            b'o' | b'O' if t.part.is_some() => out.effects.push(Effect::Swap),
            b'o' | b'O' => { core::mem::swap(&mut self.anchor, &mut self.cur); self.show_visual(t, out); }
            b'v' | b'V' => {
                let want = if key == b'v' as u16 { Mode::Visual } else { Mode::VisualLine };
                if self.mode == want { self.leave_visual(c, out); } else { self.mode = want; self.show_visual(t, out); }
            }
            b'J' => {
                self.mark();
                self.mode = Mode::Normal;
                self.join(a, breaks(t, a, b).max(1), c, out);
            }
            b'p' | b'P' => {
                let from = self.fetch(c);
                if self.regs[from].text.is_empty() {
                    // Vim deletes the selection anyway; keep it, as Ctrl+V does with no text on the clipboard.
                    self.msg = format!("E353: Nothing in register {}", if self.r == 0 { '"' } else { self.r as u8 as char });
                    return Some(false);
                }
                let (s, e) = self.vrange(t);
                let old = t[s..e].to_vec();
                let mut ins = self.regs[from].text.to_vec();
                if line && !self.regs[from].line { ins.extend_from_slice(c.nl); }
                // A last line with no line break doesn't get one.
                let ends_nl = |v: &[u16]| v.last().map_or(false, |&x| is_nl(x));
                if line && !ends_nl(&old) && ends_nl(&ins) { ins.truncate(ins.len() - if ins.ends_with(&[CR, LF]) { 2 } else { 1 }); }
                self.mode = Mode::Normal;
                out.effects.push(Effect::Edit(s, e, ins));
                out.effects.push(Effect::Select(s, s));
                // The replaced text goes where a delete without a register would.
                self.r = 0;
                self.store(old, line, true, c, out);
            }
            b'r' => {
                let Some((r, _)) = key_char(k, i + 1) else { return None };
                let (s, e) = self.vrange(t);
                self.mode = Mode::Normal;
                out.effects.push(Effect::Edit(s, e, replace_chars(&t[s..e], &units(r))));
                out.effects.push(Effect::Select(s, s));
            }
            b':' => {
                self.mark();
                self.mode = Mode::Normal;
                let p = clamp(t, self.cur);
                out.effects.push(Effect::Select(p, p));
                self.cmdline = Some((key, "'<,'>".encode_utf16().collect()));
            }
            _ => {}
        }
        Some(false)
    }

    // ------------------------------------------------------------ command line

    fn cmdline_key(&mut self, k: u16, c: &Ctx, out: &mut Out) {
        let Some((p, buf)) = self.cmdline.as_mut() else { return };
        let p = *p;
        match k {
            ESC => { self.cmdline = None; self.cmd_op = None; }
            BS if buf.is_empty() => { self.cmdline = None; self.cmd_op = None; }
            BS => { let n = prev_char((&*buf).into(), buf.len()); buf.truncate(n); }
            x if x == ctrl(b'U') => buf.clear(),
            CR => {
                let line = core::mem::take(buf);
                self.cmdline = None;
                if p == b':' as u16 { self.ex(&to_s(&line), c, out); } else { self.run_search(line, p == b'/' as u16, c, out); }
            }
            x if x >= 0xF700 && x <= K_END => {}
            x if x < 32 => {}
            x => buf.push(x),
        }
    }

    fn run_search(&mut self, pat: Vec<u16>, fwd: bool, c: &Ctx, out: &mut Out) {
        let t = c.t;
        if !pat.is_empty() { self.search = pat; }
        self.search_fwd = fwd;
        self.search_word = false;
        let op = self.cmd_op.take();
        let cur = clamp(t, c.caret);
        if self.search.is_empty() { self.msg = "E35: No previous regular expression".into(); return; }
        let Some(j) = self.search_n(t, cur, fwd, op.map_or(1, |o| o.1)) else {
            if op.is_none() { self.go_find(out); }
            return;
        };
        match op {
            Some((op, _)) => {
                self.apply(op, cur, j, Kind::Excl, c, out);
            }
            None => out.effects.push(Effect::Select(j, j)),
        }
    }

    fn ex(&mut self, line: &str, c: &Ctx, out: &mut Out) {
        let t = c.t;
        // Line numbers count from the top of the document, so work them out
        // only for a command that uses them (not for `:w`, say).
        let (here_n, total_n) = (OnceCell::new(), OnceCell::new());
        let here = || *here_n.get_or_init(|| match t.part { Some(p) => p.line(At::Caret), None => line_of(t, clamp(t, c.caret)) });
        let total = || *total_n.get_or_init(|| match t.part { Some(p) => p.line(At::Last) + 1, None => line_count(t) });
        let s = line.trim_start_matches(':').trim();
        // Range: %, '<,'>, or addresses (N, ., $, with +N/-N) separated by a
        // comma. Addresses are 0-based lines; one past the end means the last.
        let b = s.as_bytes();
        let mut i = 0;
        let num = |i: &mut usize| {
            let st = *i;
            while *i < b.len() && b[*i].is_ascii_digit() { *i += 1; }
            (*i > st).then(|| s[st..*i].parse::<usize>().unwrap_or(usize::MAX))
        };
        let addr = |i: &mut usize| -> Option<usize> {
            let mut base = match b.get(*i) {
                Some(b'.') => { *i += 1; Some(here()) }
                Some(b'$') => { *i += 1; Some(total() - 1) }
                _ => num(i).map(|n| n.saturating_sub(1)),
            };
            while let Some(&sign @ (b'+' | b'-')) = b.get(*i) {
                *i += 1;
                let n = num(i).unwrap_or(1);
                let v = base.unwrap_or_else(|| here());
                base = Some(if sign == b'+' { v.saturating_add(n) } else { v.saturating_sub(n) });
            }
            base
        };
        let range: Option<(usize, usize)> = if s == "$" {
            // Its number may not be known yet, but that isn't needed to go there.
            i = 1; Some((usize::MAX, usize::MAX))
        } else if s.starts_with('%') {
            i = 1; Some((0, usize::MAX))
        } else if s.starts_with("'<,'>") {
            i = 5;
            Some(match t.part { Some(p) => (p.line(At::From), p.line(At::To)), None => (line_of(t, self.last_visual.0), line_of(t, self.last_visual.1)) })
        } else {
            match addr(&mut i) {
                None => None,
                Some(a) => {
                    if b.get(i) == Some(&b',') { i += 1; let e = addr(&mut i).unwrap_or(a); Some((a.min(e), a.max(e))) } else { Some((a, a)) }
                }
            }
        };
        let here_range = || (here(), here());
        let rest = s[i..].trim();
        // Command name: letters plus an optional "!". "s" takes any delimiter right after it.
        let (name, arg) = if rest.starts_with('s') && !rest[1..].starts_with(|ch: char| ch.is_ascii_alphabetic()) {
            ("s", &rest[1..])
        } else {
            let mut p = rest.find(|ch: char| !ch.is_ascii_alphabetic()).unwrap_or(rest.len());
            if rest[p..].starts_with('!') { p += 1; }
            (&rest[..p], rest[p..].trim_start())
        };
        match name {
            "" => {
                if let Some((_, l)) = range {
                    if t.part.is_some() { out.effects.push(Effect::Line(l)); return; }
                    let p = first_nonblank(t, line_index(t, l));
                    out.effects.push(Effect::Select(p, p));
                }
            }
            "w" | "w!" | "write" | "update" | "up" => out.effects.push(Effect::Save),
            "q" | "quit" | "qa" | "qall" | "clo" | "close" => out.effects.push(Effect::Quit(false)),
            "q!" | "quit!" | "qa!" | "qall!" => out.effects.push(Effect::Quit(true)),
            "wq" | "wq!" | "x" | "x!" | "xit" | "exit" | "wqa" | "xa" => out.effects.push(Effect::SaveQuit),
            "noh" | "nohlsearch" => {}
            "set" | "se" => self.set(arg, out),
            "d" | "de" | "del" | "delete" | "y" | "ya" | "yank" => {
                let (a, b2) = range.unwrap_or_else(here_range);
                let op = if name.starts_with('d') { Op::Delete } else { Op::Yank };
                let (sa, sb) = (line_index(t, a), line_index(t, b2));
                if t.part.is_some_and(|p| p.hit().is_some()) { self.need = Some(Need::Lines(a, b2)); return; }
                self.apply(op, sa, sb, Kind::Line, &Ctx { caret: sa, ..*c }, out);
            }
            "s" | "substitute" => self.substitute(arg, range.unwrap_or_else(here_range), c, out),
            "h" | "help" => self.msg = "Vim keys: see the README. To turn them off, delete plugins\\vim.dll.".into(),
            _ => self.msg = format!("E492: Not an editor command: {}", s),
        }
    }

    /// `:s/pat/rep/[g]` with literal text (no regular expressions).
    fn substitute(&mut self, arg: &str, (first, last): (usize, usize), c: &Ctx, out: &mut Out) {
        let t = c.t;
        let w: Vec<u16> = arg.encode_utf16().collect();
        if w.is_empty() { self.msg = "E35: No previous regular expression".into(); return; }
        let d = w[0];
        if is_word(d) || d == SP { self.msg = "E146: Regular expressions can't be delimited by letters".into(); return; }
        let mut parts: Vec<Vec<u16>> = vec![Vec::new()];
        let mut j = 1;
        while j < w.len() {
            if w[j] == b'\\' as u16 && j + 1 < w.len() && w[j + 1] == d { parts.last_mut().unwrap().push(d); j += 2; continue; }
            if w[j] == d && parts.len() < 3 { parts.push(Vec::new()); j += 1; continue; }
            parts.last_mut().unwrap().push(w[j]);
            j += 1;
        }
        let pat = if parts[0].is_empty() { self.search.clone() } else { parts[0].clone() };
        let rep = parts.get(1).cloned().unwrap_or_default();
        let global = parts.get(2).map_or(false, |f| f.contains(&(b'g' as u16)));
        if pat.is_empty() { self.msg = "E35: No previous regular expression".into(); return; }
        self.search = pat.clone();
        self.search_word = false;
        if t.part.is_some() { out.effects.push(Effect::Substitute { first, last, with: rep, all: global }); return; }
        let ic = self.icase(&pat);
        let s = line_index(t, first);
        let e = line_end(t, line_index(t, last));
        let mut new = Vec::with_capacity(e - s);
        let (mut n, mut lines) = (0usize, 0usize);
        // The cursor goes to the start of the last changed line, in the new text.
        let mut cursor = s;
        let mut ls = s;
        loop {
            let le = line_end(t, ls);
            let line_at = s + new.len();
            let mut i = ls;
            let mut hit = false;
            while let Some(p) = find_lit((&t[..le]).into(), &pat, i, true, false, ic) {
                new.extend_from_slice(&t[i..p]);
                new.extend_from_slice(&rep);
                i = p + pat.len();
                n += 1;
                hit = true;
                if !global { break; }
            }
            new.extend_from_slice(&t[i..le]);
            if hit { lines += 1; cursor = line_at; }
            if le >= e { break; }
            let nx = skip_nl(t, le);
            new.extend_from_slice(&t[le..nx]);
            ls = nx;
        }
        if n == 0 { self.msg = format!("E486: Pattern not found: {}", to_s(&pat)); return; }
        out.effects.push(Effect::Edit(s, e, new));
        out.effects.push(Effect::Select(cursor, cursor));
        self.say_replaced(n, lines);
    }

    pub fn say_replaced(&mut self, n: usize, lines: usize) {
        if lines > 1 || n > 1 { self.msg = format!("{} substitution{} on {} line{}", n, if n == 1 { "" } else { "s" }, lines, if lines == 1 { "" } else { "s" }); }
    }
}

/// Add or remove one level of indent (a tab, or up to 4 spaces: n7e pad's tabs
/// are 4 columns wide) on each non-empty line. `spaces`: add 4 spaces, not a tab.
fn shift(src: &[u16], indent: bool, spaces: bool) -> Vec<u16> {
    let mut out = Vec::with_capacity(src.len() + 16);
    let mut i = 0;
    let mut at_start = true;
    while i < src.len() {
        let ch = src[i];
        if at_start {
            at_start = false;
            let empty = is_nl(ch);
            if indent {
                if !empty { if spaces { out.extend_from_slice(&[SP; 4]) } else { out.push(TAB) } }
            } else if ch == TAB {
                i += 1;
                continue;
            } else {
                let mut n = 0;
                while i < src.len() && src[i] == SP && n < 4 { i += 1; n += 1; }
                if n < 4 && i < src.len() && src[i] == TAB { i += 1; }
                continue;
            }
        }
        out.push(ch);
        if is_nl(ch) && !(ch == CR && i + 1 < src.len() && src[i + 1] == LF) { at_start = true; }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Not between the two halves of a surrogate pair.
    pub fn whole(t: &[u16], i: usize) -> bool { i == 0 || i >= t.len() || !(is_low(t[i]) && is_high(t[i - 1])) }

    /// A stand-in for the edit control: applies effects to a Vec, checking
    /// that each one is in bounds and leaves surrogate pairs whole.
    /// `clip` stands in for the Windows clipboard.
    pub struct Buf { pub t: Vec<u16>, pub caret: usize, pub anchor: usize, pub v: Vim, pub saved: bool, quit: Option<bool>, pub clip: Vec<u16> }

    impl Buf {
        pub fn new(s: &str) -> Buf { Buf { t: s.encode_utf16().collect(), caret: 0, anchor: 0, v: Vim::new(), saved: false, quit: None, clip: Vec::new() } }
        pub fn text(&self) -> String { String::from_utf16_lossy(&self.t) }
        pub fn key(&mut self, k: u16) {
            let nl: Vec<u16> = vec![LF];
            let out = self.v.feed(k, &Ctx { t: (&self.t).into(), caret: self.caret, nl: &nl, page: 20, clip: &|| self.clip.clone() });
            if out.pass {
                match k {
                    BS => { let p = prev_char((&self.t).into(), self.caret); self.t.drain(p..self.caret); self.caret = p; }
                    CR => { self.t.insert(self.caret, LF); self.caret += 1; }
                    // Caret keys, the clipboard and undo aren't modelled here.
                    0x03 | 0x16 | 0x18 | 0x1A | 0xF700..=K_END => {}
                    _ => { self.t.insert(self.caret, k); self.caret += 1; }
                }
                self.anchor = self.caret;
            }
            for e in out.effects {
                match e {
                    Effect::Edit(s, e, txt) => {
                        assert!(s <= e && e <= self.t.len(), "edit {s}..{e} outside 0..{}", self.t.len());
                        assert!(whole(&self.t, s) && whole(&self.t, e), "edit {s}..{e} splits a surrogate pair");
                        let n = txt.len();
                        self.t.splice(s..e, txt);
                        self.caret = s + n;
                        self.anchor = self.caret;
                    }
                    Effect::Select(a, c) => {
                        assert!(a <= self.t.len() && c <= self.t.len(), "selection {a}..{c} outside 0..{}", self.t.len());
                        assert!(whole(&self.t, a) && whole(&self.t, c), "selection {a}..{c} splits a surrogate pair");
                        self.anchor = a;
                        self.caret = c;
                    }
                    Effect::Replay(keys) => { self.v.replaying = true; for k in keys { self.key(k); } self.v.replaying = false; }
                    Effect::Save => self.saved = true,
                    Effect::Quit(f) => self.quit = Some(f),
                    Effect::SaveQuit => { self.saved = true; self.quit = Some(false); }
                    Effect::Clip(t) => self.clip = t,
                    _ => {}
                }
            }
        }
        fn keys(&mut self, s: &str) { for k in typed(s) { self.key(k); } }
        fn at(&self) -> usize { self.caret }
    }

    /// The keys for `s`, where `<Esc>`, `<CR>` and the like are one.
    pub fn typed(s: &str) -> Vec<u16> {
            let mut out = Vec::new();
            let mut it = s.chars().peekable();
            while let Some(ch) = it.next() {
                if ch == '<' {
                    let rest: String = it.clone().take_while(|&c| c != '>').collect();
                    let code = match rest.as_str() { "Esc" => Some(ESC), "CR" => Some(CR), "BS" => Some(BS), "C-r" => Some(ctrl(b'R')), _ => None };
                    if let Some(c) = code { for _ in 0..=rest.len() { it.next(); } out.push(c); continue; }
                }
                let mut b = [0u16; 2];
                out.extend_from_slice(ch.encode_utf16(&mut b));
            }
            out
    }

    fn run(text: &str, keys: &str) -> Buf { let mut b = Buf::new(text); b.keys(keys); b }

    #[test] fn visual_follows_a_selection_changed_elsewhere() {
        // Vj, then another plugin moves those lines below "z" and selects them.
        let mut b = run("a\nb\nc\nz\n", "Vj");
        assert_eq!((b.anchor, b.caret), (0, 4));
        b.t = "c\nz\na\nb\n".encode_utf16().collect();
        b.v.follow_selection((&b.t).into(), 4, 8);
        b.keys("d");
        assert_eq!(b.text(), "c\nz\n");
        // Unchanged, it keeps its own anchor and cursor.
        let mut b = run("one two", "wvl");
        let (a, c) = (b.anchor, b.caret);
        b.v.follow_selection((&b.t).into(), a, c);
        b.keys("d");
        assert_eq!(b.text(), "one o");
    }

    #[test] fn hjkl_and_counts() {
        let b = run("hello\nworld\n", "3l");
        assert_eq!(b.at(), 3);
        let b = run("hello\nworld\n", "jl");
        assert_eq!(b.at(), 7);
        let b = run("hello\nworld\n", "$");
        assert_eq!(b.at(), 4);
        let b = run("hello\nhi\nworld", "$jj");
        assert_eq!(b.at(), 13); // $ sticks to line end
        let b = run("hello", "10l");
        assert_eq!(b.at(), 4);
    }

    #[test] fn words() {
        let b = run("foo bar.baz  qux", "w");
        assert_eq!(b.at(), 4);
        let b = run("foo bar.baz  qux", "ww");
        assert_eq!(b.at(), 7);
        let b = run("foo bar.baz  qux", "W W");
        assert_eq!(b.at(), 13);
        let b = run("foo bar", "$b");
        assert_eq!(b.at(), 4);
        let b = run("foo bar", "e");
        assert_eq!(b.at(), 2);
        let b = run("foo\n\nbar", "w");
        assert_eq!(b.at(), 4); // stops on the empty line
    }

    #[test] fn delete_ops() {
        assert_eq!(run("foo bar baz", "dw").text(), "bar baz");
        assert_eq!(run("foo bar baz", "2dw").text(), "baz");
        assert_eq!(run("foo bar\nnext", "wdw").text(), "foo \nnext");
        assert_eq!(run("foo bar baz", "d$").text(), "");
        assert_eq!(run("foo bar baz", "wD").text(), "foo ");
        assert_eq!(run("abc", "x").text(), "bc");
        assert_eq!(run("abc", "$X").text(), "ac");
        assert_eq!(run("a(b c)d", "fbdi(").text(), "a()d");
        assert_eq!(run("a(b c)d", "fbda(").text(), "ad");
        assert_eq!(run("say \"hi there\" ok", "fhdi\"").text(), "say \"\" ok");
        assert_eq!(run("one two three", "wdiw").text(), "one  three");
        assert_eq!(run("one two three", "wdaw").text(), "one three");
        assert_eq!(run("abcdef", "dfd").text(), "ef");
        assert_eq!(run("abcdef", "dtd").text(), "def");
    }

    #[test] fn line_ops() {
        assert_eq!(run("a\nb\nc\n", "dd").text(), "b\nc\n");
        assert_eq!(run("a\nb\nc", "Gdd").text(), "a\nb");
        assert_eq!(run("a\nb\nc\n", "2dd").text(), "c\n");
        assert_eq!(run("a\nb\nc\n", "jdj").text(), "a\n");
        assert_eq!(run("a\nb\nc", "yyp").text(), "a\na\nb\nc");
        assert_eq!(run("a\nb\nc", "GyyP").text(), "a\nb\nc\nc");
        assert_eq!(run("a\nb\nc", "Gyyp").text(), "a\nb\nc\nc");
        assert_eq!(run("a\nb\nc", "ddp").text(), "b\na\nc");
        assert_eq!(run("x\n  a\nb", "j>>").text(), "x\n\t  a\nb");
        assert_eq!(run("\tx\n\ty", "<j").text(), "x\ny");
        assert_eq!(run("      x\n  \ty", "<j").text(), "  x\ny", "at most 4 spaces, or fewer and a tab");
        assert_eq!(run("a\r\nb\r\nc", "dd").text(), "b\r\nc");
    }

    /// With the host's tabs_to_spaces (Vim's 'expandtab'), `>` indents with 4
    /// spaces in front of whatever is there already; `<` takes them off again.
    /// `r<Tab>` writes spaces.
    #[test] fn expandtab_indents_with_spaces() {
        let et = |text: &str, keys: &str| { let mut b = Buf::new(text); b.v.expandtab = true; b.keys(keys); b };
        let b = et("x\n  a\nb", "j>>");
        assert_eq!((b.text().as_str(), b.at()), ("x\n      a\nb", 8), "the cursor on the first non-blank");
        assert_eq!(et("a\n\tb\n\nc", ">2j").text(), "    a\n    \tb\n\nc", "not an empty line; a tab stays");
        assert_eq!(et("a\nb", "Vj>").text(), "    a\n    b");
        assert_eq!(et("a\r\nb", ">j").text(), "    a\r\n    b");
        assert_eq!(et("x", ">>.").text(), "        x");
        assert_eq!(et("x", ">><<").text(), "x");
        // r<Tab> is Vim's R<Tab><Esc>: spaces to the next tab stop, the cursor on the last.
        let b = et("abcd", "lr\t");
        assert_eq!((b.text().as_str(), b.at()), ("a   cd", 3));
        assert_eq!(et("abcdef", "l2r\t").text(), "a       def", "a whole stop for each further character");
        assert_eq!(et("中ab", "lr\t").text(), "中  b", "a wide character is two columns");
        assert_eq!(et("\tab", "lr\t").text(), "\t    b", "a tab to its stop");
        assert_eq!(et("abcd", "lr\tl.").text(), "a       d");
        assert_eq!(et("ab", "vr\t").text(), "\tb", "Visual r writes a tab, as in Vim");
        assert_eq!(run("abcd", "r\t").text(), "\tbcd", "without expandtab, a tab");
    }

    /// `>` and `<` in Visual mode keep the lines selected, so they repeat (#1).
    #[test] fn visual_indent_keeps_the_selection() {
        let sel = |b: &Buf| (b.text(), b.anchor, b.caret, b.v.mode);
        // Linewise: the whole lines, indent included, also backwards and with CRLF.
        assert_eq!(sel(&run("a\nb\nc", "Vj>")), ("\ta\n\tb\nc".into(), 0, 6, Mode::VisualLine));
        assert_eq!(sel(&run("a\nb\nc", "Vj>>")), ("\t\ta\n\t\tb\nc".into(), 0, 8, Mode::VisualLine));
        assert_eq!(sel(&run("a\r\nb\r\nc", "jVk><")), ("a\r\nb\r\nc".into(), 6, 0, Mode::VisualLine));
        assert_eq!(sel(&run("x\na\nb", "jVj>")), ("x\n\ta\n\tb".into(), 2, 7, Mode::VisualLine), "the last line, with no break");
        // Characterwise: the same characters, moved with the text.
        assert_eq!(sel(&run("abc\ndef", "lvj>")), ("\tabc\n\tdef".into(), 2, 8, Mode::Visual));
        assert_eq!(sel(&run("abc\ndef", "jlvk>")), ("\tabc\n\tdef".into(), 8, 2, Mode::Visual));
        // On indentation that goes: the line's first character, a pair whole.
        assert_eq!(sel(&run("\t😀\n\tb", "jvk<")), ("😀\nb".into(), 4, 0, Mode::Visual));
        assert_eq!(sel(&run("\t😀b", "v<")), ("😀b".into(), 0, 2, Mode::Visual));
        // A mouse selection of "a\r\n": its last character is the LF.
        let mut b = Buf::new("a\r\nb");
        (b.anchor, b.caret) = (0, 3);
        b.v.mouse_select(0, 3);
        b.keys(">>");
        assert_eq!(sel(&b), ("\t\ta\r\nb".into(), 2, 5, Mode::Visual));
        // What follows acts on the lines as they are now.
        assert_eq!(run("a\nb\nc", "Vj>d").text(), "c");
        assert_eq!(run("a\nb\nc", "Vj><Esc>:'<,'>d<CR>").text(), "c");
        let b = run("abc\ndef\nghi", "lv>j");
        assert_eq!((b.anchor, b.caret), (2, 8), "j keeps the column the cursor moved to");
        // Still not a change for `.`, which repeats the last Normal mode one.
        assert_eq!(run("abc\nd", "xV><Esc>.").text(), "\tc\nd");
    }

    #[test] fn change_and_insert() {
        assert_eq!(run("foo bar", "cwbaz<Esc>").text(), "baz bar");
        assert_eq!(run("foo bar", "ccnew<Esc>").text(), "new");
        assert_eq!(run("foo", "Ax<Esc>").text(), "foox");
        assert_eq!(run("foo", "Ix<Esc>").text(), "xfoo");
        assert_eq!(run("foo", "ax<Esc>").text(), "fxoo");
        assert_eq!(run("a\nb", "onew<Esc>").text(), "a\nnew\nb");
        assert_eq!(run("a\nb", "jOnew<Esc>").text(), "a\nnew\nb");
        let b = run("foo", "Ax<Esc>");
        assert_eq!(b.at(), 3);
        assert_eq!(b.v.mode, Mode::Normal);
        assert_eq!(run("abc", "rX").text(), "Xbc");
        assert_eq!(run("abc", "2rX").text(), "XXc");
        assert_eq!(run("abc", "~~").text(), "ABc");
        assert_eq!(run("abc def", "gUiw").text(), "ABC def");
        assert_eq!(run("ab", "sX<Esc>").text(), "Xb");
    }

    #[test] fn join() {
        assert_eq!(run("a\n  b\nc", "J").text(), "a b\nc");
        assert_eq!(run("a\nb\nc", "3J").text(), "a b c");
        assert_eq!(run("a\n\nc", "J").text(), "a\nc");
    }

    #[test] fn dot_repeat() {
        assert_eq!(run("a b c d", "dw..").text(), "d");
        assert_eq!(run("x\ny\nz", "Ahi<Esc>j.").text(), "xhi\nyhi\nz");
        assert_eq!(run("aaaa", "x2.").text(), "a");
    }

    #[test] fn replace_mode() {
        let mut b = run("abcdef", "lR");
        assert_eq!((b.v.mode, b.v.status().as_str()), (Mode::Replace, "-- REPLACE --"));
        b.keys("xy<Esc>");
        assert_eq!((b.text().as_str(), b.at(), b.v.mode), ("axydef", 2, Mode::Normal));
        // Past the line's end it appends, and never takes a line break.
        let b = run("ab\ncd", "lRxyz<Esc>");
        assert_eq!((b.text().as_str(), b.at()), ("axyz\ncd", 3));
        // Enter adds a line break; what follows overwrites the rest of the line.
        let b = run("abcd", "lR<CR>x<Esc>");
        assert_eq!((b.text().as_str(), b.at()), ("a\nxcd", 2));
        // Backspace puts back what was overwritten, then only moves left.
        let b = run("abcd", "lRxy<BS><BS><BS><Esc>");
        assert_eq!((b.text().as_str(), b.at()), ("abcd", 0));
        assert_eq!(run("ab", "Rxyz<BS><Esc>").text(), "xy");
        assert_eq!(run("ab", "R<CR><BS><Esc>").text(), "ab");
        // A count types the text again, overwriting as it goes.
        let b = run("abcdefgh", "3Rab<Esc>");
        assert_eq!((b.text().as_str(), b.at()), ("abababgh", 5));
        assert_eq!(run("abc\nd", "2Rxy<Esc>").text(), "xyxy\nd");
        // A typed line break is repeated too, and Backspace takes it out again.
        let b = run("abcdef", "2Rx<CR><Esc>");
        assert_eq!((b.text().as_str(), b.at()), ("x\nx\ncdef", 4));
        assert_eq!(run("abcd", "lRx<CR>y<BS><BS><BS><Esc>").text(), "abcd");
        // `.` repeats it, count and all.
        assert_eq!(run("abcd efgh", "Rxy<Esc>w.").text(), "xycd xygh");
        assert_eq!(run("abcdefgh ijklmnop", "2Rx<Esc>w.").text(), "xxcdefgh xxklmnop");
        // A surrogate pair is one character, both typed and overwritten.
        assert_eq!(run("😁b", "R😀<Esc>").text(), "😀b");
        assert_eq!(run("😁b", "R😀<BS><Esc>").text(), "😁b");
        // Tab with expandtab: spaces to the next stop, each overwriting a character.
        let mut b = Buf::new("abcdef");
        b.v.expandtab = true;
        b.keys("lR\t<Esc>");
        assert_eq!(b.text(), "a   ef");
    }

    #[test] fn visual() {
        assert_eq!(run("hello world", "vlld").text(), "lo world");
        assert_eq!(run("hello world", "wvey0P").text(), "worldhello world");
        assert_eq!(run("a\nb\nc", "Vjd").text(), "c");
        assert_eq!(run("hello", "vlU").text(), "HEllo");
        assert_eq!(run("one two", "wviwcX<Esc>").text(), "one X");
    }

    #[test] fn registers() {
        // Named registers; "" reads the one written last.
        assert_eq!(run("a\nb", "\"ayyj\"byy\"ap").text(), "a\nb\na");
        assert_eq!(run("a\nb", "\"ayyj\"byyp").text(), "a\nb\nb");
        assert_eq!(run("a\nb\nc\nd\ne", "2\"a2yyG\"ap").text(), "a\nb\nc\nd\ne\na\nb\nc\nd", "counts before and after multiply");
        // Upper case appends; lines and characters keep a line break between them.
        assert_eq!(run("a\nb\nc", "\"ayyj\"Ayy\"ap").text(), "a\nb\na\nb\nc");
        assert_eq!(run("foo bar", "\"aywW\"Ayw$\"ap").text(), "foo barfoo bar");
        assert_eq!(run("ab\ncd", "\"aylj\"Ayy\"aP").text(), "ab\na\ncd\ncd");
        assert_eq!(run("a\nb\nc", "\"Add.\"ap").text(), "c\na\nb", ". repeats with the register");
        // "0 keeps the last yank, "1-"9 the last deletes of lines, "- smaller ones.
        assert_eq!(run("a\nb\nc", "yyjdd\"0p").text(), "a\nc\na");
        assert_eq!(run("a\nb\nc\nd", "dddd\"2p").text(), "c\na\nd");
        assert_eq!(run("ab\ncd", "ddx\"1p\"-p").text(), "d\nacb");
        // "_ keeps nothing.
        assert_eq!(run("a\nb", "yyj\"_ddp").text(), "a\na");
        // Visual mode: the replaced text goes to "- (or "1), so p then swaps.
        assert_eq!(run("one two", "viw\"ay$\"ap").text(), "one twoone");
        assert_eq!(run("one two", "\"ayiwwviw\"ap0P").text(), "twoone one");
        let b = run("abc", "\"bp");
        assert_eq!((b.text().as_str(), b.v.msg.as_str()), ("abc", "E353: Nothing in register b"));
    }

    /// "+ and "* are the Windows clipboard, which has CRLF line breaks.
    #[test] fn clipboard_registers() {
        let mut b = Buf::new("one\ntwo");
        b.keys("\"+yj");
        assert_eq!(String::from_utf16_lossy(&b.clip), "one\r\ntwo\r\n");
        b.clip = "x\r\ny\r\n".encode_utf16().collect();
        b.keys("\"*p");
        assert_eq!(b.text(), "one\nx\ny\ntwo", "ends in a line break: whole lines, in the document's line breaks");
        b.clip = "z".encode_utf16().collect();
        b.keys("\"+P");
        assert_eq!(b.text(), "one\nzx\ny\ntwo");
        // p reads what "+y last yanked, as Vim does, not the clipboard again.
        let mut b = Buf::new("a\nb");
        b.keys("\"+yy");
        b.clip = "other".encode_utf16().collect();
        b.keys("jp");
        assert_eq!(b.text(), "a\nb\na");
        b.clip.clear();
        b.keys("\"+p");
        assert_eq!((b.text().as_str(), b.v.msg.as_str()), ("a\nb\na", "E353: Nothing in register +"));
    }

    /// In Visual mode Ctrl+C, Ctrl+X and Ctrl+V are `"+y`, `"+d` and `"+p`, and
    /// Ctrl+Z undoes; each goes back to Normal mode.
    #[test] fn clipboard_keys_in_visual_mode() {
        let clip = |b: &Buf| String::from_utf16_lossy(&b.clip);
        let mut b = Buf::new("one two\nthree");
        b.keys("wve\u{3}");
        assert_eq!((clip(&b).as_str(), b.v.mode, b.at()), ("two", Mode::Normal, 4), "Ctrl+C");
        b.keys("$p");
        assert_eq!(b.text(), "one twotwo\nthree", "p puts what Ctrl+C copied");
        let mut b = Buf::new("one\ntwo\nthree");
        b.keys("jVk\u{3}");
        assert_eq!((clip(&b).as_str(), b.v.mode), ("one\r\ntwo\r\n", Mode::Normal), "whole lines, in CRLF");
        let mut b = Buf::new("one two\nthree");
        b.keys("wve\u{18}");
        assert_eq!((b.text().as_str(), clip(&b).as_str(), b.v.mode), ("one \nthree", "two", Mode::Normal), "Ctrl+X");
        b.keys("p");
        assert_eq!(b.text(), "one two\nthree", "p puts what Ctrl+X cut");
        let mut b = Buf::new("one two\nthree");
        b.clip = "X".encode_utf16().collect();
        b.keys("wve\u{16}");
        assert_eq!((b.text().as_str(), b.v.mode), ("one X\nthree", Mode::Normal), "Ctrl+V");
        let mut b = Buf::new("a\nb\nc");
        b.clip = "X".encode_utf16().collect();
        b.keys("jV\u{16}");
        assert_eq!(b.text(), "a\nX\nc", "over whole lines, the text is a line");
        let mut b = Buf::new("one\ntwo");
        b.clip = "X\r\n".encode_utf16().collect();
        b.keys("jV\u{16}");
        assert_eq!(b.text(), "one\nX", "a last line with no line break doesn't get one");
        assert_eq!(run("one\ntwo", "yyjVp").text(), "one\none", "nor from p");
        let mut b = Buf::new("one\ntwo\n");
        b.clip = "X".encode_utf16().collect();
        b.keys("GV\u{16}");
        assert_eq!(b.text(), "one\ntwo\nX", "nor an empty last line");
        let mut b = Buf::new("one two");
        b.keys("v\u{16}");
        assert_eq!((b.text().as_str(), b.v.mode, b.v.msg.as_str()), ("one two", Mode::Visual, "E353: Nothing in register +"),
                   "nothing on the clipboard: the selection stays");
        let mut b = Buf::new("abc");
        b.keys("vl");
        let out = b.v.feed(0x1A, &Ctx { t: (&b.t).into(), caret: b.caret, nl: &[LF], page: 20, clip: &Vec::new });
        assert_eq!((out.effects, out.pass, b.v.mode), (vec![Effect::Select(1, 1)], true, Mode::Normal), "Ctrl+Z: the host's undo");
    }

    #[test] fn search_and_goto() {
        let b = run("foo bar foo baz", "/foo<CR>");
        assert_eq!(b.at(), 8);
        let b = run("foo bar foo baz", "/foo<CR>n");
        assert_eq!(b.at(), 0); // wrapped
        let b = run("foobar foo x", "*");
        assert_eq!(b.at(), 0); // whole word "foobar" occurs once, so it wraps back to itself
        let b = run("foo x foo", "*");
        assert_eq!(b.at(), 6);
        assert_eq!(run("a foo b", "d/foo<CR>").text(), "foo b");
        let b = run("1\n2\n3\n4", "G");
        assert_eq!(b.at(), 6);
        let b = run("1\n2\n3\n4", "Ggg");
        assert_eq!(b.at(), 0);
        let b = run("1\n2\n3\n4", "3G");
        assert_eq!(b.at(), 4);
        let b = run("1\n2\n3\n4", ":3<CR>");
        assert_eq!(b.at(), 4);
        let b = run("(a [b] c)", "%");
        assert_eq!(b.at(), 8);
    }

    #[test] fn ex_commands() {
        assert!(run("x", ":w<CR>").saved);
        assert_eq!(run("x", ":q!<CR>").quit, Some(true));
        assert_eq!(run("x", ":wq<CR>").quit, Some(false));
        assert_eq!(run("a a\na", ":%s/a/b/g<CR>").text(), "b b\nb");
        assert_eq!(run("a a\na", ":s/a/b/<CR>").text(), "b a\na");
        assert_eq!(run("a\nb\nc", ":2,3d<CR>").text(), "a");
        let b = run("x", ":bogus<CR>");
        assert!(b.v.msg.starts_with("E492"));
        assert_eq!(run("a\nb\nc", "Vj:s/\\n//<CR>").text(), "a\nb\nc"); // literal, no match
        assert_eq!(run("a\nb\nc", "Vj:s/b/X/<CR>").text(), "a\nX\nc");
    }

    #[test] fn set_options() {
        fn out(v: &mut Vim, keys: &str) -> Vec<Effect> {
            keys.encode_utf16().flat_map(|k| v.feed(k, &Ctx { t: (&[][..]).into(), caret: 0, nl: &[LF], page: 20, clip: &Vec::new }).effects).collect()
        }
        let v = &mut Vim::new();
        assert_eq!(out(v, ":set rnu\r"), [Effect::Numbers(false, true)], "'number' starts off");
        assert_eq!(out(v, ":set rnu\r"), [], "nothing changed");
        assert_eq!(out(v, ":set nu\r"), [Effect::Numbers(true, true)]);
        assert_eq!(out(v, ":se wrap nonumber norelativenumber\r"), [Effect::Numbers(false, false), Effect::Wrap(true)], "numbers first");
        assert_eq!(out(v, ":set nowrap\r"), [Effect::Wrap(false)]);
        assert_eq!(out(v, ":set ic scs\r"), []);
        assert!(v.ignorecase && v.smartcase && v.msg.is_empty());
        out(v, ":set bogus noic\r");
        assert_eq!((v.msg.as_str(), v.ignorecase), ("E518: Unknown option: bogus", false), "the rest still set");
    }

    /// A Vim user's vimrc: only `set` lines count, and what n7e pad lacks is skipped quietly.
    #[test] fn vimrc() {
        let mut v = Vim::new();
        let rc = "\" mine\r\nset nocompatible wrap\r\nsyntax on\r\n  :set relativenumber \" relative\r\nset\tic scs\r\nmap Y y$\r\nsetlocal nonu\r\nset nonu\r\nset nu\r\n";
        assert_eq!(v.source(rc), [Effect::Numbers(true, true), Effect::Wrap(true)], "one Numbers, first");
        assert!(v.ignorecase && v.smartcase && v.msg.is_empty());
        // Numbers off, even unchanged, as lines.dll shows them until told.
        assert_eq!(Vim::new().source(""), [Effect::Numbers(false, false)], "no vimrc");
        assert_eq!(Vim::new().source("set ic\n"), [Effect::Numbers(false, false)]);
    }

    #[test] fn ignorecase_and_smartcase() {
        let t = "x FOO Foo foo";
        assert_eq!(run(t, "/foo<CR>").at(), 10, "case matters by default");
        assert_eq!(run(t, ":set ic<CR>/foo<CR>").at(), 2);
        assert_eq!(run(t, ":set ic<CR>/foo<CR>n").at(), 6, "n too");
        assert_eq!(run(t, ":set ic<CR>/Foo<CR>").at(), 2);
        assert_eq!(run(t, ":set ic scs<CR>/Foo<CR>").at(), 6, "a capital: case matters");
        assert_eq!(run(t, ":set ic scs<CR>/foo<CR>").at(), 2);
        assert_eq!(run(t, ":set scs<CR>/foo<CR>").at(), 10, "smartcase alone does nothing");
        assert_eq!(run(t, ":set ic scs<CR>$*").at(), 2, "* ignores smartcase");
        assert_eq!(run("a É", ":set ic<CR>/é<CR>").at(), 2, "beyond ASCII");
        assert_eq!(run("ab AB Ab", ":set ic scs<CR>:s/ab/x/g<CR>").text(), "x x x");
        assert_eq!(run("ab AB Ab", ":set ic scs<CR>:s/Ab/x/g<CR>").text(), "ab AB x");
    }

    #[test] fn undo_is_passed_on() {
        let mut b = Buf::new("abc");
        let out = b.v.feed(b'u' as u16, &Ctx { t: (&b.t).into(), caret: 0, nl: &[LF], page: 20, clip: &Vec::new });
        assert_eq!(out.effects, vec![Effect::Undo]);
        let out = b.v.feed(ctrl(b'R'), &Ctx { t: (&b.t).into(), caret: 0, nl: &[LF], page: 20, clip: &Vec::new });
        assert_eq!(out.effects, vec![Effect::Redo]);
    }

    /// A count undoes or redoes that many steps, up to the host's limit.
    #[test] fn undo_and_redo_take_a_count() {
        let mut b = Buf::new("abc");
        let feed = |b: &mut Buf, k: u16| b.v.feed(k, &Ctx { t: (&b.t).into(), caret: 0, nl: &[LF], page: 20, clip: &Vec::new }).effects;
        feed(&mut b, b'3' as u16);
        assert_eq!(feed(&mut b, b'u' as u16), (0..3).map(|_| Effect::Undo).collect::<Vec<_>>());
        feed(&mut b, b'2' as u16);
        assert_eq!(feed(&mut b, ctrl(b'R')), (0..2).map(|_| Effect::Redo).collect::<Vec<_>>());
        for d in "99999999".bytes() { feed(&mut b, d as u16); }
        assert_eq!(feed(&mut b, b'u' as u16).len(), MAX_UNDO);
    }

    /// In Normal and Insert mode the edit control gets Ctrl+C, Ctrl+V, Ctrl+X and Ctrl+Z.
    #[test] fn clipboard_keys_pass_through() {
        for keys in ["", "i"] {
            for k in [0x03, 0x16, 0x18, 0x1A] {
                let mut b = Buf::new("abc");
                b.keys(keys);
                let out = b.v.feed(k, &Ctx { t: (&b.t).into(), caret: 0, nl: &[LF], page: 20, clip: &Vec::new });
                assert!(out.pass && out.effects.is_empty(), "{k:#x} after {keys:?}");
            }
        }
    }

    #[test] fn escape_cancels_pending() {
        let b = run("abc", "d<Esc>x");
        assert_eq!(b.text(), "bc");
    }

    /// An emoji is two UTF-16 units; every command must treat it as one
    /// character and never split it (a lone half is saved as U+FFFD).
    #[test] fn surrogate_pairs_are_one_character() {
        // "a😀b": the emoji is units 1 and 2.
        assert_eq!(run("a😀b", "ll").at(), 3, "l steps over the whole pair");
        assert_eq!(run("a😀b", "$h").at(), 1);
        assert_eq!(run("😀b", "x").text(), "b");
        assert_eq!(run("😀a", "$X").text(), "a");
        assert_eq!(run("a😀b", "$dh").text(), "ab");
        assert_eq!(run("😀b", "dl").text(), "b");
        assert_eq!(run("😀b", "sX<Esc>").text(), "Xb");
        assert_eq!(run("ab", "r😀").text(), "😀b");
        assert_eq!(run("abc", "2r😀").text(), "😀😀c");
        assert_eq!(run("😀😀b", "vlr-").text(), "--b");
        // 😀 and 😁 share their first half, so f/t must match the whole pair.
        assert_eq!(run("x😀y😁z", "f😁").at(), 4);
        assert_eq!(run("x😀y😁z", "dt😁").text(), "😁z");
        assert_eq!(run("x😀y😁z", "cf😁<Esc>").text(), "z", "no stray half typed in Insert mode");
        let b = run("a😀", "yl$p");
        assert_eq!(b.text(), "a😀a");
        let b = run("😀", "ylp");
        assert_eq!((b.text().as_str(), b.at()), ("😀😀", 2), "cursor on the pasted pair's first half");
        let b = run("ab😀", "$i<Esc>");
        assert_eq!(b.at(), 1);
        // Upper case can be longer (ß -> SS): the cursor follows its character.
        let b = run("ß😀", "lV~");
        assert_eq!((b.text().as_str(), b.at()), ("SS😀", 2));
        assert_eq!(run("ß😀", "lg~~").text(), "SS😀");
    }

    /// Counts are capped and loops stop when they stop moving, so a mistyped
    /// count can't hang the editor (a hang or a panic loses unsaved work).
    #[test] fn huge_counts_finish() {
        assert_eq!(run("a b c", "999999d999999w").text(), "");
        assert_eq!(run("a\n\nb\n\nc", "999999}").at(), 6);
        assert_eq!(run("a\n\nb\n\nc", "G999999{").at(), 0);
        assert_eq!(run("foo x foo", "999999w").at(), 8);
        assert_eq!(run("foo x foo", "$999999b").at(), 0);
        assert_eq!(run("foo x foo", "999999e").at(), 8);
        let b = run("foo x foo y", "/foo<CR>999999n");
        assert!(b.at() == 0 || b.at() == 6);
        let b = run("foo x foo y", "999999*");
        assert!(b.at() == 0 || b.at() == 6);
        assert_eq!(run("a foo foo b", "d999999/foo<CR>").text(), "foo foo b");
        let mut b = Buf::new(&"x".repeat(100_000));
        b.keys("yy999999p");
        assert_eq!(b.t.len(), 100_000, "a paste too big to allocate is refused");
        assert!(b.v.msg.starts_with("E342"), "{}", b.v.msg);
    }

    /// How many cases to run, the seed, and random numbers below any `n`.
    /// `N7E_FUZZ_ITERS` and `N7E_FUZZ_SEED` work as in the host's property
    /// tests (CLAUDE.md §6).
    pub fn fuzzing(name: &str) -> (usize, u64, impl FnMut(usize) -> usize) {
        let iters: usize = std::env::var("N7E_FUZZ_ITERS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(5_000);
        let seed = match std::env::var("N7E_FUZZ_SEED").unwrap_or_default().trim() {
            "" => 0x7669_6D5F_6675_7A7A,
            v if v.eq_ignore_ascii_case("random") => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64,
            v => match v.strip_prefix("0x") { Some(h) => u64::from_str_radix(h, 16), None => v.parse() }.expect("N7E_FUZZ_SEED"),
        };
        println!("{name}: N7E_FUZZ_SEED={seed:#x} iterations={iters}");
        let mut x = seed.max(1);
        (iters, seed, move |n: usize| { x ^= x >> 12; x ^= x << 25; x ^= x >> 27; (x.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize })
    }

    pub const TEXT: &[&str] = &["a", "A", "b", " ", "\t", "\n", "\r\n", "\r", "(", ")", "\"", "ß", "é", "😀", "😁"];
    // Whole keystrokes: a pair is typed as both halves in a row, as WM_CHAR sends it.
    pub const KEYS: &[&str] = &[
        "h", "j", "k", "l", "w", "b", "e", "W", "B", "E", "0", "^", "$", "G", "gg", "f", "t", "F", "T", ";", ",", "%",
        "{", "}", "+", "-", "n", "N", "*", "#", "i", "a", "I", "A", "o", "O", "x", "X", "s", "S", "D", "C", "Y", "p",
        "P", "J", "~", "r", "R", "u", ".", "v", "V", "d", "c", "y", ">", "<", "g~", "gu", "gU", "zz", "zt", "iw", "aw", "\t",
        "i(", "a)", "i\"", "2", "3", "😀", "😁", "ß", "\u{1B}", "\u{1B}", "\r", "\u{8}", "\u{4}", "\u{15}", "\u{2}",
        "\u{12}", "\u{3}", "\u{16}", "\u{18}", "\u{1A}", "\u{F700}", "\u{F701}", "\u{F703}", "\u{F705}", "/a\r", "?b\r", "/😁\r", ":s/a/b/g\r",
        ":%s/b/😀/\r", ":2,3d\r", ":$\r", ":.+1y\r", ":set wrap\r", ":set ic\r", ":set scs\r", ":set noic\r", "/A\r", ":w\r", ":q\r", ":bogus\r",
        "\"a", "\"A", "\"0", "\"1", "\"-", "\"_", "\"+", "\"*", "\"\"",
    ];

    /// Random keys on random text, through the checks in `Buf::key`. In the
    /// editor a panic would end the process, unsaved document and all.
    #[test] fn fuzz_random_keys() {
        let (iters, seed, mut below) = fuzzing("fuzz_random_keys");
        for case in 0..iters {
            let doc: String = (0..below(40)).map(|_| TEXT[below(TEXT.len())]).collect();
            let keys: Vec<&str> = (0..below(30)).map(|_| KEYS[below(KEYS.len())]).collect();
            let mut b = Buf::new(&doc);
            let et = below(2) == 0; // the host's tabs_to_spaces, either way
            b.v.expandtab = et;
            b.clip = (0..below(8)).map(|_| TEXT[below(TEXT.len())]).collect::<String>().encode_utf16().collect();
            b.caret = below(b.t.len() + 1);
            if !whole(&b.t, b.caret) { b.caret -= 1; }
            let start = b.caret;
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                for k in &keys { for u in k.encode_utf16() { b.key(u); } }
            }));
            if run.is_err() {
                panic!("case {case} (N7E_FUZZ_SEED={seed:#x}): text {doc:?}, caret {start}, expandtab {et}, keys {keys:?}");
            }
        }
    }

    #[test] fn status_text() {
        let mut b = Buf::new("abc");
        b.keys("i");
        assert_eq!(b.v.status(), "-- INSERT --");
        b.keys("<Esc>2d");
        assert_eq!(b.v.status(), "2d");
        b.keys("<Esc>:wq");
        assert_eq!(b.v.status(), ":wq");
    }

    /// All that a key may change, to compare two of them by.
    pub fn state(v: &Vim) -> String {
        let regs: Vec<_> = v.regs.iter().enumerate().filter(|r| !r.1.text.is_empty()).map(|(i, r)| (i, to_s(&r.text), r.line)).collect();
        format!("{:?} {:?} status {:?} unnamed {} {regs:?} search {:?} change {:?} col {:?}", v.mode, v.keys, v.status(), v.unnamed,
                (to_s(&v.search), v.search_fwd, v.search_word), to_s(&v.last_change), v.want_col)
    }
}
