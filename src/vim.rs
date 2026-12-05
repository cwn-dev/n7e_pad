//! Optional Vim-style modal editing (off by default; Help > About has the switch).
//!
//! This module is pure: it gets one key at a time plus a borrowed view of the
//! text and the caret, and returns a list of `Effect`s for `main.rs` to apply to
//! the edit control. It never touches Win32, so it can be unit-tested with a
//! plain buffer (see the tests at the bottom).
//!
//! Positions are UTF-16 indices into the edit control's text. In Normal mode the
//! caret index `i` means "the cursor is on character `t[i]`". Lines may end in
//! CRLF, LF or CR, because the edit control keeps line endings as they are.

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode { Normal, Insert, Visual, VisualLine }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scroll { Lines(isize), Center, Top, Bottom }

#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Replace `[s, e)` with the text, as one undoable step.
    Edit(usize, usize, Vec<u16>),
    /// Set the selection: (anchor, caret). Equal values place the caret.
    Select(usize, usize),
    Undo,
    Save,
    /// Close the window; `true` discards unsaved changes (`:q!`).
    Quit(bool),
    SaveQuit,
    Scroll(Scroll),
    /// Feed these keys again (the `.` command).
    Replay(Vec<u16>),
    Wrap(bool),
}

pub struct Out {
    pub effects: Vec<Effect>,
    /// Let the edit control handle the key itself (typing in Insert mode).
    pub pass: bool,
}

/// What the engine sees of the document for one key.
pub struct Ctx<'a> {
    pub t: &'a [u16],
    pub caret: usize,
    /// The document's line ending, used when a command inserts a new line.
    pub nl: &'a [u16],
    /// Number of lines visible in the window (for Ctrl+D / Ctrl+U / Ctrl+B).
    pub page: usize,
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
    Find { ch: u16, fwd: bool, till: bool },
    RepeatFind(bool),
    Match,
    DownFirst, UpFirst,
    SearchNext(bool),
    Star(bool),
    Object { inner: bool, ch: u16 },
}

enum Parse<T> { More, Bad, Done(T, usize) }

pub struct Vim {
    pub mode: Mode,
    keys: Vec<u16>,
    anchor: usize,
    cur: usize,
    want_col: Option<usize>,
    reg: Vec<u16>,
    reg_line: bool,
    last_find: Option<(u16, bool, bool)>,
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
}

// ---------------------------------------------------------------- text helpers

fn is_nl(c: u16) -> bool { c == CR || c == LF }
fn is_blank(c: u16) -> bool { c == SP || c == TAB }
fn is_word(c: u16) -> bool {
    c > 127 || (c as u8).is_ascii_alphanumeric() || c == b'_' as u16
}
/// 0 = blank or line break, 1 = punctuation, 2 = word character.
fn class(c: u16, big: bool) -> u8 {
    if is_blank(c) || is_nl(c) { 0 } else if big || is_word(c) { 2 } else { 1 }
}

fn line_start(t: &[u16], i: usize) -> usize {
    let mut j = i.min(t.len());
    while j > 0 && !is_nl(t[j - 1]) { j -= 1; }
    j
}
fn line_end(t: &[u16], i: usize) -> usize {
    let mut j = i.min(t.len());
    while j < t.len() && !is_nl(t[j]) { j += 1; }
    j
}
/// Index just past the line break at `e` (which must be a line end).
fn skip_nl(t: &[u16], e: usize) -> usize {
    if e >= t.len() { e } else if t[e] == CR && e + 1 < t.len() && t[e + 1] == LF { e + 2 } else { e + 1 }
}
fn next_line(t: &[u16], i: usize) -> Option<usize> {
    let e = line_end(t, i);
    if e >= t.len() { None } else { Some(skip_nl(t, e)) }
}
fn prev_line(t: &[u16], i: usize) -> Option<usize> {
    let s = line_start(t, i);
    if s == 0 { return None; }
    let mut p = s - 1;
    if t[p] == LF && p > 0 && t[p - 1] == CR { p -= 1; }
    Some(line_start(t, p))
}
fn line_of(t: &[u16], i: usize) -> usize {
    let mut n = 0;
    let mut j = 0;
    let end = i.min(t.len());
    while j < end {
        if t[j] == LF || (t[j] == CR && !(j + 1 < t.len() && t[j + 1] == LF)) { n += 1; }
        j += 1;
    }
    n
}
fn line_count(t: &[u16]) -> usize { line_of(t, t.len()) + 1 }
/// Start of 0-based line `n`, or of the last line if there are fewer.
fn line_index(t: &[u16], n: usize) -> usize {
    let mut s = 0;
    for _ in 0..n {
        match next_line(t, s) { Some(x) => s = x, None => break }
    }
    s
}
fn first_nonblank(t: &[u16], i: usize) -> usize {
    let s = line_start(t, i);
    let e = line_end(t, i);
    let mut j = s;
    while j < e && is_blank(t[j]) { j += 1; }
    if j == e && e > s { e - 1 } else { j }
}
/// Keep a Normal-mode cursor on a character: not on the line break of a
/// non-empty line, and not on the second half of a surrogate pair.
pub fn clamp(t: &[u16], i: usize) -> usize {
    let i = i.min(t.len());
    let s = line_start(t, i);
    let e = line_end(t, i);
    let mut i = if e > s && i >= e { e - 1 } else { i };
    if i > s && i < t.len() && (0xDC00..0xE000).contains(&t[i]) { i -= 1; }
    i
}
fn next_char(t: &[u16], i: usize) -> usize {
    if i + 1 < t.len() && (0xD800..0xDC00).contains(&t[i]) { i + 2 } else { (i + 1).min(t.len()) }
}

fn word_fwd(t: &[u16], i: usize, big: bool) -> usize {
    let n = t.len();
    if i >= n { return n; }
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
    j
}
fn word_back(t: &[u16], i: usize, big: bool) -> usize {
    let mut j = i.min(t.len());
    loop {
        if j == 0 { return 0; }
        let ch = t[j - 1];
        if is_nl(ch) {
            j -= 1;
            if ch == LF && j > 0 && t[j - 1] == CR { j -= 1; }
            if line_start(t, j) == j { return j; } // empty line
            continue;
        }
        if is_blank(ch) { j -= 1; continue; }
        break;
    }
    let c = class(t[j - 1], big);
    while j > 0 && class(t[j - 1], big) == c { j -= 1; }
    j
}
fn word_end(t: &[u16], i: usize, big: bool) -> usize {
    let n = t.len();
    if n == 0 { return 0; }
    let mut j = i + 1;
    while j < n && class(t[j], big) == 0 { j += 1; }
    if j >= n { return n - 1; }
    let c = class(t[j], big);
    while j + 1 < n && class(t[j + 1], big) == c { j += 1; }
    j
}

fn find_lit(t: &[u16], p: &[u16], from: usize, fwd: bool, whole: bool) -> Option<usize> {
    if p.is_empty() || p.len() > t.len() { return None; }
    let last = t.len() - p.len();
    let hit = |i: usize| {
        &t[i..i + p.len()] == p
            && (!whole || ((i == 0 || !is_word(t[i - 1])) && (i + p.len() >= t.len() || !is_word(t[i + p.len()]))))
    };
    if fwd {
        (from.min(last + 1)..=last).find(|&i| hit(i))
    } else {
        (0..from.min(last + 1)).rev().find(|&i| hit(i))
    }
}

fn to_s(v: &[u16]) -> String { String::from_utf16_lossy(v) }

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
        Some(n.min(1_000_000))
    } else { None }
}

fn parse_motion(k: &[u16], i: usize, objects: bool) -> Parse<Motion> {
    if i >= k.len() { return Parse::More; }
    let c = k[i];
    let one = |m| Parse::Done(m, i + 1);
    let need = |f: &dyn Fn(u16) -> Motion| if i + 1 < k.len() { Parse::Done(f(k[i + 1]), i + 2) } else { Parse::More };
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
            mode: Mode::Normal, keys: Vec::new(), anchor: 0, cur: 0, want_col: None,
            reg: Vec::new(), reg_line: false, last_find: None, search: Vec::new(), search_fwd: true,
            search_word: false, cmdline: None, cmd_op: None, msg: String::new(), rec: None,
            last_change: Vec::new(), replaying: false, last_visual: (0, 0),
        }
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

    pub fn feed(&mut self, k: u16, c: &Ctx) -> Out {
        let mut out = Out { effects: Vec::new(), pass: false };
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
                    let t = c.t;
                    let i = c.caret.min(t.len());
                    let p = if i > line_start(t, i) { i - 1 } else { i };
                    let p = clamp(t, p);
                    out.effects.push(Effect::Select(p, p));
                } else if k >= 0xF700 && k <= K_END {
                    // Arrow keys arrive here only when the host maps them; let the control move.
                    out.pass = true;
                } else {
                    if let Some(r) = self.rec.as_mut() { r.push(k); }
                    out.pass = true;
                }
            }
            _ => {
                self.msg.clear();
                // Clipboard shortcuts and Undo keep their Windows meaning in Normal mode.
                if self.mode == Mode::Normal && self.keys.is_empty() && matches!(k, 0x03 | 0x16 | 0x18 | 0x1A) {
                    out.pass = true;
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
                            if self.mode == Mode::Insert { self.rec = Some(keys); } else { self.last_change = keys; }
                        }
                    }
                }
            }
        }
        out
    }

    // ------------------------------------------------------------ Normal mode

    /// Returns None if more keys are needed, Some(is_change) when finished.
    fn normal(&mut self, k: &[u16], c: &Ctx, out: &mut Out) -> Option<bool> {
        let t = c.t;
        let cur = clamp(t, c.caret);
        let mut i = 0;
        let count1 = parse_count(k, &mut i);
        if i >= k.len() { return None; }
        let key = k[i];

        // Operator + motion.
        match op_of(k, i) {
            Parse::More => return None,
            Parse::Done(op, j) => {
                let mut j = j;
                let count2 = parse_count(k, &mut j);
                let count = count1.unwrap_or(1).saturating_mul(count2.unwrap_or(1));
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
                    let last = line_index(t, line_of(t, cur) + count - 1);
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
                let count = count1.unwrap_or(1);
                if let Some((_, b, _)) = self.motion(m, t, cur, count, count1, false) {
                    let p = clamp(t, b);
                    out.effects.push(Effect::Select(p, p));
                }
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
            let target = if down { line_of(t, cur) + lines } else { line_of(t, cur).saturating_sub(lines) };
            let p = first_nonblank(t, line_index(t, target));
            sel(out, p);
            out.effects.push(Effect::Scroll(Scroll::Lines(if down { lines as isize } else { -(lines as isize) })));
            return Some(false);
        }
        if key == ctrl(b'R') { out.effects.push(Effect::Undo); return Some(false); }
        if key > 127 { return Some(false); }
        match key as u8 {
            b'i' => { self.mode = Mode::Insert; sel(out, cur); }
            b'a' => { self.mode = Mode::Insert; sel(out, if cur < le { next_char(t, cur) } else { cur }); }
            b'I' => { self.mode = Mode::Insert; let p = first_nonblank(t, cur); sel(out, if p < le && is_blank(t[p]) { le } else { p }); }
            b'A' => { self.mode = Mode::Insert; sel(out, le); }
            b'o' => {
                self.mode = Mode::Insert;
                out.effects.push(Effect::Edit(le, le, c.nl.to_vec()));
                sel(out, le + c.nl.len());
            }
            b'O' => {
                self.mode = Mode::Insert;
                // Break the line above at its end rather than this one at its
                // start: the edit control then merges the line break and the
                // typing into one undo step, as it does for `o`.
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
            b'x' => { if cur < le { let e = (cur + n).min(le); self.apply(Op::Delete, cur, e, Kind::Excl, c, out); } }
            b'X' => { if cur > ls { let s = cur.saturating_sub(n).max(ls); self.apply(Op::Delete, s, cur, Kind::Excl, c, out); } }
            b's' => { let e = (cur + n).min(le); self.apply(Op::Change, cur, e, Kind::Excl, c, out); }
            b'S' => { let last = line_index(t, line_of(t, cur) + n - 1); self.apply(Op::Change, cur, last, Kind::Line, c, out); }
            b'D' | b'C' => {
                let last = line_index(t, line_of(t, cur) + n - 1);
                let e = line_end(t, last);
                self.apply(if ch(b'D') { Op::Delete } else { Op::Change }, cur, e, Kind::Excl, c, out);
            }
            b'Y' => { let last = line_index(t, line_of(t, cur) + n - 1); self.apply(Op::Yank, cur, last, Kind::Line, c, out); return Some(false); }
            b'p' | b'P' => { self.put(ch(b'p'), n, cur, c, out); }
            b'J' => { self.join(cur, n.max(2) - 1, c, out); }
            b'~' => {
                if cur < le {
                    let e = (cur + n).min(le);
                    out.effects.push(Effect::Edit(cur, e, map_case(&t[cur..e], Op::Toggle)));
                    sel(out, if e < le { e } else { le - 1 });
                }
            }
            b'r' => {
                let Some(&r) = k.get(i + 1) else { return None };
                if r == ESC { return Some(false); }
                if cur + n > le { return Some(false); }
                if r == CR {
                    out.effects.push(Effect::Edit(cur, cur + n, c.nl.to_vec()));
                    sel(out, cur + c.nl.len());
                } else {
                    out.effects.push(Effect::Edit(cur, cur + n, vec![r; n]));
                    sel(out, cur + n - 1);
                }
            }
            b'u' => { out.effects.push(Effect::Undo); return Some(false); }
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
    fn w_for_op(t: &[u16], a: usize, b: usize) -> usize {
        let mut j = b;
        while j > a && (is_blank(t[j - 1]) || is_nl(t[j - 1])) { j -= 1; }
        if t[j..b].iter().any(|&x| is_nl(x)) { line_end(t, j) } else { b }
    }

    // ------------------------------------------------------------ motions

    /// Returns (from, to, kind). `count` is the repeat; `explicit` is the count
    /// as typed (G and gg use it as a line number).
    fn motion(&mut self, m: Motion, t: &[u16], cur: usize, count: usize, explicit: Option<usize>, for_op: bool) -> Option<(usize, usize, Kind)> {
        let ls = line_start(t, cur);
        let le = line_end(t, cur);
        let keep_col = matches!(m, Motion::Up | Motion::Down);
        if !keep_col { self.want_col = None; }
        let r = match m {
            Motion::Left => (cur, cur.saturating_sub(count).max(ls), Kind::Excl),
            Motion::Right => {
                let lim = if for_op { le } else { le.saturating_sub(1).max(ls) };
                (cur, (cur + count).min(lim.max(cur)), Kind::Excl)
            }
            Motion::Up | Motion::Down => {
                let col = *self.want_col.get_or_insert(cur - ls);
                let mut s = ls;
                for _ in 0..count {
                    let nx = if m == Motion::Down { next_line(t, s) } else { prev_line(t, s) };
                    match nx { Some(x) => s = x, None => break }
                }
                if s == ls && !for_op { return None; }
                let e = line_end(t, s);
                let p = s.saturating_add(col).min(e);
                (cur, if !for_op && p == e && e > s { e - 1 } else { p }, Kind::Line)
            }
            Motion::WordFwd(big) => { let mut j = cur; for _ in 0..count { j = word_fwd(t, j, big); } (cur, j, Kind::Excl) }
            Motion::WordBack(big) => { let mut j = cur; for _ in 0..count { j = word_back(t, j, big); } (cur, j, Kind::Excl) }
            Motion::WordEnd(big) => { let mut j = cur; for _ in 0..count { j = word_end(t, j, big); } (cur, j, Kind::Incl) }
            Motion::Col0 => (cur, ls, Kind::Excl),
            Motion::FirstNonBlank => (cur, first_nonblank(t, cur), Kind::Excl),
            Motion::LineEnd => {
                let target = line_index(t, line_of(t, cur) + count - 1);
                let e = line_end(t, target);
                self.want_col = Some(usize::MAX);
                (cur, if e > line_start(t, target) && !for_op { e - 1 } else { e }, if for_op { Kind::Excl } else { Kind::Incl })
            }
            Motion::LastLine | Motion::FirstLine => {
                let n = match (m, explicit) {
                    (_, Some(n)) => n.saturating_sub(1),
                    (Motion::LastLine, None) => line_count(t) - 1,
                    _ => 0,
                };
                (cur, first_nonblank(t, line_index(t, n)), Kind::Line)
            }
            Motion::ParaFwd | Motion::ParaBack => {
                let fwd = m == Motion::ParaFwd;
                let mut s = ls;
                for _ in 0..count {
                    // Skip empty lines, then find the next empty line.
                    loop {
                        let nx = if fwd { next_line(t, s) } else { prev_line(t, s) };
                        match nx {
                            None => { s = if fwd { t.len() } else { 0 }; break; }
                            Some(x) => { s = x; if line_end(t, s) == s && !(fwd && s == t.len()) { break; } }
                        }
                    }
                }
                (cur, s, Kind::Excl)
            }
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
                let start = (cur..le).find(|&j| t[j] < 128 && (open.contains(&(t[j] as u8)) || close.contains(&(t[j] as u8))))?;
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
                    if fwd { j += 1; if j >= t.len() { return None; } } else { if j == 0 { return None; } j -= 1; }
                }
                (cur, j, Kind::Incl)
            }
            Motion::DownFirst | Motion::UpFirst => {
                let mut s = ls;
                for _ in 0..count {
                    let nx = if m == Motion::DownFirst { next_line(t, s) } else { prev_line(t, s) };
                    match nx { Some(x) => s = x, None => break }
                }
                (cur, first_nonblank(t, s), Kind::Line)
            }
            Motion::SearchNext(rev) => {
                if self.search.is_empty() { self.msg = "E35: No previous regular expression".into(); return None; }
                let fwd = self.search_fwd != rev;
                let mut j = cur;
                for _ in 0..count { j = self.do_search(t, j, fwd)?; }
                (cur, j, Kind::Excl)
            }
            Motion::Star(fwd) => {
                let mut s = cur;
                while s < le && !is_word(t[s]) { s += 1; }
                if s >= le { self.msg = "E348: No string under cursor".into(); return None; }
                let mut a = s;
                while a > ls && is_word(t[a - 1]) { a -= 1; }
                let mut e = s;
                while e < le && is_word(t[e]) { e += 1; }
                self.search = t[a..e].to_vec();
                self.search_fwd = fwd;
                self.search_word = true;
                let mut j = a;
                for _ in 0..count { j = self.do_search(t, j, fwd)?; }
                (cur, j, Kind::Excl)
            }
            Motion::Object { inner, ch } => { let (s, e) = self.object(t, cur, inner, ch)?; (s, e, Kind::Excl) }
        };
        Some(r)
    }

    fn find_char(&self, t: &[u16], cur: usize, ch: u16, fwd: bool, till: bool, count: usize, repeat: bool) -> Option<usize> {
        let ls = line_start(t, cur);
        let le = line_end(t, cur);
        let mut j = cur;
        for n in 0..count {
            // Repeating `t`/`T` must not get stuck on the character right next to the cursor.
            let skip = if till && repeat && n == 0 { 1 } else { 0 };
            if fwd {
                j = (j + 1 + skip..le).find(|&x| t[x] == ch)?;
            } else {
                j = (ls..j.saturating_sub(skip)).rev().find(|&x| t[x] == ch)?;
            }
        }
        Some(if till { if fwd { j - 1 } else { j + 1 } } else { j })
    }

    fn do_search(&mut self, t: &[u16], from: usize, fwd: bool) -> Option<usize> {
        let p = self.search.clone();
        let r = if fwd { find_lit(t, &p, from + 1, true, self.search_word) } else { find_lit(t, &p, from, false, self.search_word) };
        if r.is_some() { return r; }
        let r = if fwd { find_lit(t, &p, 0, true, self.search_word) } else { find_lit(t, &p, t.len(), false, self.search_word) };
        match r {
            Some(x) => { self.msg = if fwd { "search hit BOTTOM, continuing at TOP" } else { "search hit TOP, continuing at BOTTOM" }.into(); Some(x) }
            None => { self.msg = format!("E486: Pattern not found: {}", to_s(&p)); None }
        }
    }

    /// Text objects: iw aw iW aW, quotes, and brackets. Returns [s, e).
    fn object(&self, t: &[u16], cur: usize, inner: bool, ch: u16) -> Option<(usize, usize)> {
        let ls = line_start(t, cur);
        let le = line_end(t, cur);
        if ch > 127 { return None; }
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
                Some((s, e))
            }
            b'"' | b'\'' | b'`' => {
                let qs: Vec<usize> = (ls..le).filter(|&j| t[j] == ch).collect();
                let pair = qs.chunks(2).filter(|p| p.len() == 2).find(|p| cur <= p[1])?;
                let (a, b) = (pair[0], pair[1]);
                if inner { Some((a + 1, b)) } else {
                    let mut e = b + 1;
                    while e < le && is_blank(t[e]) { e += 1; }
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
                    if a == 0 { return None; }
                    a -= 1;
                };
                let mut depth = 0;
                let mut b = open + 1;
                let close = loop {
                    if b >= t.len() { return None; }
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

    fn set_reg(&mut self, v: Vec<u16>, line: bool) { self.reg = v; self.reg_line = line; }

    fn apply(&mut self, op: Op, a: usize, b: usize, kind: Kind, c: &Ctx, out: &mut Out) {
        let t = c.t;
        let (mut s, mut e) = (a.min(b), a.max(b));
        if kind == Kind::Line {
            let first = line_start(t, s);
            let last = e;
            let mut e2 = match next_line(t, last) { Some(x) => x, None => t.len() };
            s = first;
            match op {
                Op::Delete => {
                    let mut text = t[s..e2].to_vec();
                    if next_line(t, last).is_none() { text.extend_from_slice(c.nl); }
                    self.set_reg(text, true);
                    let mut cursor_line = s;
                    if next_line(t, last).is_none() && s > 0 {
                        // Deleting the last lines also removes the line break before them.
                        let mut p = s - 1;
                        if t[p] == LF && p > 0 && t[p - 1] == CR { p -= 1; }
                        s = p;
                        cursor_line = line_start(t, p);
                    }
                    let n = line_of(t, last) - line_of(t, first) + 1;
                    out.effects.push(Effect::Edit(s, e2, Vec::new()));
                    // First non-blank of the line now at cursor_line.
                    let rest: &[u16] = if cursor_line == s { &t[e2..] } else { &t[cursor_line..s] };
                    let lead = rest.iter().take_while(|&&x| is_blank(x)).count();
                    let len = rest.iter().take_while(|&&x| !is_nl(x)).count();
                    let p = cursor_line + if lead >= len && len > 0 { len - 1 } else { lead };
                    out.effects.push(Effect::Select(p, p));
                    if n >= 3 { self.msg = format!("{} fewer lines", n); }
                }
                Op::Change => {
                    let mut text = t[s..e2].to_vec();
                    if next_line(t, last).is_none() { text.extend_from_slice(c.nl); }
                    self.set_reg(text, true);
                    let le = line_end(t, last);
                    out.effects.push(Effect::Edit(s, le, Vec::new()));
                    out.effects.push(Effect::Select(s, s));
                    self.mode = Mode::Insert;
                }
                Op::Yank => {
                    let mut text = t[s..e2].to_vec();
                    if next_line(t, last).is_none() { text.extend_from_slice(c.nl); }
                    let n = line_of(t, last) - line_of(t, first) + 1;
                    self.set_reg(text, true);
                    let p = if line_start(t, c.caret) == first { clamp(t, c.caret) } else { clamp(t, a.min(b)) };
                    out.effects.push(Effect::Select(p, p));
                    if n >= 3 { self.msg = format!("{} lines yanked", n); }
                }
                Op::Indent | Op::Outdent | Op::Toggle | Op::Lower | Op::Upper => {
                    e2 = line_end(t, last);
                    let src = &t[s..e2];
                    let new = if matches!(op, Op::Indent | Op::Outdent) { shift(src, op == Op::Indent) } else { map_case(src, op) };
                    out.effects.push(Effect::Edit(s, e2, new));
                    let p = if matches!(op, Op::Indent | Op::Outdent) {
                        // First non-blank of the first line, as it reads after the shift.
                        let first_line = shift(&t[s..line_end(t, s)], op == Op::Indent);
                        let l = first_line.iter().take_while(|&&x| is_blank(x)).count();
                        s + if l >= first_line.len() && !first_line.is_empty() { first_line.len() - 1 } else { l }
                    } else { clamp(t, a.min(b)) };
                    out.effects.push(Effect::Select(p, p));
                }
            }
            return;
        }
        if kind == Kind::Incl && e < t.len() && !is_nl(t[e]) { e = next_char(t, e); }
        e = e.min(t.len());
        s = s.min(e);
        match op {
            Op::Delete | Op::Change => {
                self.set_reg(t[s..e].to_vec(), false);
                out.effects.push(Effect::Edit(s, e, Vec::new()));
                if op == Op::Change {
                    self.mode = Mode::Insert;
                    out.effects.push(Effect::Select(s, s));
                } else {
                    // After the delete, keep the cursor on a character of the same line.
                    let ls = line_start(t, s);
                    let after = t[e..].iter().take_while(|&&x| !is_nl(x)).count();
                    let p = if after == 0 && s > ls { s - 1 } else { s };
                    out.effects.push(Effect::Select(p, p));
                }
            }
            Op::Yank => {
                self.set_reg(t[s..e].to_vec(), false);
                let p = clamp(t, s);
                out.effects.push(Effect::Select(p, p));
            }
            Op::Indent | Op::Outdent => {
                let ls = line_start(t, s);
                let le = line_end(t, e.saturating_sub(1).max(s));
                out.effects.push(Effect::Edit(ls, le, shift(&t[ls..le], op == Op::Indent)));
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
        if self.reg.is_empty() { return; }
        let mut text = Vec::with_capacity(self.reg.len() * n);
        for _ in 0..n { text.extend_from_slice(&self.reg); }
        if self.reg_line {
            let (pos, ins) = if after {
                match next_line(t, cur) {
                    Some(x) => (x, text),
                    None => {
                        // Last line has no line break: add one before, drop the trailing one.
                        let mut v = c.nl.to_vec();
                        let mut body = text;
                        if body.ends_with(c.nl) { body.truncate(body.len() - c.nl.len()); }
                        else if body.last().map_or(false, |&x| is_nl(x)) { body.pop(); }
                        v.extend_from_slice(&body);
                        (t.len(), v)
                    }
                }
            } else { (line_start(t, cur), text) };
            let line_at = if pos == t.len() && after && next_line(t, cur).is_none() { pos + c.nl.len() } else { pos };
            let lead = ins[line_at - pos..].iter().take_while(|&&x| is_blank(x)).count();
            out.effects.push(Effect::Edit(pos, pos, ins));
            out.effects.push(Effect::Select(line_at + lead, line_at + lead));
        } else {
            let pos = if after && cur < line_end(t, cur) { next_char(t, cur) } else { cur };
            let len = text.len();
            out.effects.push(Effect::Edit(pos, pos, text));
            let p = pos + len.saturating_sub(1);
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

    fn vrange(&self, t: &[u16]) -> (usize, usize) {
        let (a, b) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        if self.mode == Mode::VisualLine {
            (line_start(t, a), next_line(t, b).unwrap_or(t.len()))
        } else {
            let e = if b < t.len() { if is_nl(t[b]) { skip_nl(t, b) } else { next_char(t, b) } } else { t.len() };
            (a, e)
        }
    }

    fn show_visual(&self, t: &[u16], out: &mut Out) {
        let (s, e) = self.vrange(t);
        if self.cur >= self.anchor { out.effects.push(Effect::Select(s, e)); } else { out.effects.push(Effect::Select(e, s)); }
    }

    fn leave_visual(&mut self, c: &Ctx, out: &mut Out) {
        let t = c.t;
        self.last_visual = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        self.mode = Mode::Normal;
        let p = clamp(t, self.cur);
        out.effects.push(Effect::Select(p, p));
    }

    fn visual(&mut self, k: &[u16], c: &Ctx, out: &mut Out) -> Option<bool> {
        let t = c.t;
        let mut i = 0;
        let count = parse_count(k, &mut i);
        if i >= k.len() { return None; }
        let key = k[i];
        let n = count.unwrap_or(1);
        self.cur = self.cur.min(t.len());
        self.anchor = self.anchor.min(t.len());

        // Text object selects it.
        if key == b'i' as u16 || key == b'a' as u16 {
            let Some(&ch) = k.get(i + 1) else { return None };
            if let Some((s, e)) = self.object(t, self.cur, key == b'i' as u16, ch) {
                if e > s { self.anchor = s; self.cur = e - 1; }
            }
            self.show_visual(t, out);
            return Some(false);
        }
        match parse_motion(k, i, false) {
            Parse::More => return None,
            Parse::Done(m, _) => {
                if let Some((_, b, _)) = self.motion(m, t, self.cur, n, count, false) { self.cur = clamp(t, b); }
                self.show_visual(t, out);
                return Some(false);
            }
            Parse::Bad => {}
        }
        if key > 127 { return Some(false); }
        let (a, b) = (self.anchor.min(self.cur), self.anchor.max(self.cur));
        let line = self.mode == Mode::VisualLine;
        let kind = if line { Kind::Line } else { Kind::Incl };
        let op = match key as u8 {
            b'd' | b'x' => Some(Op::Delete),
            b'c' | b's' => Some(Op::Change),
            b'y' => Some(Op::Yank),
            b'>' => Some(Op::Indent),
            b'<' => Some(Op::Outdent),
            b'~' => Some(Op::Toggle),
            b'u' => Some(Op::Lower),
            b'U' => Some(Op::Upper),
            _ => None,
        };
        if let Some(op) = op {
            self.last_visual = (a, b);
            self.mode = Mode::Normal;
            self.apply(op, a, b, kind, c, out);
            return Some(false);
        }
        match key as u8 {
            b'D' | b'X' | b'Y' | b'C' | b'S' | b'R' => {
                let op = match key as u8 { b'Y' => Op::Yank, b'D' | b'X' => Op::Delete, _ => Op::Change };
                self.last_visual = (a, b);
                self.mode = Mode::Normal;
                self.apply(op, a, b, Kind::Line, c, out);
            }
            b'o' | b'O' => { core::mem::swap(&mut self.anchor, &mut self.cur); self.show_visual(t, out); }
            b'v' | b'V' => {
                let want = if key == b'v' as u16 { Mode::Visual } else { Mode::VisualLine };
                if self.mode == want { self.leave_visual(c, out); } else { self.mode = want; self.show_visual(t, out); }
            }
            b'J' => {
                self.last_visual = (a, b);
                self.mode = Mode::Normal;
                let lines = line_of(t, b) - line_of(t, a);
                self.join(a, lines.max(1), c, out);
            }
            b'p' | b'P' => {
                let (s, e) = self.vrange(t);
                let old = t[s..e].to_vec();
                let mut ins = self.reg.clone();
                if line && !self.reg_line { ins.extend_from_slice(c.nl); }
                self.mode = Mode::Normal;
                out.effects.push(Effect::Edit(s, e, ins));
                out.effects.push(Effect::Select(s, s));
                self.set_reg(old, line);
            }
            b'r' => {
                let Some(&r) = k.get(i + 1) else { return None };
                let (s, e) = self.vrange(t);
                let new: Vec<u16> = t[s..e].iter().map(|&x| if is_nl(x) || r == ESC { x } else { r }).collect();
                self.mode = Mode::Normal;
                out.effects.push(Effect::Edit(s, e, new));
                out.effects.push(Effect::Select(s, s));
            }
            b':' => {
                self.last_visual = (a, b);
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
            BS => { if buf.pop().is_none() { self.cmdline = None; self.cmd_op = None; } }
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
        let count = op.map_or(1, |o| o.1);
        let mut j = cur;
        for _ in 0..count {
            match self.do_search(t, j, fwd) { Some(x) => j = x, None => return }
        }
        match op {
            Some((op, _)) => {
                self.apply(op, cur, j, Kind::Excl, c, out);
            }
            None => out.effects.push(Effect::Select(j, j)),
        }
    }

    fn ex(&mut self, line: &str, c: &Ctx, out: &mut Out) {
        let t = c.t;
        let cur = clamp(t, c.caret);
        let total = line_count(t);
        let here = line_of(t, cur);
        let s = line.trim_start_matches(':').trim();
        // Range: %, '<,'>, or addresses (N, ., $, with +N/-N) separated by a comma.
        let b = s.as_bytes();
        let mut i = 0;
        let addr = |i: &mut usize| -> Option<usize> {
            let mut base: Option<usize> = None;
            if *i < b.len() {
                match b[*i] {
                    b'.' => { *i += 1; base = Some(here); }
                    b'$' => { *i += 1; base = Some(total - 1); }
                    d if d.is_ascii_digit() => {
                        let st = *i;
                        while *i < b.len() && b[*i].is_ascii_digit() { *i += 1; }
                        base = Some(s[st..*i].parse::<usize>().unwrap_or(1).saturating_sub(1));
                    }
                    _ => {}
                }
            }
            while *i < b.len() && (b[*i] == b'+' || b[*i] == b'-') {
                let plus = b[*i] == b'+';
                *i += 1;
                let st = *i;
                while *i < b.len() && b[*i].is_ascii_digit() { *i += 1; }
                let n: usize = if st == *i { 1 } else { s[st..*i].parse().unwrap_or(0) };
                let v = base.unwrap_or(here);
                base = Some(if plus { v + n } else { v.saturating_sub(n) });
            }
            base.map(|v| v.min(total - 1))
        };
        let range: Option<(usize, usize)> = if s.starts_with('%') {
            i = 1; Some((0, total - 1))
        } else if s.starts_with("'<,'>") {
            i = 5; Some((line_of(t, self.last_visual.0), line_of(t, self.last_visual.1)))
        } else {
            match addr(&mut i) {
                None => None,
                Some(a) => {
                    if i < b.len() && b[i] == b',' { i += 1; let e = addr(&mut i).unwrap_or(a); Some((a.min(e), a.max(e))) } else { Some((a, a)) }
                }
            }
        };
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
                    let p = first_nonblank(t, line_index(t, l));
                    out.effects.push(Effect::Select(p, p));
                }
            }
            "w" | "w!" | "write" | "update" | "up" => out.effects.push(Effect::Save),
            "q" | "quit" | "qa" | "qall" | "clo" | "close" => out.effects.push(Effect::Quit(false)),
            "q!" | "quit!" | "qa!" | "qall!" => out.effects.push(Effect::Quit(true)),
            "wq" | "wq!" | "x" | "x!" | "xit" | "exit" | "wqa" | "xa" => out.effects.push(Effect::SaveQuit),
            "noh" | "nohlsearch" => {}
            "set" | "se" => match arg.trim() {
                "wrap" => out.effects.push(Effect::Wrap(true)),
                "nowrap" => out.effects.push(Effect::Wrap(false)),
                o => self.msg = format!("E518: Unknown option: {}", o),
            },
            "d" | "de" | "del" | "delete" | "y" | "ya" | "yank" => {
                let (a, b2) = range.unwrap_or((here, here));
                let op = if name.starts_with('d') { Op::Delete } else { Op::Yank };
                let (sa, sb) = (line_index(t, a), line_index(t, b2));
                self.apply(op, sa, sb, Kind::Line, &Ctx { caret: sa, ..*c }, out);
            }
            "s" | "substitute" => self.substitute(arg, range.unwrap_or((here, here)), c, out),
            "h" | "help" => self.msg = "Vim keys: see README. Turn off in Help > About.".into(),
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
        let s = line_index(t, first);
        let e = line_end(t, line_index(t, last));
        let mut new = Vec::with_capacity(e - s);
        let (mut n, mut lines, mut last_line) = (0usize, 0usize, None);
        let mut ls = s;
        loop {
            let le = line_end(t, ls);
            let mut i = ls;
            let mut hit = false;
            while let Some(p) = find_lit(&t[..le], &pat, i, true, false) {
                new.extend_from_slice(&t[i..p]);
                new.extend_from_slice(&rep);
                i = p + pat.len();
                n += 1;
                hit = true;
                if !global { break; }
            }
            new.extend_from_slice(&t[i..le]);
            if hit { lines += 1; last_line = Some(ls); }
            if le >= e { break; }
            let nx = skip_nl(t, le);
            new.extend_from_slice(&t[le..nx]);
            ls = nx;
        }
        if n == 0 { self.msg = format!("E486: Pattern not found: {}", to_s(&pat)); return; }
        let ll = last_line.unwrap_or(s);
        let delta_before: isize = {
            // Cursor goes to the start of the last changed line, in the new text.
            let mut d = 0isize;
            let mut i = s;
            while i < ll {
                let le = line_end(t, i);
                let cnt = {
                    let mut k = 0; let mut q = i;
                    while let Some(p) = find_lit(&t[..le], &pat, q, true, false) { k += 1; q = p + pat.len(); if !global { break; } }
                    k
                };
                d += cnt as isize * (rep.len() as isize - pat.len() as isize);
                i = skip_nl(t, le);
            }
            d
        };
        out.effects.push(Effect::Edit(s, e, new));
        let p = (ll as isize + delta_before).max(0) as usize;
        out.effects.push(Effect::Select(p, p));
        if lines > 1 || n > 1 { self.msg = format!("{} substitution{} on {} line{}", n, if n == 1 { "" } else { "s" }, lines, if lines == 1 { "" } else { "s" }); }
    }
}

/// Add or remove one level of indent (a tab, or up to 8 spaces) on each non-empty line.
fn shift(src: &[u16], indent: bool) -> Vec<u16> {
    let mut out = Vec::with_capacity(src.len() + 16);
    let mut i = 0;
    let mut at_start = true;
    while i < src.len() {
        let ch = src[i];
        if at_start {
            at_start = false;
            let empty = is_nl(ch);
            if indent {
                if !empty { out.push(TAB); }
            } else if ch == TAB {
                i += 1;
                continue;
            } else {
                let mut n = 0;
                while i < src.len() && src[i] == SP && n < 8 { i += 1; n += 1; }
                if n < 8 && i < src.len() && src[i] == TAB { i += 1; }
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
mod tests {
    use super::*;

    /// A stand-in for the edit control: applies effects to a Vec.
    struct Buf { t: Vec<u16>, caret: usize, anchor: usize, v: Vim, saved: bool, quit: Option<bool> }

    impl Buf {
        fn new(s: &str) -> Buf { Buf { t: s.encode_utf16().collect(), caret: 0, anchor: 0, v: Vim::new(), saved: false, quit: None } }
        fn text(&self) -> String { String::from_utf16_lossy(&self.t) }
        fn key(&mut self, k: u16) {
            let nl: Vec<u16> = vec![LF];
            let out = self.v.feed(k, &Ctx { t: &self.t, caret: self.caret, nl: &nl, page: 20 });
            if out.pass {
                match k {
                    BS => { if self.caret > 0 { self.t.remove(self.caret - 1); self.caret -= 1; } }
                    CR => { self.t.insert(self.caret, LF); self.caret += 1; }
                    _ => { self.t.insert(self.caret, k); self.caret += 1; }
                }
                self.anchor = self.caret;
            }
            for e in out.effects {
                match e {
                    Effect::Edit(s, e, txt) => { let n = txt.len(); self.t.splice(s..e, txt); self.caret = s + n; self.anchor = self.caret; }
                    Effect::Select(a, c) => { self.anchor = a; self.caret = c; }
                    Effect::Replay(keys) => { self.v.replaying = true; for k in keys { self.key(k); } self.v.replaying = false; }
                    Effect::Save => self.saved = true,
                    Effect::Quit(f) => self.quit = Some(f),
                    Effect::SaveQuit => { self.saved = true; self.quit = Some(false); }
                    _ => {}
                }
            }
        }
        fn keys(&mut self, s: &str) {
            let mut it = s.chars().peekable();
            while let Some(ch) = it.next() {
                if ch == '<' {
                    let rest: String = it.clone().take_while(|&c| c != '>').collect();
                    let code = match rest.as_str() { "Esc" => Some(ESC), "CR" => Some(CR), "BS" => Some(BS), "C-r" => Some(ctrl(b'R')), _ => None };
                    if let Some(c) = code { for _ in 0..=rest.len() { it.next(); } self.key(c); continue; }
                }
                let mut b = [0u16; 2];
                for u in ch.encode_utf16(&mut b) { self.key(*u); }
            }
        }
        fn at(&self) -> usize { self.caret }
    }

    fn run(text: &str, keys: &str) -> Buf { let mut b = Buf::new(text); b.keys(keys); b }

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
        assert_eq!(run("a\r\nb\r\nc", "dd").text(), "b\r\nc");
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

    #[test] fn visual() {
        assert_eq!(run("hello world", "vlld").text(), "lo world");
        assert_eq!(run("hello world", "wvey0P").text(), "worldhello world");
        assert_eq!(run("a\nb\nc", "Vjd").text(), "c");
        assert_eq!(run("hello", "vlU").text(), "HEllo");
        assert_eq!(run("one two", "wviwcX<Esc>").text(), "one X");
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

    #[test] fn undo_is_passed_on() {
        let mut b = Buf::new("abc");
        let out = b.v.feed(b'u' as u16, &Ctx { t: &b.t, caret: 0, nl: &[LF], page: 20 });
        assert_eq!(out.effects, vec![Effect::Undo]);
    }

    #[test] fn clipboard_keys_pass_through() {
        let mut b = Buf::new("abc");
        let out = b.v.feed(0x16, &Ctx { t: &b.t, caret: 0, nl: &[LF], page: 20 });
        assert!(out.pass);
    }

    #[test] fn escape_cancels_pending() {
        let b = run("abc", "d<Esc>x");
        assert_eq!(b.text(), "bc");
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
}
