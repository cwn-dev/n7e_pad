//! Tests of the engine (`cargo test -p n7e_regex`): examples, then a property
//! fuzz against `Ref`, a plain backtracking matcher over the parsed tree
//! written apart from the compiler and the VM. `N7E_FUZZ_ITERS` and
//! `N7E_FUZZ_SEED` work as in the host's property tests (CLAUDE.md §6).

use crate::engine::*;

fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }

/// The first match at or after `from`, as (start, end), case sensitive.
fn find(p: &str, t: &str, from: usize) -> Option<(usize, usize)> {
    Regex::new(&w(p), false).unwrap().find(&w(t), from, false, 2).map(|m| (m[0], m[1]))
}

/// Every match, as Replace All takes them, as text.
fn all(p: &str, t: &str, icase: bool) -> Vec<String> {
    let (mut re, t) = (Regex::new(&w(p), icase).unwrap(), w(t));
    let (mut v, mut i) = (Vec::new(), 0);
    while let Some(m) = re.find(&t, i, !v.is_empty(), 2) {
        v.push(String::from_utf16(&t[m[0]..m[1]]).unwrap());
        i = m[1];
    }
    v
}

/// Replace All, as the host does it with `find` and `expand`.
fn replace(p: &str, t: &str, r: &str) -> String {
    let (mut re, t, r) = (Regex::new(&w(p), false).unwrap(), w(t), w(r));
    let (mut out, mut i, mut n) = (Vec::new(), 0, 0);
    while let Some(m) = re.find(&t, i, n > 0, re.slots()) {
        out.extend_from_slice(&t[i..m[0]]);
        expand(&r, &t, &m, &mut out);
        i = m[1];
        n += 1;
    }
    out.extend_from_slice(&t[i..]);
    String::from_utf16(&out).unwrap()
}

fn error(p: &str) -> String { Regex::new(&w(p), false).err().expect(p).0 }

#[test]
fn literals_dot_and_escapes() {
    assert_eq!(find("bc", "abcbc", 0), Some((1, 3)));
    assert_eq!(find("bc", "abcbc", 2), Some((3, 5)));
    assert_eq!(find("x", "abc", 0), None);
    assert_eq!(find("a.c", "a\nc abc", 0), Some((4, 7)), ". isn't a line break");
    assert_eq!(find("a.c", "a\rc", 0), None);
    assert_eq!(find(r"a\.c", "abc a.c", 0), Some((4, 7)));
    assert_eq!(find(r"\t\n\r\f\v", "x\t\n\r\x0C\x0B", 0), Some((1, 6)));
    assert_eq!(find(r"\$\(\)\[\]\{\}\|\*\+\?\^\\/", "$()[]{}|*+?^\\/", 0), Some((0, 14)));
    // A `{` or `}` that starts no count is itself; so is `]` outside a class.
    assert_eq!(find("a{,2}", "a{,2}", 0), Some((0, 5)));
    assert_eq!(find("a{x}]", "a{x}]", 0), Some((0, 5)));
    assert_eq!(find("é😀", "aé😀", 0), Some((1, 4)));
}

#[test]
fn quantifiers_greedy_and_lazy() {
    assert_eq!(find("ab*", "abbbc", 0), Some((0, 4)));
    assert_eq!(find("ab*?", "abbbc", 0), Some((0, 1)));
    assert_eq!(find("ab+", "a ab", 0), Some((2, 4)));
    assert_eq!(find("ab+?", "abbb", 0), Some((0, 2)));
    assert_eq!(find("ab?", "abb", 0), Some((0, 2)));
    assert_eq!(find("ab??", "abb", 0), Some((0, 1)));
    assert_eq!(find("ab{2}", "ab abb", 0), Some((3, 6)));
    assert_eq!(find("ab{2,}", "abbbb", 0), Some((0, 5)));
    assert_eq!(find("ab{1,3}", "abbbb", 0), Some((0, 4)));
    assert_eq!(find("ab{1,3}?", "abbbb", 0), Some((0, 2)));
    assert_eq!(find("ab{0}c", "ac", 0), Some((0, 2)));
    assert_eq!(find("<.*>", "<a><b>", 0), Some((0, 6)));
    assert_eq!(find("<.*?>", "<a><b>", 0), Some((0, 3)));
}

#[test]
fn alternation_takes_the_first_that_works() {
    assert_eq!(find("a|ab", "ab", 0), Some((0, 1)));
    assert_eq!(find("ab|a", "ab", 0), Some((0, 2)));
    assert_eq!(find("cat|dog", "hotdog cat", 0), Some((3, 6)), "the leftmost, whichever alternative");
    assert_eq!(find("x(?:a|b)+y", "xababy", 0), Some((0, 6)));
    assert_eq!(find("|a", "a", 0), Some((0, 0)));
}

#[test]
fn classes() {
    assert_eq!(find("[b-d]+", "abcde", 0), Some((1, 4)));
    assert_eq!(find("[^a-c]", "abcd", 0), Some((3, 4)));
    assert_eq!(find("[]a]+", "x]a]", 0), Some((1, 4)), "] first is a literal");
    assert_eq!(find("[a-]+", "x-a-", 0), Some((1, 4)), "- last is a literal");
    assert_eq!(find("[-a]+", "x-a-", 0), Some((1, 4)), "- first is a literal");
    assert_eq!(find(r"[\d_]+", "ab1_2c", 0), Some((2, 5)));
    assert_eq!(find(r"[\D]+", "12ab3", 0), Some((2, 4)));
    assert_eq!(find(r"[^\s]+", "  ab c", 0), Some((2, 4)));
    assert_eq!(find(r"[\]\\]+", r"a]\b", 0), Some((1, 3)));
    assert_eq!(find("[^a]", "a\n", 0), Some((1, 2)), "a negated class takes line breaks");
    assert_eq!(find("[😀-😂]", "a😁", 0), Some((1, 3)));
}

#[test]
fn named_classes() {
    assert_eq!(find(r"\d+", "ab 123 c", 0), Some((3, 6)));
    assert_eq!(find(r"\d", "٣", 0), None, "\\d is ASCII digits only");
    assert_eq!(find(r"\w+", "  héllo_1 x", 0), Some((2, 9)), "\\w takes letters of any script");
    assert_eq!(find(r"\W+", "ab, cd", 0), Some((2, 4)));
    assert_eq!(find(r"\s+", "a \t\r\n\u{A0}b", 0), Some((1, 6)));
    assert_eq!(find(r"\S+", "  ab ", 0), Some((2, 4)));
    assert_eq!(find(r"\D", "12a", 0), Some((2, 3)));
}

#[test]
fn match_case_off() {
    assert_eq!(all("cat", "Cat cAT cat dog", true), ["Cat", "cAT", "cat"]);
    assert_eq!(all("[A-C]+", "abcd ABC", true), ["abc", "ABC"]);
    assert_eq!(all("[^a-c]+", "ABCdef", true), ["def"], "a negated class leaves out both cases");
    assert_eq!(all("é", "É é", true), ["É", "é"]);
    assert_eq!(all("cat", "Cat cat", false), ["cat"]);
}

#[test]
fn lines_start_and_end_with_any_line_break() {
    let t = "ab\r\ncd\nef\rgh";
    assert_eq!(all("^\\w", t, false), ["a", "c", "e", "g"]);
    assert_eq!(all("\\w$", t, false), ["b", "d", "f", "h"]);
    // Between a CR and its LF is no line's start or end.
    let mut re = Regex::new(&w("^"), false).unwrap();
    let starts: Vec<usize> = (0..=t.len()).filter_map(|i| re.find(&w(t), i, false, 2).filter(|m| m[0] == i).map(|m| m[0])).collect();
    assert_eq!(starts, [0, 4, 7, 10]);
    let mut re = Regex::new(&w("$"), false).unwrap();
    let ends: Vec<usize> = (0..=t.len()).filter_map(|i| re.find(&w(t), i, false, 2).filter(|m| m[0] == i).map(|m| m[0])).collect();
    assert_eq!(ends, [2, 6, 9, 12]);
    assert_eq!(find("^$", "a\n\nb", 0), Some((2, 2)));
    assert_eq!(find("a$", "a\n", 0), Some((0, 1)));
    assert_eq!(find("^b", "a\n", 0), None);
    assert_eq!(find("\\n^", "a\nb", 0), Some((1, 2)));
}

#[test]
fn word_boundaries() {
    assert_eq!(all(r"\bcat\b", "cat concat cats cat", false).len(), 2);
    assert_eq!(find(r"\bcat\b", "concat cat", 0), Some((7, 10)));
    assert_eq!(find(r"\Bcat", "cat concat", 0), Some((7, 10)));
    assert_eq!(find(r"\b", "  ab", 0), Some((2, 2)));
    assert_eq!(find(r"\bé", "aé é", 0), Some((3, 4)), "é is a word character");
    assert_eq!(find(r"a\b", "a😀", 0), Some((0, 1)), "an emoji isn't");
}

#[test]
fn groups_and_replacements() {
    assert_eq!(replace(r"(\w+)@(\w+)", "x a@b c@d", "$2 at $1"), "x b at a d at c");
    assert_eq!(replace("a(b)?c", "ac abc", "[$1]"), "[] [b]", "a group that took no part is empty");
    assert_eq!(replace("a", "a", "$$1 $0 $5 $ $x"), "$1 a  $ $x", "$$ is $, a group the pattern lacks is empty");
    assert_eq!(replace("(a)", "a", "$10"), "a0", "$10 is $1 then 0");
    assert_eq!(replace("(a)|(b)", "ab", "<$1$2>"), "<a><b>");
    assert_eq!(replace("(?:(a)|b)+", "ab", "<$1>"), "<a>", "a group keeps its last value");
    assert_eq!(replace("(a)(?:b)(c)", "abc", "$2$1"), "ca", "(?: ) doesn't count");
    assert_eq!(replace("((((((((((a))))))))))", "a", "$9"), "a");
    assert_eq!(replace("(a)", "a😀a", "$1-"), "a-😀a-");
}

#[test]
fn empty_matches_always_move_on() {
    assert_eq!(replace("x*", "axb", "-"), "-a-b-");
    assert_eq!(replace("a*?", "aa", "-"), "-a-a-");
    assert_eq!(replace("^", "a\nb\r\nc", "> "), "> a\n> b\r\n> c");
    assert_eq!(replace("$", "a\nb", ";"), "a;\nb;");
    assert_eq!(replace("", "😀", "-"), "-😀-", "never between the halves of a pair");
    // Find Next from the caret: an empty match at the caret is passed over.
    let (mut re, t) = (Regex::new(&w("^"), false).unwrap(), w("a\nb"));
    assert_eq!(re.find(&t, 0, true, 2).map(|m| m[0]), Some(2));
    assert_eq!(re.find(&t, 2, true, 2), None);
    assert_eq!(re.find(&t, 0, false, 2).map(|m| m[0]), Some(0));
}

#[test]
fn find_back_takes_matches_in_order_from_a_line_start() {
    let (mut re, t) = (Regex::new(&w(r"\w+"), false).unwrap(), w("hello world\nfoo bar"));
    let back = |re: &mut Regex, from| re.find_back(&t, from, 2).map(|m| (m[0], m[1]));
    assert_eq!(back(&mut re, t.len()), Some((16, 19)));
    assert_eq!(back(&mut re, 16), Some((12, 15)));
    assert_eq!(back(&mut re, 12), Some((6, 11)), "the line before");
    assert_eq!(back(&mut re, 8), Some((6, 11)), "a match the caret is in");
    assert_eq!(back(&mut re, 6), Some((0, 5)));
    assert_eq!(back(&mut re, 0), None);
    // Matches may run over line breaks.
    let mut re = Regex::new(&w("d\\nf"), false).unwrap();
    assert_eq!(re.find_back(&t, t.len(), 2).map(|m| m[0]), Some(10));
    // Empty matches: each step goes back one.
    let mut re = Regex::new(&w("x*"), false).unwrap();
    assert_eq!(re.find_back(&w("ab"), 2, 2).map(|m| (m[0], m[1])), Some((1, 1)));
    assert_eq!(re.find_back(&w("ab"), 1, 2).map(|m| (m[0], m[1])), Some((0, 0)));
    assert_eq!(re.find_back(&w("axx"), 3, 2).map(|m| (m[0], m[1])), Some((1, 3)));
    // Past the end, as Find Previous wraps round: a match at the end counts.
    let mut re = Regex::new(&w("$"), false).unwrap();
    assert_eq!(re.find_back(&w("abc"), 3, 2), None);
    assert_eq!(re.find_back(&w("abc"), 4, 2).map(|m| (m[0], m[1])), Some((3, 3)));
    assert_eq!(re.find_back(&w(""), 1, 2).map(|m| (m[0], m[1])), Some((0, 0)));
}

#[test]
fn errors_say_what_is_wrong() {
    assert_eq!(error("(ab"), "a ( has no )");
    assert_eq!(error("ab)"), "a ) has no (");
    assert_eq!(error("[ab"), "a [ has no ]");
    assert_eq!(error("[]"), "a [ has no ]");
    assert_eq!(error("*a"), "* has nothing to repeat");
    assert_eq!(error("a|+"), "+ has nothing to repeat");
    assert_eq!(error("(?)"), "(?) isn't supported");
    assert_eq!(error("{2}"), "{ has nothing to repeat");
    assert_eq!(error("a**"), "* has nothing to repeat");
    assert_eq!(error("a{2}{3}"), "{ has nothing to repeat");
    assert_eq!(error("a???"), "? has nothing to repeat");
    assert_eq!(error("ab\\"), "the pattern ends in \\");
    assert_eq!(error("\\q"), "\\q isn't supported");
    assert_eq!(error("[\\b]"), "\\b isn't supported");
    assert_eq!(error("(a)\\1"), "backreferences (\\1) aren't supported");
    assert_eq!(error("(?=a)"), "(?= isn't supported");
    assert_eq!(error("(?<n>a)"), "(?< isn't supported");
    assert_eq!(error("(?"), "a ( has no )");
    assert_eq!(error("a{1001}"), "repeat counts above 1000 aren't supported");
    assert_eq!(error("a{99999999999999999999}"), "repeat counts above 1000 aren't supported");
    assert_eq!(error("a{3,2}"), "{3,2} counts backwards");
    assert_eq!(error("[z-a]"), "z-a is backwards");
    assert_eq!(error("[a-\\d]"), "a range can't end with \\d, \\w or \\s");
    assert_eq!(error("(a{1000}){1000}"), "the pattern is too large");
    assert_eq!(error(&"(".repeat(300)), "groups are nested too deeply");
}

#[test]
fn pathological_patterns_stay_linear() {
    // Each would take exponential time in a backtracking engine.
    let t = w(&"a".repeat(5000));
    for p in ["(a*)*b", "(a|aa)*b", "(a|a)*b", "(?:a+)+b", "(.*)*b", "(a?){50}a{50}c"] {
        let start = std::time::Instant::now();
        assert_eq!(Regex::new(&w(p), false).unwrap().find(&t, 0, false, 4), None, "{p}");
        assert!(start.elapsed().as_secs() < 20, "{p} took {:?}", start.elapsed());
    }
    assert_eq!(find("(a?){30}a{30}", &"a".repeat(30), 0), Some((0, 30)));
}

/// Compiling is bounded too: nested counts over a body that compiles to
/// nothing would take 10^12 steps, and copies of one class would each be
/// tried on all 65,536 units (the review of PR 71).
#[test]
fn pathological_patterns_compile_fast() {
    for p in ["(?:(?:(?:(?:){1000}){1000}){1000}){1000}", "(?:(?:(?:(?:^){1000}){1000}){1000}){1000}", "(?:[a-z]?){1000}b", "(?:(?:\\b|){1000}){1000}x"] {
        let start = std::time::Instant::now();
        let _ = Regex::new(&w(p), true);
        assert!(start.elapsed().as_secs() < 5, "{p} took {:?}", start.elapsed());
    }
    assert_eq!(find("(?:(?:(?:){1000}){1000}){1000}x", "ax", 0), Some((1, 2)));
    assert_eq!(find("(?:[a-z]?){5}b", "Abcb", 0), Some((1, 4)), "A is no letter a to z with Match case");
}

#[test]
fn find_back_reads_the_text_a_few_times_at_most() {
    // `[\s\S]*x` reads to the end from every position. Searching back one
    // line at a time would read the whole text once per line.
    let t = w(&"no match here\r\n".repeat(20_000));
    let mut re = Regex::new(&w(r"[\s\S]*x"), false).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(re.find_back(&t, t.len(), 2), None);
    assert!(start.elapsed().as_secs() < 20, "took {:?}", start.elapsed());
}

/// An unbounded loop whose body can match empty ends an iteration that
/// matched empty, as Perl does; but where the body then starts again at the
/// position an earlier iteration stopped in, the VM keeps only the earlier
/// thread, so it may pick another of the matches starting at the same place
/// than Perl would (as RE2 and Rust's regex do). These pin what it picks.
#[test]
fn loops_that_can_match_empty() {
    assert_eq!(find("(a*)*", "b", 0), Some((0, 0)));
    assert_eq!(find("(|a)*", "aa", 0), Some((0, 2)));
    assert_eq!(find("(?:a*)*b", "aab", 0), Some((0, 3)));
    // Perl takes 0..7 here: its second iteration takes `[^\n]*?` again.
    let t = w(".AA\r1A ");
    let m = Regex::new(&w(r"(?:[^\n]*?|a|.){2,}"), true).unwrap().find(&t, 0, false, 2).unwrap();
    assert_eq!((m[0], m[1]), (0, 3));
}

#[test]
fn surrogate_pairs_are_one_character() {
    assert_eq!(find("a.b", "a😀b", 0), Some((0, 4)));
    assert_eq!(find("^.$", "😀", 0), Some((0, 2)));
    assert_eq!(find("[^a]", "😀", 0), Some((0, 2)));
    // An unpaired surrogate is a character of its own.
    let t = [b'a' as u16, 0xD800, b'b' as u16];
    assert_eq!(Regex::new(&w("a.b"), false).unwrap().find(&t, 0, false, 2).map(|m| m[1]), Some(3));
}

// ---------------------------------------------------------------- the fuzz

/// A backtracking matcher over the tree, for comparison: slow, simple, and
/// apart from the compiler and the VM. It follows the VM's one rule that a
/// backtracker wouldn't have on its own: an iteration of an unbounded loop
/// that consumes nothing ends that way through (the VM's thread is back at an
/// instruction it has already visited at this position).
struct Ref<'a> {
    t: &'a [u16],
    icase: bool,
}

type K<'k> = &'k mut dyn FnMut(usize, &mut Vec<usize>) -> bool;

impl Ref<'_> {
    /// Match `n` at `i`, then `k`; true at the first way that works, in
    /// priority order, with `caps` as it left them.
    fn m(&self, n: &Node, i: usize, caps: &mut Vec<usize>, k: K) -> bool {
        let t = self.t;
        match n {
            Node::Empty => k(i, caps),
            &Node::Char(c) => i < t.len() && {
                let (x, l) = decode(t, i);
                (if self.icase { fold(x) == fold(c) } else { x == c }) && k(i + l, caps)
            },
            Node::Any => i < t.len() && {
                let (x, l) = decode(t, i);
                x != 10 && x != 13 && k(i + l, caps)
            },
            Node::Class(cl) => i < t.len() && {
                let (x, l) = decode(t, i);
                cl.matches(x, self.icase) && k(i + l, caps)
            },
            &Node::Look(l) => holds(l, t, i) && k(i, caps),
            Node::Group(Some(g), sub) if *g <= MAX_GROUP => {
                let (s, e) = (2 * g, 2 * g + 1);
                let old = caps[s];
                caps[s] = i;
                let ok = self.m(sub, i, caps, &mut |j, caps: &mut Vec<usize>| {
                    let old_end = caps[e];
                    caps[e] = j;
                    k(j, caps) || { caps[e] = old_end; false }
                });
                if !ok { caps[s] = old; }
                ok
            }
            Node::Group(_, sub) => self.m(sub, i, caps, k),
            Node::Concat(v) => self.seq(v, i, caps, k),
            Node::Alt(v) => v.iter().any(|x| self.m(x, i, caps, &mut *k)),
            &Node::Repeat { ref node, min, max, greedy } => self.rep(node, min, max, greedy, 0, i, caps, k),
        }
    }

    fn seq(&self, v: &[Node], i: usize, caps: &mut Vec<usize>, k: K) -> bool {
        match v.split_first() {
            None => k(i, caps),
            Some((x, rest)) => self.m(x, i, caps, &mut |j, caps: &mut Vec<usize>| self.seq(rest, j, caps, &mut *k)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rep(&self, node: &Node, min: u32, max: Option<u32>, greedy: bool, count: u32, i: usize, caps: &mut Vec<usize>, k: K) -> bool {
        if count < min {
            return self.m(node, i, caps, &mut |j, caps: &mut Vec<usize>| self.rep(node, min, max, greedy, count + 1, j, caps, &mut *k));
        }
        let can_more = max.map_or(true, |m| count < m);
        if greedy {
            (can_more && self.more(node, min, max, greedy, count, i, caps, &mut *k)) || k(i, caps)
        } else {
            k(i, caps) || (can_more && self.more(node, min, max, greedy, count, i, caps, &mut *k))
        }
    }

    /// One more copy for `rep`. Past `min`, a copy in an unbounded loop must
    /// consume something.
    #[allow(clippy::too_many_arguments)]
    fn more(&self, node: &Node, min: u32, max: Option<u32>, greedy: bool, count: u32, i: usize, caps: &mut Vec<usize>, k: K) -> bool {
        self.m(node, i, caps, &mut |j, caps: &mut Vec<usize>| {
            (max.is_some() || j != i) && self.rep(node, min, max, greedy, count + 1, j, caps, &mut *k)
        })
    }

    /// The first match starting at or after `from`, with every capture slot.
    fn search(&self, node: &Node, slots: usize, from: usize) -> Option<Vec<usize>> {
        let mut s = from;
        loop {
            let mut caps = vec![NONE; slots];
            caps[0] = s;
            let mut found = None;
            if self.m(node, s, &mut caps, &mut |j, caps: &mut Vec<usize>| { caps[1] = j; found = Some(caps.clone()); true }) { return found; }
            if s >= self.t.len() { return None; }
            s += decode(self.t, s).1;
        }
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        let x = &mut self.0;
        *x ^= *x >> 12;
        *x ^= *x << 25;
        *x ^= *x >> 27;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, v: &[T]) -> T { v[self.below(v.len())] }
}

fn fuzz_setup(test: &str) -> (usize, Rng) {
    let iters: usize = std::env::var("N7E_FUZZ_ITERS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000);
    let seed = match std::env::var("N7E_FUZZ_SEED").unwrap_or_default().trim() {
        "" => 0x7265_6765_785F_667A,
        v if v.eq_ignore_ascii_case("random") => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64,
        v => match v.strip_prefix("0x") { Some(h) => u64::from_str_radix(h, 16), None => v.parse() }.expect("N7E_FUZZ_SEED"),
    };
    println!("{test}: N7E_FUZZ_SEED={seed:#x} iterations={iters}");
    let seed = test.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01B3));
    (iters, Rng(seed.max(1)))
}

const TEXT_CHARS: &[char] = &['a', 'b', 'A', ' ', '\n', '\r', '_', '1', '.'];

fn text(r: &mut Rng, line_breaks: bool) -> Vec<u16> {
    let n = r.below(11);
    (0..n).map(|_| loop {
        let c = r.pick(TEXT_CHARS);
        if line_breaks || (c != '\n' && c != '\r') { break c as u16; }
    }).collect()
}

/// A random tree, in the shape the parser gives (so that parsing its
/// rendering gives it back). Groups are numbered later, by `number`.
fn tree(r: &mut Rng, depth: u32) -> Node {
    let lit = |r: &mut Rng| r.pick(&['a', 'b', 'A', '1', ' ', '_', '.', '\n']) as u32;
    match r.below(if depth == 0 { 4 } else { 9 }) {
        0 => Node::Char(lit(r)),
        1 => Node::Any,
        2 => {
            let items = (0..1 + r.below(3)).map(|_| match r.below(4) {
                0 => Item::Named(r.pick(&[Named::Digit, Named::Word, Named::Space]), r.below(2) == 0),
                1 => Item::Range(b'a' as u32, b'b' as u32),
                2 => Item::Range(b'A' as u32, b'Z' as u32),
                _ => { let c = r.pick(&['a', '1', '_', ' ', '\n']) as u32; Item::Range(c, c) }
            }).collect();
            Node::Class(Class { negated: r.below(3) == 0, items })
        }
        3 => Node::Look(r.pick(&[Look::LineStart, Look::LineEnd, Look::WordBoundary, Look::NotWordBoundary])),
        4 => Node::Group(if r.below(3) == 0 { None } else { Some(0) }, Box::new(tree(r, depth - 1))),
        5 => {
            let v: Vec<Node> = (0..2 + r.below(2)).map(|_| tree(r, depth - 1)).flat_map(|n| match n {
                Node::Concat(v) => v,
                Node::Empty => vec![],
                Node::Alt(_) => vec![Node::Group(None, Box::new(n))],
                n => vec![n],
            }).collect();
            match v.len() { 0 => Node::Empty, 1 => v.into_iter().next().unwrap(), _ => Node::Concat(v) }
        }
        6 => Node::Alt((0..2 + r.below(2)).flat_map(|_| match tree(r, depth - 1) {
            Node::Alt(v) => v,
            n => vec![n],
        }).collect()),
        _ => {
            let node = match tree(r, depth - 1) {
                n @ (Node::Concat(_) | Node::Alt(_) | Node::Repeat { .. } | Node::Empty) => Node::Group(None, Box::new(n)),
                n => n,
            };
            let min = r.below(3) as u32;
            // An unbounded loop over something that can match empty is where
            // the VM may choose otherwise than a backtracker (see the
            // engine's module doc): `loops_that_can_match_empty` covers it.
            let max = if r.below(2) == 0 && !nullable(&node) { None } else { Some(min + r.below(3) as u32) };
            Node::Repeat { node: Box::new(node), min, max, greedy: r.below(2) == 0 }
        }
    }
}

/// Can `n` match the empty string?
fn nullable(n: &Node) -> bool {
    match n {
        Node::Empty | Node::Look(_) => true,
        Node::Char(_) | Node::Any | Node::Class(_) => false,
        Node::Group(_, sub) => nullable(sub),
        Node::Concat(v) => v.iter().all(nullable),
        Node::Alt(v) => v.iter().any(nullable),
        Node::Repeat { node, min, .. } => *min == 0 || nullable(node),
    }
}

/// Number the capturing groups in the order their `(` comes, as the parser does.
fn number(n: &mut Node, next: &mut usize) {
    match n {
        Node::Group(g, sub) => {
            if let Some(g) = g { *next += 1; *g = *next; }
            number(sub, next);
        }
        Node::Concat(v) | Node::Alt(v) => for x in v { number(x, next) },
        Node::Repeat { node, .. } => number(node, next),
        _ => {}
    }
}

fn render(n: &Node, out: &mut String) {
    let ch = |c: u32, out: &mut String| match char::from_u32(c).unwrap() {
        '\n' => out.push_str("\\n"),
        c if "\\.^$|?*+()[]{}-".contains(c) => { out.push('\\'); out.push(c); }
        c => out.push(c),
    };
    match n {
        Node::Empty => {}
        &Node::Char(c) => ch(c, out),
        Node::Any => out.push('.'),
        Node::Class(cl) => {
            out.push('[');
            if cl.negated { out.push('^'); }
            for it in &cl.items {
                match *it {
                    Item::Range(lo, hi) => { ch(lo, out); if hi != lo { out.push('-'); ch(hi, out); } }
                    Item::Named(n, not) => {
                        let c = match n { Named::Digit => 'd', Named::Word => 'w', Named::Space => 's' };
                        out.push('\\');
                        out.push(if not { c.to_ascii_uppercase() } else { c });
                    }
                }
            }
            out.push(']');
        }
        Node::Look(l) => out.push_str(match l { Look::LineStart => "^", Look::LineEnd => "$", Look::WordBoundary => "\\b", Look::NotWordBoundary => "\\B" }),
        Node::Group(g, sub) => {
            out.push_str(if g.is_some() { "(" } else { "(?:" });
            render(sub, out);
            out.push(')');
        }
        Node::Concat(v) => for x in v { render(x, out) },
        Node::Alt(v) => for (i, x) in v.iter().enumerate() {
            if i > 0 { out.push('|'); }
            render(x, out);
        },
        &Node::Repeat { ref node, min, max, greedy } => {
            render(node, out);
            out.push_str(&match (min, max) {
                (0, None) => "*".into(),
                (1, None) => "+".into(),
                (0, Some(1)) => "?".into(),
                (m, None) => format!("{{{m},}}"),
                (m, Some(x)) if x == m => format!("{{{m}}}"),
                (m, Some(x)) => format!("{{{m},{x}}}"),
            });
            if !greedy { out.push('?'); }
        }
    }
}

/// Random trees, rendered and parsed back, match as `Ref` says on random
/// text: the same match, with the same groups, from every position, with
/// Match case on and off. Searching back, on text of one line, gives the last
/// match `Ref` finds going forward from the start.
#[test]
fn fuzz_against_a_backtracking_matcher() {
    let (iters, mut r) = fuzz_setup("fuzz_against_a_backtracking_matcher");
    for case in 0..iters {
        let mut node = tree(&mut r, 3);
        let mut groups = 0;
        number(&mut node, &mut groups);
        let mut p = String::new();
        render(&node, &mut p);
        let parsed = parse(&w(&p)).unwrap_or_else(|e| panic!("case {case}: {p:?} doesn't parse: {e:?}"));
        assert_eq!(parsed.node, node, "case {case}: {p:?} parses differently");
        assert_eq!(parsed.groups, groups);
        let line_breaks = r.below(2) == 0;
        let t = text(&mut r, line_breaks);
        let icase = r.below(2) == 0;
        let mut re = Regex::new(&w(&p), icase).unwrap();
        let slots = re.slots();
        let rf = Ref { t: &t, icase };
        let show = || format!("case {case}: pattern {p:?}, text {:?}, icase {icase}", String::from_utf16_lossy(&t));
        for from in 0..=t.len() {
            assert_eq!(re.find(&t, from, false, slots), rf.search(&node, slots, from), "{}, from {from}", show());
        }
        // A part of the text: what is found in it holds for all of it.
        for end in (0..=t.len()).filter(|&i| i == t.len() || t[i] & 0xFC00 != 0xDC00) {
            for (from, not_empty) in [(0, false), (end / 2, true), (end, true)] {
                let whole = re.find(&t, from, not_empty, slots);
                match re.find_part(&t[..end], from, not_empty, slots) {
                    Ok(m) => assert_eq!(Some(m), whole, "{}, {from}..{end}", show()),
                    Err(i) => assert!(i >= from && i <= end && whole.is_none_or(|m| m[0] >= i), "{}, {from}..{end}: {i}", show()),
                }
            }
        }
        if t.iter().all(|&c| c != 10 && c != 13) {
            // Ref's matches in order from the start, as Replace All takes them.
            let mut ms: Vec<Vec<usize>> = Vec::new();
            let mut i = 0;
            while let Some(m) = rf.search(&node, slots, i) {
                let m = if !ms.is_empty() && m[0] == i && m[1] == i {
                    if i == t.len() { break; }
                    match rf.search(&node, slots, i + 1) { Some(m) => m, None => break }
                } else { m };
                i = m[1];
                ms.push(m);
            }
            for from in 0..=t.len() + 1 {
                let want = ms.iter().rev().find(|m| m[0] < from).cloned();
                assert_eq!(re.find_back(&t, from, slots), want, "{}, back from {from}", show());
            }
        }
    }
}

/// Random strings of regex syntax: parsing either fails or gives a program
/// that searches any text without panicking (which in the editor would end
/// the process).
#[test]
fn fuzz_any_pattern_is_safe() {
    let (iters, mut r) = fuzz_setup("fuzz_any_pattern_is_safe");
    const BITS: &[&str] = &[
        "a", "b", "A", ".", "*", "+", "?", "|", "(", ")", "(?:", "(?", "[", "]", "[^", "-", "{", "}", "{2}", "{1,3}", "{2,}",
        ",", "^", "$", "\\", "\\d", "\\w", "\\s", "\\D", "\\W", "\\S", "\\b", "\\B", "\\n", "\\r", "\\t", "\\.", "\\1", "😀", "0",
    ];
    for case in 0..iters {
        let p: String = (0..r.below(12)).map(|_| r.pick(BITS)).collect();
        let t = text(&mut r, true);
        for icase in [false, true] {
            let Ok(mut re) = Regex::new(&w(&p), icase) else { continue };
            let slots = re.slots();
            for from in 0..=t.len() {
                for m in [re.find(&t, from, from > 0, slots), re.find_back(&t, from + 1, slots)].into_iter().flatten() {
                    assert!(m[0] <= m[1] && m[1] <= t.len(), "case {case}: {p:?} gave {m:?}");
                    let mut out = Vec::new();
                    expand(&w("$0$1$2$$"), &t, &m, &mut out);
                }
            }
        }
    }
}
