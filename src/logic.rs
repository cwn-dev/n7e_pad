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
    let last = t.len() - p.len();
    if down {
        let first = p[0];
        let ff = fold.map(|f| f[first as usize]);
        let mut i = from;
        while i <= last {
            let c = t[i];
            let hit = match (fold, ff) { (Some(f), Some(x)) => f[c as usize] == x, _ => c == first };
            if hit && matches_at(t, i, p, fold) { return Some(i); }
            i += 1;
        }
        None
    } else {
        let mut i = from.min(last + 1);
        while i > 0 {
            i -= 1;
            if matches_at(t, i, p, fold) { return Some(i); }
        }
        None
    }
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
    let mut out: Vec<u16> = Vec::with_capacity(t.len());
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

pub const ZOOM_MIN: u32 = 10;
pub const ZOOM_MAX: u32 = 500;

/// Next zoom level up: the next multiple of 10, capped at 500%.
pub fn zoom_in(pct: u32) -> u32 { ((pct / 10).saturating_add(1).saturating_mul(10)).clamp(ZOOM_MIN, ZOOM_MAX) }

/// Next zoom level down: the previous multiple of 10, at least 10%.
pub fn zoom_out(pct: u32) -> u32 { (pct.saturating_add(9) / 10).saturating_sub(1).saturating_mul(10).clamp(ZOOM_MIN, ZOOM_MAX) }

/// Percent-encode a selection for a search URL (spaces become '+').
pub fn url_query(s: &str) -> String {
    let mut q = String::with_capacity(s.len());
    for b in s.trim().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => q.push(b as char),
            b' ' => q.push('+'),
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                q.push('%');
                q.push(HEX[(b >> 4) as usize] as char);
                q.push(HEX[(b & 15) as usize] as char);
            }
        }
    }
    q
}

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

/// Split into physical lines (CRLF, LF or CR) and expand tabs to 8 columns.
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
            let n = 8 - cur.len() % 8;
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
