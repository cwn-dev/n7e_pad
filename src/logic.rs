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

/// Replace All with a plugin's search mode: `next(from, not_empty)` gives the
/// first match starting at or after `from` and its replacement, `not_empty`
/// asking it to skip an empty match at `from` (where the last one ended).
/// Matches are taken left to right. Returns as `replace_all` does. `next`
/// must give `from <= start <= end <= t.len()`, and no empty match at `from`
/// when told so, or this may slice out of range or not end.
pub fn replace_matches(t: &[u16], mut next: impl FnMut(usize, bool) -> Option<(usize, usize, Vec<u16>)>) -> Option<(Vec<u16>, usize)> {
    let mut out: Vec<u16> = Vec::with_capacity(t.len() + 1);
    let (mut i, mut n) = (0, 0);
    while let Some((s, e, r)) = next(i, n > 0) {
        out.extend_from_slice(&t[i..s]);
        out.extend_from_slice(&r);
        i = e;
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

/// What a double click at `p` (a position between characters) selects: the
/// run of word characters (as for Ctrl+Backspace), of blanks, or of other
/// characters, that the character after `p` belongs to, or the one before it
/// when that is a word character or the one after is a line break. No
/// trailing blank, unlike the stock control. Empty between two line breaks.
pub fn word_at(t: &[u16], p: usize) -> (usize, usize) {
    let class = |c: u16| match c {
        CR | LF => 0,
        SPACE | TAB => 1,
        c if c > 127 || (c as u8).is_ascii_alphanumeric() || c == b'_' as u16 => 2,
        _ => 3,
    };
    let p = p.min(t.len());
    let after = t.get(p).map_or(0, |&c| class(c));
    let before = if p > 0 { class(t[p - 1]) } else { 0 };
    let k = if after == 2 || before != 2 && after != 0 { after } else { before };
    if k == 0 { return (p, p); }
    let (mut s, mut e) = if k == after { (p, p + 1) } else { (p - 1, p) };
    while s > 0 && class(t[s - 1]) == k { s -= 1; }
    while e < t.len() && class(t[e]) == k { e += 1; }
    (s, e)
}

/// The file line holding `p`, with its line break (CR, LF or CRLF): what a
/// triple click selects. A position between a CR and its LF counts as before the CR.
pub fn line_at(t: &[u16], p: usize) -> (usize, usize) {
    let mut p = p.min(t.len());
    if p > 0 && p < t.len() && t[p - 1] == CR && t[p] == LF { p -= 1; }
    let s = t[..p].iter().rposition(|&c| c == CR || c == LF).map_or(0, |i| i + 1);
    let e = t[p..].iter().position(|&c| c == CR || c == LF).map_or(t.len(), |i| p + i);
    let e = if t[e..].starts_with(&[CR, LF]) { e + 2 } else if e < t.len() { e + 1 } else { e };
    (s, e)
}

/// Columns per tab stop: on screen and for Shift+Tab. The original's are 8.
pub const TAB_WIDTH: usize = 4;

/// How many spaces Tab types at `p` with the `tabs_to_spaces` preference:
/// enough to reach the next tab stop, as a tab would. Columns count from the
/// start of `p`'s line, a tab to its stop (`columns` for the rest).
pub fn spaces_to_tab_stop(t: &[u16], p: usize) -> usize {
    let p = p.min(t.len());
    let col = char::decode_utf16(t[line_start(t, p)..p].iter().copied()).fold(0, |col, c| match c {
        Ok('\t') => col + TAB_WIDTH - col % TAB_WIDTH,
        Ok(c) => col + columns(c as u32),
        Err(_) => col + 1,
    });
    TAB_WIDTH - col % TAB_WIDTH
}

pub use crate::columns::columns;

/// What Tab puts before a line: a tab, or with `spaces` (the
/// `tabs_to_spaces` preference) a tab stop's worth of spaces.
fn indent_text(spaces: bool) -> &'static [u16] { if spaces { &[SPACE; TAB_WIDTH] } else { &[TAB] } }

/// What Tab or Shift+Tab does to the caret's line, or to every line the
/// selection touches except one it only reaches the start of: Tab puts a tab
/// (with `spaces`, 4 spaces) before each non-empty line, Shift+Tab takes one
/// tab stop's worth of indentation off each (Vim keys' `>` and `<` do the
/// same). `shift_text` gives the new text.
#[derive(Debug, PartialEq, Eq)]
pub struct Shift {
    /// `t[from..to]`, from the first changed line to the end of the last,
    /// becomes `len` characters.
    pub from: usize,
    pub to: usize,
    pub len: usize,
    /// The selection afterwards, ends in the order given. A position inside
    /// removed indentation moves to where it started; one at a line start
    /// stays in front of added indentation.
    pub sel: (usize, usize),
}

/// Plan Tab (`indent`) or Shift+Tab for the selection `anchor`..`caret`;
/// `None` if no line changes. `spaces`: Tab indents with spaces.
pub fn shift(t: &[u16], anchor: usize, caret: usize, indent: bool, spaces: bool) -> Option<Shift> {
    let (a, b) = (anchor.min(t.len()), caret.min(t.len()));
    let end = a.max(b);
    let mut ls = line_start(t, a.min(b));
    let (mut from, mut to, mut grow, mut da, mut db) = (None, 0, 0isize, 0isize, 0isize);
    loop {
        let le = line_end(t, ls);
        let (cut, add) = line_edit(t, ls, le, indent, spaces);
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
pub fn shift_text(t: &[u16], o: &Shift, indent: bool, spaces: bool, out: &mut Vec<u16>) {
    let mut ls = o.from;
    while ls < o.to {
        let le = line_end(t, ls);
        let (cut, add) = line_edit(t, ls, le, indent, spaces);
        let nx = after(t, le).map_or(o.to, |nx| nx.min(o.to));
        if add > 0 { out.extend_from_slice(indent_text(spaces)); }
        out.extend_from_slice(&t[ls + cut..nx]);
        ls = nx;
    }
}

/// (characters cut, characters added) at the start of the line `ls..le`.
fn line_edit(t: &[u16], ls: usize, le: usize, indent: bool, spaces: bool) -> (usize, usize) {
    if !indent { (indent_step(t, ls), 0) } else if le > ls { (0, indent_text(spaces).len()) } else { (0, 0) }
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

/// The first line at or after `from` (a line start) that may be `page`
/// pixels wide or more, as (start, length): a cheap upper bound, so the edit
/// control need only measure these. No character is taken to be wider than
/// `ch` pixels, a tab than `tab`, anything past ASCII than `2 * ch`.
/// shortcut: a fallback font's glyph wider than twice the font's widest is missed; measure every line if that is ever seen.
pub fn maybe_wide_line(t: &[u16], mut from: usize, page: u64, ch: u64, tab: u64) -> Option<(usize, usize)> {
    while from < t.len() {
        let (mut i, mut w) = (from, 0u64);
        while i < t.len() && t[i] != CR && t[i] != LF {
            w += if t[i] == 9 { tab } else if t[i] < 0x80 { ch } else { 2 * ch };
            i += 1;
        }
        if w >= page { return Some((from, i - from)); }
        from = after(t, i)?;
    }
    None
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

/// The folder holding a file: the path up to its last `\` or `/`. The
/// separator stays after a drive (`C:\`) or at the start, where cutting it
/// off would name something else. Empty without a separator.
pub fn parent_dir(path: &[u16]) -> &[u16] {
    let Some(i) = path.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) else { return &[] };
    if i == 0 || path[i - 1] == b':' as u16 { &path[..=i] } else { &path[..i] }
}

/// Fill a message template's `%%` with a file name.
pub fn fmt_name(template: &str, name: &str) -> String { template.replace("%%", name) }

/// Split a raw command line the way the original does: skip the program name
/// (quote-aware), then blanks; the rest is one path with its double quotes
/// removed. Runs of spaces inside an unquoted path are kept, which re-joining
/// `argv` would lose. The original's `/p` (print) isn't supported.
pub fn split_cmdline(raw: &[u16]) -> Option<Vec<u16>> {
    let raw = until_nul(raw);
    let mut i = 0;
    let mut quoted = false;
    while i < raw.len() && (quoted || (raw[i] != SPACE && raw[i] != TAB)) {
        if raw[i] == QUOTE { quoted = !quoted; }
        i += 1;
    }
    while i < raw.len() && (raw[i] == SPACE || raw[i] == TAB) { i += 1; }
    let path: Vec<u16> = raw[i..].iter().copied().filter(|&c| c != QUOTE).collect();
    let end = path.iter().rposition(|&c| c != SPACE && c != TAB).map(|e| e + 1).unwrap_or(0);
    if end == 0 { None } else { Some(path[..end].to_vec()) }
}

/// What a second n7e pad sends the window it hands its file to (issue 45):
/// its config file's path, a NUL, then the file's path.
pub fn forward_message(config: &[u16], path: &[u16]) -> Vec<u16> {
    let mut m = Vec::with_capacity(config.len() + 1 + path.len());
    m.extend_from_slice(config);
    m.push(0);
    m.extend_from_slice(path);
    m
}

/// `forward_message` read back from the bytes another process sent: the
/// file's path, if the sender uses the config file `config` (case ignored)
/// and the path is a whole, absolute one. Anything else is refused: the data
/// comes from outside, so nothing about it is assumed (length, alignment, a
/// final NUL).
pub fn forwarded_path(data: &[u8], config: &[u16]) -> Option<Vec<u16>> {
    // Two paths of at most 32767 units each, and the NUL between them.
    if data.len() % 2 != 0 || data.len() > 2 * 2 * 32768 { return None; }
    let units: Vec<u16> = data.chunks_exact(2).map(|b| u16::from_ne_bytes([b[0], b[1]])).collect();
    let nul = units.iter().position(|&c| c == 0)?;
    let (sender, path) = (&units[..nul], &units[nul + 1..]);
    let f = fold_table();
    let same = sender.len() == config.len() && sender.iter().zip(config).all(|(&x, &y)| f[x as usize] == f[y as usize]);
    use std::os::windows::ffi::OsStringExt;
    let absolute = std::path::Path::new(&std::ffi::OsString::from_wide(path)).is_absolute();
    (same && absolute && !path.contains(&0)).then(|| path.to_vec())
}

// ---------------------------------------------------------------- loading

/// The edit control stops at the first NUL, which would silently truncate the
/// document (and the file, on save). The original turns NULs into spaces.
pub fn nul_to_space(t: &mut [u16]) {
    for c in t.iter_mut() { if *c == 0 { *c = SPACE; } }
}

/// `t` with each of its line breaks (CR LF, LF or CR) as `eol`, as the edit
/// control pastes it. None if there isn't the memory.
pub fn with_eol(t: &[u16], eol: &[u16]) -> Option<Vec<u16>> {
    const CR: u16 = 13;
    const LF: u16 = 10;
    let breaks = t.iter().filter(|&&c| c == CR || c == LF).count();
    let mut v = Vec::new();
    v.try_reserve_exact(t.len() + breaks).ok()?;
    let mut i = 0;
    while i < t.len() {
        match t[i] {
            CR | LF => { v.extend_from_slice(eol); i += if t[i..].starts_with(&[CR, LF]) { 2 } else { 1 }; }
            c => { v.push(c); i += 1; }
        }
    }
    Some(v)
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
