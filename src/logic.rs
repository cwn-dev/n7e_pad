//! Text logic with no window state, kept apart from the UI code so it can be
//! unit-tested and fuzzed (see `src/tests/`). Everything here works on plain
//! UTF-16 slices; only `fold_table` calls Win32.

use crate::ffi::*;
use std::sync::OnceLock;

const CR: u16 = b'\r' as u16;
const LF: u16 = b'\n' as u16;
const TAB: u16 = b'\t' as u16;
const SPACE: u16 = b' ' as u16;
const QUOTE: u16 = b'"' as u16;

// ---------------------------------------------------------------- find / replace

/// 64K-entry lowercase table built once with CharLowerBuffW (locale-correct,
/// O(1) per char). Built on first use, never at startup (CLAUDE.md §5).
pub fn fold_table() -> &'static [u16] {
    static FOLD: OnceLock<Box<[u16]>> = OnceLock::new();
    FOLD.get_or_init(|| {
        let mut t: Vec<u16> = (0..=0xFFFFu32).map(|c| c as u16).collect();
        // Leave surrogates alone; lowercase the rest.
        unsafe {
            CharLowerBuffW(t.as_mut_ptr(), 0xD800);
            CharLowerBuffW(t.as_mut_ptr().add(0xE000), 0x2000);
        }
        t.into_boxed_slice()
    })
}

/// Does `p` occur in `t` at `i`? `fold` makes the comparison case-insensitive.
pub fn matches_at(t: &[u16], i: usize, p: &[u16], fold: Option<&[u16]>) -> bool {
    let Some(end) = i.checked_add(p.len()) else { return false };
    if end > t.len() { return false; }
    match fold {
        None => &t[i..end] == p,
        Some(f) => t[i..end].iter().zip(p).all(|(&a, &b)| f[a as usize] == f[b as usize]),
    }
}

/// Search down for the first match starting at or after `from`, or up for
/// the last match starting before `from`.
pub fn find_in(t: &[u16], p: &[u16], from: usize, down: bool, fold: Option<&[u16]>) -> Option<usize> {
    if p.is_empty() || p.len() > t.len() { return None; }
    let end = t.len() - p.len() + 1; // matches start before this
    let first = p[0];
    let ff = fold.map(|f| f[first as usize]);
    // Most positions fail on the first character, so test that before the
    // rest. (Plain loops: as iterators this ran three times slower.)
    let same = |c: u16| match (fold, ff) { (Some(f), Some(x)) => f[c as usize] == x, _ => c == first };
    if down {
        let mut i = from;
        while i < end {
            if same(t[i]) && matches_at(t, i, p, fold) { return Some(i); }
            i += 1;
        }
    } else {
        let mut i = from.min(end);
        while i > 0 {
            i -= 1;
            if same(t[i]) && matches_at(t, i, p, fold) { return Some(i); }
        }
    }
    None
}

/// Find Next / Find Previous from the selection `s..e`: down searches from
/// `e`, up from `s`. With `wrap`, a miss carries on from the top (down) or the
/// bottom (up). The flag says whether it wrapped.
pub fn find_next(t: &[u16], p: &[u16], s: usize, e: usize, down: bool, wrap: bool, fold: Option<&[u16]>) -> Option<(usize, bool)> {
    if let Some(i) = find_in(t, p, if down { e } else { s }, down, fold) { return Some((i, false)); }
    if !wrap { return None; }
    find_in(t, p, if down { 0 } else { t.len() }, down, fold).map(|i| (i, true))
}

/// Replace every non-overlapping match, left to right. Returns the new text
/// and the number of replacements, or `None` if there was no match.
pub fn replace_all(t: &[u16], p: &[u16], r: &[u16], fold: Option<&[u16]>) -> Option<(Vec<u16>, usize)> {
    if p.is_empty() { return None; }
    // +1: room for the NUL that main.rs adds for the edit control, so a
    // same-length replacement never reallocates the whole document.
    let mut out: Vec<u16> = Vec::with_capacity(t.len() + 1);
    let (mut i, mut n) = (0, 0);
    while let Some(j) = find_in(t, p, i, true, fold) {
        out.extend_from_slice(&t[i..j]);
        out.extend_from_slice(r);
        i = j + p.len();
        n += 1;
    }
    if n == 0 { return None; }
    out.extend_from_slice(&t[i..]);
    Some((out, n))
}

/// The text to pre-fill the Find box with: a selection shorter than 128
/// characters that doesn't span lines, like the original.
pub fn find_seed(sel: &[u16]) -> Option<&[u16]> {
    if sel.is_empty() || sel.len() >= 128 || sel.iter().any(|&c| c == CR || c == LF) { None } else { Some(sel) }
}

/// NUL-terminated contents of a fixed-size dialog buffer.
pub fn until_nul(b: &[u16]) -> &[u16] { &b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())] }

// ---------------------------------------------------------------- editing

/// Where Ctrl+Backspace should delete back to from `caret`: one line break,
/// or trailing blanks plus one word, or a single punctuation character.
pub fn prev_word_start(t: &[u16], caret: usize) -> usize {
    let is_space = |c: u16| c == SPACE || c == TAB;
    let is_nl = |c: u16| c == CR || c == LF;
    let is_word = |c: u16| c > 127 || (c as u8).is_ascii_alphanumeric() || c == b'_' as u16;
    let mut i = caret.min(t.len());
    if i > 0 && is_nl(t[i - 1]) {
        i -= 1;
        if i > 0 && t[i] == LF && t[i - 1] == CR { i -= 1; }
        return i;
    }
    while i > 0 && is_space(t[i - 1]) { i -= 1; }
    if i > 0 && is_word(t[i - 1]) {
        while i > 0 && is_word(t[i - 1]) { i -= 1; }
    } else if i > 0 && !is_nl(t[i - 1]) {
        i -= 1;
    }
    i
}

/// Columns per tab stop: on screen, in print and for Shift+Tab. The original's are 8.
pub const TAB_WIDTH: usize = 4;

/// What Tab or Shift+Tab does to the caret's line, or to every line the
/// selection touches except one it only reaches the start of: Tab puts a tab
/// before each non-empty line, Shift+Tab takes one tab stop's worth of
/// indentation off each (Vim keys' `>` and `<` do the same). `shift_text`
/// gives the new text.
#[derive(Debug, PartialEq, Eq)]
pub struct Shift {
    /// `t[from..to]`, from the first changed line to the end of the last,
    /// becomes `len` characters.
    pub from: usize,
    pub to: usize,
    pub len: usize,
    /// The selection afterwards, ends in the order given. A position inside
    /// removed indentation moves to where it started; one at a line start
    /// stays in front of an added tab.
    pub sel: (usize, usize),
}

/// Plan Tab (`indent`) or Shift+Tab for the selection `anchor`..`caret`;
/// `None` if no line changes.
pub fn shift(t: &[u16], anchor: usize, caret: usize, indent: bool) -> Option<Shift> {
    let (a, b) = (anchor.min(t.len()), caret.min(t.len()));
    let end = a.max(b);
    let mut ls = line_start(t, a.min(b));
    let (mut from, mut to, mut grow, mut da, mut db) = (None, 0, 0isize, 0isize, 0isize);
    loop {
        let le = line_end(t, ls);
        let (cut, add) = line_edit(t, ls, le, indent);
        if cut + add > 0 {
            from.get_or_insert(ls);
            to = le;
            grow += add as isize - cut as isize;
            // Only text after the line start moves a position.
            let moved = |p: usize| if p > ls { add as isize - cut.min(p - ls) as isize } else { 0 };
            da += moved(a);
            db += moved(b);
        }
        match after(t, le) { Some(nx) if nx < end => ls = nx, _ => break }
    }
    let from = from?;
    let at = |p: usize, d: isize| (p as isize + d) as usize;
    Some(Shift { from, to, len: at(to - from, grow), sel: (at(a, da), at(b, db)) })
}

/// The text that replaces `t[o.from..o.to]`, added to `out`.
pub fn shift_text(t: &[u16], o: &Shift, indent: bool, out: &mut Vec<u16>) {
    let mut ls = o.from;
    while ls < o.to {
        let le = line_end(t, ls);
        let (cut, add) = line_edit(t, ls, le, indent);
        let nx = after(t, le).map_or(o.to, |nx| nx.min(o.to));
        if add > 0 { out.push(TAB); }
        out.extend_from_slice(&t[ls + cut..nx]);
        ls = nx;
    }
}

/// (characters cut, tabs added) at the start of the line `ls..le`.
fn line_edit(t: &[u16], ls: usize, le: usize, indent: bool) -> (usize, usize) {
    if indent { (0, (le > ls) as usize) } else { (indent_step(t, ls), 0) }
}

/// One tab stop's worth of indentation at the line start `i`: a tab, or up
/// to `TAB_WIDTH` spaces and the tab after them if there are fewer.
fn indent_step(t: &[u16], i: usize) -> usize {
    let mut n = 0;
    while n < TAB_WIDTH && t.get(i + n) == Some(&SPACE) { n += 1; }
    if n < TAB_WIDTH && t.get(i + n) == Some(&TAB) { n += 1; }
    n
}

/// Start of the line `p` is on. Between the CR and LF of a CRLF counts as
/// the end of its line.
fn line_start(t: &[u16], p: usize) -> usize {
    let mut p = p.min(t.len());
    if p > 0 && t[p - 1] == CR && t.get(p) == Some(&LF) { p -= 1; }
    t[..p].iter().rposition(|&c| c == CR || c == LF).map_or(0, |i| i + 1)
}

/// Where the line starting at `ls` ends: its line break, or the end of the text.
fn line_end(t: &[u16], ls: usize) -> usize {
    t[ls..].iter().position(|&c| c == CR || c == LF).map_or(t.len(), |j| ls + j)
}

/// Start of the line after the line break at `le`, if there is one.
fn after(t: &[u16], le: usize) -> Option<usize> {
    let c = *t.get(le)?;
    Some(if c == CR && t.get(le + 1) == Some(&LF) { le + 2 } else { le + 1 })
}

pub const ZOOM_MIN: u32 = 10;
pub const ZOOM_MAX: u32 = 500;

/// Next zoom level up: the next multiple of 10, capped at 500%.
pub fn zoom_in(pct: u32) -> u32 { ((pct / 10).saturating_add(1).saturating_mul(10)).clamp(ZOOM_MIN, ZOOM_MAX) }

/// Next zoom level down: the previous multiple of 10, at least 10%.
pub fn zoom_out(pct: u32) -> u32 { (pct.saturating_add(9) / 10).saturating_sub(1).saturating_mul(10).clamp(ZOOM_MIN, ZOOM_MAX) }

// ---------------------------------------------------------------- paths and messages

/// The file-name part of a path (after the last `\` or `/`).
pub fn file_name(path: &[u16]) -> &[u16] {
    let start = path.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16).map(|i| i + 1).unwrap_or(0);
    &path[start..]
}

/// Fill a message template's `%%` with a file name.
pub fn fmt_name(template: &str, name: &str) -> String { template.replace("%%", name) }

/// Split a raw command line the way the original does: skip the program name
/// (quote-aware), then blanks; a leading `/p` or `/P` means print; the rest
/// is one path with its double quotes removed. Runs of spaces inside an
/// unquoted path are kept, which re-joining `argv` would lose.
pub fn split_cmdline(raw: &[u16]) -> (bool, Option<Vec<u16>>) {
    let raw = until_nul(raw);
    let mut i = 0;
    let mut quoted = false;
    while i < raw.len() && (quoted || (raw[i] != SPACE && raw[i] != TAB)) {
        if raw[i] == QUOTE { quoted = !quoted; }
        i += 1;
    }
    let skip_blanks = |mut i: usize| { while i < raw.len() && (raw[i] == SPACE || raw[i] == TAB) { i += 1; } i };
    i = skip_blanks(i);
    let mut print = false;
    let is_p = raw.len() >= i + 2 && raw[i] == b'/' as u16 && (raw[i + 1] | 0x20) == b'p' as u16
        && (i + 2 == raw.len() || raw[i + 2] == SPACE || raw[i + 2] == TAB);
    if is_p {
        print = true;
        i = skip_blanks(i + 2);
    }
    let path: Vec<u16> = raw[i..].iter().copied().filter(|&c| c != QUOTE).collect();
    let end = path.iter().rposition(|&c| c != SPACE && c != TAB).map(|e| e + 1).unwrap_or(0);
    if end == 0 { (print, None) } else { (print, Some(path[..end].to_vec())) }
}

// ---------------------------------------------------------------- loading

/// The edit control stops at the first NUL, which would silently truncate the
/// document (and the file, on save). The original turns NULs into spaces.
pub fn nul_to_space(t: &mut [u16]) {
    for c in t.iter_mut() { if *c == 0 { *c = SPACE; } }
}

// ---------------------------------------------------------------- printing

/// Split into physical lines (CRLF, LF or CR) and expand tabs to `TAB_WIDTH` columns.
pub fn print_lines(text: &[u16]) -> Vec<Vec<u16>> {
    let mut out = Vec::new();
    let mut cur: Vec<u16> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if c == CR || c == LF {
            out.push(core::mem::take(&mut cur));
            if c == CR && i + 1 < text.len() && text[i + 1] == LF { i += 1; }
        } else if c == TAB {
            let n = TAB_WIDTH - cur.len() % TAB_WIDTH;
            cur.extend(core::iter::repeat(SPACE).take(n));
        } else {
            cur.push(c);
        }
        i += 1;
    }
    out.push(cur);
    out
}

/// How many characters of `rest` to print on this line, given that `fit`
/// fit in the width: at least one (so printing always progresses), breaking
/// after the last space when the line has to wrap.
pub fn wrap_len(rest: &[u16], fit: usize) -> usize {
    let mut n = fit.max(1).min(rest.len());
    if n < rest.len() {
        if let Some(sp) = rest[..n].iter().rposition(|&c| c == SPACE) { if sp > 0 { n = sp + 1; } }
    }
    n
}

/// The plugin list in Help > About, from (file, name if loaded) pairs.
pub fn plugin_list<'a>(files: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> String {
    let lines: Vec<String> = files.into_iter().map(|(file, name)| match name {
        Some(n) => format!("    {} ({})", n, file),
        None => format!("    {} (not loaded)", file),
    }).collect();
    if lines.is_empty() {
        "Plugins: none. To add one, copy its DLL into the plugins folder next to n7e_pad.exe.".into()
    } else {
        format!("Plugins:\n{}", lines.join("\n"))
    }
}
