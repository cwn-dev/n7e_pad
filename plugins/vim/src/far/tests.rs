//! What Vim keys do in a document that only parts of are there, against what the engine does in all of it.

use super::*;
use crate::engine::tests::{fuzzing, state, typed, whole, Buf, KEYS, TEXT};
use crate::engine::{ESC, K_END};

/// A stand-in for the host: a place is 10 more than 3 times the index in all of the text.
struct Win {
    t: Vec<u16>,
    /// What is there of it.
    from: usize,
    to: usize,
    anchor: usize,
    caret: usize,
    /// The most text it gives; what was refused.
    limit: usize,
    refused: bool,
    replaced: bool,
    /// `reach` gives whole lines, as the host does unless they are too long.
    lines: bool,
    size: usize,
    counted: bool,
}

const fn place(i: usize) -> u64 { 10 + 3 * i as u64 }

impl Win {
    fn new(s: &str) -> Win {
        let t: Vec<u16> = s.encode_utf16().collect();
        Win { from: 0, to: t.len(), t, anchor: 0, caret: 0, limit: usize::MAX, refused: false, replaced: false, lines: true, size: 7, counted: true }
    }
    fn index(&self, place: u64) -> usize { ((place.max(10) - 10) / 3).min(self.t.len() as u64) as usize }
    /// Not inside a character or a CR LF pair.
    fn snap(&self, i: usize) -> usize {
        if i > 0 && i < self.t.len() && (!whole(&self.t, i) || self.t[i] == 10 && self.t[i - 1] == 13) { i - 1 } else { i }
    }
    fn have(&mut self, from: usize, to: usize) {
        (self.from, self.to) = (self.snap(from), to);
        if self.snap(to) < to { self.to += 1; }
        if self.lines {
            while self.from > 0 && !engine::is_nl(self.t[self.from - 1]) { self.from -= 1; }
            while self.to < self.t.len() && !(self.to > 0 && engine::is_nl(self.t[self.to - 1]) && self.to > to) { self.to += 1; }
            if self.snap(self.to) < self.to { self.to += 1; }
        }
    }
    fn line_starts(&self) -> Vec<usize> {
        let t = &self.t;
        let mut s = vec![0];
        s.extend((1..=t.len()).filter(|&i| t[i - 1] == 10 || t[i - 1] == 13 && t.get(i) != Some(&10)));
        s
    }
}

impl Doc for Win {
    fn text(&self) -> &[u16] { &self.t[self.from..self.to] }
    fn places(&self) -> Places {
        Places { size: 0, from: place(self.from), to: place(self.to), start: place(0), end: place(self.t.len()), anchor: place(self.anchor), caret: place(self.caret) }
    }
    fn reach(&mut self, from: u64, to: u64) -> bool {
        let (from, to) = (self.index(from), self.index(to));
        assert!(from <= to);
        if to - from > self.limit { self.refused = true; return false; }
        self.have(from, to);
        true
    }
    fn place_at(&self, i: usize) -> u64 { assert!(i <= self.to - self.from); place(self.from + i) }
    fn index_at(&self, place: u64) -> usize { self.index(place).clamp(self.from, self.to) - self.from }
    fn select(&mut self, anchor: u64, caret: u64) {
        (self.anchor, self.caret) = (self.index(anchor), self.index(caret));
        assert!(whole(&self.t, self.anchor) && whole(&self.t, self.caret));
        // The host has the caret there, and may not have what else there was.
        let c = self.caret;
        self.have(c, c);
    }
    fn line_at(&self, place: u64) -> Option<usize> {
        let i = self.snap(self.index(place));
        self.counted.then(|| self.line_starts().iter().filter(|&&s| s <= i).count() - 1)
    }
    fn line_place(&self, line: usize) -> Option<u64> {
        let s = self.line_starts();
        self.counted.then(|| place(s[line.min(s.len() - 1)]))
    }
    fn searching(&mut self, _: u32) -> bool { true }
    fn replace_all(&mut self, from: u64, to: u64, find: &mut dyn FnMut(&[u16], usize, bool) -> Hit) -> Option<(u64, u64)> {
        // As `replace::All`: a stretch at a time.
        let (mut at, to) = (self.index(from), self.index(to));
        let (mut out, mut n, mut last, mut size) = (self.t[..at].to_vec(), 0, 0, self.size);
        'on: loop {
            let hi = to.min(at + size);
            let b = self.snap(at.saturating_sub(1));
            let hi = if hi < to { self.snap(hi).max(at) } else { hi };
            let mut i = at;
            loop {
                match find(&self.t[b..hi], i - b, hi < to) {
                    Hit::At(s, e, with) => {
                        let (s, e) = (b + s, b + e);
                        assert!(s >= i && e > s && e <= hi);
                        out.extend_from_slice(&self.t[i..s]);
                        out.extend(with);
                        (i, n, last) = (e, n + 1, out.len());
                    }
                    Hit::More(s) => {
                        assert!(hi < to && b + s >= i);
                        out.extend_from_slice(&self.t[i..b + s]);
                        size = if b + s > at { self.size } else { size * 2 };
                        at = b + s;
                        continue 'on;
                    }
                    Hit::No => { out.extend_from_slice(&self.t[i..]); break 'on; }
                }
            }
        }
        if n > 0 {
            self.t = out;
            self.replaced = true;
            self.select(from, from);
        }
        Some((n, place(last)))
    }
}

/// Vim keys in a `Win`, as `lib.rs` has them in the host.
struct Pad { d: Win, v: Vim, far: Far, clip: Vec<u16>, saved: bool }

impl Pad {
    fn new(s: &str) -> Pad { Pad { d: Win::new(s), v: Vim::new(), far: Far::default(), clip: Vec::new(), saved: false } }
    fn key(&mut self, k: u16) {
        const BS: u16 = 8;
        let out = self.far.feed(&mut self.v, &mut self.d, k, &[10], 20, &|| self.clip.clone());
        assert!(out.need.is_none());
        if out.pass {
            let d = &mut self.d;
            let c = d.caret;
            let n = d.t.len();
            match k {
                BS => { let p = engine::prev_char((&d.t).into(), c); d.t.drain(p..c); d.caret = p; }
                0x03 | 0x16 | 0x18 | 0x1A | 0xF700..=K_END => {}
                _ => { d.t.insert(c, if k == 13 { 10 } else { k }); d.caret += 1; }
            }
            d.anchor = d.caret;
            if d.t.len() != n { (d.from, d.to) = (0, d.t.len()); }
        }
        for e in out.effects {
            let Some(e) = self.far.apply(&mut self.v, &mut self.d, e) else { continue };
            let d = &mut self.d;
            match e {
                Effect::Edit(s, e, with) => {
                    let (s, e) = (d.from + s, d.from + e);
                    assert!(s <= e && e <= d.to && whole(&d.t, s) && whole(&d.t, e));
                    (d.caret, d.anchor, d.to) = (s + with.len(), s + with.len(), d.to + with.len() - (e - s));
                    d.t.splice(s..e, with);
                }
                Effect::Select(a, c) => {
                    assert!(a.max(c) <= d.to - d.from);
                    (d.anchor, d.caret) = (d.from + a, d.from + c);
                }
                Effect::Replay(keys) => { self.v.replaying = true; for k in keys { self.key(k); } self.v.replaying = false; }
                Effect::Save => self.saved = true,
                Effect::Clip(t) => self.clip = t,
                _ => {}
            }
        }
    }
    fn text(&self) -> String { String::from_utf16_lossy(&self.d.t) }
}

/// A key does in any part of the document, however small, what it does in the
/// whole: to the text, the selection, the registers and the status. Or, where
/// that takes more text than the host gives, nothing.
#[test]
fn fuzz_parts_are_as_the_whole() {
    let (iters, seed, mut below) = fuzzing("fuzz_parts_are_as_the_whole");
    const MORE: &[&str] = &[
        "dG", "dgg", "yG", "d2G", ">G", "gUgg", "3G", "2gg", "G", "gg", "d/a\r", "c?b\r", "2d/A\r", "dn", "dN", "d*", "y#", "3n", "2N", "*", "#", "n",
        ":%d\r", ":.,$d\r", ":.,+2d\r", ":.-1,.y\r", ":$-1\r", ":1\r", ":$\r", ":%s/a/bb/\r", ":%s/b//g\r", ":.,$s/a/A/\r", ":2,3s/ /\\/\r", ":'<,'>d\r",
        ":'<,'>s/a/b/g\r", "vG", "vgg", "VG", "Vgg", "vGo", "v/a\r", "vn", "vN", "v*", "ggVGd", "ggvG\"ay", "ggVG>", "d}", "d{", "9j", "9k", "d%", "di(", "20w", "20b",
    ];
    for case in 0..iters {
        let doc: String = (0..below(60)).map(|_| TEXT[below(TEXT.len())]).collect();
        let keys: Vec<&str> = (0..below(20)).map(|_| if below(2) == 0 { KEYS[below(KEYS.len())] } else { MORE[below(MORE.len())] }).collect();
        let mut b = Buf::new(&doc);
        let mut p = Pad::new(&doc);
        b.v.expandtab = below(2) == 0;
        p.v.expandtab = b.v.expandtab;
        b.clip = (0..below(8)).map(|_| TEXT[below(TEXT.len())]).collect::<String>().encode_utf16().collect();
        p.clip = b.clip.clone();
        b.caret = below(b.t.len() + 1);
        if !whole(&b.t, b.caret) { b.caret -= 1; }
        b.anchor = b.caret;
        (p.d.caret, p.d.anchor) = (b.caret, b.caret);
        if below(3) == 0 { p.d.limit = 3 * below(40); }
        let (start, mut at) = (b.caret, 0);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for k in &keys {
                at += 1;
                for u in k.encode_utf16() {
                    // Any part, as long as the caret is in it; or the one there is.
                    if below(4) > 0 {
                        let (c, n) = (p.d.caret, p.d.t.len());
                        p.d.lines = below(2) == 0;
                        p.d.size = 1 + below(12);
                        let (from, to) = (c - below(c.min(9) + 1), c + below((n - c).min(9) + 1));
                        p.d.have(from, to);
                    }
                    let was = (p.text(), p.clip.clone());
                    p.d.replaced = false;
                    b.key(u);
                    p.key(u);
                    // The caret needn't get to the line's start after `:s`, but the rest is done.
                    if p.d.refused { return assert_eq!((p.text(), p.clip.clone()), if p.d.replaced { (b.text(), b.clip.clone()) } else { was }, "refused"); }
                    assert_eq!(p.text(), b.text());
                    assert_eq!((p.d.anchor, p.d.caret), (b.anchor, b.caret), "the selection");
                    assert_eq!(state(&p.v), state(&b.v));
                    assert_eq!((&p.clip, p.saved), (&b.clip, b.saved));
                }
            }
        }));
        if run.is_err() {
            panic!("case {case} (N7E_FUZZ_SEED={seed:#x}): text {doc:?}, caret {start}, keys {:?}", &keys[..at]);
        }
    }
}

/// What the host refuses leaves everything as it was, and the command is over.
#[test]
fn what_is_refused_is_not_done() {
    let text = "a (b\nc\n".repeat(40) + "x) y\nz";
    for keys in ["dG", "yG", "gUG", "dgg", "d/y\r", "dn", ":1,$d\r", ":%y\r", "\"ay9999j", "VGd", "vG\"ay", "vgg>", "vGJ", "d%", "vGrx", "vG\u{18}"] {
        let mut p = Pad::new(&text);
        p.key(b'9' as u16);
        for u in typed("9G/y<CR><Esc>49G") { p.key(u); }
        p.d.limit = 100;
        let (sel, before) = ((p.d.anchor, p.d.caret), state(&p.v));
        for u in keys.encode_utf16() { p.key(u); }
        assert!(p.d.refused, "{keys:?}");
        assert_eq!(p.text(), text, "{keys:?}");
        assert!(p.clip.is_empty(), "{keys:?}");
        if visual(&p.v) { p.key(ESC); } else { assert_eq!((p.d.anchor, p.d.caret), sel, "{keys:?}"); }
        if !keys.contains('/') && !keys.contains('v') { assert_eq!(state(&p.v), before, "{keys:?}: no register is set, nor a command left half typed"); }
        // The host goes back to the text it had.
        p.d.have(p.d.caret, p.d.caret);
        p.key(b'x' as u16);
        assert_eq!(p.text().len(), text.len() - 1, "{keys:?}");
    }
    // Going there, selecting as far and replacing need no more text than that.
    for (keys, sel) in [("G", (285, 285)), ("ggvG", (0, 286)), ("GVgg", (286, 0)), ("GvggoG", (0, 286)), ("/z\r", (285, 285)), ("/z\r43Gvn", (147, 286))] {
        let mut p = Pad::new(&text);
        for u in typed("43G") { p.key(u); }
        p.d.limit = 100;
        for u in keys.encode_utf16() { p.key(u); }
        assert!(!p.d.refused, "{keys:?}");
        assert_eq!((p.d.anchor, p.d.caret), sel, "{keys:?}");
    }
}

/// Lines that aren't counted yet can't be gone to, except the last.
#[test]
fn lines_not_counted_yet() {
    for (keys, there) in [("G", true), (":$\r", true), ("3G", false), (":3\r", false), (":3d\r", false), (":%s/a/b/\r", false), (":.,$d\r", false), ("d3G", false), (":$-1\r", false)] {
        let mut p = Pad::new("a\nb\nc\nd");
        p.d.counted = false;
        p.d.have(0, 1);
        for u in keys.encode_utf16() { p.key(u); }
        assert_eq!((p.d.caret, p.v.msg == UNCOUNTED), (if there { 6 } else { 0 }, !there), "{keys:?}");
        assert_eq!(p.text(), "a\nb\nc\nd");
    }
}

/// `G` counts further than the counts of other commands do.
#[test]
fn a_line_past_the_largest_count() {
    let mut p = Pad::new(&"\n".repeat(1_200_000));
    p.d.have(0, 10);
    p.d.limit = 5000;
    for (keys, at) in [("1100000G", 1_099_999), (":1100001\r", 1_100_000), ("gg", 0)] {
        for u in keys.encode_utf16() { p.key(u); }
        assert_eq!(p.d.caret, at, "{keys:?}");
    }
}

/// The mouse, or another plugin, has selected something else: that is what counts.
#[test]
fn visual_mode_follows_the_selection() {
    let mut p = Pad::new("one two three four");
    for u in "vw".encode_utf16() { p.key(u); }
    for (anchor, caret, left) in [(8, 14, "one two four"), (14, 8, "one two four")] {
        let mut p = Pad { d: Win::new("one two three four"), v: p.v.clone(), far: Far { shown: p.far.shown, ..Far::default() }, clip: Vec::new(), saved: false };
        (p.d.anchor, p.d.caret) = (anchor, caret);
        p.d.have(caret, caret);
        p.key(b'd' as u16);
        assert_eq!(p.text(), left);
    }
}
