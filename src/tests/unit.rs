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

/// Replace All through a search mode, here one that matches every run of
/// `x`s, empty ones too (as a regex `x*` would), with "-".
#[test]
fn replace_matches_moves_past_empty_matches() {
    let run = |t: &[u16], from: usize, not_empty: bool| {
        let mut i = from;
        loop {
            let mut j = i;
            while j < t.len() && t[j] == b'x' as u16 { j += 1; }
            if !(not_empty && i == from && j == from) { return Some((i, j, w("-"))); }
            if i == t.len() { return None; }
            i += 1;
        }
    };
    let text = w("axxb");
    let (out, n) = replace_matches(&text, |from, ne| run(&text, from, ne)).unwrap();
    // Empty before a, the xs, none where they ended (as Rust's regex), empty at the end.
    assert_eq!((String::from_utf16(&out).unwrap(), n), ("-a-b-".into(), 3));
    assert!(replace_matches(&w("abc"), |_, _| None).is_none());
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

// ---------------------------------------------------------------- double and triple click

#[test]
fn word_at_picks_the_run_clicked() {
    let wa = |s: &str, p| word_at(&w(s), p);
    assert_eq!(wa("foo bar", 1), (0, 3), "no trailing space");
    assert_eq!(wa("foo bar", 3), (0, 3), "right after a word: that word");
    assert_eq!(wa("foo bar", 4), (4, 7));
    assert_eq!(wa("foo   bar", 4), (3, 6), "a run of blanks");
    assert_eq!(wa("a.,b", 2), (1, 3), "a run of punctuation");
    assert_eq!(wa("x.y", 1), (0, 1), "a word beats the punctuation after it");
    assert_eq!(wa("snake_case1 x", 5), (0, 11));
    assert_eq!(wa("über straße", 7), (5, 11), "non-ASCII counts as a word character");
    assert_eq!(wa("ab \r\ncd", 3), (2, 3), "at a line's end: the blank before it");
    assert_eq!(wa("ab\r\ncd", 2), (0, 2));
    assert_eq!(wa("ab\r\n\r\ncd", 4), (4, 4), "an empty line selects nothing");
    assert_eq!(wa("", 0), (0, 0));
    assert_eq!(wa("abc", 99), (0, 3), "past the end is clamped");
}

#[test]
fn line_at_takes_the_break() {
    let la = |s: &str, p| line_at(&w(s), p);
    assert_eq!(la("one\r\ntwo\r\n", 6), (5, 10));
    assert_eq!(la("one\r\ntwo", 0), (0, 5));
    assert_eq!(la("one\r\ntwo", 3), (0, 5), "at the line's end");
    assert_eq!(la("one\r\ntwo", 4), (0, 5), "between CR and LF: the line before");
    assert_eq!(la("one\r\ntwo", 8), (5, 8), "the last line has no break");
    assert_eq!(la("a\nb\rc", 2), (2, 4));
    assert_eq!(la("a\n\nb", 2), (2, 3), "an empty line is its break");
    assert_eq!(la("", 0), (0, 0));
}

// ---------------------------------------------------------------- Shift+Tab

/// Tab (`indent`, with `spaces` as `tabs_to_spaces`) or Shift+Tab on `s` with
/// the selection `anchor`..`caret`: the new text and selection.
fn sh(s: &str, anchor: usize, caret: usize, indent: bool, spaces: bool) -> Option<(String, (usize, usize))> {
    let t = w(s);
    let o = shift(&t, anchor, caret, indent, spaces)?;
    let mut new = t[..o.from].to_vec();
    shift_text(&t, &o, indent, spaces, &mut new);
    assert_eq!(new.len(), o.from + o.len);
    new.extend_from_slice(&t[o.to..]);
    Some((String::from_utf16(&new).unwrap(), o.sel))
}

fn od(s: &str, anchor: usize, caret: usize) -> Option<(String, (usize, usize))> {
    let r = sh(s, anchor, caret, false, false);
    assert_eq!(sh(s, anchor, caret, false, true), r, "Shift+Tab doesn't depend on tabs_to_spaces");
    r
}

fn some(s: &str, sel: (usize, usize)) -> Option<(String, (usize, usize))> { Some((s.into(), sel)) }

#[test]
fn shift_tab_outdents_the_caret_line() {
    assert_eq!(od("\t\tone", 4, 4), some("\tone", (3, 3)), "from anywhere in the line");
    assert_eq!(od("\tone", 0, 0), some("one", (0, 0)), "from the line start");
    assert_eq!(od("\t\tx", 1, 1), some("\tx", (0, 0)), "a caret inside the cut goes to its start");
    assert_eq!(od("  two", 5, 5), some("two", (3, 3)), "fewer than 4 spaces");
    assert_eq!(od("      six", 9, 9), some("  six", (5, 5)), "at most 4 spaces");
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
    assert_eq!(sh(t, 0, 9, true, false), some("\ta\r\n\tb\r\n\r\n\tc", (0, 12)), "not an empty line");
    assert_eq!(sh(t, 1, 3, true, false), some("\ta\r\nb\r\n\r\nc", (2, 4)), "not a line the selection only reaches the start of");
    assert_eq!(sh(t, 4, 0, true, false), some("\ta\r\n\tb\r\n\r\nc", (6, 0)), "a line start stays in front of its new tab");
    assert_eq!(sh("\r\n\r\n", 0, 4, true, false), None, "only empty lines");
    assert_eq!(sh("ab", 1, 2, true, false), some("\tab", (2, 3)), "a selection within a line");
}

/// With tabs_to_spaces, Tab puts 4 spaces before each line, whatever
/// indentation is there already (a tab stays a tab), and Shift+Tab takes them off.
#[test]
fn tab_indents_with_spaces() {
    let t = "a\r\n\tb\r\n\r\n  c";
    assert_eq!(sh(t, 0, 12, true, true), some("    a\r\n    \tb\r\n\r\n      c", (0, 24)), "4 spaces, not an empty line");
    assert_eq!(sh(t, 4, 0, true, true), some("    a\r\n    \tb\r\n\r\n  c", (12, 0)), "a line start stays in front of its spaces");
    assert_eq!(sh("ab", 1, 2, true, true), some("    ab", (5, 6)), "a selection within a line");
    assert_eq!(sh("\r\n\r\n", 0, 4, true, true), None, "only empty lines");
    let (once, _) = sh(t, 0, 12, true, true).unwrap();
    assert_eq!(od(&once, 0, 24).map(|r| r.0), Some(t.to_owned()), "Shift+Tab undoes it");
}

/// Tab with tabs_to_spaces and nothing selected: spaces to the next tab stop.
#[test]
fn spaces_reach_the_next_tab_stop() {
    let n = |s: &str, p: usize| spaces_to_tab_stop(&w(s), p);
    assert_eq!([n("abcde", 0), n("abcde", 1), n("abcde", 2), n("abcde", 3), n("abcde", 4), n("abcde", 5)], [4, 3, 2, 1, 4, 3]);
    assert_eq!(n("", 0), 4);
    assert_eq!(n("a\tb", 2), 4, "a tab counts to its stop");
    assert_eq!(n("ab\tc", 4), 3);
    assert_eq!(n("abcd\t", 5), 4, "a tab at a stop is a whole tab stop");
    assert_eq!(n("abcdef\r\nxy", 10), 2, "columns count from the caret's line");
    assert_eq!(n("abcdef\nx", 8), 3);
    assert_eq!(n("abcdef\rx", 8), 3, "a lone CR ends a line too");
    assert_eq!(n("\u{1F600}x", 3), 1, "an emoji is two columns, as the control draws it");
    assert_eq!(n("中x", 2), 1, "so is a CJK character");
    assert_eq!(n("中", 1), 2);
    assert_eq!(n("\u{FF21}\u{AC00}\u{20000}", 4), 2, "fullwidth, Hangul, a CJK extension pair");
    assert_eq!(n("é\u{3B1}\u{2192}", 3), 1, "accented, Greek and symbols are one column");
    assert_eq!(spaces_to_tab_stop(&[0xD800, b'x' as u16], 2), 2, "a lone surrogate is one column");
    assert_eq!(n("abc", 99), 1, "a caret past the end is clamped");
}

/// Backspace with tabs_to_spaces and nothing selected: spaces back to the previous tab stop.
#[test]
fn backspace_takes_spaces_back_to_the_tab_stop() {
    let n = |s: &str| spaces_back_to_tab_stop(&w(s), s.encode_utf16().count());
    assert_eq!(n("ab      "), 4, "a whole stop from column 8");
    assert_eq!(n("ab    "), 2, "from column 6 to 4");
    assert_eq!(n("ab  "), 2, "fewer spaces than to the stop");
    assert_eq!(n("x "), 1);
    assert_eq!([n(""), n("ab"), n("  ab"), n("\t"), n("  \t")], [0; 5], "no space before the caret");
    assert_eq!([n(" "), n("  "), n("   "), n("    "), n("     "), n("        ")], [1, 2, 3, 4, 1, 4], "at the line's start");
    assert_eq!([n("\t  "), n("\t    "), n("\t     "), n("a\t ")], [2, 4, 1, 1], "a tab counts to its stop, and stays");
    assert_eq!([n("中  "), n("中   "), n("\u{1F600}   ")], [2, 1, 1], "wide characters are two columns");
    assert_eq!([n("abc\r\n     "), n("abc\n     "), n("abc\r     ")], [1; 3], "columns count from the caret's line");
    assert_eq!([n("    \r\n"), n("    \n"), n("    \r")], [0; 3], "a line break isn't a space");
    assert_eq!([n("    \r\n  "), n("    \n  "), n("    \r  ")], [2; 3], "never past the line's start");
    assert_eq!(spaces_back_to_tab_stop(&w("      ab"), 6), 2, "the text after the caret doesn't count");
    assert_eq!(spaces_back_to_tab_stop(&w("a  "), 99), 2, "a caret past the end is clamped");
}

/// The lines the horizontal bar may still be needed for (Word Wrap off).
#[test]
fn maybe_wide_line_bounds_each_line() {
    // 10 px a character, 40 px a tab, 20 px past ASCII; a 50 px view.
    let f = |s: &str, from: usize| maybe_wide_line(&w(s), from, 50, 10, 40);
    assert_eq!(f("", 0), None);
    assert_eq!(f("abcd\r\nabcde", 0), Some((6, 5)), "5 characters reach the view, 4 don't");
    assert_eq!(f("abcde\nx", 0), Some((0, 5)));
    assert_eq!(f("abcde\rabcdef", 1), Some((6, 6)), "from the line after; a lone CR ends a line");
    assert_eq!(f("a\tb\r\n", 0), Some((0, 3)), "a tab counts as a whole stop");
    assert_eq!(f("中中x\r\n中中", 0), Some((0, 3)), "past ASCII counts twice");
    assert_eq!(f("abcd\r\n\r\nabcd\n", 0), None);
    assert_eq!(f("abcdefg", 7), None, "from the end");
    assert_eq!(f("ab\r\nabcde\r\n", 0), Some((4, 5)), "a line ending at a CRLF at the end");
    assert_eq!(f("\t\tx\r\n", 0), Some((0, 3)), "two tabs and a character");
    assert_eq!(f("é中\r\n", 0), None, "two past ASCII are 40 px");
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

#[test]
fn parent_dirs() {
    let p = |s: &str| String::from_utf16(parent_dir(&w(s))).unwrap();
    assert_eq!(p(r"C:\dir\sub\file.txt"), r"C:\dir\sub");
    assert_eq!(p("C:/dir/file.txt"), "C:/dir");
    // "C:" alone would be the drive's current folder, not its root.
    assert_eq!(p(r"C:\file.txt"), r"C:\");
    assert_eq!(p(r"\\?\C:\file.txt"), r"\\?\C:\");
    assert_eq!(p(r"\\server\share\file.txt"), r"\\server\share");
    assert_eq!(p(r"\\?\UNC\server\share\file.txt"), r"\\?\UNC\server\share");
    assert_eq!(p(r"\file.txt"), r"\");
    assert_eq!(p("file.txt"), "");
}

// ---------------------------------------------------------------- command line

fn cmd(s: &str) -> Option<String> {
    split_cmdline(&w(s)).map(|v| String::from_utf16(&v).unwrap())
}

#[test]
fn command_line() {
    assert_eq!(cmd("n7e_pad.exe"), None);
    assert_eq!(cmd("n7e_pad.exe   "), None);
    assert_eq!(cmd(r#""C:\Program Files\n7e_pad.exe""#), None);
    assert_eq!(cmd("n7e_pad.exe a.txt"), Some("a.txt".into()));
    assert_eq!(cmd(r#""C:\Program Files\n7e_pad.exe" "C:\My Docs\a.txt""#), Some(r"C:\My Docs\a.txt".into()));
    assert_eq!(cmd("n7e_pad.exe two  spaces.txt"), Some("two  spaces.txt".into()), "runs of spaces kept");
    assert_eq!(cmd("n7e_pad.exe\tunder tab.txt  "), Some("under tab.txt".into()), "trailing blanks dropped");
    assert_eq!(cmd("n7e_pad.exe /p a.txt"), Some("/p a.txt".into()), "no /p (print) switch");
    assert_eq!(cmd(r#"n7e_pad.exe """#), None);
    assert_eq!(cmd(r#""unterminated.exe a.txt"#), None, "unterminated quote swallows everything");
    assert_eq!(cmd(""), None);
    assert_eq!(split_cmdline(&[b'x' as u16, 0, b' ' as u16, b'y' as u16]), None, "stops at NUL");
}

#[test]
fn forwarded_paths_are_checked() {
    let bytes = |u: &[u16]| u.iter().flat_map(|c| c.to_ne_bytes()).collect::<Vec<u8>>();
    let config = w(r"C:\Users\me\.n7e_pad\config");
    let file = w(r"C:\My Docs\a.txt");
    let ok = bytes(&forward_message(&config, &file));
    assert_eq!(forwarded_path(&ok, &config), Some(file.clone()));
    assert_eq!(forwarded_path(&ok, &w(r"c:\users\ME\.N7E_PAD\Config")), Some(file.clone()), "config's case ignored");
    assert_eq!(forwarded_path(&ok, &w(r"C:\Users\you\.n7e_pad\config")), None, "another config");
    assert_eq!(forwarded_path(&ok, &w(r"C:\Users\me\.n7e_pad\config2")), None, "a longer config");
    assert_eq!(forwarded_path(&ok[..ok.len() - 1], &config), None, "odd length");
    assert_eq!(forwarded_path(&bytes(&config), &config), None, "no NUL");
    assert_eq!(forwarded_path(&bytes(&forward_message(&config, &w("a.txt"))), &config), None, "relative");
    assert_eq!(forwarded_path(&bytes(&forward_message(&config, &w(r"C:a.txt"))), &config), None, "drive-relative");
    assert_eq!(forwarded_path(&bytes(&forward_message(&config, &[])), &config), None, "empty");
    let unc = w(r"\\server\share\a.txt");
    assert_eq!(forwarded_path(&bytes(&forward_message(&config, &unc)), &config), Some(unc), "UNC");
    let mut nul = file.clone(); nul.push(0);
    assert_eq!(forwarded_path(&bytes(&forward_message(&config, &nul)), &config), None, "a NUL in the path");
    let mut huge = forward_message(&config, &file); huge.resize(2 * 32768 + 1, b'x' as u16);
    assert_eq!(forwarded_path(&bytes(&huge), &config), None, "too long");
    assert_eq!(forwarded_path(&[], &config), None);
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

/// 8.3 short names are expanded, also in the folder of a file not there yet.
#[test]
fn long_path_expands_short_names() {
    let top = std::env::temp_dir().join(format!("n7e_pad_unit_long_{}", std::process::id()));
    let dir = top.join("a long folder name");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a file.txt"), b"").unwrap();
    let mut buf = [0u16; 1024];
    let n = unsafe { GetShortPathNameW(wide(dir.to_str().unwrap()).as_ptr(), buf.as_mut_ptr(), 1024) } as usize;
    assert!(n > 0 && n < 1024);
    let short = String::from_utf16(&buf[..n]).unwrap();
    let lp = |s: &str| String::from_utf16(&text::long_path(w(s))).unwrap();
    let long = lp(dir.to_str().unwrap()); // TEMP itself may be short (GitHub's runners)
    assert!(long.ends_with("\\a long folder name"), "{long}");
    assert_eq!(lp(&format!("{short}\\a file.txt")), format!("{long}\\a file.txt"));
    assert_eq!(lp(&format!("{short}\\new.txt")), format!("{long}\\new.txt"), "the folder of a file not there yet");
    let gone = format!("{short}\\no such dir\\x.txt");
    assert_eq!(lp(&gone), gone, "nothing to look up: unchanged");
    let root = format!("{}NO_SUC~1.TXT", &long[..3]);
    assert_eq!(lp(&root), root, "a drive root keeps its backslash");
    let typed = format!("{}\\A FILE.TXT", long.to_uppercase());
    assert_eq!(lp(&typed), typed, "no short name: left as typed, case and all");
    std::fs::remove_dir_all(&top).unwrap();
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
    let before = (s.point10, s.weight, s.face, s.x);
    s.sanitize();
    assert_eq!(before, (s.point10, s.weight, s.face, s.x), "defaults survive sanitize");
}

#[test]
fn settings_sanitize_clamps_junk() {
    let mut s = Settings::default();
    s.point10 = -5;
    s.weight = 99_999;
    s.italic = 7;
    s.face = [b'X' as u16; 32];
    s.x = 100; s.y = 100; s.w = i32::MAX; s.h = 400;
    s.sanitize();
    assert_eq!(s.point10, 110);
    assert_eq!(s.weight, 400);
    assert_eq!(s.italic, 1);
    assert_eq!(s.face[31], 0, "face name is NUL-terminated");
    assert_eq!((s.x, s.y, s.w, s.h), (CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT));

    let mut s = Settings::default();
    s.face = [0; 32];
    s.sanitize();
    assert_eq!(s.face, Settings::default().face, "empty face name falls back to the default");

    let mut s = Settings::default();
    (s.x, s.y, s.w, s.h) = (-8, -8, 1000, 700);
    s.sanitize();
    assert_eq!((s.x, s.y, s.w, s.h), (-8, -8, 1000, 700), "a maximised-style negative origin is kept");
}

fn face_of(s: &Settings) -> String {
    let n = s.face.iter().position(|&c| c == 0).unwrap();
    String::from_utf16_lossy(&s.face[..n])
}

#[test]
fn config_file_parses_every_setting() {
    let s = Settings::parse(
        "font=Courier New\nfont_size=10.5\nfont_weight=700\nfont_italic=true\nfont_charset=0\n\
         font_pitch_and_family=2\nword_wrap=true\nstatus_bar=false\ntabs_to_spaces=off\nopen_in_existing_window=no\nwindow_x=-8\nwindow_y=20\n\
         window_width=800\nwindow_height=600\nwindow_maximized=yes\nfind_up=1\nfind_wrap_around=on\nfind_match_case=TRUE\nfind_mode=yes\n");
    assert_eq!(face_of(&s), "Courier New");
    assert_eq!((s.point10, s.weight, s.italic, s.charset, s.pitch), (105, 700, 1, 0, 2));
    assert!(s.wrap && !s.status_bar && !s.tabs_to_spaces && !s.open_in_existing_window && s.maximized);
    assert_eq!(s.in_file, (1 << crate::settings::NAMES.len()) - 1, "every name known");
    assert!(Settings::default().tabs_to_spaces, "on unless the file says otherwise");
    assert!(Settings::default().open_in_existing_window, "on unless the file says otherwise");
    assert_eq!((s.x, s.y, s.w, s.h), (-8, 20, 800, 600));
    assert!(s.reverse && s.wrap_around && s.match_case && s.find_mode);
    assert!(!s.find_used, "only Find or Replace sets that");
}

#[test]
fn config_file_skips_what_it_does_not_understand() {
    let d = Settings::default();
    let s = Settings::parse(
        "# a comment: word_wrap=true\n  ; another=1\n\n[section]\nno equals sign\n=no name\n\
         VimMode=1\nfont=\nfont_size=big\nfont_size=--5\nfont_size=10.\nfont_size=.5\nfont_weight=1e3\n\
         word_wrap=7\nfont_charset=256\nwindow_x=99999999999\n");
    assert_eq!(s.face, d.face, "an empty font name is ignored");
    assert_eq!((s.point10, s.weight, s.charset, s.wrap, s.x), (d.point10, d.weight, d.charset, d.wrap, d.x));

    // Spaces around names and values, any ASCII case, CRLF, and the last line wins.
    let s = Settings::parse("  Word_Wrap =  true \r\nFONT_SIZE= 12\r\nfont_size=14\r\n font = Lucida Console \r\n");
    assert!(s.wrap);
    assert_eq!(s.point10, 140);
    assert_eq!(face_of(&s), "Lucida Console");
    // A value may hold '=' and '#'.
    assert_eq!(face_of(&Settings::parse("font=A=B #1")), "A=B #1");
}

#[test]
fn config_font_sizes_and_names() {
    use crate::settings::{format_tenths, parse_tenths};
    for (t, s) in [(110, "11"), (105, "10.5"), (10, "1"), (7200, "720"), (-55, "-5.5"), (-5, "-0.5")] {
        assert_eq!(format_tenths(t), s);
        assert_eq!(parse_tenths(s), Some(t));
    }
    assert_eq!(parse_tenths("10.25"), Some(102), "only the first decimal counts");
    assert_eq!(parse_tenths("+11"), None);
    assert_eq!(parse_tenths("999999999"), None, "overflow");
    assert_eq!(parse_tenths(&format_tenths(i32::MIN)), Some(i32::MIN));

    // Cut to 31 UTF-16 units, never through a surrogate pair.
    let long = format!("{}\u{1F600}x", "a".repeat(30));
    let s = Settings::parse(&format!("font={long}"));
    assert_eq!(face_of(&s), "a".repeat(30), "the emoji would need units 31 and 32");
    assert_eq!(s.face[31], 0);
    let s = Settings::parse("font=Café 中文 \u{1F600}");
    assert_eq!(face_of(&s), "Café 中文 \u{1F600}");
}

#[test]
fn config_file_round_trips() {
    let mut s = Settings::default();
    for (i, c) in "Café".encode_utf16().enumerate() { s.face[i] = c; }
    (s.point10, s.weight, s.italic, s.wrap, s.status_bar, s.tabs_to_spaces) = (95, 300, 1, true, false, false);
    (s.x, s.y, s.w, s.h, s.maximized) = (-8, 7, 640, 480, true);
    (s.reverse, s.wrap_around, s.match_case, s.find_mode, s.find_used) = (true, false, true, true, true);
    let text = crate::settings::merge("", &s.changes(&Settings::default()));
    assert!(text.starts_with("# n7e pad settings"), "a new file says what it is:\n{text}");
    let back = Settings::parse(&text);
    assert_eq!(back.entries(), s.entries());
    let names: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).map(|l| l.split('=').next().unwrap()).collect();
    assert_eq!(names, s.entries().iter().map(|e| e.0).collect::<Vec<_>>(), "every setting, in order");
}

#[test]
fn config_save_writes_only_what_changed() {
    use crate::settings::merge;
    let loaded = Settings::parse("word_wrap=false\nstatus_bar=true\n");
    let mut now = loaded.clone();
    now.wrap = true;
    // Someone changed status_bar in the file meanwhile, and added a comment
    // and an unknown name: all kept, and word_wrap rewritten in place.
    let old = "# mine\r\nword_wrap=false\r\nstatus_bar=false\r\nwhatever=1\r\nWORD_WRAP=false\r\n";
    let new = merge(old, &now.changes(&loaded));
    let lines: Vec<&str> = new.lines().collect();
    assert_eq!(&lines[..5], ["# mine", "word_wrap=true", "status_bar=false", "whatever=1", "word_wrap=true"]);
    assert!(lines[5..].iter().all(|l| !l.starts_with("word_wrap") && !l.starts_with("status_bar")));
    assert!(lines.contains(&"font=Consolas"), "missing settings are added");
    assert!(!new.contains("find_"), "Find options only once Find was used");
    assert!(!new.starts_with("# n7e pad"), "the header only starts a new file");

    // Nothing changed and nothing missing: the same text, so nothing is written.
    let again = merge(&new, &now.changes(&now));
    assert_eq!(again, new);

    // Once Find was used, its options are added, and a changed one rewritten.
    now.find_used = true;
    let with_find = merge(&new, &now.changes(&now));
    assert!(with_find.contains("find_match_case=false"));
    let mut later = now.clone();
    later.match_case = true;
    assert!(merge(&with_find, &later.changes(&now)).contains("find_match_case=true"));
    assert!(!merge(&with_find, &later.changes(&now)).contains("find_match_case=false"));

    // Lines end as the file's first one does, a last line without one too;
    // a new file gets CRLF; nothing to write and no file: still no file.
    assert_eq!(merge("a=1\nb=2", &[]), "a=1\nb=2\n");
    assert_eq!(merge("a=1\r\nb=2", &[]), "a=1\r\nb=2\r\n");
    assert_eq!(merge("a=1", &[("word_wrap", "true".into(), true)]), "a=1\r\nword_wrap=true\r\n");
    assert!(merge("", &[("word_wrap", "true".into(), true)]).ends_with(".\r\nword_wrap=true\r\n"));
    assert_eq!(merge("", &[]), "");
    let lf = "# mine\nword_wrap=false\n";
    let lf_loaded = Settings::parse(lf);
    let mut lf_now = lf_loaded.clone();
    lf_now.wrap = true;
    let lf_new = merge(lf, &lf_now.changes(&lf_loaded));
    assert!(lf_new.starts_with("# mine\nword_wrap=true\nfont=Consolas\n") && !lf_new.contains('\r'), "{lf_new:?}");
}

/// A line deleted (or the whole file) while the window was open stays
/// deleted, unless that window changed the setting; a setting the file
/// never named is still added.
#[test]
fn config_save_leaves_deleted_lines_deleted() {
    use crate::settings::{merge, NAMES};
    let full = merge("", &Settings::default().changes(&Settings::default()));
    let mut text = full.replace("font_size=11", "font_size=14");
    text.push_str("word_wrap=true\r\n");
    let loaded = Settings::parse(&text);
    assert_eq!(loaded.in_file, (1 << (NAMES.len() - 4)) - 1, "every setting but the Find options named");
    let mut now = loaded.clone();

    let without = text.replace("font_size=14\r\n", "");
    assert_eq!(merge(&without, &now.changes(&loaded)), without, "font_size stays deleted");
    assert_eq!(merge("", &now.changes(&loaded)), "", "so does the whole file");

    now.status_bar = false;
    let changed = merge("", &now.changes(&loaded));
    assert!(changed.ends_with(".\r\nstatus_bar=false\r\n"), "only what changed: {changed:?}");

    // Find was used: its options were never named, so they are added.
    now.find_used = true;
    let with_find = merge(&without, &now.changes(&loaded));
    assert!(with_find.contains("find_up=false") && !with_find.contains("font_size="), "{with_find:?}");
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
