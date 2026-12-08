use super::w;
use crate::ffi::*;
use crate::logic::*;
use crate::settings::Settings;
use crate::text::{self, Encoding};

fn ci() -> Option<&'static [u16]> { Some(fold_table()) }

// ---------------------------------------------------------------- find

#[test]
fn find_down_and_up() {
    let t = w("abc abc abc");
    let p = w("abc");
    assert_eq!(find_in(&t, &p, 0, true, None), Some(0));
    assert_eq!(find_in(&t, &p, 1, true, None), Some(4));
    assert_eq!(find_in(&t, &p, 8, true, None), Some(8));
    assert_eq!(find_in(&t, &p, 9, true, None), None);
    assert_eq!(find_in(&t, &p, 11, true, None), None);
    // Up finds matches that start strictly before `from`.
    assert_eq!(find_in(&t, &p, 11, false, None), Some(8));
    assert_eq!(find_in(&t, &p, 8, false, None), Some(4));
    assert_eq!(find_in(&t, &p, 1, false, None), Some(0));
    assert_eq!(find_in(&t, &p, 0, false, None), None);
}

#[test]
fn find_edge_cases() {
    assert_eq!(find_in(&w("abc"), &[], 0, true, None), None, "empty pattern");
    assert_eq!(find_in(&[], &w("a"), 0, true, None), None, "empty text");
    assert_eq!(find_in(&w("ab"), &w("abc"), 0, true, None), None, "pattern longer than text");
    assert_eq!(find_in(&w("abc"), &w("abc"), 0, true, None), Some(0), "whole text");
    assert_eq!(find_in(&w("abc"), &w("c"), usize::MAX, true, None), None, "from past the end");
    assert_eq!(find_in(&w("abc"), &w("c"), usize::MAX, false, None), Some(2), "up from past the end");
    assert_eq!(find_in(&w("aaa"), &w("aa"), 0, true, None), Some(0));
    assert_eq!(find_in(&w("aaa"), &w("aa"), 1, true, None), Some(1));
    assert_eq!(find_in(&w("aaa"), &w("aa"), 3, false, None), Some(1));
}

#[test]
fn find_next_wraps_around() {
    let t = w("ab xx ab xx ab");
    let p = w("ab");
    // Without wrap-around a miss is a miss.
    assert_eq!(find_next(&t, &p, 12, 14, true, false, None), None);
    assert_eq!(find_next(&t, &p, 0, 2, false, false, None), None);
    // Down carries on from the top, up from the bottom.
    assert_eq!(find_next(&t, &p, 12, 14, true, true, None), Some((0, true)));
    assert_eq!(find_next(&t, &p, 0, 2, false, true, None), Some((12, true)));
    // A hit before the end isn't a wrap.
    assert_eq!(find_next(&t, &p, 0, 2, true, true, None), Some((6, false)));
    assert_eq!(find_next(&t, &p, 12, 14, false, true, None), Some((6, false)));
    // The only match wraps onto itself; no match anywhere stays a miss.
    assert_eq!(find_next(&w("xx ab"), &p, 3, 5, true, true, None), Some((3, true)));
    assert_eq!(find_next(&w("xx ab"), &p, 3, 5, false, true, None), Some((3, true)));
    assert_eq!(find_next(&t, &w("zz"), 0, 0, true, true, None), None);
    assert_eq!(find_next(&[], &p, 0, 0, false, true, None), None);
}

#[test]
fn find_case_insensitive() {
    let t = w("Hello WORLD, hello world");
    assert_eq!(find_in(&t, &w("world"), 0, true, None), Some(19));
    assert_eq!(find_in(&t, &w("world"), 0, true, ci()), Some(6));
    assert_eq!(find_in(&t, &w("HELLO"), 1, true, ci()), Some(13));
    // Non-ASCII folding comes from CharLowerBuffW.
    assert_eq!(find_in(&w("ÄÖÜ straße"), &w("äöü"), 0, true, ci()), Some(0));
    assert_eq!(find_in(&w("ΣΊΣΥΦΟΣ"), &w("σίσυφοσ"), 0, true, ci()), Some(0));
}

#[test]
fn fold_table_shape() {
    let f = fold_table();
    assert_eq!(f.len(), 0x10000);
    assert_eq!(f[b'A' as usize], b'a' as u16);
    assert_eq!(f[b'a' as usize], b'a' as u16);
    assert_eq!(f[b'0' as usize], b'0' as u16);
    // Surrogates must map to themselves, or pairs could "match" each other.
    for c in 0xD800..0xE000usize { assert_eq!(f[c], c as u16); }
    assert!(core::ptr::eq(f, fold_table()), "built once");
}

#[test]
fn matches_at_bounds() {
    let t = w("abc");
    assert!(matches_at(&t, 1, &w("bc"), None));
    assert!(!matches_at(&t, 2, &w("bc"), None));
    assert!(!matches_at(&t, usize::MAX, &w("a"), None), "no overflow");
    assert!(matches_at(&t, 3, &[], None));
}

#[test]
fn replace_all_basic() {
    let (out, n) = replace_all(&w("a.b.c"), &w("."), &w("::"), None).unwrap();
    assert_eq!((String::from_utf16(&out).unwrap(), n), ("a::b::c".into(), 2));
    // Non-overlapping, left to right.
    let (out, n) = replace_all(&w("aaaa"), &w("aa"), &w("b"), None).unwrap();
    assert_eq!((String::from_utf16(&out).unwrap(), n), ("bb".into(), 2));
    // Replacement containing the pattern doesn't loop.
    let (out, _) = replace_all(&w("x"), &w("x"), &w("xx"), None).unwrap();
    assert_eq!(String::from_utf16(&out).unwrap(), "xx");
    // Delete.
    let (out, _) = replace_all(&w("a-b-"), &w("-"), &[], None).unwrap();
    assert_eq!(String::from_utf16(&out).unwrap(), "ab");
    assert!(replace_all(&w("abc"), &w("z"), &w("y"), None).is_none());
    assert!(replace_all(&w("abc"), &[], &w("y"), None).is_none());
    let (out, n) = replace_all(&w("Cat cat CAT"), &w("cat"), &w("dog"), ci()).unwrap();
    assert_eq!((String::from_utf16(&out).unwrap(), n), ("dog dog dog".into(), 3));
}

#[test]
fn find_seed_rules() {
    assert_eq!(find_seed(&w("word")), Some(&w("word")[..]));
    assert_eq!(find_seed(&[]), None);
    assert_eq!(find_seed(&w("two\nlines")), None);
    assert_eq!(find_seed(&w("two\rlines")), None);
    assert_eq!(find_seed(&vec![b'x' as u16; 127]).map(|s| s.len()), Some(127));
    assert_eq!(find_seed(&vec![b'x' as u16; 128]), None);
}

#[test]
fn until_nul_works() {
    assert_eq!(until_nul(&[1, 2, 0, 3]), &[1, 2]);
    assert_eq!(until_nul(&[1, 2]), &[1, 2]);
    assert_eq!(until_nul(&[0]), &[] as &[u16]);
}

// ---------------------------------------------------------------- Ctrl+Backspace

fn pws(s: &str, caret: usize) -> usize { prev_word_start(&w(s), caret) }

#[test]
fn prev_word() {
    assert_eq!(pws("hello world", 11), 6);
    assert_eq!(pws("hello world   ", 14), 6, "trailing blanks go with the word");
    assert_eq!(pws("hello", 3), 0, "from the middle of a word");
    assert_eq!(pws("a, b", 2), 1, "single punctuation");
    assert_eq!(pws("snake_case1", 11), 0);
    assert_eq!(pws("line\r\n", 6), 4, "CRLF is one step");
    assert_eq!(pws("line\n", 5), 4);
    assert_eq!(pws("line\r", 5), 4);
    assert_eq!(pws("a\n   ", 5), 2, "blanks after a newline stop at it");
    assert_eq!(pws("", 0), 0);
    assert_eq!(pws("abc", 0), 0);
    assert_eq!(pws("abc", 99), 0, "caret past the end is clamped");
    assert_eq!(pws("über", 4), 0, "non-ASCII counts as a word character");
}

// ---------------------------------------------------------------- Shift+Tab

/// Tab (`indent`) or Shift+Tab on `s` with the selection `anchor`..`caret`: the new text and selection.
fn sh(s: &str, anchor: usize, caret: usize, indent: bool) -> Option<(String, (usize, usize))> {
    let t = w(s);
    let o = shift(&t, anchor, caret, indent)?;
    let mut new = t[..o.from].to_vec();
    shift_text(&t, &o, indent, &mut new);
    assert_eq!(new.len(), o.from + o.len);
    new.extend_from_slice(&t[o.to..]);
    Some((String::from_utf16(&new).unwrap(), o.sel))
}

fn od(s: &str, anchor: usize, caret: usize) -> Option<(String, (usize, usize))> { sh(s, anchor, caret, false) }

fn some(s: &str, sel: (usize, usize)) -> Option<(String, (usize, usize))> { Some((s.into(), sel)) }

#[test]
fn shift_tab_outdents_the_caret_line() {
    assert_eq!(od("\t\tone", 4, 4), some("\tone", (3, 3)), "from anywhere in the line");
    assert_eq!(od("\tone", 0, 0), some("one", (0, 0)), "from the line start");
    assert_eq!(od("\t\tx", 1, 1), some("\tx", (0, 0)), "a caret inside the cut goes to its start");
    assert_eq!(od("    four", 8, 8), some("four", (4, 4)), "fewer than 8 spaces");
    assert_eq!(od("          ten", 13, 13), some("  ten", (5, 5)), "at most 8 spaces");
    assert_eq!(od("  \tx", 4, 4), some("x", (1, 1)), "spaces and the tab that ends their tab stop");
    assert_eq!(od("\t  x", 4, 4), some("  x", (3, 3)), "a tab, and nothing after it");
    assert_eq!(od("\tx\ty", 3, 3), some("x\ty", (2, 2)), "only indentation, not a tab after text");
    assert_eq!(od("a\n\tb\nc", 3, 3), some("a\nb\nc", (2, 2)), "only the caret's line");
    assert_eq!(od("x\ty", 2, 2), None, "nothing to remove");
    assert_eq!(od("\u{A0}x", 1, 1), None, "a no-break space isn't indentation");
    assert_eq!(od("", 0, 0), None);
    assert_eq!(od("one", 99, 99), None, "a caret past the end is clamped");
    assert_eq!(od("\tone", 99, 99), some("one", (3, 3)));
}

#[test]
fn shift_tab_outdents_every_selected_line() {
    let t = "\ta\r\n\tb\r\n\tc";
    assert_eq!(od(t, 1, 6), some("a\r\nb\r\n\tc", (0, 4)), "each line the selection touches");
    assert_eq!(od(t, 6, 1), some("a\r\nb\r\n\tc", (4, 0)), "a backward selection stays backward");
    assert_eq!(od(t, 0, 4), some("a\r\n\tb\r\n\tc", (0, 3)), "not a line the selection only reaches the start of");
    assert_eq!(od(t, 0, 5), some("a\r\nb\r\n\tc", (0, 3)), "but one it goes into");
    assert_eq!(od("\ta\nb\n  c\n", 0, 9), some("a\nb\nc\n", (0, 6)), "an unindented line between stays");
    assert_eq!(od("\ta\r\tb", 0, 5), some("a\rb", (0, 3)), "a lone CR ends a line");
    assert_eq!(od("\ta\r\n\tb", 3, 3), some("a\r\n\tb", (2, 2)), "between CR and LF is the end of the line");
}

#[test]
fn tab_indents_every_selected_line() {
    let t = "a\r\nb\r\n\r\nc";
    assert_eq!(sh(t, 0, 9, true), some("\ta\r\n\tb\r\n\r\n\tc", (0, 12)), "not an empty line");
    assert_eq!(sh(t, 1, 3, true), some("\ta\r\nb\r\n\r\nc", (2, 4)), "not a line the selection only reaches the start of");
    assert_eq!(sh(t, 4, 0, true), some("\ta\r\n\tb\r\n\r\nc", (6, 0)), "a line start stays in front of its new tab");
    assert_eq!(sh("\r\n\r\n", 0, 4, true), None, "only empty lines");
    assert_eq!(sh("ab", 1, 2, true), some("\tab", (2, 3)), "a selection within a line");
}

// ---------------------------------------------------------------- zoom, URL, names

#[test]
fn zoom_steps() {
    assert_eq!(zoom_in(100), 110);
    assert_eq!(zoom_in(105), 110);
    assert_eq!(zoom_in(490), 500);
    assert_eq!(zoom_in(500), 500);
    assert_eq!(zoom_in(u32::MAX), 500);
    assert_eq!(zoom_out(100), 90);
    assert_eq!(zoom_out(105), 100);
    assert_eq!(zoom_out(20), 10);
    assert_eq!(zoom_out(10), 10);
    assert_eq!(zoom_out(0), 10);
    assert_eq!(zoom_out(u32::MAX), 500);
}

#[test]
fn file_names() {
    assert_eq!(file_name(&w(r"C:\dir\file.txt")), &w("file.txt")[..]);
    assert_eq!(file_name(&w("C:/dir/file.txt")), &w("file.txt")[..]);
    assert_eq!(file_name(&w("file.txt")), &w("file.txt")[..]);
    assert_eq!(file_name(&w(r"C:\dir\")), &[] as &[u16]);
    assert_eq!(fmt_name("Cannot find the %% file.", "a.txt"), "Cannot find the a.txt file.");
    assert_eq!(fmt_name("no placeholder", "a.txt"), "no placeholder");
}

// ---------------------------------------------------------------- command line

fn cmd(s: &str) -> (bool, Option<String>) {
    let (p, path) = split_cmdline(&w(s));
    (p, path.map(|v| String::from_utf16(&v).unwrap()))
}

#[test]
fn command_line() {
    assert_eq!(cmd("n7e_pad.exe"), (false, None));
    assert_eq!(cmd("n7e_pad.exe   "), (false, None));
    assert_eq!(cmd(r#""C:\Program Files\n7e_pad.exe""#), (false, None));
    assert_eq!(cmd("n7e_pad.exe a.txt"), (false, Some("a.txt".into())));
    assert_eq!(cmd(r#""C:\Program Files\n7e_pad.exe" "C:\My Docs\a.txt""#), (false, Some(r"C:\My Docs\a.txt".into())));
    assert_eq!(cmd("n7e_pad.exe two  spaces.txt"), (false, Some("two  spaces.txt".into())), "runs of spaces kept");
    assert_eq!(cmd("n7e_pad.exe\tunder tab.txt  "), (false, Some("under tab.txt".into())), "trailing blanks dropped");
    assert_eq!(cmd("n7e_pad.exe /p a.txt"), (true, Some("a.txt".into())));
    assert_eq!(cmd("n7e_pad.exe /P   \"a b.txt\""), (true, Some("a b.txt".into())));
    assert_eq!(cmd("n7e_pad.exe /p"), (true, None));
    assert_eq!(cmd("n7e_pad.exe /pfile.txt"), (false, Some("/pfile.txt".into())), "/p must stand alone");
    assert_eq!(cmd(r#"n7e_pad.exe """#), (false, None));
    assert_eq!(cmd(r#""unterminated.exe a.txt"#), (false, None), "unterminated quote swallows everything");
    assert_eq!(cmd(""), (false, None));
    assert_eq!(split_cmdline(&[b'x' as u16, 0, b' ' as u16, b'y' as u16]), (false, None), "stops at NUL");
}

// ---------------------------------------------------------------- printing helpers

fn pl(s: &str) -> Vec<String> { print_lines(&w(s)).iter().map(|l| String::from_utf16(l).unwrap()).collect() }

#[test]
fn print_line_splitting() {
    assert_eq!(pl(""), vec![""]);
    assert_eq!(pl("a\r\nb\nc\rd"), vec!["a", "b", "c", "d"]);
    assert_eq!(pl("a\n"), vec!["a", ""]);
    assert_eq!(pl("\r\n\r\n"), vec!["", "", ""]);
    assert_eq!(pl("\n\r"), vec!["", "", ""], "LF CR is two breaks");
    assert_eq!(pl("\tx"), vec!["        x"]);
    assert_eq!(pl("abc\tx"), vec!["abc     x"]);
    assert_eq!(pl("12345678\tx"), vec!["12345678        x"]);
}

#[test]
fn print_wrap_points() {
    let t = w("hello world again");
    assert_eq!(wrap_len(&t, 100), t.len(), "everything fits");
    assert_eq!(wrap_len(&t, 8), 6, "break after the last space");
    assert_eq!(wrap_len(&t, 3), 3, "no space: hard break");
    assert_eq!(wrap_len(&t, 0), 1, "always progresses");
    assert_eq!(wrap_len(&w(" abc"), 2), 2, "a leading space isn't a break point");
}

// ---------------------------------------------------------------- loading: NULs

#[test]
fn nul_becomes_space() {
    let mut v = vec![b'a' as u16, 0, b'b' as u16, 0];
    nul_to_space(&mut v);
    assert_eq!(v, w("a b "));
}

// ---------------------------------------------------------------- text.rs

fn dec(b: &[u8]) -> (Encoding, String) {
    let e = text::detect(b);
    let v = text::decode(b, e);
    assert_eq!(v.last(), Some(&0), "decode output is NUL-terminated");
    assert!(!v[..v.len() - 1].contains(&0), "no interior NUL");
    (e, String::from_utf16_lossy(&v[..v.len() - 1]))
}

#[test]
fn detect_boms() {
    assert_eq!(dec(b"\xEF\xBB\xBFhi"), (Encoding::Utf8Bom, "hi".into()));
    assert_eq!(dec(b"\xFF\xFEh\0i\0"), (Encoding::Utf16Le, "hi".into()));
    assert_eq!(dec(b"\xFE\xFF\0h\0i"), (Encoding::Utf16Be, "hi".into()));
    assert_eq!(dec(b"\xEF\xBB\xBF"), (Encoding::Utf8Bom, "".into()));
    assert_eq!(dec(b"\xFF\xFE"), (Encoding::Utf16Le, "".into()));
}

#[test]
fn detect_without_bom() {
    assert_eq!(dec(b""), (Encoding::Utf8, "".into()));
    assert_eq!(dec(b"plain ascii\r\n"), (Encoding::Utf8, "plain ascii\r\n".into()));
    assert_eq!(dec("caf\u{e9} \u{1F600}".as_bytes()), (Encoding::Utf8, "caf\u{e9} \u{1F600}".into()));
    assert_eq!(text::detect(b"caf\xE9"), Encoding::Ansi, "invalid UTF-8 falls back to ANSI");
    assert_eq!(text::detect(b"\xC3"), Encoding::Ansi, "truncated UTF-8 sequence");
    // BOM-less UTF-16 LE that IsTextUnicode recognises.
    let le: Vec<u8> = "This is a longer line of BOM-less UTF-16 text, long enough for the statistics."
        .encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    assert_eq!(dec(&le).0, Encoding::Utf16Le);
}

#[test]
fn ansi_decodes_with_the_code_page() {
    // 0xE9 is é in 1252 (the CI runners' code page); elsewhere just check it decodes.
    let (e, s) = dec(b"caf\xE9");
    assert_eq!(e, Encoding::Ansi);
    if unsafe { GetACP() } == 1252 { assert_eq!(s, "caf\u{e9}"); } else { assert_eq!(s.chars().count(), 4); }
}

#[test]
fn decode_replaces_nuls() {
    // UTF-8 with NULs: the original shows (and saves) them as spaces.
    let v = text::decode(b"a\0b\0", Encoding::Utf8);
    assert_eq!(v, [b'a' as u16, 32, b'b' as u16, 32, 0]);
    let v = text::decode(b"\xFF\xFEa\0\0\0b\0", Encoding::Utf16Le);
    assert_eq!(v, [b'a' as u16, 32, b'b' as u16, 0]);
}

#[test]
fn decode_odd_and_mismatched_input() {
    // An odd trailing byte in UTF-16 is dropped rather than read out of bounds.
    assert_eq!(text::decode(b"\xFF\xFEa\0b", Encoding::Utf16Le), [b'a' as u16, 0]);
    // Only the BOM that matches the encoding is stripped.
    assert_eq!(text::decode(b"\xFE\xFFa\0", Encoding::Utf16Le), [0xFFFE, b'a' as u16, 0]);
    // Utf8Bom without the BOM (can't come from detect, but mustn't panic).
    assert_eq!(text::decode(b"a", Encoding::Utf8Bom), [b'a' as u16, 0]);
    assert_eq!(text::decode(b"", Encoding::Utf8Bom), [0]);
    // Invalid UTF-8 decoded as UTF-8 becomes U+FFFD, not a panic or truncation.
    assert_eq!(text::decode(b"a\xFFb", Encoding::Utf8), [b'a' as u16, 0xFFFD, b'b' as u16, 0]);
}

#[test]
fn encode_each_encoding() {
    let t = w("hi\u{e9}");
    assert_eq!(text::encode(&t, Encoding::Utf8).unwrap(), (b"hi\xC3\xA9".to_vec(), false));
    assert_eq!(text::encode(&t, Encoding::Utf8Bom).unwrap(), (b"\xEF\xBB\xBFhi\xC3\xA9".to_vec(), false));
    assert_eq!(text::encode(&t, Encoding::Utf16Le).unwrap(), (b"\xFF\xFEh\0i\0\xE9\0".to_vec(), false));
    assert_eq!(text::encode(&t, Encoding::Utf16Be).unwrap(), (b"\xFE\xFF\0h\0i\0\xE9".to_vec(), false));
    assert_eq!(text::encode(&[], Encoding::Utf8).unwrap(), (vec![], false));
    assert_eq!(text::encode(&[], Encoding::Utf8Bom).unwrap(), (b"\xEF\xBB\xBF".to_vec(), false));
    assert_eq!(text::encode(&[], Encoding::Utf16Le).unwrap(), (b"\xFF\xFE".to_vec(), false));
}

#[test]
fn encode_ansi_reports_loss() {
    let (b, lost) = text::encode(&w("plain"), Encoding::Ansi).unwrap();
    assert_eq!((b, lost), (b"plain".to_vec(), false));
    if unsafe { GetACP() } != 1252 { return; }
    // CJK and emoji aren't in any single-byte Western code page.
    let (_, lost) = text::encode(&w("\u{4E2D}\u{1F600}"), Encoding::Ansi).unwrap();
    assert!(lost);
    // Ł isn't in 1252 either, but Windows has a look-alike for it (L) that it
    // would save without saying so. It must be reported like any other loss.
    assert_eq!(text::encode(&w("\u{141}"), Encoding::Ansi).unwrap(), (b"?".to_vec(), true));
    // What 1252 does hold is kept, including 0x80..0x9F.
    assert_eq!(text::encode(&w("\u{20AC}\u{e9}"), Encoding::Ansi).unwrap(), (b"\x80\xE9".to_vec(), false));
}

#[test]
fn files_round_trip_on_disk() {
    let dir = std::env::temp_dir().join(format!("n7e_pad_unit_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("round trip.txt");
    let wp = wide(path.to_str().unwrap());

    for (enc, s) in [(Encoding::Utf8, "a\nb"), (Encoding::Utf8Bom, "x\r\ny"), (Encoding::Utf16Le, "\u{1F600}"),
                     (Encoding::Utf16Be, "z"), (Encoding::Ansi, "ascii")] {
        let (bytes, _) = text::encode(&w(s), enc).unwrap();
        text::write_file(&wp, &bytes).unwrap();
        let back = text::read_file(&wp).ok().unwrap();
        assert_eq!(back, bytes);
        // Pure ASCII saved as ANSI is indistinguishable from UTF-8, and reads back as UTF-8.
        let expect = if enc == Encoding::Ansi { Encoding::Utf8 } else { enc };
        assert_eq!(text::detect(&back), expect, "{s:?}");
        let d = text::decode(&back, enc);
        assert_eq!(&d[..d.len() - 1], &w(s)[..]);
    }

    // Saving shorter content truncates (OPEN_ALWAYS + SetEndOfFile).
    text::write_file(&wp, b"long long long").unwrap();
    text::write_file(&wp, b"short").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"short");
    text::write_file(&wp, b"").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"");

    // Errors.
    let missing = wide(dir.join("missing.txt").to_str().unwrap());
    assert_eq!(text::read_file(&missing).err(), Some(text::LoadError::NotFound));
    let missing_dir = wide(dir.join("no such dir").join("x.txt").to_str().unwrap());
    assert_eq!(text::read_file(&missing_dir).err(), Some(text::LoadError::NotFound));
    assert!(text::read_file(&wide(dir.to_str().unwrap())).is_err(), "a directory isn't a file");
    assert!(text::write_file(&missing_dir, b"x").is_err());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn write_keeps_hard_links() {
    // Writing in place is what keeps hard links (and ACLs) intact.
    let dir = std::env::temp_dir().join(format!("n7e_pad_link_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, b"old").unwrap();
    std::fs::hard_link(&a, &b).unwrap();
    text::write_file(&wide(a.to_str().unwrap()), b"new").unwrap();
    assert_eq!(std::fs::read(&b).unwrap(), b"new");
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------- settings

#[test]
fn settings_defaults_are_sane() {
    let mut s = Settings::default();
    let before = (s.point10, s.weight, s.face, s.x, s.margins.left, s.margins.bottom);
    s.sanitize();
    assert_eq!(before, (s.point10, s.weight, s.face, s.x, s.margins.left, s.margins.bottom), "defaults survive sanitize");
}

#[test]
fn settings_sanitize_clamps_registry_junk() {
    let mut s = Settings::default();
    s.point10 = -5;
    s.weight = 99_999;
    s.italic = 7;
    s.face = [b'X' as u16; 32];
    s.x = 100; s.y = 100; s.w = i32::MAX; s.h = 400;
    s.margins = RECT { left: -1, top: i32::MAX, right: 500, bottom: i32::MIN };
    s.sanitize();
    assert_eq!(s.point10, 110);
    assert_eq!(s.weight, 400);
    assert_eq!(s.italic, 1);
    assert_eq!(s.face[31], 0, "face name is NUL-terminated");
    assert_eq!((s.x, s.y, s.w, s.h), (CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT));
    assert_eq!((s.margins.left, s.margins.top, s.margins.right, s.margins.bottom), (0, 20_000, 500, 0));

    let mut s = Settings::default();
    s.face = [0; 32];
    s.sanitize();
    assert_eq!(s.face, Settings::default().face, "empty face name falls back to the default");

    let mut s = Settings::default();
    (s.x, s.y, s.w, s.h) = (-8, -8, 1000, 700);
    s.sanitize();
    assert_eq!((s.x, s.y, s.w, s.h), (-8, -8, 1000, 700), "a maximised-style negative origin is kept");
}

// ---------------------------------------------------------------- misc helpers

#[test]
fn wide_strings() {
    assert_eq!(wide("ab"), [b'a' as u16, b'b' as u16, 0]);
    let p = wz!("h\u{e9}\u{1F600}");
    let s = unsafe { core::slice::from_raw_parts(p, 5) };
    assert_eq!(s, [b'h' as u16, 0xE9, 0xD83D, 0xDE00, 0]);
    assert_eq!(utf16_len("a\u{e9}\u{20AC}\u{1F600}"), 5);
}

#[test]
fn goto_dialog_template_is_well_formed() {
    let t = crate::goto_template();
    let words: Vec<u16> = t.iter().flat_map(|&d| [d as u16, (d >> 16) as u16]).collect();
    let style = words[0] as u32 | (words[1] as u32) << 16;
    assert!(style & DS_SETFONT != 0);
    assert_eq!(words[4], 4, "four controls");
    // Real check: Windows can build a dialog from it (created hidden, then destroyed).
    unsafe {
        let h = CreateDialogIndirectParamW(GetModuleHandleW(core::ptr::null()), t.as_ptr().cast(), 0, dummy_proc, 0);
        assert!(h != 0, "CreateDialogIndirectParamW failed: {}", GetLastError());
        assert!(GetDlgItem(h, 100) != 0, "line-number edit exists");
        assert!(GetDlgItem(h, IDOK) != 0 && GetDlgItem(h, IDCANCEL) != 0);
        DestroyWindow(h);
    }
}

unsafe extern "system" fn dummy_proc(_: HWND, _: u32, _: WPARAM, _: LPARAM) -> isize { 0 }

#[test]
fn plugin_list_text() {
    assert!(plugin_list([]).starts_with("Plugins: none."));
    assert_eq!(plugin_list([("vim.dll", Some("Vim keys")), ("bad.dll", None)]),
               "Plugins:\n    Vim keys (vim.dll)\n    bad.dll (not loaded)");
}

#[test]
fn about_dialog_template_is_well_formed() {
    for list in [plugin_list([]), plugin_list([("a.dll", Some("A")), ("b.dll", None), ("c.dll", None)])] {
        let t = crate::about_template(&list);
        unsafe {
            let h = CreateDialogIndirectParamW(GetModuleHandleW(core::ptr::null()), t.as_ptr().cast(), 0, dummy_proc, 0);
            assert!(h != 0, "CreateDialogIndirectParamW failed: {}", GetLastError());
            let p = GetDlgItem(h, 101);
            assert!(p != 0, "plugin list exists");
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(p, buf.as_mut_ptr(), 512) as usize;
            assert_eq!(String::from_utf16_lossy(&buf[..n]), list);
            assert!(GetDlgItem(h, IDOK) != 0);
            DestroyWindow(h);
        }
    }
}

// ---------------------------------------------------------------- encoding picker

#[test]
fn picker_ids_match_the_originals_numbering() {
    use crate::filedlg::{from_picker_id, picker_id, picker_items};
    // The original's internal numbers: 1 ANSI, 2 UTF-16 LE, 3 UTF-16 BE, 4 UTF-8 with BOM, 5 UTF-8.
    let all = [(1, Encoding::Ansi), (2, Encoding::Utf16Le), (3, Encoding::Utf16Be), (4, Encoding::Utf8Bom), (5, Encoding::Utf8)];
    for (id, e) in all {
        assert_eq!(picker_id(e), id);
        assert_eq!(from_picker_id(id), Some(e));
    }
    assert_eq!(from_picker_id(0), None, "Auto-Detect");
    assert_eq!(from_picker_id(6), None, "GB18030 isn't supported");
    let shown: Vec<_> = picker_items(true).collect();
    assert_eq!(shown, [(0, "Auto-Detect"), (1, "ANSI"), (2, "UTF-16 LE"), (3, "UTF-16 BE"), (5, "UTF-8"), (4, "UTF-8 with BOM")]);
    assert_eq!(picker_items(false).count(), 5);
}
