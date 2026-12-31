//! `document.rs` and `pieces.rs` against a plain copy of the document, with
//! real files. `document.rs` reads and writes 16 bytes at a time in tests, so
//! a save that fails can do so anywhere.

use super::fuzz::{iters, rng, CODE_PAGES};
use super::{w, Rng};
use crate::document::{Document, Failed, Refused, ROOM};
use crate::sections::{breaks, scan, width, Index, Shape};
use crate::text::{self, Encoding};
use crate::pieces::State;
use crate::replace::{plain, All, Hit, Went};
use crate::undo::{Change, History, Kind};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[link(name = "kernel32")]
extern "system" {
    fn LockFileEx(file: isize, flags: u32, reserved: u32, len: u32, len_hi: u32, overlapped: *mut u64) -> i32;
}

/// How much text the undo history keeps of one change here; after a save, three times that.
const KEPT: usize = 50;

const ENCODINGS: [Encoding; 5] = [Encoding::Ansi, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Utf8, Encoding::Utf8Bom];

/// Lets others read `p` but not write byte `at` or after it.
struct NoWrite(#[allow(dead_code)] std::fs::File);

impl NoWrite {
    fn new(p: &Path, at: u64) -> NoWrite {
        let f = std::fs::File::open(p).unwrap();
        let mut ov = [0u64, 0, at, 0];
        assert_ne!(unsafe { LockFileEx(f.as_raw_handle() as isize, 1, 0, u32::MAX, 0, ov.as_mut_ptr()) }, 0);
        NoWrite(f)
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("n7e_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

fn path(p: &Path) -> Vec<u16> { p.as_os_str().encode_wide().collect() }

/// The file `p` with `b` in it, opened.
fn open(p: &Path, b: &[u8], enc: Encoding) -> Document {
    std::fs::write(p, b).unwrap();
    let mut z = path(p);
    z.push(0);
    let s = Shape { enc, body: text::bom_len(b, enc) as u64, len: b.len() as u64 };
    let stamp = text::stamp(&z);
    Document::on_disk(z, s, stamp)
}

fn all(d: &Document) -> Vec<u8> { d.read()(0, d.s.len as usize + 10).unwrap() }

/// Replace `cut` bytes at `at` with `t`, as an edit does.
fn edit(d: &mut Document, at: u64, cut: u64, t: &str) {
    d.hold().unwrap();
    let e = d.pieces.encode(&w(t)).unwrap();
    d.replace(&Index::new(2), at, cut, &e).unwrap();
}

/// Save with the file locked from byte `at` on: what is left.
fn fail(d: &mut Document, p: &Path, at: u64) -> (PathBuf, u64) {
    let lock = NoWrite::new(p, at);
    let e = d.save(d.s.enc, &mut [], &mut |_| ()).expect_err("locked");
    drop(lock);
    let Failed::Partway { temp, from, .. } = e else { panic!("{e:?}") };
    (temp, from)
}

/// A name no other run of the tests has: saving puts files in %TEMP%, which they share.
fn own(name: &str) -> String { format!("{name}-{}.txt", std::process::id()) }

fn name(p: &Path) -> String { p.file_name().unwrap().to_str().unwrap().to_string() }

/// Only what differs is written: from the first change, to the end or to the
/// last change if the length is the same. Undoing an edit moves that.
#[test]
fn a_save_writes_from_the_first_change() {
    let d = Dir::new("first_change");
    let p = d.0.join(own("a"));
    let old: Vec<u8> = (0..100u8).map(|i| b'a' + i % 26).collect();
    for (edits, first, last) in [
        (&[(0, 1, "x")][..], 0, Some(1)),
        (&[(0, 0, "x")], 0, None),
        (&[(40, 5, "xxxxx")], 40, Some(45)),
        (&[(40, 5, "xxxx")], 40, None),
        (&[(40, 5, "xxxxxx")], 40, None),
        (&[(20, 1, "x"), (70, 1, "x")], 20, Some(71)),
        (&[(20, 0, "x"), (71, 1, "")], 20, Some(71)),
        (&[(99, 1, "x")], 99, None),
        (&[(100, 0, "x")], 100, None),
        // The first one undone, so it is the second that counts.
        (&[(20, 0, "xy"), (72, 1, "x"), (20, 2, "")], 70, Some(71)),
        (&[(20, 3, ""), (67, 1, "x"), (20, 0, "uvw")], 70, Some(71)),
    ] {
        let mut doc = open(&p, &old, Encoding::Utf8);
        for &(at, cut, t) in edits { edit(&mut doc, at, cut, t); }
        let want = all(&doc);
        // Byte 0 can't be written, so nothing is: the temporary file has it all.
        let (temp, from) = fail(&mut doc, &p, 0);
        let end = last.unwrap_or(want.len() as u64);
        assert_eq!((from, std::fs::read(&temp).unwrap()), (first, want[first as usize..end as usize].to_vec()), "{edits:?}");
        let to = last.map_or(String::new(), |n| format!("-to-{n}"));
        assert_eq!(name(&temp), format!("{}.from-{first}{to}.n7e_pad.tmp", own("a")));
        assert_eq!(all(&doc), want);
        assert_eq!(doc.save(Encoding::Utf8, &mut [], &mut |_| ()).unwrap(), first);
        assert_eq!(std::fs::read(&p).unwrap(), want, "{edits:?}");
        assert!(!temp.exists());
        assert!(doc.unedited() && !doc.locked());
    }
    // Cut short, there is nothing to write.
    let mut doc = open(&p, &old, Encoding::Utf8);
    edit(&mut doc, 60, 40, "");
    assert_eq!(doc.save(Encoding::Utf8, &mut [], &mut |_| ()).unwrap(), 60);
    assert_eq!(std::fs::read(&p).unwrap(), old[..60]);
}

/// Undoing all there is leaves nothing to save, and lets go of the file.
#[test]
fn an_edit_undone_is_no_edit() {
    let d = Dir::new("undone");
    let p = d.0.join(own("a"));
    let mut doc = open(&p, b"one\r\ntwo\r\nthree", Encoding::Utf8);
    edit(&mut doc, 5, 5, "2\n");
    edit(&mut doc, 0, 3, "");
    assert!(std::fs::OpenOptions::new().write(true).open(&p).is_err(), "locked");
    assert_eq!(std::fs::read(&p).unwrap(), b"one\r\ntwo\r\nthree", "but not for reading");
    edit(&mut doc, 0, 0, "one");
    edit(&mut doc, 5, 2, "two\r\n");
    assert!(doc.unedited());
    assert_eq!(doc.pieces.size().1, 1);
    doc.release();
    std::fs::OpenOptions::new().write(true).open(&p).expect("free again");
}

/// Typing makes one piece however long, corrections included.
#[test]
fn typing_stays_in_one_piece() {
    let d = Dir::new("typing");
    let mut doc = open(&d.0.join(own("a")), b"ab", Encoding::Utf8);
    for i in 0..500 {
        edit(&mut doc, 1 + i, 0, "xy");
        edit(&mut doc, 2 + i, 1, "");
    }
    assert_eq!(doc.pieces.size(), (500, 3));
}

/// A file another program has open for writing, or has changed since, takes no edits.
#[test]
fn a_file_that_cant_be_held_is_refused() {
    let d = Dir::new("refused");
    let p = d.0.join(own("a"));
    let mut doc = open(&p, b"text", Encoding::Utf8);
    let theirs = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
    assert_eq!(doc.hold(), Err(Refused::InUse));
    drop(theirs);
    std::fs::write(&p, "other").unwrap();
    assert_eq!(doc.hold(), Err(Refused::Changed));
    assert!(matches!(doc.save_as(&path(&d.0.join("b.txt")), Encoding::Utf8, &mut [], &mut |_| ()), Err(Failed::Untouched(_))));
    assert!(!d.0.join("b.txt").exists());
    std::fs::remove_file(&p).unwrap();
    assert_eq!(doc.hold(), Err(Refused::Unreachable));
    assert!(!doc.locked());
}

fn stamp(p: &Path) -> Option<text::Stamp> { let mut z = path(p); z.push(0); text::stamp(&z) }

/// Saving `d` over its file and to another one is refused, and changes neither.
fn cant_be_saved(d: &mut Document, p: &Path) {
    let was = std::fs::read(p).unwrap();
    let to = p.with_extension("other");
    let refused = |r: Result<u64, Failed>| assert!(matches!(&r, Err(Failed::Untouched(why)) if why == Refused::Changed.why()), "{r:?}");
    refused(d.save(d.s.enc, &mut [], &mut |_| ()));
    refused(d.save_as(&path(&to), d.s.enc, &mut [], &mut |_| ()));
    assert_eq!(d.hold(), Err(Refused::Changed));
    assert!(std::fs::read(p).unwrap() == was && !to.exists());
}

/// A lock that still works says that a file with another time has the same
/// text. One that has ended, with its drive or its share, says nothing.
#[test]
fn a_lock_that_has_ended_is_no_lock() {
    let d = Dir::new("ended");
    let p = d.0.join(own("a"));
    let mut doc = open(&p, b"one two three", Encoding::Utf8);
    edit(&mut doc, 4, 3, "2");
    let set_time = |s: u64| {
        // FILE_WRITE_ATTRIBUTES, which a lock doesn't stop.
        let f = std::fs::OpenOptions::new().access_mode(0x100).open(&p).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(s)).unwrap();
        stamp(&p)
    };
    let now = set_time(60);
    assert!(doc.restamp(now));
    assert_eq!(doc.stamp(), now);
    let (time, size) = now.unwrap();
    for other in [None, Some((time, size + 1)), Some((time + 1, size))] { assert!(!doc.restamp(other), "not the file that is locked: {other:?}"); }

    // Ended, with the file as it was: locked again.
    doc.unplug(false);
    assert_eq!(doc.hold(), Ok(()));
    assert!(std::fs::OpenOptions::new().write(true).open(&p).is_err());
    // Another time, or another text of the same size: there is no telling which.
    for theirs in [None, Some(b"ONE two three")] {
        doc.unplug(false);
        let was = doc.stamp();
        if let Some(b) = theirs { std::fs::write(&p, b).unwrap(); }
        let now = set_time(120);
        assert!(!doc.restamp(now));
        assert_eq!(doc.stamp(), was, "as it was locked");
        cant_be_saved(&mut doc, &p);
    }
}

/// A save stopped partway because the file went out of reach. Once it is back,
/// only the user can say that nothing else has changed it.
#[test]
fn a_save_cut_off_goes_on_only_if_told_to() {
    let d = Dir::new("cut_off");
    let p = d.0.join(own("a"));
    let mut doc = open(&p, &[b'a'; 100], Encoding::Utf8);
    edit(&mut doc, 40, 1, "new");
    let want = all(&doc);
    let (temp, from) = fail(&mut doc, &p, 60);
    assert_eq!(from, 40);
    doc.unplug(true);
    cant_be_saved(&mut doc, &p);
    assert!(temp.exists());
    doc.accept(stamp(&p));
    assert_eq!(all(&doc), want);
    doc.save(Encoding::Utf8, &mut [], &mut |_| ()).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), want);
    assert!(!temp.exists());
    // What is known isn't given up for the asking.
    let was = doc.stamp();
    doc.accept(Some((1, 1)));
    assert_eq!(doc.stamp(), was);
}

/// A full disk stops a save before it has written over anything: its own
/// file, or one that Save As replaces, in this encoding or another.
#[test]
fn a_full_disk_costs_no_file_its_text() {
    let d = Dir::new("full");
    let (p, to) = (d.0.join(own("a")), d.0.join(own("b")));
    let old: Vec<u8> = "caf\u{E9} ".repeat(20).into_bytes();
    let mut doc = open(&p, &old, Encoding::Utf8);
    edit(&mut doc, 6, 0, "\u{4E2D}\u{1F600} and more");
    let want = all(&doc);
    let full = |room: u64, save: &mut dyn FnMut() -> Result<u64, Failed>| {
        ROOM.set(room);
        assert!(matches!(save(), Err(Failed::Untouched(_))));
        ROOM.set(u64::MAX);
    };
    full(want.len() as u64 - 1, &mut || doc.save(Encoding::Utf8, &mut [], &mut |_| ()));
    assert_eq!(std::fs::read(&p).unwrap(), old);
    for enc in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf8Bom] {
        let new = [text::bom(enc), &text::encode(&w(std::str::from_utf8(&want).unwrap()), enc).unwrap().0[text::bom(enc).len()..]].concat();
        for theirs in [&b"theirs"[..], b""] {
            std::fs::write(&to, theirs).unwrap();
            // A byte too few, up to the last.
            full(new.len() as u64 - 1, &mut || doc.save_as(&path(&to), enc, &mut [], &mut |_| ()));
            assert_eq!(std::fs::read(&to).unwrap(), theirs, "{enc:?}");
        }
        assert!(all(&doc) == want && doc.locked());
        // Just enough; and none more is needed over a longer file.
        for theirs in [10, 1000] {
            let mut doc = open(&d.0.join(own("c")), &want, Encoding::Utf8);
            std::fs::write(&to, vec![b'x'; theirs]).unwrap();
            ROOM.set(if theirs == 10 { new.len() as u64 } else { 0 });
            doc.save_as(&path(&to), enc, &mut [], &mut |_| ()).unwrap();
            ROOM.set(u64::MAX);
            assert_eq!(std::fs::read(&to).unwrap(), new, "{enc:?}");
        }
    }
}

/// What ANSI can't hold stays on the screen and is `?` in the file.
#[test]
fn lost_characters() {
    if text::acp_is_utf8() { return; }
    let d = Dir::new("lost");
    let p = d.0.join(own("a"));
    let mut doc = open(&p, b"caf\xE9", Encoding::Ansi);
    assert!(!doc.loses(Encoding::Ansi).unwrap() && !doc.loses(Encoding::Utf8).unwrap());
    edit(&mut doc, 4, 0, " \u{141}\u{1F600}\u{E9}");
    assert!(doc.loses(Encoding::Ansi).unwrap() && !doc.loses(Encoding::Utf8).unwrap());
    let show = |d: &Document, at: u64| d.pieces.text(at, &d.read()(at, 100).unwrap());
    assert_eq!(show(&doc, 0), w("caf\u{E9} \u{141}\u{1F600}\u{E9}"));
    assert_eq!(show(&doc, 5), w("\u{141}\u{1F600}\u{E9}"));
    let e = doc.elements(4, 4).unwrap();
    assert_eq!(doc.pieces.decode(&e), w(" \u{141}\u{1F600}"));
    let q = d.0.join("b.txt");
    doc.save_as(&path(&q), Encoding::Utf8, &mut [], &mut |_| ()).unwrap();
    assert_eq!(std::fs::read(&q).unwrap(), "caf\u{E9} \u{141}\u{1F600}\u{E9}".as_bytes());
    assert_eq!(std::fs::read(&p).unwrap(), b"caf\xE9");
    assert!(doc.loses(Encoding::Ansi).unwrap());
    doc.save(Encoding::Ansi, &mut [], &mut |_| ()).unwrap();
    assert_eq!(std::fs::read(&q).unwrap(), b"caf\xE9 ???\xE9");
}

// ---------------------------------------------------------------- property test

/// A character: its bytes, what they are as elements, and what it shows as.
#[derive(Clone, PartialEq, Debug)]
struct Char { bytes: Vec<u8>, text: Vec<u16> }

fn bytes(t: &[Char]) -> Vec<u8> { t.iter().flat_map(|c| c.bytes.clone()).collect() }
fn shown(t: &[Char]) -> Vec<u16> { t.iter().flat_map(|c| c.text.clone()).collect() }

/// `t`, typed, one character at a time.
fn chars(t: &str, enc: Encoding) -> Vec<Char> {
    let bom = text::bom(enc).len();
    t.chars().map(|c| {
        let text = w(&c.to_string());
        Char { bytes: text::encode(&text, enc).unwrap().0[bom..].to_vec(), text }
    }).collect()
}

fn random(r: &mut Rng, max: usize) -> String {
    let breaks = r.pick(&[2, 5, 40]);
    (0..r.below(max + 1)).map(|_| if r.chance(breaks) { r.pick(&['\r', '\n', '\n']) } else { r.pick(&['a', 'b', ' ', 'é', '中', '😀', 'Ł', '\u{FEFF}', '表', 'め']) }).collect()
}

/// What a file may have besides: NULs, and bytes that aren't text.
fn file(r: &mut Rng, enc: Encoding) -> Vec<Char> {
    let mut t = chars(&random(r, 100), enc);
    // Not `?` for what ANSI can't hold: the file is only bytes.
    if enc == Encoding::Ansi { for c in &mut t { if c.bytes.contains(&b'?') { *c = Char { bytes: vec![b'x'], text: w("x") }; } } }
    for _ in 0..r.below(4) {
        let nul = Char { bytes: vec![0; width(enc)], text: w(" ") };
        let c = if matches!(enc, Encoding::Utf8 | Encoding::Utf8Bom) && r.chance(2) { Char { bytes: vec![0xFF], text: vec![0xFFFD] } } else { nul };
        t.insert(r.below(t.len() + 1), c);
    }
    t
}

struct Model {
    doc: Document,
    p: PathBuf,
    /// What the document should be, and the file.
    t: Vec<Char>,
    on_disk: Vec<u8>,
    h: History,
    /// `t` with as many steps done.
    states: Vec<Vec<Char>>,
    /// Counted for what the document is based on, not always to the end.
    index: Index,
    temp: Option<PathBuf>,
    /// Before the save under way: what the history will hold after it, and the document's base.
    kept: Vec<Option<State>>,
    id: u32,
}

impl Model {
    fn bom(&self) -> usize { self.doc.s.body as usize }
    fn want(&self) -> Vec<u8> { [text::bom(self.doc.s.enc), &bytes(&self.t)].concat() }
    /// Where character `i` is.
    fn at(&self, i: usize) -> u64 { (self.bom() + bytes(&self.t[..i]).len()) as u64 }

    fn count(&mut self, r: &mut Rng, first: u64) {
        let i = Mutex::new(if first == 0 { Index::new(2 * (1 + r.below(12))) } else { self.index.up_to(first) });
        let mut left = if r.chance(2) { usize::MAX } else { r.below(8) };
        let parts = self.doc.parts().to_vec();
        scan(&|at, n| crate::document::read_parts(&parts, at, n), self.doc.base(), false, &i, &mut || { left = left.saturating_sub(1); left > 0 });
        self.index = i.into_inner().unwrap();
    }

    fn undo(&mut self, undo: bool) {
        let Some(i) = (if undo { self.h.undo() } else { self.h.redo() }) else { return };
        self.doc.hold().unwrap();
        let w = width(self.doc.s.enc) as u64;
        let n = self.h.step(i).edits.len();
        for k in 0..n {
            let k = if undo { n - 1 - k } else { k };
            let Change::Text(e) = &self.h.step(i).edits[k] else {
                assert!(self.h.exchange(i, k, |s| self.doc.take(s)));
                continue;
            };
            let (from, to) = if undo { (&e.inserted, &e.removed) } else { (&e.removed, &e.inserted) };
            assert_eq!(&self.doc.elements(e.pos as u64 * w, from.len() as u64 * w).unwrap(), from);
            self.doc.replace(&self.index, e.pos as u64 * w, from.len() as u64 * w, to).unwrap();
        }
        self.t = self.states[self.h.done()].clone();
        if self.h.at_saved() && self.temp.is_none() { assert!(self.doc.unedited(), "undone back to the file"); }
        self.doc.release();
    }

    fn edit(&mut self, r: &mut Rng) {
        let n = self.t.len();
        let a = if r.chance(3) { r.pick(&[0, n]) } else { r.below(n + 1) };
        let b = (a + r.pick(&[0, 0, 1, 3, 30, 200])).min(n);
        let new = if r.chance(8) { self.t[a..b].iter().map(|c| String::from_utf16_lossy(&c.text)).collect() } else { let m = r.pick(&[0, 1, 1, 5, 40]); random(r, m) };
        self.doc.hold().unwrap();
        let (at, cut) = (self.at(a), self.at(b) - self.at(a));
        let inserted = self.doc.pieces.encode(&w(&new)).unwrap();
        let c = self.doc.change(&self.index, at, cut, inserted, KEPT).unwrap();
        assert_eq!(matches!(c, Change::Whole(_)), cut as usize / width(self.doc.s.enc) > KEPT);
        self.t.splice(a..b, chars(&new, self.doc.s.enc));
        let kind = r.pick(&[Kind::Other, Kind::Typing, Kind::Backspace, Kind::Delete]);
        self.record(c, kind);
    }

    fn record(&mut self, c: Change, kind: Kind) {
        let done = self.h.done();
        if c.text().is_some_and(|e| e.removed.is_empty() && e.inserted.is_empty()) { return; }
        self.states.truncate(done + 1);
        if self.h.record_change(c, kind, (0, 0), (0, 0)) { self.states.push(self.t.clone()) } else { *self.states.last_mut().unwrap() = self.t.clone() }
        assert_eq!(self.h.units(), self.h.counted_units());
    }

    /// Replace All, a few elements at a time, against the whole text at once.
    fn replace_all(&mut self, r: &mut Rng) {
        let p = w(r.pick(&["a", "b", "é", "ab", "\r\n", "\n", "\r", " ", "aa", "Ł", "😀", "中a", "め", "表"]));
        let new = w(r.pick(&["", "x", "a", "\n", "\r", "aba", "Ł中", "😀\r\n", "a long text put in many times"]));
        let empty = r.chance(4);
        // Of all of it, or from one character to another.
        let (a, b) = if r.chance(2) { (0, self.t.len()) } else { let (a, b) = (r.below(self.t.len() + 1), r.below(self.t.len() + 1)); (a.min(b), a.max(b)) };
        let (from, to) = (self.at(a), self.at(b));
        self.doc.hold().unwrap();
        let mut all = All::new(&self.doc, from, to, 1 + r.below(60)).unwrap();
        // `runs`: as a search mode may, any number of `p` or the end of the text.
        let runs = empty && p.len() == 1;
        let mut find_run = |t: &[u16], from: usize, not_empty: bool, end: bool| {
            let i = (from..t.len()).find(|&i| t[i] == p[0]).unwrap_or(t.len());
            let j = (i..t.len()).find(|&j| t[j] != p[0]).unwrap_or(t.len());
            if j == t.len() && !end { Hit::More(i) } else if i == j && i == from && not_empty { Hit::No } else { Hit::At(i, j, new.clone()) }
        };
        let went = loop {
            let went = if runs { all.step(&mut self.doc, &mut find_run) } else { all.step(&mut self.doc, &mut plain(&p, &new, None)) };
            if went != Went::On { break went; }
        };
        assert_eq!(went, Went::Done);
        // One character at a time: a CR LF is two here, and so is it there.
        let part: Vec<u16> = shown(&self.t[a..b]);
        let mut want: Vec<Char> = self.t[..a].to_vec();
        let (mut i, mut n) = (0, 0u64);
        let put = chars(&String::from_utf16(&new).unwrap(), self.doc.s.enc);
        let mut at = a;
        while at < b {
            let hit = part[i..].starts_with(&p);
            if hit {
                let mut k = p.len();
                if runs { while part.get(i + k) == Some(&p[0]) { k += 1; } }
                want.extend(put.iter().cloned());
                n += 1;
                let end = i + k;
                while i < end { i += self.t[at].text.len(); at += 1; }
            } else { want.push(self.t[at].clone()); i += self.t[at].text.len(); at += 1; }
        }
        if runs && !part.ends_with(&p) { want.extend(put.iter().cloned()); n += 1; }
        want.extend_from_slice(&self.t[b..]);
        assert_eq!(all.count, n, "{p:?} in {part:?}");
        if n == 0 { self.doc.release(); return; }
        let c = self.doc.finish(all, KEPT).unwrap();
        self.t = want;
        self.record(c, Kind::Other);
    }

    /// The document is now in `enc`: what that did to its characters.
    fn is_now(&mut self, enc: Encoding, was: Encoding) {
        if self.doc.pieces.id() != self.id {
            let done = self.h.done();
            self.h.rebase(core::mem::take(&mut self.kept));
            self.states.drain(..done - self.h.done());
            self.states.truncate(self.h.len() + 1);
            assert_eq!(self.h.units(), self.h.counted_units());
        }
        if enc == was {
            let lost = |c: &Char| enc == Encoding::Ansi && c.text != text::decode_part(&c.bytes, enc);
            if !self.t.iter().any(lost) { return self.h.mark_saved(); }
        }
        self.t = self.t.iter().flat_map(|c| {
            let b = if enc == was { c.bytes.clone() } else { text::encode(&c.text, enc).unwrap().0[text::bom(enc).len()..].to_vec() };
            // Each half of what ANSI has lost is a `?`.
            let n = if b.starts_with(b"?") { 1 } else { b.len().max(1) };
            if enc == Encoding::Ansi { b.chunks(n).map(|b| Char { bytes: b.to_vec(), text: text::decode_part(b, enc) }).collect() } else { vec![Char { bytes: b, text: c.text.clone() }] }
        }).collect();
        self.h.clear(true);
        self.states = vec![self.t.clone()];
    }

    /// Where character `i` was is where it still is, in any encoding.
    fn moved(&self, i: usize, to: u64) { if self.doc.s.enc != Encoding::Ansi { assert_eq!(to, self.at(i), "character {i}"); } }

    fn save(&mut self, r: &mut Rng, dir: &Path) {
        self.kept = self.h.carry(|s| self.doc.carry(s, 3 * KEPT));
        self.id = self.doc.pieces.id();
        let i = r.below(self.t.len() + 1);
        let mut places = [self.at(i), self.at(0), self.at(self.t.len())];
        let was = self.doc.s.enc;
        let enc = if r.chance(6) { r.pick(&ENCODINGS) } else { was };
        if r.chance(4) {
            if r.chance(3) {
                assert!(matches!(self.doc.save_as(&path(&dir.join("no such folder").join("x")), enc, &mut [], &mut |_| ()), Err(Failed::Untouched(_))));
                return;
            }
            let to = dir.join(own(if name(&self.p) == own("one") { "two" } else { "one" }));
            let old = std::fs::read(&self.p).unwrap();
            let first = self.doc.save_as(&path(&to), enc, &mut places, &mut |_| ()).unwrap();
            assert_eq!(std::fs::read(&self.p).unwrap(), old, "the old file is as it was");
            self.p = to;
            self.is_now(enc, was);
            self.moved(i, places[0]);
            self.saved(r, first);
            return;
        }
        let lock = r.chance(2).then(|| NoWrite::new(&self.p, r.below(self.on_disk.len() + 20) as u64));
        let old = self.want();
        let got = self.doc.save(enc, &mut places, &mut |n| assert!(n <= 100));
        let failed = lock.is_some();
        drop(lock);
        match got {
            Ok(first) => { self.is_now(enc, was); self.moved(i, places[0]); self.saved(r, first); }
            Err(Failed::Untouched(why)) => {
                assert!(failed, "{why}");
                assert_eq!(std::fs::read(&self.p).unwrap(), self.on_disk);
                self.doc.release();
            }
            Err(Failed::Partway { temp, from, .. }) => {
                assert!(failed);
                self.is_now(enc, was);
                self.moved(i, places[0]);
                self.h.forget_saved();
                let (file, new) = (std::fs::read(&self.p).unwrap(), self.want());
                assert_eq!(file[..from as usize], self.on_disk[..from as usize], "the start is as it was");
                assert!(enc != was || old == new);
                // What the README says to do by hand.
                let part = std::fs::read(&temp).unwrap();
                let mut again = file[..from as usize].to_vec();
                again.extend_from_slice(&part);
                if name(&temp).contains("-to-") { again.extend_from_slice(&file[again.len()..]); }
                assert_eq!(again, new, "put back together");
                assert_ne!(self.temp.as_ref(), Some(&temp));
                if let Some(t) = &self.temp { assert!(!t.exists(), "the new one has all of it"); }
                self.temp = Some(temp);
                self.on_disk = file;
                self.count(r, from);
            }
        }
    }

    fn saved(&mut self, r: &mut Rng, first: u64) {
        self.on_disk = std::fs::read(&self.p).unwrap();
        assert_eq!(self.on_disk, self.want(), "the saved file");
        assert!(self.doc.unedited() && !self.doc.locked());
        if let Some(t) = self.temp.take() { assert!(!t.exists()); }
        self.count(r, first);
    }

    fn check(&self, r: &mut Rng) {
        let want = self.want();
        assert_eq!(self.doc.s.len, want.len() as u64);
        assert_eq!(all(&self.doc), want);
        let (a, b) = (r.below(self.t.len() + 1), r.below(self.t.len() + 1));
        let (a, b) = (a.min(b), a.max(b));
        let part = self.doc.read()(self.at(a), (self.at(b) - self.at(a)) as usize).unwrap();
        assert_eq!(self.doc.pieces.text(self.at(a), &part), shown(&self.t[a..b]));
        assert_eq!(self.doc.pieces.decode(&self.doc.elements(self.at(a), self.at(b) - self.at(a)).unwrap()), shown(&self.t[a..b]));
        // Lines, as far as they are counted.
        let enc = self.doc.s.enc;
        let line = |i: usize| breaks(&bytes(&self.t[..i]), enc);
        let whole = self.index.total.is_some();
        if whole { assert_eq!(self.doc.pieces.lines(&self.index), line(self.t.len()) + 1); }
        let is = |i: usize, c: u16| self.t.get(i).is_some_and(|x| x.text == [c]);
        // Between a CR and its LF, still on the line they end.
        let want = line(a) - (a > 0 && is(a - 1, 13) && is(a, 10)) as u64;
        let got = self.doc.line_of(&self.index, self.at(a));
        assert!(got == Some(want) || got.is_none() && !whole, "{got:?}, not {want} of {:?}", self.t);
        let n = r.below(line(self.t.len()) as usize + 2) as u64;
        let start = (0..=self.t.len()).find(|&i| line(i) == n && !(i > 0 && is(i - 1, 13) && is(i, 10))).map(|i| self.at(i));
        let got = self.doc.line_start(&self.index, n);
        assert!(got == start || got.is_none() && !whole, "line {n}: {got:?}, not {start:?} of {:?}", self.t);
        // Kept from changes while there is something to save.
        assert_eq!(self.doc.locked(), std::fs::OpenOptions::new().write(true).open(&self.p).is_err());
        assert!(self.doc.locked() || self.doc.unedited());
    }
}

/// Any edits, undos, redos, saves and saves that fail, in any encoding.
#[test]
fn fuzz_edits_and_saves() {
    let mut r = rng("fuzz_edits_and_saves");
    let dir = Dir::new("fuzz_document");
    for _ in 0..iters() / 200 {
        text::ACP.set(r.pick(&CODE_PAGES));
        let enc = r.pick(&ENCODINGS);
        let t = file(&mut r, enc);
        let p = dir.0.join(own("one"));
        let on_disk = [text::bom(enc), &bytes(&t)].concat();
        let mut m = Model {
            doc: open(&p, &on_disk, enc), p, on_disk, h: History::default(), states: vec![t.clone()], t,
            index: Index::new(2), temp: None, kept: Vec::new(), id: 0,
        };
        m.count(&mut r, 0);
        for _ in 0..r.below(30) {
            match r.below(11) {
                0..=4 => m.edit(&mut r),
                5 | 6 => m.undo(true),
                7 => m.undo(false),
                8 => m.replace_all(&mut r),
                _ => m.save(&mut r, &dir.0),
            }
            m.check(&mut r);
        }
        drop(m.doc);
        // Kept: the file is no use without it.
        if let Some(t) = m.temp { std::fs::remove_file(t).unwrap(); }
    }
    let left = |e: &std::fs::DirEntry| ["one", "two"].iter().any(|f| e.file_name().to_string_lossy().starts_with(&format!("{}.from-", own(f))));
    assert!(!std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().any(|e| left(&e)), "temporary files left");
}

/// A change too big to keep as text, undone and redone after a save: what it
/// took out was read before that, and the rest is where the file has it now.
#[test]
fn a_big_change_is_undone_after_a_save() {
    let dir = Dir::new("big_change");
    let was: Vec<u8> = (0..=255).map(|i| b'a' + i % 26).collect();
    for front in ["", "x", "in front"] {
        let mut d = open(&dir.0.join(own("big")), &was, Encoding::Utf8);
        d.hold().unwrap();
        edit(&mut d, 0, 0, front);
        let before = all(&d);
        let Some(Change::Whole(s)) = d.change(&Index::new(2), 100, KEPT as u64 + 1, w("y"), KEPT) else { panic!("not so big") };
        let after = all(&d);
        assert!(d.carry(&s, KEPT).is_none(), "more than may be read");
        let mut s = d.carry(&s, KEPT + 1).unwrap();
        d.save(Encoding::Utf8, &mut [], &mut |_| ()).unwrap();
        for want in [&before, &after, &before] {
            assert!(d.take(&mut s));
            assert_eq!(&all(&d), want, "{front:?}");
        }
    }
}

/// On a Japanese, Chinese or Korean Windows a stretch never ends or starts
/// inside a character, however long a run of bytes that can be either half.
#[test]
fn replace_all_on_a_double_byte_code_page() {
    let d = Dir::new("dbcs");
    for cp in [932, 936, 949, 950] {
        text::ACP.set(cp);
        let run = [0x82, 0xE1].repeat(100);
        let file = [&run[..], b"x", &run, b"x\xE1\x82", &run].concat();
        let mut doc = open(&d.0.join(own("a")), &file, Encoding::Ansi);
        for size in 1..300 {
            doc.hold().unwrap();
            let mut all = All::new(&doc, 0, doc.s.len, size).unwrap();
            while let went @ (Went::On | Went::Done) = all.step(&mut doc, &mut plain(&w("x"), &w("Yy"), None)) { if went == Went::Done { break; } }
            assert_eq!(all.count, 2, "{cp}, {size}");
            let Change::Whole(mut was) = doc.finish(all, 0).unwrap() else { panic!() };
            assert_eq!(self::all(&doc), [&run[..], b"Yy", &run, b"Yy\xE1\x82", &run].concat(), "{cp}, {size}");
            assert!(doc.take(&mut was));
            assert!(self::all(&doc) == file && doc.unedited());
        }
    }
}

/// Replace All gives up on more matches than there may be memory for (64K units here), with nothing changed.
#[test]
fn too_many_matches_are_refused() {
    let dir = Dir::new("too_many");
    let line = format!("a{}\n", "-".repeat(50));
    for (lines, went) in [(500, Went::Done), (4000, Went::TooMany)] {
        let was = line.repeat(lines).into_bytes();
        let mut d = open(&dir.0.join(own("many")), &was, Encoding::Utf8);
        let mut all_ = All::new(&d, 0, d.s.len, 1000).unwrap();
        let (a, b) = (w("a"), w("b"));
        let end = loop {
            let end = all_.step(&mut d, &mut plain(&a, &b, None));
            if end != Went::On { break end; }
        };
        assert_eq!(end, went);
        assert!(all(&d) == was && d.unedited());
        if went == Went::Done {
            assert!(matches!(d.finish(all_, KEPT), Some(Change::Whole(_))));
            assert!(all(&d) == line.replace('a', "b").repeat(lines).into_bytes());
        }
    }
}

/// A text held in memory: the same, with nothing to lock.
#[test]
fn a_held_text() {
    let mut d = Document::held(w("one\r\ntwo"));
    assert!(!d.is_on_disk());
    edit(&mut d, 6, 0, "x😀");
    assert_eq!(d.text().unwrap(), w("onex😀\r\ntwo"));
    assert_eq!(d.pieces.text(6, &d.read()(6, 6).unwrap()), w("x😀"));
    assert!(!d.locked());
}
