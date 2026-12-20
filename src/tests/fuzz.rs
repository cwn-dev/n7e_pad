//! Randomised property tests ("fuzzing" without external crates).
//!
//! Coverage-guided fuzzers (cargo-fuzz / libFuzzer) need nightly Rust, the
//! MSVC toolchain and external crates, none of which this project uses, so
//! these tests generate structured random input instead and check
//! properties that must always hold: no panics, round trips, and agreement
//! with simple reference implementations.
//!
//! `N7E_FUZZ_ITERS` sets the number of cases per property (default 10000).
//! `N7E_FUZZ_SEED` sets the seed: a number (decimal or 0x-hex) or `random`.
//! Each test prints its seed, which cargo shows when a test fails; rerun with
//! that seed to reproduce.

use super::Rng;
use crate::logic::*;
use crate::settings::Settings;
use crate::text::{self, Encoding};

pub(super) fn iters() -> usize {
    std::env::var("N7E_FUZZ_ITERS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000)
}

pub(super) fn rng(test: &str) -> Rng {
    let v = std::env::var("N7E_FUZZ_SEED").unwrap_or_default();
    let v = v.trim();
    let base = if v.eq_ignore_ascii_case("random") {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
    } else if let Some(h) = v.strip_prefix("0x") {
        u64::from_str_radix(h, 16).expect("N7E_FUZZ_SEED")
    } else if !v.is_empty() {
        v.parse().expect("N7E_FUZZ_SEED")
    } else {
        0x6E37_655F_7061_6421
    };
    // Give each test its own stream so they don't all see the same inputs.
    let seed = test.bytes().fold(base, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01B3));
    println!("{test}: N7E_FUZZ_SEED={base:#x} iterations={}", iters());
    Rng::new(seed)
}

// ---------------------------------------------------------------- generators

/// Characters chosen to hit the interesting cases: line breaks, tabs, NUL,
/// case pairs, non-ASCII, BOM, noncharacters and both halves of surrogates.
const UNITS: &[u16] = &[
    b'a' as u16, b'b' as u16, b'A' as u16, b'B' as u16, b' ' as u16, b'\t' as u16, b'\r' as u16, b'\n' as u16,
    b'_' as u16, b'.' as u16, b'"' as u16, b'/' as u16, b'p' as u16, b'P' as u16, b'0' as u16,
    0, 0xE9, 0xC9, 0x3A3, 0x3C3, 0x4E2D, 0xFEFF, 0xFFFE, 0xFFFF, 0xD83D, 0xDE00,
];

fn units(r: &mut Rng, max: usize) -> Vec<u16> {
    let n = r.below(max + 1);
    (0..n).map(|_| if r.chance(8) { r.next() as u16 } else { r.pick(UNITS) }).collect()
}

/// Well-formed UTF-16 (pairs kept together), no NUL.
fn valid_text(r: &mut Rng, max: usize) -> Vec<u16> {
    let n = r.below(max + 1);
    let mut s = String::new();
    for _ in 0..n {
        let c = match r.below(6) {
            0 => r.pick(&['\r', '\n', '\t', ' ']),
            1 => char::from_u32(0x20 + r.below(0x5F) as u32).unwrap(),
            2 => r.pick(&['é', 'Σ', 'σ', 'ß', '中', '\u{FEFF}', '😀', '\u{10FFFF}']),
            _ => loop {
                if let Some(c) = char::from_u32(1 + r.below(0x10FFFF) as u32) { break c; }
            },
        };
        s.push(c);
    }
    s.encode_utf16().collect()
}

fn bytes(r: &mut Rng, max: usize) -> Vec<u8> {
    let n = r.below(max + 1);
    let mut v: Vec<u8> = (0..n).map(|_| match r.below(4) {
        0 => r.next() as u8,
        1 => 0,
        _ => { let pool = b"ab \r\n\xEF\xBB\xBF\xFF\xFE\xC3\xA9"; pool[r.below(pool.len())] }
    }).collect();
    // Sometimes start with a BOM.
    if r.chance(4) {
        let boms: [&[u8]; 3] = [b"\xEF\xBB\xBF", b"\xFF\xFE", b"\xFE\xFF"];
        let mut b = r.pick(&boms).to_vec();
        b.extend(v);
        v = b;
    }
    v
}

// ---------------------------------------------------------------- reference implementations

fn ref_find(t: &[u16], p: &[u16], from: usize, down: bool, fold: Option<&[u16]>) -> Option<usize> {
    if p.is_empty() || p.len() > t.len() { return None; }
    let eq = |a: u16, b: u16| match fold { Some(f) => f[a as usize] == f[b as usize], None => a == b };
    let at = |i: usize| t[i..i + p.len()].iter().zip(p).all(|(&a, &b)| eq(a, b));
    let last = t.len() - p.len();
    if down { (from..=last).find(|&i| at(i)) } else { (0..=last).rev().find(|&i| i < from && at(i)) }
}

fn ref_replace_all(t: &[u16], p: &[u16], r: &[u16], fold: Option<&[u16]>) -> Option<(Vec<u16>, usize)> {
    if p.is_empty() { return None; }
    let (mut out, mut i, mut n) = (Vec::new(), 0, 0);
    while i < t.len() {
        if ref_find(t, p, i, true, fold) == Some(i) {
            out.extend_from_slice(r);
            i += p.len();
            n += 1;
        } else {
            out.push(t[i]);
            i += 1;
        }
    }
    if n == 0 { None } else { Some((out, n)) }
}

/// Tab (`indent`) or Shift+Tab the slow way: split into lines, give each
/// touched non-empty line a tab (with `spaces`, a tab stop's worth of spaces)
/// or cut its indentation by columns (up to the first tab stop), and map the
/// selection.
fn ref_shift(t: &[u16], a: usize, b: usize, indent: bool, spaces: bool) -> Option<(Vec<u16>, (usize, usize))> {
    let (cr, lf, sp, tab) = (b'\r' as u16, b'\n' as u16, b' ' as u16, b'\t' as u16);
    let unit = if spaces { vec![sp; TAB_WIDTH] } else { vec![tab] };
    let (a, b) = (a.min(t.len()), b.min(t.len()));
    // Lines as (start, start of the next one), CRLF as one break.
    let mut lines = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < t.len() {
        if t[i] == cr || t[i] == lf {
            i += if t[i] == cr && t.get(i + 1) == Some(&lf) { 2 } else { 1 };
            lines.push((start, i));
            start = i;
        } else {
            i += 1;
        }
    }
    lines.push((start, t.len()));
    let line_of = |p: usize| lines.iter().rposition(|&(ls, _)| ls <= p).unwrap();
    let (s, e) = (a.min(b), a.max(b));
    let (first, mut last) = (line_of(s), line_of(e));
    if last > first && lines[last].0 == e { last -= 1; }
    let (mut out, mut cuts, mut adds) = (Vec::new(), Vec::new(), Vec::new());
    for (k, &(ls, next)) in lines.iter().enumerate() {
        let mut j = ls;
        let touched = (first..=last).contains(&k);
        if touched && indent && ls < t.len() && t[ls] != cr && t[ls] != lf {
            out.extend_from_slice(&unit);
            adds.push(ls);
        }
        if touched && !indent {
            let mut col = 0;
            while j < next && col < TAB_WIDTH && (t[j] == sp || t[j] == tab) {
                col = if t[j] == tab { TAB_WIDTH } else { col + 1 };
                j += 1;
            }
        }
        if j > ls { cuts.push((ls, j)); }
        out.extend_from_slice(&t[j..next]);
    }
    if cuts.is_empty() && adds.is_empty() { return None; }
    let map = |p: usize| p + adds.iter().filter(|&&c| c < p).count() * unit.len()
        - cuts.iter().map(|&(c, d)| if p >= d { d - c } else if p > c { p - c } else { 0 }).sum::<usize>();
    Some((out, (map(a), map(b))))
}

// ---------------------------------------------------------------- properties

#[test]
fn fuzz_find_matches_reference() {
    let mut r = rng("find");
    let fold = fold_table();
    for i in 0..iters() {
        // A small alphabet makes matches common.
        let alpha = [b'a' as u16, b'A' as u16, b'b' as u16, 0xE9, 0xC9, b'\n' as u16];
        let t: Vec<u16> = (0..r.below(40)).map(|_| r.pick(&alpha)).collect();
        let p: Vec<u16> = (0..r.below(4)).map(|_| r.pick(&alpha)).collect();
        let from = r.below(t.len() + 3);
        let down = r.chance(2);
        let f = if r.chance(2) { Some(fold) } else { None };
        let got = find_in(&t, &p, from, down, f);
        assert_eq!(got, ref_find(&t, &p, from, down, f), "case {i}: t={t:?} p={p:?} from={from} down={down} ci={}", f.is_some());
        if let Some(j) = got {
            assert!(matches_at(&t, j, &p, f));
            assert!(if down { j >= from } else { j < from });
        }
        // Wrap-around: the same hit when there is one past the selection,
        // otherwise the first (down) or last (up) match in the whole text.
        let (s, e) = { let a = r.below(t.len() + 1); let b = r.below(t.len() + 1); (a.min(b), a.max(b)) };
        let wrap = r.chance(2);
        let want = match ref_find(&t, &p, if down { e } else { s }, down, f) {
            Some(j) => Some((j, false)),
            None if wrap => ref_find(&t, &p, if down { 0 } else { t.len() }, down, f).map(|j| (j, true)),
            None => None,
        };
        assert_eq!(find_next(&t, &p, s, e, down, wrap, f), want, "case {i}: t={t:?} p={p:?} sel={s}..{e} down={down} wrap={wrap}");
    }
}

#[test]
fn fuzz_replace_all_matches_reference() {
    let mut r = rng("replace_all");
    let fold = fold_table();
    for i in 0..iters() {
        let alpha = [b'a' as u16, b'A' as u16, b'b' as u16, b'\r' as u16, b'\n' as u16];
        let t: Vec<u16> = (0..r.below(40)).map(|_| r.pick(&alpha)).collect();
        let p: Vec<u16> = (0..r.below(4)).map(|_| r.pick(&alpha)).collect();
        let rep: Vec<u16> = (0..r.below(4)).map(|_| r.pick(&alpha)).collect();
        let f = if r.chance(2) { Some(fold) } else { None };
        let got = replace_all(&t, &p, &rep, f);
        assert_eq!(got, ref_replace_all(&t, &p, &rep, f), "case {i}: t={t:?} p={p:?} r={rep:?}");
        if let Some((out, n)) = got {
            assert_eq!(out.len() as isize, t.len() as isize + n as isize * (rep.len() as isize - p.len() as isize));
        }
    }
}

#[test]
fn fuzz_prev_word_start() {
    let mut r = rng("prev_word");
    for i in 0..iters() {
        let t = units(&mut r, 30);
        let caret = r.below(t.len() + 3);
        let s = prev_word_start(&t, caret);
        let c = caret.min(t.len());
        assert!(s <= c, "case {i}: went forward");
        if c > 0 { assert!(s < c, "case {i}: no progress in {t:?} at {caret}"); }
        // It deletes at most one line break, and only as the whole deletion.
        let cut = &t[s..c];
        let breaks = cut.iter().filter(|&&u| u == b'\r' as u16 || u == b'\n' as u16).count();
        if breaks > 0 {
            assert!(cut == [b'\r' as u16, b'\n' as u16] || cut.len() == 1, "case {i}: deleted {cut:?}");
        }
    }
}

/// Against taking one space at a time until a tab stop.
#[test]
fn fuzz_spaces_back_to_tab_stop() {
    let mut r = rng("spaces_back");
    for i in 0..iters() {
        let t: Vec<u16> = units(&mut r, 20).into_iter().flat_map(|u| vec![u; if u == b' ' as u16 { 1 + r.below(9) } else { 1 }]).collect();
        let p = r.below(t.len() + 3);
        let end = p.min(t.len());
        let mut q = end;
        while q > 0 && t[q - 1] == b' ' as u16 {
            q -= 1;
            if spaces_to_tab_stop(&t, q) == TAB_WIDTH { break; }
        }
        assert_eq!(spaces_back_to_tab_stop(&t, p), end - q, "case {i}: {t:?} at {p}");
    }
}

#[test]
fn fuzz_word_and_line_at() {
    let mut r = rng("word_line_at");
    let nl = |u: u16| u == b'\r' as u16 || u == b'\n' as u16;
    for i in 0..iters() {
        let t = units(&mut r, 30);
        let p = r.below(t.len() + 1);
        let (s, e) = word_at(&t, p);
        assert!(s <= p && p <= e && e <= t.len(), "case {i}: word {s}..{e} misses {p} in {t:?}");
        assert!(!t[s..e].iter().any(|&u| nl(u)), "case {i}: word takes a line break");
        let (s, e) = line_at(&t, p);
        assert!(s <= p && p <= e && e <= t.len(), "case {i}: line {s}..{e} in {t:?}");
        assert!(s == 0 || nl(t[s - 1]), "case {i}: line starts mid-line");
        assert!(e == t.len() || nl(t[e - 1]), "case {i}: line ends mid-line");
        let breaks = t[s..e].iter().position(|&u| nl(u)).map_or(0, |k| e - s - k);
        assert!(breaks <= 2 && (breaks < 2 || t[e - 2..e] == [b'\r' as u16, b'\n' as u16]), "case {i}: {t:?} {s}..{e}");
    }
}

#[test]
fn fuzz_shift_matches_reference() {
    let mut r = rng("shift");
    // Mostly blanks and line breaks, so lines are often indented, sometimes by more than one tab stop.
    let alpha = [b' ' as u16, b' ' as u16, b' ' as u16, b'\t' as u16, b'\t' as u16, b'\r' as u16, b'\n' as u16,
                 b'a' as u16, 0xA0, 0xD83D, 0xDE00];
    for i in 0..iters() {
        let t: Vec<u16> = (0..r.below(40)).map(|_| r.pick(&alpha)).collect();
        let (a, b) = (r.below(t.len() + 3), r.below(t.len() + 3));
        let (indent, spaces) = (r.chance(2), r.chance(2));
        let want = ref_shift(&t, a, b, indent, spaces);
        let Some(o) = shift(&t, a, b, indent, spaces) else {
            assert_eq!(want, None, "case {i}: no change to {t:?} with {a}..{b}, indent={indent}, spaces={spaces}");
            continue;
        };
        assert!(o.from < o.to && o.to <= t.len(), "case {i}: {o:?}");
        let mut new = t[..o.from].to_vec();
        shift_text(&t, &o, indent, spaces, &mut new);
        assert_eq!(new.len(), o.from + o.len, "case {i}: shift_text's length");
        new.extend_from_slice(&t[o.to..]);
        assert_eq!(Some((new, o.sel)), want, "case {i}: {t:?} with {a}..{b}, indent={indent}, spaces={spaces}");
    }
}

#[test]
fn fuzz_split_cmdline() {
    let mut r = rng("cmdline");
    for i in 0..iters() {
        let raw = units(&mut r, 40);
        let path = split_cmdline(&raw);
        if let Some(p) = &path {
            assert!(!p.is_empty(), "case {i}");
            assert!(!p.contains(&(b'"' as u16)), "case {i}: quotes left in {p:?}");
            assert!(!p.contains(&0), "case {i}");
            let last = *p.last().unwrap();
            assert!(last != b' ' as u16 && last != b'\t' as u16, "case {i}: trailing blank");
        }

        // Round trip: any name without quotes, NUL or edge blanks survives being quoted.
        let name: Vec<u16> = units(&mut r, 20).into_iter().filter(|&c| c != b'"' as u16 && c != 0).collect();
        let trimmed: Vec<u16> = {
            let is_blank = |c: &u16| *c == b' ' as u16 || *c == b'\t' as u16;
            let start = name.iter().position(|c| !is_blank(c)).unwrap_or(name.len());
            let end = name.iter().rposition(|c| !is_blank(c)).map(|e| e + 1).unwrap_or(start);
            name[start..end].to_vec()
        };
        let mut line: Vec<u16> = "\"C:\\Program Files\\n7e_pad.exe\" ".encode_utf16().collect();
        line.push(b'"' as u16);
        line.extend(&trimmed);
        line.push(b'"' as u16);
        assert_eq!(split_cmdline(&line), if trimmed.is_empty() { None } else { Some(trimmed.clone()) }, "case {i}: {line:?}");
    }
}

#[test]
fn fuzz_detect_and_decode_never_misbehave() {
    let mut r = rng("decode");
    let encs = [Encoding::Ansi, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Utf8, Encoding::Utf8Bom];
    for i in 0..iters() {
        let b = bytes(&mut r, 300);
        let detected = text::detect(&b);
        for enc in encs.iter().copied().chain(Some(detected)) {
            let v = text::decode(&b, enc);
            assert_eq!(v.last(), Some(&0), "case {i}: {enc:?} not terminated");
            assert!(!v[..v.len() - 1].contains(&0), "case {i}: {enc:?} left an interior NUL, which truncates the edit control");
        }
        // BOM detection is exact.
        match detected {
            Encoding::Utf8Bom => assert!(b.starts_with(b"\xEF\xBB\xBF")),
            Encoding::Utf16Be => assert!(b.starts_with(b"\xFE\xFF")),
            Encoding::Utf8 => assert!(core::str::from_utf8(&b).is_ok(), "case {i}: claimed UTF-8"),
            _ => {}
        }
    }
}

#[test]
fn fuzz_unicode_round_trips() {
    let mut r = rng("round_trip");
    for i in 0..iters() {
        // UTF-16 keeps every code unit, even lone surrogates (but not NUL,
        // which the edit control can't hold).
        let raw: Vec<u16> = units(&mut r, 60).into_iter().filter(|&c| c != 0).collect();
        for enc in [Encoding::Utf16Le, Encoding::Utf16Be] {
            let (b, lost) = text::encode(&raw, enc).unwrap();
            assert!(!lost);
            assert_eq!(text::detect(&b), enc, "case {i}: BOM detected");
            let back = text::decode(&b, enc);
            assert_eq!(&back[..back.len() - 1], &raw[..], "case {i}: {enc:?}");
        }

        // UTF-8 keeps every valid string.
        let t = valid_text(&mut r, 60);
        for enc in [Encoding::Utf8, Encoding::Utf8Bom] {
            let (b, lost) = text::encode(&t, enc).unwrap();
            assert!(!lost);
            let d = text::detect(&b);
            let back = text::decode(&b, d);
            let back = &back[..back.len() - 1];
            if enc == Encoding::Utf8 && t.first() == Some(&0xFEFF) {
                // Text that starts with U+FEFF, saved without a BOM, reads back as a BOM.
                assert_eq!((d, back), (Encoding::Utf8Bom, &t[1..]), "case {i}");
            } else {
                assert_eq!(d, enc, "case {i}: {t:?}");
                assert_eq!(back, &t[..], "case {i}: {enc:?}");
            }
        }

        // ANSI keeps ASCII exactly.
        let ascii: Vec<u16> = (0..r.below(60)).map(|_| 1 + r.below(127) as u16).collect();
        let (b, lost) = text::encode(&ascii, Encoding::Ansi).unwrap();
        assert!(!lost);
        let back = text::decode(&b, Encoding::Ansi);
        assert_eq!(&back[..back.len() - 1], &ascii[..], "case {i}");
    }
}

#[test]
fn fuzz_zoom() {
    let mut r = rng("zoom");
    for i in 0..iters() {
        let z = if r.chance(4) { r.next() as u32 } else { r.below(600) as u32 };
        let up = zoom_in(z);
        let down = zoom_out(z);
        assert!((ZOOM_MIN..=ZOOM_MAX).contains(&up) && (ZOOM_MIN..=ZOOM_MAX).contains(&down), "case {i}: {z}");
        if (ZOOM_MIN..ZOOM_MAX).contains(&z) { assert!(up > z, "case {i}: zoom in from {z}"); }
        if (ZOOM_MIN + 1..=ZOOM_MAX).contains(&z) { assert!(down < z, "case {i}: zoom out from {z}"); }
    }
}

/// Any settings written to a config file, over any text already there, read
/// back as written; every line that isn't a changed setting's is kept; and
/// saving again with nothing changed writes the same text.
#[test]
fn fuzz_config_file() {
    use crate::settings::merge;
    let mut r = rng("config");
    let names = ["font", "font_size", "word_wrap", "Window_X", "find_up", "find_match_case", "Find_Mode", "status_bar", "Tabs_To_Spaces", "other", "#", ";", "["];
    for i in 0..iters() {
        // Junk the file may hold: comments, known and unknown names with any values, odd spacing.
        let mut old = String::new();
        for _ in 0..r.below(8) {
            let line = String::from_utf16_lossy(&units(&mut r, 12)).replace(['\r', '\n'], "");
            let pad = if r.chance(3) { " " } else { "" };
            match r.below(3) {
                0 => old.push_str(&line),
                _ => { old.push_str(pad); old.push_str(r.pick(&names)); old.push_str(pad); old.push('='); old.push_str(&line); }
            }
            old.push_str(r.pick(&["\r\n", "\n"]));
        }
        let loaded = Settings::parse(&old);
        let mut s = loaded.clone();
        let any = |r: &mut Rng| if r.chance(3) { r.next() as i32 } else { r.below(3000) as i32 - 1000 };
        if r.chance(2) { s.point10 = any(&mut r); }
        if r.chance(2) { s.x = any(&mut r); s.w = any(&mut r); }
        if r.chance(2) { s.weight = any(&mut r); }
        if r.chance(2) {
            // A face name of any characters but line breaks, and not starting or ending in a space.
            let t: String = String::from_utf16_lossy(&valid_text(&mut r, 20)).chars()
                .filter(|c| !c.is_whitespace() && !c.is_control()).collect();
            s.face = Settings::parse(&format!("font={t}")).face;
        }
        s.wrap = r.chance(2); s.status_bar = r.chance(2); s.maximized = r.chance(2); s.tabs_to_spaces = r.chance(2); s.open_in_existing_window = r.chance(2);
        s.find_used = r.chance(2); s.match_case = r.chance(2); s.find_mode = r.chance(2);

        let list = s.changes(&loaded);
        let new = merge(&old, &list);
        let back = Settings::parse(&new);
        let (got, want) = (back.entries(), s.entries());
        for ((name, v), (_, w)) in got.iter().zip(&want) {
            let in_list = list.iter().find(|c| c.0 == *name);
            match in_list {
                Some((_, _, true)) => assert_eq!(v, w, "case {i}: changed {name} reads back\n{old:?}\n{new:?}"),
                // Unchanged: whatever the file said, or the value if it said nothing.
                Some((_, _, false)) => assert_eq!(v, &loaded.entries().iter().find(|e| e.0 == *name).unwrap().1, "case {i}: {name}"),
                None => {}
            }
        }
        for line in old.lines() {
            let t = line.trim();
            let owned = t.split_once('=').map(|(n, _)| n.trim()).is_some_and(|n| {
                !t.starts_with('#') && !t.starts_with(';') && list.iter().any(|c| c.2 && c.0.eq_ignore_ascii_case(n))
            });
            if !owned { assert!(new.lines().any(|l| l == line), "case {i}: kept {line:?}\n{new:?}"); }
        }
        assert_eq!(merge(&new, &s.changes(&s)), new, "case {i}: saving again changes nothing");
    }
}

#[test]
fn fuzz_settings_sanitize() {
    let mut r = rng("settings");
    for i in 0..iters() {
        let mut s = Settings::default();
        let mut any = || if r.chance(3) { r.next() as i32 } else { r.below(3000) as i32 - 1000 };
        s.point10 = any(); s.weight = any();
        s.x = any(); s.y = any(); s.w = any(); s.h = any();
        s.italic = r.next() as u8;
        for c in s.face.iter_mut() { *c = if r.chance(5) { 0 } else { r.next() as u16 }; }
        s.sanitize();
        assert!((10..=7200).contains(&s.point10), "case {i}");
        assert!((0..=1000).contains(&s.weight), "case {i}");
        assert!(s.italic <= 1 && s.face[31] == 0 && s.face[0] != 0, "case {i}");
        if s.x != crate::ffi::CW_USEDEFAULT {
            assert!(s.w > 0 && s.h > 0 && s.x.checked_add(s.w).is_some() && s.y.checked_add(s.h).is_some(), "case {i}");
        }
    }
}
