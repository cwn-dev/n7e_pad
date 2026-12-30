//! The regular expression engine of `regex.dll`: pure, with no Win32 calls,
//! unit-tested and fuzzed against a plain backtracking matcher in `tests.rs`.
//!
//! A pattern goes through three stages, each a function over plain data:
//!
//! 1. **Parse** (`parse`): the pattern becomes a `Node` tree, or an `Error`
//!    worded for the user.
//! 2. **Compile** (`compile`): the tree becomes a `Prog`, the instructions
//!    (`Inst`) of a Thompson NFA.
//! 3. **Match** (`Vm`): a Pike VM runs the program over the text, every
//!    thread one character at a time, in step. Threads are kept in priority
//!    order, so the match is the one a backtracking engine (Perl, .NET,
//!    JavaScript) finds first: the leftmost, then greedy or lazy as written,
//!    then the first alternative that works. One exception, shared with RE2
//!    and Rust's regex: in a `*`, `+` or `{m,}` whose body can match empty,
//!    the VM may pick another match from the same start than Perl would
//!    (`loops_that_can_match_empty` in `tests.rs`). Two threads at one instruction
//!    and position have the same future, so only the first is kept: a search
//!    takes at most (text length × program length) steps whatever the pattern
//!    (`(a*)*b` included), and following the empty moves uses a stack of its
//!    own, so nothing recurses as deep as the text is long.
//!
//! Text is UTF-16, as the edit control keeps it, and positions are UTF-16
//! indices. Matching goes by code point (a surrogate pair is one character);
//! an unpaired surrogate is a character of its own. Line breaks are CRLF, LF
//! or CR, as in the edit control.
//!
//! # Adding syntax
//!
//! Each feature is a `Node` the parser makes, a case in `Compiler::emit`
//! (with an `Inst` of its own if no existing one does) and a case in the VM
//! (`add` for an instruction that consumes nothing, `Prog::consumes` for one
//! that consumes a character). The tests' reference matcher (`tests.rs`,
//! `Ref::m`) gets the same case, and the fuzz's pattern generator the node.
//!
//! - **Named groups** `(?<name>…)`: the parser only. Make a `Node::Group`
//!   with the next number, keep a name → number table in `Parsed`, and have
//!   `expand` take `${name}`.
//! - **Lookahead** `(?=…)` `(?!…)`: a `Node::Ahead { negate, node }`.
//!   Compile the sub-tree as a `Prog` of its own, kept in the outer one, and
//!   have an `Inst::Ahead(k)` in `add` run it anchored at the position (a
//!   second `Vm`, `search` with `last_start == from`), going on only if it
//!   matched (or, negated, didn't). Each such step costs a search, so the
//!   worst case is no longer linear, but stays polynomial.
//! - **Lookbehind** `(?<=…)` `(?<!…)`: the same, for sub-patterns of one
//!   fixed length `n` (the usual limit), run anchored at `pos - n` and
//!   required to end at `pos`.
//! - **Backreferences** `\1`: a Pike VM can't run them, since it keeps one
//!   thread per instruction whatever its groups hold. Add a backtracking
//!   matcher over the same `Prog` with an `Inst::Backref(n)`, used only for
//!   programs holding one, with a step budget that ends the search with an
//!   error rather than hang.
//!
//! Escapes and `(?` groups that mean nothing yet are errors, not literals,
//! so giving them a meaning later changes no pattern that works today.

const CR: u32 = 13;
const LF: u32 = 10;

/// `{m,n}` counts above this are refused.
pub const MAX_REPEAT: u32 = 1000;
/// Programs longer than this are refused: a search's time and memory grow
/// with it (`(a{1000}){1000}` would be a million instructions).
pub const MAX_INSTS: usize = 10_000;
/// Groups nested deeper than this are refused, so parsing and compiling,
/// which recurse over the tree, stay shallow.
const MAX_DEPTH: usize = 200;
/// Groups after this one aren't captured: `$0`–`$9` can't name them.
pub const MAX_GROUP: usize = 9;

/// What is wrong with a pattern, for the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

fn err<T>(s: impl Into<String>) -> Result<T, Error> { Err(Error(s.into())) }

/// A capture slot no thread has set: its group took no part in the match.
pub const NONE: usize = usize::MAX;

// ---------------------------------------------------------------- the tree

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// Matches the empty string.
    Empty,
    Char(u32),
    /// `.`: any character but CR and LF.
    Any,
    Class(Class),
    /// An assertion about the position, which consumes nothing.
    Look(Look),
    /// A group: `Some(n)` captures as group `n`, counting `(` from 1.
    Group(Option<usize>, Box<Node>),
    Concat(Vec<Node>),
    /// Alternatives, tried in order.
    Alt(Vec<Node>),
    /// `min` to `max` (`None`: any number of) copies of `node`; `greedy`
    /// tries more copies before fewer.
    Repeat { node: Box<Node>, min: u32, max: Option<u32>, greedy: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    /// `^`: at the start of the text or of a line.
    LineStart,
    /// `$`: at the end of the text or of a line (before its line break).
    LineEnd,
    /// `\b`: between a word character and something else.
    WordBoundary,
    /// `\B`: not at `\b`.
    NotWordBoundary,
}

/// `[…]`, or `\d` and the like on their own.
#[derive(Clone, Debug, PartialEq)]
pub struct Class {
    pub negated: bool,
    pub items: Vec<Item>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    /// The characters `lo..=hi`.
    Range(u32, u32),
    /// `\d`, `\w` or `\s`; `true` for the opposite (`\D`, `\W`, `\S`).
    Named(Named, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Named {
    /// `\d`: the ASCII digits.
    Digit,
    /// `\w`: letters and digits in any script, and `_`.
    Word,
    /// `\s`: white space, line breaks included.
    Space,
}

impl Named {
    fn has(self, c: u32) -> bool {
        match self {
            Named::Digit => (b'0' as u32..=b'9' as u32).contains(&c),
            Named::Word => is_word(c),
            Named::Space => if c < 0x10000 { has_bit(&tables().space, c) } else { false },
        }
    }
}

pub fn is_word(c: u32) -> bool {
    if c < 128 { return (c as u8).is_ascii_alphanumeric() || c == b'_' as u32; }
    if c < 0x10000 { has_bit(&tables().word, c) } else { char::from_u32(c).is_some_and(char::is_alphanumeric) }
}

fn has_bit(bits: &[u64], c: u32) -> bool { bits[c as usize / 64] & 1 << (c % 64) != 0 }

/// For every character up to U+FFFF, what Unicode's tables say, looked up
/// once (a few milliseconds, at the first search) rather than for each
/// character of the text and each unit `first_units` tries.
struct Tables {
    fold: Box<[u32]>,
    upper: Box<[u32]>,
    word: Box<[u64]>,
    space: Box<[u64]>,
}

fn tables() -> &'static Tables {
    static T: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = Tables { fold: vec![0; 0x10000].into(), upper: vec![0; 0x10000].into(), word: vec![0; 1024].into(), space: vec![0; 1024].into() };
        for c in 0..0x10000u32 {
            let ch = char::from_u32(c);
            t.fold[c as usize] = ch.map_or(c, |ch| one(ch.to_lowercase(), c));
            t.upper[c as usize] = ch.map_or(c, |ch| one(ch.to_uppercase(), c));
            if ch.is_some_and(char::is_alphanumeric) || c == b'_' as u32 { t.word[c as usize / 64] |= 1 << (c % 64); }
            if ch.is_some_and(char::is_whitespace) { t.space[c as usize / 64] |= 1 << (c % 64); }
        }
        t
    })
}

/// The one character a case mapping gives, or `c` if it gives several
/// (`İ` keeps its case, `ß` its upper case).
fn one(mut i: impl Iterator<Item = char>, c: u32) -> u32 {
    match (i.next(), i.next()) { (Some(x), None) => x as u32, _ => c }
}

impl Class {
    /// Does `c` belong? With `icase`, so does a character whose lower or
    /// upper case does.
    pub fn matches(&self, c: u32, icase: bool) -> bool {
        let has = |x: u32| self.items.iter().any(|it| match *it {
            Item::Range(lo, hi) => lo <= x && x <= hi,
            Item::Named(n, not) => n.has(x) != not,
        });
        let mut r = has(c);
        if !r && icase {
            let (l, u) = (fold(c), upper(c));
            r = (l != c && has(l)) || (u != c && has(u));
        }
        r != self.negated
    }
}

/// Lower case, where that is one character.
pub fn fold(c: u32) -> u32 {
    if c < 128 { return (c as u8).to_ascii_lowercase() as u32; }
    if c < 0x10000 { return tables().fold[c as usize]; }
    char::from_u32(c).map_or(c, |ch| one(ch.to_lowercase(), c))
}

/// Upper case, where that is one character.
fn upper(c: u32) -> u32 {
    if c < 128 { return (c as u8).to_ascii_uppercase() as u32; }
    if c < 0x10000 { return tables().upper[c as usize]; }
    char::from_u32(c).map_or(c, |ch| one(ch.to_uppercase(), c))
}

// ---------------------------------------------------------------- parsing

/// A parsed pattern.
pub struct Parsed {
    pub node: Node,
    /// How many capturing groups it has.
    pub groups: usize,
}

/// The pattern's characters, a surrogate pair as one.
fn chars(s: &[u16]) -> Vec<u32> {
    let mut v = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let (c, w) = decode(s, i);
        v.push(c);
        i += w;
    }
    v
}

fn show(c: u32) -> char { char::from_u32(c).unwrap_or('\u{FFFD}') }

pub fn parse(pattern: &[u16]) -> Result<Parsed, Error> {
    let c = chars(pattern);
    let mut p = Parser { c: &c, i: 0, groups: 0, depth: 0 };
    let node = p.alt()?;
    // `alt` stops only at the end or at a `)` it has no `(` for.
    if p.i < c.len() { return err("a ) has no ("); }
    Ok(Parsed { node, groups: p.groups })
}

struct Parser<'a> {
    c: &'a [u32],
    i: usize,
    groups: usize,
    depth: usize,
}

/// What a `\` stands for.
enum Escape {
    Char(u32),
    Named(Named, bool),
    Look(Look),
}

impl Parser<'_> {
    fn peek(&self) -> Option<u32> { self.c.get(self.i).copied() }

    fn at(&self, ch: char) -> bool { self.peek() == Some(ch as u32) }

    fn eat(&mut self, ch: char) -> bool {
        let yes = self.at(ch);
        if yes { self.i += 1; }
        yes
    }

    /// `a|b|…`
    fn alt(&mut self) -> Result<Node, Error> {
        let mut v = vec![self.concat()?];
        while self.eat('|') { v.push(self.concat()?); }
        Ok(if v.len() == 1 { v.pop().unwrap() } else { Node::Alt(v) })
    }

    /// Atoms, each with its quantifier, up to `|`, `)` or the end.
    fn concat(&mut self) -> Result<Node, Error> {
        let mut v = Vec::new();
        while self.peek().is_some() && !self.at('|') && !self.at(')') {
            let atom = self.atom()?;
            v.push(self.repeat(atom)?);
        }
        Ok(match v.len() { 0 => Node::Empty, 1 => v.pop().unwrap(), _ => Node::Concat(v) })
    }

    fn repeat(&mut self, atom: Node) -> Result<Node, Error> {
        let Some((min, max)) = self.quantifier()? else { return Ok(atom) };
        let greedy = !self.eat('?');
        let at = self.i;
        if self.quantifier()?.is_some() { return err(format!("{} has nothing to repeat", show(self.c[at]))); }
        Ok(Node::Repeat { node: Box::new(atom), min, max, greedy })
    }

    /// `*`, `+`, `?`, `{m}`, `{m,}` or `{m,n}`, consumed. None, consuming
    /// nothing, if there is none here: a `{` that starts none is a literal.
    fn quantifier(&mut self) -> Result<Option<(u32, Option<u32>)>, Error> {
        let q = match self.peek().map(show) {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => return self.counts(),
            _ => return Ok(None),
        };
        self.i += 1;
        Ok(Some(q))
    }

    fn counts(&mut self) -> Result<Option<(u32, Option<u32>)>, Error> {
        let start = self.i;
        self.i += 1;
        let Some(min) = self.number() else { self.i = start; return Ok(None) };
        // None: not a quantifier. Some(None): no upper limit.
        let max = if self.eat(',') { if self.at('}') { Some(None) } else { self.number().map(Some) } } else { Some(Some(min)) };
        let Some(max) = max.filter(|_| self.eat('}')) else { self.i = start; return Ok(None) };
        if min > MAX_REPEAT as u64 || max.is_some_and(|m| m > MAX_REPEAT as u64) {
            return err(format!("repeat counts above {MAX_REPEAT} aren't supported"));
        }
        if max.is_some_and(|m| m < min) { return err(format!("{{{min},{}}} counts backwards", max.unwrap())); }
        Ok(Some((min as u32, max.map(|m| m as u32))))
    }

    /// Decimal digits, as a number (saturating); None if there are none.
    fn number(&mut self) -> Option<u64> {
        let start = self.i;
        let mut n: u64 = 0;
        while let Some(d) = self.peek().filter(|&c| (b'0' as u32..=b'9' as u32).contains(&c)) {
            n = n.saturating_mul(10).saturating_add((d - b'0' as u32) as u64);
            self.i += 1;
        }
        (self.i > start).then_some(n)
    }

    fn atom(&mut self) -> Result<Node, Error> {
        let c = self.c[self.i];
        self.i += 1;
        Ok(match show(c) {
            '(' => self.group()?,
            '[' => Node::Class(self.class()?),
            '.' => Node::Any,
            '^' => Node::Look(Look::LineStart),
            '$' => Node::Look(Look::LineEnd),
            '\\' => match self.escape(false)? {
                Escape::Char(x) => Node::Char(x),
                Escape::Named(n, not) => Node::Class(Class { negated: false, items: vec![Item::Named(n, not)] }),
                Escape::Look(l) => Node::Look(l),
            },
            '*' | '+' | '?' => return err(format!("{} has nothing to repeat", show(c))),
            '{' => {
                self.i -= 1;
                if self.quantifier()?.is_some() { return err("{ has nothing to repeat"); }
                self.i += 1;
                Node::Char(c)
            }
            _ => Node::Char(c),
        })
    }

    /// After `(`: a group up to its `)`.
    fn group(&mut self) -> Result<Node, Error> {
        let index = if self.eat('?') {
            if !self.eat(':') {
                return err(match self.peek() { Some(c) => format!("(?{} isn't supported", show(c)), None => "a ( has no )".into() });
            }
            None
        } else {
            self.groups += 1;
            Some(self.groups)
        };
        self.depth += 1;
        if self.depth > MAX_DEPTH { return err("groups are nested too deeply"); }
        let node = self.alt()?;
        if !self.eat(')') { return err("a ( has no )"); }
        self.depth -= 1;
        Ok(Node::Group(index, Box::new(node)))
    }

    /// After `[`: the class up to its `]`. A `]` first, or a `-` first or
    /// last, is a literal.
    fn class(&mut self) -> Result<Class, Error> {
        let negated = self.eat('^');
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else { return err("a [ has no ]") };
            self.i += 1;
            if c == b']' as u32 && !first { break; }
            first = false;
            let lo = match self.member(c)? { Ok(x) => x, Err(item) => { items.push(item); continue } };
            if self.at('-') && self.c.get(self.i + 1).is_some_and(|&d| d != b']' as u32) {
                let d = self.c[self.i + 1];
                self.i += 2;
                let Ok(hi) = self.member(d)? else { return err("a range can't end with \\d, \\w or \\s") };
                if hi < lo { return err(format!("{}-{} is backwards", show(lo), show(hi))); }
                items.push(Item::Range(lo, hi));
            } else {
                items.push(Item::Range(lo, lo));
            }
        }
        Ok(Class { negated, items })
    }

    /// A class member `c` (its escape read if it is `\`): a character, or
    /// `Err` with `\d` and the like.
    fn member(&mut self, c: u32) -> Result<Result<u32, Item>, Error> {
        if c != b'\\' as u32 { return Ok(Ok(c)); }
        Ok(match self.escape(true)? {
            Escape::Char(x) => Ok(x),
            Escape::Named(n, not) => Err(Item::Named(n, not)),
            Escape::Look(_) => unreachable!("escape(true) gives no assertion"),
        })
    }

    /// After `\`.
    fn escape(&mut self, in_class: bool) -> Result<Escape, Error> {
        let Some(c) = self.peek() else { return err("the pattern ends in \\") };
        self.i += 1;
        Ok(match show(c) {
            'd' => Escape::Named(Named::Digit, false),
            'D' => Escape::Named(Named::Digit, true),
            'w' => Escape::Named(Named::Word, false),
            'W' => Escape::Named(Named::Word, true),
            's' => Escape::Named(Named::Space, false),
            'S' => Escape::Named(Named::Space, true),
            'b' if !in_class => Escape::Look(Look::WordBoundary),
            'B' if !in_class => Escape::Look(Look::NotWordBoundary),
            't' => Escape::Char(9),
            'n' => Escape::Char(LF),
            'r' => Escape::Char(CR),
            'f' => Escape::Char(12),
            'v' => Escape::Char(11),
            x if x.is_ascii_digit() => return err(format!("backreferences (\\{x}) aren't supported")),
            x if x.is_ascii_alphabetic() => return err(format!("\\{x} isn't supported")),
            _ => Escape::Char(c),
        })
    }
}

// ---------------------------------------------------------------- compiling

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Inst {
    /// Consume this character (lower case, with `Prog::icase`).
    Char(u32),
    /// Consume any character but CR and LF.
    Any,
    /// Consume a character of `Prog::classes[k]`.
    Class(usize),
    /// Go on only if the assertion holds here.
    Look(Look),
    /// Record the position in capture slot `k` (group `k / 2`'s start or end).
    Save(usize),
    /// Go on at both, the first before the second.
    Split(usize, usize),
    Jmp(usize),
    Match,
}

pub struct Prog {
    pub insts: Vec<Inst>,
    classes: Vec<Class>,
    icase: bool,
    /// Capture slots: two per group (group 0 is the whole match), up to `MAX_GROUP`.
    pub slots: usize,
    /// A bit for each UTF-16 unit that can start a match, if the pattern
    /// can't match empty and testing is worth it: the search skips other
    /// positions without starting a thread there.
    first: Option<Box<[u64]>>,
}

pub fn compile(p: &Parsed, icase: bool) -> Result<Prog, Error> {
    let mut c = Compiler { insts: Vec::new(), classes: Vec::new(), icase };
    c.push(Inst::Save(0))?;
    c.emit(&p.node)?;
    c.push(Inst::Save(1))?;
    c.push(Inst::Match)?;
    let mut prog = Prog { insts: c.insts, classes: c.classes, icase, slots: 2 * (p.groups.min(MAX_GROUP) + 1), first: None };
    prog.first = first_units(&prog);
    Ok(prog)
}

struct Compiler {
    insts: Vec<Inst>,
    classes: Vec<Class>,
    icase: bool,
}

impl Compiler {
    fn push(&mut self, i: Inst) -> Result<usize, Error> {
        if self.insts.len() >= MAX_INSTS { return err("the pattern is too large"); }
        self.insts.push(i);
        Ok(self.insts.len() - 1)
    }

    /// A `Split` to patch: first into what follows, second to `end`, swapped
    /// if not `greedy`.
    fn split(&mut self, at: usize, end: usize, greedy: bool) {
        self.insts[at] = if greedy { Inst::Split(at + 1, end) } else { Inst::Split(end, at + 1) };
    }

    fn emit(&mut self, n: &Node) -> Result<(), Error> {
        match n {
            Node::Empty => {}
            &Node::Char(c) => { self.push(Inst::Char(if self.icase { fold(c) } else { c }))?; }
            Node::Any => { self.push(Inst::Any)?; }
            Node::Class(cl) => {
                self.classes.push(cl.clone());
                self.push(Inst::Class(self.classes.len() - 1))?;
            }
            &Node::Look(l) => { self.push(Inst::Look(l))?; }
            Node::Group(Some(g), sub) if *g <= MAX_GROUP => {
                self.push(Inst::Save(2 * g))?;
                self.emit(sub)?;
                self.push(Inst::Save(2 * g + 1))?;
            }
            Node::Group(_, sub) => self.emit(sub)?,
            Node::Concat(v) => for x in v { self.emit(x)?; },
            Node::Alt(v) => {
                // Split(a, next) a Jmp(end) next: Split(b, next2) b Jmp(end) … z end:
                let mut jumps = Vec::new();
                for (k, x) in v.iter().enumerate() {
                    if k + 1 == v.len() { self.emit(x)?; break; }
                    let s = self.push(Inst::Split(0, 0))?;
                    self.emit(x)?;
                    jumps.push(self.push(Inst::Jmp(0))?);
                    self.insts[s] = Inst::Split(s + 1, self.insts.len());
                }
                let end = self.insts.len();
                for j in jumps { self.insts[j] = Inst::Jmp(end); }
            }
            &Node::Repeat { ref node, min, max, greedy } => {
                for _ in 0..min {
                    let before = self.insts.len();
                    self.emit(node)?;
                    // A body that compiles to nothing does every time: copying it
                    // again costs time only (`(?:(?:){1000}){1000}`…), and MAX_INSTS
                    // can't see it.
                    if self.insts.len() == before { break; }
                }
                match max {
                    // L: Split(body, end) body Jmp(L) end:
                    None => {
                        let l = self.push(Inst::Split(0, 0))?;
                        self.emit(node)?;
                        self.push(Inst::Jmp(l))?;
                        self.split(l, self.insts.len(), greedy);
                    }
                    // Split(body, end) body Split(body, end) body … end:
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in min..max {
                            splits.push(self.push(Inst::Split(0, 0))?);
                            self.emit(node)?;
                        }
                        let end = self.insts.len();
                        for s in splits { self.split(s, end, greedy); }
                    }
                }
            }
        }
        Ok(())
    }
}

impl Prog {
    /// Does the instruction at `pc` consume `c`?
    fn consumes(&self, pc: usize, c: u32) -> bool {
        match self.insts[pc] {
            Inst::Char(x) => x == if self.icase { fold(c) } else { c },
            Inst::Any => c != CR && c != LF,
            Inst::Class(k) => self.classes[k].matches(c, self.icase),
            _ => false,
        }
    }
}

/// `Prog::first`: the instructions a match can start with, tested against
/// every UTF-16 unit once. None if the pattern can match empty (every
/// position may start a match), or would let nearly every unit through.
fn first_units(prog: &Prog) -> Option<Box<[u64]>> {
    let mut seen = vec![false; prog.insts.len()];
    let mut todo = vec![0];
    let mut starts = Vec::new();
    while let Some(pc) = todo.pop() {
        if core::mem::replace(&mut seen[pc], true) { continue; }
        match prog.insts[pc] {
            Inst::Jmp(x) => todo.push(x),
            Inst::Split(x, y) => { todo.push(x); todo.push(y); }
            // An assertion may hold: go past it.
            Inst::Save(_) | Inst::Look(_) => todo.push(pc + 1),
            Inst::Match | Inst::Any => return None,
            Inst::Class(k) if prog.classes[k].negated => return None,
            // Each is tried on all 65,536 units, so copies (`(?:[a-z]?){1000}b`) count once.
            _ if starts.iter().any(|&q| same_test(prog, q, pc)) => {}
            // That many tests let most units through anyway.
            _ if starts.len() == 64 => return None,
            _ => starts.push(pc),
        }
    }
    let mut bits = vec![0u64; 0x10000 / 64].into_boxed_slice();
    for u in 0..0x10000u32 {
        // A high surrogate starts a pair: any character past U+FFFF may follow.
        if (0xD800..0xDC00).contains(&u) || starts.iter().any(|&pc| prog.consumes(pc, u)) {
            bits[u as usize / 64] |= 1 << (u % 64);
        }
    }
    Some(bits)
}

/// Do the instructions at `a` and `b` consume the same characters?
fn same_test(prog: &Prog, a: usize, b: usize) -> bool {
    match (prog.insts[a], prog.insts[b]) {
        (Inst::Class(x), Inst::Class(y)) => prog.classes[x] == prog.classes[y],
        (x, y) => x == y,
    }
}

// ---------------------------------------------------------------- matching

/// The character at `i` and its length in UTF-16 units (an unpaired
/// surrogate is a character of its own).
pub fn decode(t: &[u16], i: usize) -> (u32, usize) {
    let c = t[i] as u32;
    if (0xD800..0xDC00).contains(&c) {
        if let Some(&d) = t.get(i + 1) {
            if (0xDC00..0xE000).contains(&(d as u32)) { return (0x10000 + ((c - 0xD800) << 10) + (d as u32 - 0xDC00), 2); }
        }
    }
    (c, 1)
}

/// The character ending at `i > 0`.
fn decode_back(t: &[u16], i: usize) -> u32 {
    if i >= 2 && (0xDC00..0xE000).contains(&(t[i - 1] as u32)) && (0xD800..0xDC00).contains(&(t[i - 2] as u32)) {
        return decode(t, i - 2).0;
    }
    t[i - 1] as u32
}

/// Does the assertion hold at `pos`? Between the CR and LF of a CRLF is
/// neither a line's start nor its end.
pub fn holds(l: Look, t: &[u16], pos: usize) -> bool {
    let at = |i: usize| t.get(i).map(|&c| c as u32);
    match l {
        Look::LineStart => pos == 0 || at(pos - 1) == Some(LF) || (at(pos - 1) == Some(CR) && at(pos) != Some(LF)),
        Look::LineEnd => pos >= t.len() || at(pos) == Some(CR) || (at(pos) == Some(LF) && (pos == 0 || at(pos - 1) != Some(CR))),
        Look::WordBoundary | Look::NotWordBoundary => {
            let before = pos > 0 && is_word(decode_back(t, pos));
            let after = pos < t.len() && is_word(decode(t, pos).0);
            (before != after) == (l == Look::WordBoundary)
        }
    }
}

/// The threads at one position: a sparse set of instructions, in priority
/// order, each with its capture slots.
struct Threads {
    dense: Vec<usize>,
    sparse: Vec<usize>,
    slots: Vec<usize>,
    /// Slots kept per instruction (`Prog::slots`).
    width: usize,
}

impl Threads {
    fn new(n: usize, width: usize) -> Threads {
        Threads { dense: Vec::with_capacity(n), sparse: vec![0; n], slots: vec![NONE; n * width], width }
    }

    fn contains(&self, pc: usize) -> bool {
        let i = self.sparse[pc];
        i < self.dense.len() && self.dense[i] == pc
    }

    fn insert(&mut self, pc: usize) {
        self.sparse[pc] = self.dense.len();
        self.dense.push(pc);
    }
}

/// `add`'s work list: follow an instruction, or put a capture slot back once
/// the instructions after a `Save` have been followed.
enum Frame {
    Explore(usize),
    Restore(usize, usize),
}

/// A Pike VM for one program, its buffers kept from search to search.
pub struct Vm {
    cur: Threads,
    next: Threads,
    stack: Vec<Frame>,
    caps: Vec<usize>,
    /// The earliest start of a match that the last search saw the end of the
    /// text decide: with more text it might match, or match more. Else `NONE`.
    open: usize,
}

impl Vm {
    pub fn new(prog: &Prog) -> Vm {
        let n = prog.insts.len();
        Vm { cur: Threads::new(n, prog.slots), next: Threads::new(n, prog.slots), stack: Vec::new(), caps: vec![NONE; prog.slots], open: NONE }
    }

    /// The match a backtracking engine would find first among those starting
    /// in `from..=last_start`: its first `n` capture slots (start and end of
    /// group 0, then of group 1, …).
    pub fn search(&mut self, prog: &Prog, t: &[u16], from: usize, last_start: usize, n: usize) -> Option<Vec<usize>> {
        let n = n.clamp(2, prog.slots);
        let last_start = last_start.min(t.len());
        let mut pos = from.min(t.len());
        let mut found = None;
        self.cur.dense.clear();
        self.open = NONE;
        loop {
            // A new thread at each position, after (so below) those already running.
            if found.is_none() && pos <= last_start {
                if self.cur.dense.is_empty() {
                    if let Some(first) = &prog.first {
                        while pos < t.len() && pos <= last_start && first[t[pos] as usize / 64] & 1 << (t[pos] % 64) == 0 { pos += 1; }
                        // Such a pattern can't match empty, so not at the end either.
                        if pos >= t.len() || pos > last_start { break; }
                    }
                }
                self.caps[..n].fill(NONE);
                add(&mut self.cur, &mut self.stack, &mut self.caps[..n], prog, t, 0, pos, &mut self.open);
            }
            if self.cur.dense.is_empty() { break; }
            let (c, w) = if pos < t.len() { decode(t, pos) } else { (0, 0) };
            self.next.dense.clear();
            for k in 0..self.cur.dense.len() {
                let pc = self.cur.dense[k];
                let at = pc * self.cur.width;
                if prog.insts[pc] == Inst::Match {
                    found = Some(self.cur.slots[at..at + n].to_vec());
                    // The threads after this one have lower priority: drop them.
                    break;
                }
                if w > 0 && prog.consumes(pc, c) {
                    self.caps[..n].copy_from_slice(&self.cur.slots[at..at + n]);
                    add(&mut self.next, &mut self.stack, &mut self.caps[..n], prog, t, pc + 1, pos + w, &mut self.open);
                }
                if w == 0 && matches!(prog.insts[pc], Inst::Char(_) | Inst::Any | Inst::Class(_)) { self.open = self.open.min(self.cur.slots[at]); }
            }
            core::mem::swap(&mut self.cur, &mut self.next);
            if w == 0 { break; }
            pos += w;
        }
        found
    }
}

/// Add a thread at `pc` with capture slots `caps` to `list`, following every
/// instruction that consumes nothing, in priority order. Each instruction is
/// taken once per position: a later thread reaching it would have the same
/// future as the earlier, higher-priority one (and an empty loop ends).
/// `open` as `Vm::open`: an assertion at the end of the text depends on it.
#[allow(clippy::too_many_arguments)]
fn add(list: &mut Threads, stack: &mut Vec<Frame>, caps: &mut [usize], prog: &Prog, t: &[u16], pc: usize, pos: usize, open: &mut usize) {
    stack.push(Frame::Explore(pc));
    while let Some(f) = stack.pop() {
        let pc = match f {
            Frame::Restore(s, v) => { caps[s] = v; continue }
            Frame::Explore(pc) => pc,
        };
        if list.contains(pc) { continue; }
        list.insert(pc);
        match prog.insts[pc] {
            Inst::Jmp(x) => stack.push(Frame::Explore(x)),
            Inst::Split(x, y) => {
                stack.push(Frame::Explore(y));
                stack.push(Frame::Explore(x));
            }
            Inst::Save(s) => {
                if s < caps.len() {
                    stack.push(Frame::Restore(s, caps[s]));
                    caps[s] = pos;
                }
                stack.push(Frame::Explore(pc + 1));
            }
            Inst::Look(l) => {
                if pos == t.len() { *open = caps[0].min(*open); }
                if holds(l, t, pos) { stack.push(Frame::Explore(pc + 1)) }
            }
            _ => {
                let at = pc * list.width;
                list.slots[at..at + caps.len()].copy_from_slice(caps);
            }
        }
    }
}

// ---------------------------------------------------------------- searching

/// A compiled pattern, ready to search.
pub struct Regex {
    prog: Prog,
    vm: Vm,
}

/// Start of the line `p` is on (between a CR and its LF counts as the end of
/// the line before).
fn line_start(t: &[u16], mut p: usize) -> usize {
    while p > 0 && !holds(Look::LineStart, t, p) { p -= 1; }
    p
}

impl Regex {
    /// `icase`: Match case is off.
    pub fn new(pattern: &[u16], icase: bool) -> Result<Regex, Error> {
        let prog = compile(&parse(pattern)?, icase)?;
        let vm = Vm::new(&prog);
        Ok(Regex { prog, vm })
    }

    /// Capture slots there are: ask `find` for this many to expand `$1`….
    pub fn slots(&self) -> usize { self.prog.slots }

    /// The first match starting at or after `from`, as its first `n` capture
    /// slots. `not_empty`: `from` is where the last match ended, so an empty
    /// match there is passed over and the search goes on from the next
    /// character (as Rust's regex does), so Find Next and Replace All always
    /// move on.
    ///
    /// shortcut: a match is final only once every thread of higher priority has
    /// died, so in `[\s\S]*b|a` without a `b` each search reads to the end and
    /// Replace All of the `a`s is quadratic, as in a backtracking engine; look
    /// for a way round it only if that is ever seen in real use.
    pub fn find(&mut self, t: &[u16], from: usize, not_empty: bool, n: usize) -> Option<Vec<usize>> {
        let from = from.min(t.len());
        let m = self.vm.search(&self.prog, t, from, t.len(), n)?;
        if !(not_empty && m[0] == from && m[1] == from) { return Some(m); }
        if from == t.len() { return None; }
        let open = self.vm.open;
        let m = self.vm.search(&self.prog, t, from + decode(t, from).1, t.len(), n);
        self.vm.open = self.vm.open.min(open);
        m
    }

    /// `find` in a text that goes on after `t`: the match, if it is the same
    /// whatever comes next, else (Err) a place that no match starts before.
    pub fn find_part(&mut self, t: &[u16], from: usize, not_empty: bool, n: usize) -> Result<Vec<usize>, usize> {
        let m = self.find(t, from, not_empty, n);
        // One that starts later than the match comes second to it.
        if self.vm.open != NONE && m.as_ref().is_none_or(|m| self.vm.open <= m[0]) { return Err(self.vm.open); }
        m.ok_or(t.len())
    }

    /// The last match starting before `from`, matches being taken one after
    /// another going forward from the start of a line, as `find` would give
    /// them: from the end of "hello world", `\w+` finds "world", not "d". The
    /// text is searched backwards in pieces that start at a line start and
    /// double in size, so a pattern that reads to the end of the text from
    /// every position (`[\s\S]*x`) still costs about log(size) passes, not
    /// one per line.
    ///
    /// `from` past the end (`t.len() + 1`) includes a match at the end, as
    /// Find Previous wrapping round from the bottom needs.
    pub fn find_back(&mut self, t: &[u16], from: usize, n: usize) -> Option<Vec<usize>> {
        let mut hi = from.min(t.len() + 1);
        let mut size = 1;
        while hi > 0 {
            let lo = line_start(t, hi.saturating_sub(size));
            // Matches in order from `lo`; the last that starts before `hi`.
            let (mut pos, mut last) = (lo, None::<Vec<usize>>);
            while pos < hi {
                let Some(m) = self.vm.search(&self.prog, t, pos, hi - 1, n) else { break };
                let after = last.as_ref().map_or(NONE, |l| l[1]);
                if m[0] == m[1] && m[0] == after {
                    // An empty match where the last ended: on from the next character.
                    if m[0] == t.len() { break; }
                    pos = m[0] + decode(t, m[0]).1;
                    continue;
                }
                pos = m[1];
                last = Some(m);
            }
            if last.is_some() { return last; }
            hi = lo;
            size = size.saturating_mul(2);
        }
        None
    }
}

/// Add the replacement `r` for the match `caps` (its capture slots) in `t` to
/// `out`: `$0`–`$9` are the match and its groups (nothing for a group that
/// took no part, or that the pattern doesn't have), `$$` is `$`, and the rest
/// is as typed.
pub fn expand(r: &[u16], t: &[u16], caps: &[usize], out: &mut Vec<u16>) {
    let dollar = b'$' as u16;
    let mut i = 0;
    while i < r.len() {
        if r[i] == dollar && i + 1 < r.len() {
            let d = r[i + 1];
            if d == dollar { out.push(dollar); i += 2; continue; }
            if (b'0' as u16..=b'9' as u16).contains(&d) {
                let g = (d - b'0' as u16) as usize;
                if let (Some(&s), Some(&e)) = (caps.get(2 * g), caps.get(2 * g + 1)) {
                    if s <= e && e <= t.len() { out.extend_from_slice(&t[s..e]); }
                }
                i += 2;
                continue;
            }
        }
        out.push(r[i]);
        i += 1;
    }
}
