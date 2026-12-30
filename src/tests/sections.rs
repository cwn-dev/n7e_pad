//! `sections.rs` against the same file read and decoded whole. The property
//! tests cut small files every few bytes, so every boundary case comes up.

use super::fuzz::{iters, rng, CODE_PAGES};
use super::Rng;
use crate::logic;
use crate::pieces::Pieces;
use crate::sections::*;
use crate::text::{self, Encoding};
use std::sync::Mutex;

const ENCODINGS: [Encoding; 5] = [Encoding::Ansi, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Utf8, Encoding::Utf8Bom];

/// `b` as a file.
fn read(b: &[u8]) -> impl Fn(u64, usize) -> Option<Vec<u8>> + '_ {
    |at, n| { let at = (at as usize).min(b.len()); Some(b[at..(at + n).min(b.len())].to_vec()) }
}

/// `text` as a file's bytes, byte order mark included.
fn file(text: &str, enc: Encoding) -> (Vec<u8>, Shape) {
    let w: Vec<u16> = text.encode_utf16().collect();
    let b = text::encode(&w, enc).unwrap().0;
    let s = Shape { enc, body: text::bom_len(&b, enc) as u64, len: b.len() as u64 };
    (b, s)
}

fn whole(b: &[u8], s: Shape) -> Vec<u16> { text::decode_part(&b[s.body as usize..], s.enc) }

/// The line (from 0) of each character position of `t`, by counting from the top.
fn line_at(t: &[u16], i: usize) -> u64 {
    (0..i).filter(|&k| t[k] == 10 || t[k] == 13 && t.get(k + 1) != Some(&10)).count() as u64
}

fn index(b: &[u8], s: Shape, step: usize) -> Index {
    let i = Mutex::new(Index::new(step));
    scan(&read(b), s, true, &i, &mut || true);
    i.into_inner().unwrap()
}

/// Random text: many line breaks of every kind, or few; characters of one to
/// four UTF-8 bytes (ANSI ones, on one code page or another, for ANSI).
fn text(r: &mut Rng, enc: Encoding, max: usize) -> String {
    let breaks = r.pick(&[2, 5, 40]);
    let chars: &[char] = if enc == Encoding::Ansi { &['a', 'b', ' ', 'é', '\t', '中', '中', '表', 'め'] } else { &['a', 'b', ' ', 'é', '中', '😀', '\u{FEFF}', 'A'] };
    (0..r.below(max + 1)).map(|_| if r.chance(breaks) { r.pick(&['\r', '\n', '\n']) } else { r.pick(chars) }).collect()
}

/// Any bytes are ANSI text: halves of characters where they don't belong.
fn any_ansi(r: &mut Rng, max: usize) -> (Vec<u8>, Shape) {
    let b: Vec<u8> = (0..r.below(max + 1)).map(|_| r.pick(&[b'a', b'@', 0, 0x82, 0x82, 0xE1, 0xE1, 0xC4, 0xFE, 0x80, 0xFF, 13, 10])).collect();
    let s = Shape { enc: Encoding::Ansi, body: 0, len: b.len() as u64 };
    (b, s)
}

#[test]
fn a_section_starts_and_ends_at_lines() {
    let t: String = (0..100).map(|i| format!("line {i}\r\n")).collect();
    for enc in ENCODINGS {
        let (b, s) = file(&t, enc);
        let (from, part) = section(&read(&b), s, s.len / 2, 256, 64).unwrap();
        let got = String::from_utf16(&text::decode_part(&part, enc)).unwrap();
        assert!(from > s.body && got.starts_with("line ") && got.ends_with("\r\n"), "{enc:?}: {got:?}");
        assert!(part.len() > 128 && part.len() <= 256 + 64, "{enc:?}: {}", part.len());
        // At the ends of the file it holds them, less than that shows all of it.
        assert_eq!(section(&read(&b), s, s.body, 256, 64).unwrap().0, s.body);
        let (from, part) = section(&read(&b), s, s.len, 256, 64).unwrap();
        assert_eq!(from + part.len() as u64, s.len);
        assert_eq!(section(&read(&b), s, s.body, 1 << 20, 64).unwrap(), (s.body, b[s.body as usize..].to_vec()));
    }
}

/// A text held in memory is counted as a file of it would be.
#[test]
fn a_held_text_is_indexed_like_a_file() {
    // Every text of up to 6 of these.
    for n in 0..=6 {
        for k in 0..3usize.pow(n) {
            let t: Vec<u16> = (0..n).map(|i| [10, 13, 97][k / 3usize.pow(i) % 3]).collect();
            let b: Vec<u8> = t.iter().flat_map(|c| c.to_le_bytes()).collect();
            for step in [2, 4, 6, 100] {
                let i = Mutex::new(Index::new(step));
                scan(&read(&b), Shape { enc: Encoding::Utf16Le, body: 0, len: b.len() as u64 }, false, &i, &mut || true);
                let (i, held) = (i.into_inner().unwrap(), index_of(&t, step));
                assert_eq!((held.marks, held.total), (i.marks, i.total), "{t:?} {step}");
            }
        }
    }
}

/// What the control is given: some lines around the place, from line start to line start.
#[test]
fn a_section_is_trimmed_to_whole_lines() {
    for (enc, eol) in ENCODINGS.into_iter().flat_map(|e| [(e, "\r\n"), (e, "\n"), (e, "\r")]) {
        let (b, s) = file(&(0..100).map(|i| format!("{i:02}{eol}")).collect::<String>(), enc);
        let (all, size) = ((s.body, b[s.body as usize..].to_vec()), (b.len() - s.body as usize) / 100);
        let lines = |a: usize, b: usize| (s.body + (a * size) as u64, all.1[a * size..b * size].to_vec());
        for k in 0..size {
            // Anywhere in line 50, but between its CR and LF as much as in it.
            let k = (k / width(enc) * width(enc)) as u64;
            assert_eq!(trim(all.clone(), s.body + 50 * size as u64 + k, 3, 4, enc), lines(47, 55), "{enc:?} {eol:?} {k}");
        }
        assert_eq!(trim(all.clone(), s.body, 3, 4, enc), lines(0, 5), "{enc:?} {eol:?}");
        assert_eq!(trim(all.clone(), s.body + 98 * size as u64, 3, 4, enc), lines(95, 100), "{enc:?} {eol:?}");
        assert_eq!(trim(all.clone(), s.body + 50 * size as u64, 100, 100, enc), all, "{enc:?} {eol:?}");
        // One long line has no less to be cut to.
        let one = (s.body, all.1[..2 * width(enc)].to_vec());
        assert_eq!(trim(one.clone(), s.body + width(enc) as u64, 0, 0, enc), one);
    }
}

/// One line much longer than a section is cut between two characters.
#[test]
fn a_long_line_is_cut_between_characters() {
    for enc in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf16Be] {
        let (b, s) = file(&"é中😀".repeat(500), enc);
        for at in (s.body..s.len).step_by(2) {
            let (_, part) = section(&read(&b), s, at, 64, 16).unwrap();
            String::from_utf16(&text::decode_part(&part, enc)).expect("no half pair");
            assert!(!text::decode_part(&part, enc).contains(&0xFFFD), "{enc:?} at {at}");
        }
    }
}

#[test]
fn a_file_that_shrank_has_no_section() {
    let (b, s) = file("abc\n", Encoding::Utf8);
    let s = Shape { len: s.len + 1, ..s };
    assert_eq!(section(&read(&b), s, 0, 64, 16), None);
    assert_eq!(section(&|_, _| None, s, 0, 64, 16), None);
    assert_eq!(Hunt::new(true, true, 0).step(&read(&b), &|_, b| text::decode_part(b, s.enc), s, 64, 8, &mut |_, _, _| None), Step::Unreadable);
    let i = index(&b, s, 2);
    assert_eq!((i.total, i.breaks()), (None, 0), "the scan stops");
}

#[test]
fn finds_the_encoding_of_a_cut_file() {
    let t = "aé中😀".repeat(20);
    for n in 1..t.len() { assert_eq!(detect(&t.as_bytes()[..n]), Encoding::Utf8, "{n}"); }
    assert_eq!(detect(b"caf\xE9 au lait"), Encoding::Ansi);
    assert_eq!(detect(&[0xFF, 0xFE, 65, 0]), Encoding::Utf16Le);
}

/// Bytes that aren't UTF-8 are found wherever the scan is cut, a character cut
/// off at the end of the file included; good UTF-8 never is.
#[test]
fn the_scan_checks_utf8() {
    let good = "aé中😀\r\n".repeat(3);
    for step in (2..20).step_by(2) {
        let s = |b: &[u8]| Shape { enc: Encoding::Utf8, body: 0, len: b.len() as u64 };
        assert!(!index(good.as_bytes(), s(good.as_bytes()), step).bad_utf8, "{step}");
        for i in 0..good.len() {
            let mut b = good.clone().into_bytes();
            b[i] = 0xFF;
            assert!(index(&b, s(&b), step).bad_utf8, "{step} {i}");
        }
        let cut = &"abc中".as_bytes()[..5];
        assert!(index(cut, s(cut), step).bad_utf8, "{step}");
    }
}

/// Any section of any file is the same characters as that part of the whole
/// text, holds the place asked for, and is found again from its bytes.
#[test]
fn fuzz_sections() {
    let mut r = rng("fuzz_sections");
    for _ in 0..iters() {
        text::ACP.set(r.pick(&CODE_PAGES));
        let enc = r.pick(&ENCODINGS);
        let (b, s) = if enc == Encoding::Ansi && r.chance(3) { any_ansi(&mut r, 200) } else { file(&text(&mut r, enc, 200), enc) };
        let all = whole(&b, s);
        let at = s.body + r.below((s.len - s.body) as usize + 1) as u64;
        let line = 4 * (1 + r.below(8));
        let (from, part) = section(&read(&b), s, at, 4 * line, line).unwrap();
        let to = from + part.len() as u64;
        assert!(s.body <= from && from <= at && at <= to && to <= s.len, "{enc:?} {from} {at} {to}");
        assert!(at < to || to == s.len, "more to come after it");
        let t = text::decode_part(&part, enc);
        let start = units(&b[s.body as usize..from as usize], enc);
        assert_eq!(all[start..start + t.len()], t[..], "{enc:?} {from}..{to} of {b:?}");
        assert!(!(all.get(start) == Some(&10) && start > 0 && all[start - 1] == 13), "inside a CR LF");
        assert_eq!(units(&part, enc), t.len());
        // Every position there and back; the second half of a pair gives the pair.
        let u = r.below(t.len() + 1);
        let i = byte_at(&part, u, enc);
        let back = units(&part[..i], enc);
        assert!(back == u || back + 1 == u && t[u] & 0xFC00 == 0xDC00, "{enc:?} {u} {i} {back}");
    }
}

/// Bytes that aren't valid in their encoding still map the same way both ways.
#[test]
fn fuzz_positions_in_any_bytes() {
    let mut r = rng("fuzz_positions_in_any_bytes");
    for _ in 0..iters() {
        let b: Vec<u8> = (0..r.below(30)).map(|_| r.pick(&[b'a', 0, 0x80, 0xBF, 0xC3, 0xA9, 0xE4, 0xB8, 0xAD, 0xF0, 0x9F, 0x98, 0xED, 0xF4, 0xFF, 10])).collect();
        for (enc, cp) in [(Encoding::Ansi, 0), (Encoding::Utf8, 0), (Encoding::Ansi, r.pick(&CODE_PAGES)), (Encoding::Ansi, 65001)] {
            text::ACP.set(cp);
            let n = text::decode_part(&b, enc).len();
            assert_eq!(units(&b, enc), n);
            assert_eq!(byte_at(&b, n, enc), b.len(), "{enc:?} {b:X?}");
            let u = r.below(n + 1);
            let i = byte_at(&b, u, enc);
            let back = units(&b[..i], enc);
            assert!(back == u || back + 1 == u, "{enc:?} {b:X?}: {u} -> {i} -> {back}");
        }
    }
}

/// On a double-byte code page any place in any bytes gives the character it is
/// in, as walking there from the start does.
#[test]
fn fuzz_double_byte_boundaries() {
    let mut r = rng("fuzz_double_byte_boundaries");
    for _ in 0..iters() {
        text::ACP.set(r.pick(&CODE_PAGES[2..]));
        let (b, s) = any_ansi(&mut r, 300);
        let mut starts = vec![0];
        while let Some(&i) = starts.last().filter(|&&i| i < b.len()) { starts.push(i + byte_at(&b[i..], 1, s.enc)); }
        let i = r.below(b.len() + 1);
        let k = starts.partition_point(|&k| k <= i) - 1;
        assert_eq!(boundary(&read(&b), s, i as u64), Some(starts[k] as u64), "{i} of {b:X?}");
        // Not between a CR and an LF either, unless that CR is half a character.
        let split = k > 0 && b[starts[k]..].first() == Some(&10) && b[starts[k - 1]..starts[k]] == [13];
        let from = starts[r.below(k + 1)].min(if split { starts[k - 1] } else { usize::MAX });
        assert_eq!(from + char_start(&b[from..], i - from, s.enc), starts[k - split as usize], "{i} of {b:X?} from {from}");
        text::ACP.set(65001);
        assert_eq!(char_start("中😀é".as_bytes(), i.min(9), s.enc), char_start("中😀é".as_bytes(), i.min(9), Encoding::Utf8));
    }
}

/// The index gives the line of any place, and the start of any line, that
/// counting from the top gives. (`tests/document.rs` has the same with edits.)
#[test]
fn fuzz_index() {
    let mut r = rng("fuzz_index");
    for _ in 0..iters() {
        text::ACP.set(r.pick(&CODE_PAGES));
        let enc = r.pick(&ENCODINGS);
        let (b, s) = file(&text(&mut r, enc, 120), enc);
        let all = whole(&b, s);
        let step = 2 * (1 + r.below(12));
        let i = index(&b, s, step);
        let last = line_at(&all, all.len());
        let p = Pieces::new(enc, s.len);
        assert_eq!((i.total, p.lines(&i), i.bad_utf8), (Some(last), last + 1, enc != Encoding::Utf8 && enc != Encoding::Utf8Bom && std::str::from_utf8(&b).is_err()));
        let u = r.below(all.len() + 1);
        let inside = u > 0 && (all[u - 1] == 13 && all.get(u) == Some(&10) || all.get(u).is_some_and(|c| c & 0xFC00 == 0xDC00));
        let at = s.body + byte_at(&b[s.body as usize..], u, enc) as u64;
        if !inside { assert_eq!(p.line_of(&read(&b), &i, s.body, at), Some(line_at(&all, u)), "{enc:?} step {step}, unit {u} of {all:?}"); }
        let n = r.below(last as usize + 3) as u64;
        let want = (0..=all.len()).find(|&u| line_at(&all, u) == n && !(u > 0 && all[u - 1] == 13 && all.get(u) == Some(&10)));
        assert_eq!(p.line_start(&read(&b), &i, s.body, n), want.map(|u| s.body + byte_at(&b[s.body as usize..], u, enc) as u64), "{enc:?} step {step}, line {n} of {all:?}");
    }
}

/// A search piece by piece finds what one through the whole text does.
#[test]
fn fuzz_hunt() {
    let mut r = rng("fuzz_hunt");
    for _ in 0..iters() {
        text::ACP.set(r.pick(&CODE_PAGES));
        let enc = r.pick(&ENCODINGS);
        let (b, s) = if enc == Encoding::Ansi && r.chance(3) { any_ansi(&mut r, 150) } else { file(&text(&mut r, enc, 150), enc) };
        let all = whole(&b, s);
        // A piece of the text, or something else.
        let p: Vec<u16> = if all.is_empty() || r.chance(4) { "ab".encode_utf16().collect() } else {
            let i = r.below(all.len());
            all[i..(i + 1 + r.below(4)).min(all.len())].to_vec()
        };
        // Patterns and carets are whole characters, as the user's are.
        let whole_chars = |t: &[u16]| String::from_utf16(t).is_ok();
        let u = r.below(all.len() + 1);
        if !whole_chars(&p) || !whole_chars(&all[..u]) || u > 0 && all[u - 1] == 13 && all.get(u) == Some(&10) { continue; }
        let (down, wrap) = (r.chance(2), r.chance(2));
        let fold = if r.chance(2) { Some(logic::fold_table()) } else { None };
        let place = |u: usize| s.body + byte_at(&b[s.body as usize..], u, enc) as u64;
        let want = match logic::find_next(&all, &p, u, u, down, wrap, fold) {
            Some((i, wrapped)) => Step::Found(place(i), place(i + p.len()), wrapped),
            None => Step::Missing,
        };
        let mut h = Hunt::new(down, wrap, place(u));
        let size = 8 + r.below(40);
        let mut n = 0;
        let got = loop {
            n += 1;
            assert!(n < 200, "never ends");
            assert!(h.percent(s) <= 100);
            match h.step(&read(&b), &|_, b| text::decode_part(b, enc), s, size, 32, &mut |t, from, _| logic::find_in(t, &p, from, down, fold).map(|i| (i, i + p.len()))) {
                Step::More => {}
                end => break end,
            }
        };
        assert_eq!(got, want, "{enc:?} {p:?} from {u} down={down} wrap={wrap} size={size} in {all:?}");
    }
}
