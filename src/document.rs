//! A document shown a section at a time (v2, issue 4) and the file it comes
//! from: reading it, keeping other programs from changing the file while it
//! has unsaved edits, and saving. No window state, so a test can save, and
//! fail to, as the app does.
//!
//! **Saving over the file** writes only from the first byte that changes on.
//! The new bytes, to the end or (if the length stays the same) to the end of
//! the last change, first go to a temporary file, on the disk before anything
//! else is touched, and are then copied over that part of the file, in place,
//! so that it keeps its permissions, attributes and hard links. If that stops
//! partway, the start of the file and the temporary file are all there is of
//! the new text: the document then reads from those two (`Part`), so it is
//! whole here, and can be saved again or elsewhere. The temporary file is
//! kept until that works. Its name says at which byte of the file it joins
//! on, to put the file back together by hand after a power cut (README.md).
//! It has that name only once all of it is on the disk: before that it ends
//! in `.part`, and the file hasn't been touched.
//!
//! **Changes by other programs:** what isn't edited is read from the file
//! again when it is wanted. So `hold` must come before the first edit: it
//! locks the file, and refuses one that has changed since it was opened. A
//! lock can end without a word (a drive taken out, a share that drops). From
//! then on the file's stamp must be just the one it had while it was locked.

use crate::pieces::{Pieces, State};
use crate::replace::All;
use crate::sections::{char_start, width, Index, Shape};
use crate::text::{self, Encoding, LoadError, Stamp};
use crate::undo::{Change, Edit};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How much is read and written at a time.
const CHUNK: usize = if cfg!(test) { 16 } else { 1 << 20 };

enum Source {
    /// A file, by its NUL-terminated path.
    Disk(Vec<u16>),
    /// A text in memory, read as UTF-16 LE.
    Held(Vec<u16>),
}

/// A run of a source.
#[derive(Clone)]
pub struct Part { src: Arc<Source>, at: u64, len: u64 }

/// `sections::Read` for `parts`, one after the other. A file is opened
/// afresh each time: see large.rs.
pub fn read_parts(parts: &[Part], at: u64, n: usize) -> Option<Vec<u8>> { read_with(None, parts, at, n) }

/// The same, reading a source that is open already as that.
fn read_with(open: Option<(&Arc<Source>, &text::File)>, parts: &[Part], at: u64, n: usize) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).ok()?;
    let mut start = 0;
    for p in parts {
        let (a, b) = (at.max(start), (at + n as u64).min(start + p.len));
        if a < b {
            let (from, n) = (p.at + (a - start), (b - a) as usize);
            match &*p.src {
                Source::Disk(path) => {
                    let got = match open {
                        Some((src, f)) if Arc::ptr_eq(src, &p.src) => f.read(from, n),
                        _ => text::File::open(path).and_then(|f| f.read(from, n)),
                    }.ok()?;
                    v.extend_from_slice(&got);
                    if got.len() < n { break; }
                }
                Source::Held(t) => v.extend(t[from as usize / 2..(from as usize + n) / 2].iter().flat_map(|c| c.to_le_bytes())),
            }
        }
        start += p.len;
    }
    Some(v)
}

/// Why the file can't be changed now.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Refused {
    /// Another program has it open for writing.
    InUse,
    /// It isn't as it was when opened.
    Changed,
    Unreachable,
}

impl Refused {
    pub fn why(self) -> &'static str {
        match self {
            Refused::InUse => "another program has the file open for writing",
            Refused::Changed => "another program has changed the file",
            Refused::Unreachable => "the file can't be reached",
        }
    }
}

#[derive(Debug)]
pub enum Failed {
    /// Nothing has changed, for this reason.
    Untouched(String),
    /// The file has been written in part. `temp` has all that was to be
    /// written; the document is the same as the file before byte `from`.
    Partway { why: String, temp: PathBuf, from: u64 },
}

impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Failed { Failed::Untouched(e.to_string()) }
}

/// A temporary file, which no other program can change or delete while this
/// lives. Dropping it leaves it on the disk.
struct Temp { path: PathBuf, file: fs::File }

impl Temp {
    /// A new one for the bytes of `file` from `first` on, or up to `last`. It is there as `part` until `finish`.
    fn new(file: &Path, first: u64, last: Option<u64>) -> io::Result<Temp> {
        let name: Vec<u16> = file.file_name().unwrap_or_default().encode_wide().take(120).collect();
        let to = last.map_or(String::new(), |n| format!("-to-{n}"));
        for k in 1.. {
            let again = if k == 1 { String::new() } else { format!(" ({k})") };
            let mut n = std::ffi::OsString::from_wide(&name);
            n.push(format!(".from-{first}{to}{again}.n7e_pad.tmp"));
            let path = std::env::temp_dir().join(n);
            match Temp::open(&part(&path), true) {
                // One kept from a save that failed, or from a power cut.
                Ok(file) if path.exists() => Temp { path, file }.cancel(),
                Ok(file) => return Ok(Temp { path, file }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && k < 1000 => {}
                Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", std::env::temp_dir().display()))),
            }
        }
        unreachable!()
    }

    fn open(path: &Path, new: bool) -> io::Result<fs::File> {
        OpenOptions::new().read(true).write(true).create_new(new).share_mode(crate::ffi::FILE_SHARE_READ).open(path)
    }

    /// All of it is written: have it on the disk, and then its name.
    fn finish(self) -> io::Result<Temp> {
        let Temp { path, file } = self;
        let ready = flush(&file).and_then(|_| {
            drop(file);
            fs::rename(part(&path), &path)?;
            let file = Temp::open(&path, false)?;
            flush(&file).map(|_| file)
        });
        match ready {
            Ok(file) => Ok(Temp { path, file }),
            Err(e) => {
                for p in [part(&path), path] { let _ = fs::remove_file(p); }
                Err(e)
            }
        }
    }

    /// Delete it, before `finish`.
    fn cancel(self) {
        drop(self.file);
        let _ = fs::remove_file(part(&self.path));
    }

    /// Delete it, after.
    fn delete(self) {
        drop(self.file);
        let _ = fs::remove_file(&self.path);
    }

    fn source(&self) -> Arc<Source> { Arc::new(Source::Disk(self.path.as_os_str().encode_wide().chain([0]).collect())) }
}

/// What a temporary file is called until it is complete.
fn part(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".part");
    p.into()
}

pub struct Document {
    /// `len` is with the edits.
    pub s: Shape,
    pub pieces: Pieces,
    /// The base of `pieces`: the file, or what `Failed::Partway` left of it and the temporary file.
    parts: Vec<Part>,
    /// The file, or the text held in memory.
    file: Arc<Source>,
    /// The file when it was opened, last saved, or last known to be locked.
    /// None if a save of ours stopped partway and it couldn't be reached then: see `accept`.
    stamp: Option<Stamp>,
    /// Held while there are unsaved edits.
    lock: Option<text::File>,
    /// Part of the base is in it.
    temp: Option<Temp>,
}

fn whole(src: &Arc<Source>, len: u64) -> Vec<Part> { vec![Part { src: src.clone(), at: 0, len }] }

impl Document {
    /// The file at `path` (NUL-terminated), as `stamp` had it. Without that
    /// it can't be told whether it has changed since: it takes no edits.
    pub fn on_disk(path: Vec<u16>, s: Shape, stamp: Option<Stamp>) -> Document {
        Document::new(Source::Disk(path), s, Some(stamp.unwrap_or_default()))
    }

    /// `text`, in memory.
    pub fn held(text: Vec<u16>) -> Document {
        let s = Shape { enc: Encoding::Utf16Le, body: 0, len: text.len() as u64 * 2 };
        Document::new(Source::Held(text), s, None)
    }

    fn new(file: Source, s: Shape, stamp: Option<Stamp>) -> Document {
        let file = Arc::new(file);
        Document { s, pieces: Pieces::new(s.enc, s.len), parts: whole(&file, s.len), file, stamp, lock: None, temp: None }
    }

    /// The file's path, NUL-terminated; None for a text in memory.
    fn path(&self) -> Option<&[u16]> { if let Source::Disk(p) = &*self.file { Some(p) } else { None } }
    pub fn is_on_disk(&self) -> bool { self.path().is_some() }
    pub fn locked(&self) -> bool { self.lock.is_some() }
    pub fn stamp(&self) -> Option<Stamp> { self.stamp }

    /// `sections::Read` for the base.
    fn read_base(&self, at: u64, n: usize) -> Option<Vec<u8>> {
        read_with(self.lock.as_ref().map(|l| (&self.file, l)), &self.parts, at, n)
    }

    /// `sections::Read` for the document.
    pub fn read(&self) -> impl Fn(u64, usize) -> Option<Vec<u8>> + '_ {
        |at, n| self.pieces.read(&|at, n| self.read_base(at, n), at, n)
    }

    pub fn parts(&self) -> &[Part] { &self.parts }
    /// What `parts` hold, for `sections::scan`.
    pub fn base(&self) -> Shape { Shape { len: self.pieces.base_len(), ..self.s } }

    pub fn elements(&self, at: u64, n: u64) -> Option<Vec<u16>> { self.pieces.elements(&|at, n| self.read_base(at, n), at, n) }

    /// Put `new` (elements) in place of the `cut` bytes at `at`. None, with
    /// nothing changed, if that can't be read or there isn't the memory.
    pub fn replace(&mut self, i: &Index, at: u64, cut: u64, new: &[u16]) -> Option<()> {
        let (open, parts) = (self.lock.as_ref().map(|l| (&self.file, l)), &self.parts);
        self.pieces.replace(&|at, n| read_with(open, parts, at, n), i, at, cut, new)?;
        self.s.len = self.pieces.len();
        Some(())
    }

    /// The same, for the undo history, which gets the text that was there if
    /// it is up to `most` elements long. A text in memory always is: with Word
    /// Wrap off again, the history goes on without this.
    pub fn change(&mut self, i: &Index, at: u64, cut: u64, new: Vec<u16>, most: usize) -> Option<Change> {
        let w = width(self.s.enc) as u64;
        if self.is_on_disk() && cut / w > most as u64 {
            let was = self.pieces.state()?;
            self.replace(i, at, cut, &new)?;
            return Some(Change::Whole(was));
        }
        let removed = self.elements(at, cut)?;
        self.replace(i, at, cut, &new)?;
        Some(Change::Text(Edit { pos: (at / w) as usize, removed, inserted: new }))
    }

    /// Replace All is done: have its result as the document. As `change`,
    /// with both the texts up to `most`.
    pub fn finish(&mut self, all: All, most: usize) -> Option<Change> {
        let (w, was, (at, end)) = (width(self.s.enc) as u64, self.s.len, all.span);
        let mut s = all.draft.finish(&self.pieces)?;
        // What the last replacement ends at, in the new text.
        let new_end = end + s.len() - was;
        let whole = self.is_on_disk() && (end - at + new_end - at) / w > most as u64;
        let removed = if whole { Vec::new() } else { self.elements(at, end - at)? };
        self.take(&mut s);
        if whole { return Some(Change::Whole(s)); }
        let Some(inserted) = self.elements(at, new_end - at) else { self.take(&mut s); return None };
        Some(Change::Text(Edit { pos: (at / w) as usize, removed, inserted }))
    }

    /// Exchange the document with `s` (undo, redo). False if that can't be: see `Pieces::swap`.
    pub fn take(&mut self, s: &mut State) -> bool {
        let done = self.pieces.swap(s);
        self.s.len = self.pieces.len();
        done
    }

    /// `Pieces::carry`, before a save.
    pub fn carry(&self, s: &State, most: usize) -> Option<State> { self.pieces.carry(&|at, n| self.read_base(at, n), s, most) }

    /// The base turned out not to be UTF-8.
    pub fn is_ansi(&mut self) -> Option<()> {
        self.pieces.recode(Encoding::Ansi)?;
        (self.s.enc, self.s.len) = (Encoding::Ansi, self.pieces.len());
        Some(())
    }

    pub fn line_of(&self, i: &Index, at: u64) -> Option<u64> { self.pieces.line_of(&|at, n| self.read_base(at, n), i, self.s.body, at) }
    pub fn line_start(&self, i: &Index, n: u64) -> Option<u64> { self.pieces.line_start(&|at, n| self.read_base(at, n), i, self.s.body, n) }

    /// All of the text; None if there isn't the memory (or it can't be read).
    pub fn text(&self) -> Option<Vec<u16>> {
        let mut t = Vec::new();
        t.try_reserve_exact((self.s.len - self.s.body) as usize / 2 + 1).ok()?;
        let mut at = self.s.body;
        while at < self.s.len {
            let n = (self.s.len - at).min(CHUNK as u64);
            t.extend(self.elements(at, n)?);
            at += n;
        }
        Some(t)
    }

    // ------------------------------------------------------------ the lock

    /// Before an edit: keep other programs from changing the file, and make
    /// sure none has.
    pub fn hold(&mut self) -> Result<(), Refused> {
        // A drive that was taken out, or a share that dropped, has ended the lock.
        if self.lock.as_ref().is_some_and(|l| l.read(0, 1).is_ok()) { return Ok(()); }
        self.lock = None;
        let Some(path) = self.path() else { return Ok(()) };
        let lock = text::File::lock(path).map_err(|e| if e == LoadError::InUse { Refused::InUse } else { Refused::Unreachable })?;
        let Some(now) = text::stamp(path) else { return Err(Refused::Unreachable) };
        if self.stamp != Some(now) { return Err(Refused::Changed); }
        self.lock = Some(lock);
        Ok(())
    }

    /// The file has all of the text: nothing to save.
    pub fn unedited(&self) -> bool { self.pieces.whole() && self.temp.is_none() }

    /// Let go of the file if there is nothing to save.
    pub fn release(&mut self) { if self.unedited() { self.lock = None; } }

    /// The file has another stamp, `now`. True if only its time can have
    /// changed, as it is locked still: the lock works, and is on that file.
    pub fn restamp(&mut self, now: Option<Stamp>) -> bool {
        let same = self.lock.as_ref().is_some_and(|l| l.read(0, 1).is_ok() && l.stamp() == now)
            && now.zip(self.stamp).is_some_and(|(now, was)| now.1 == was.1);
        if same { self.stamp = now; }
        same
    }

    /// Our save stopped partway, and the file couldn't be reached then, so
    /// nobody can tell whether another program has changed it since. The user
    /// has been asked, and goes on with it as it is `now`.
    pub fn accept(&mut self, now: Option<Stamp>) { if self.stamp.is_none() { self.stamp = now; } }

    /// As when the file's drive is taken out, or (`saving`) was during a save that stopped partway.
    #[cfg(test)]
    pub fn unplug(&mut self, saving: bool) {
        self.lock = Some(text::File::unplugged());
        if saving { (self.lock, self.stamp) = (None, None); }
    }

    // ------------------------------------------------------------ saving

    /// Whether saving in `enc` would lose characters. Goes through all of
    /// the text if that is another encoding.
    pub fn loses(&self, enc: Encoding) -> io::Result<bool> {
        if enc != Encoding::Ansi || text::acp_is_utf8() { return Ok(false); }
        if enc == self.s.enc { return Ok(self.pieces.loses()); }
        self.recode(enc, true, &mut [], &mut |_, _| Ok(()))
    }

    /// Write the document over its file, as `enc`. `told` is given the
    /// progress in percent. Gives the place up to which the file is as it was.
    /// `places` in the document are changed to where they are now.
    pub fn save(&mut self, enc: Encoding, places: &mut [u64], told: &mut dyn FnMut(u64)) -> Result<u64, Failed> {
        let Some(path) = self.path().map(|p| PathBuf::from(std::ffi::OsString::from_wide(&p[..p.len() - 1]))) else {
            return Err(Failed::Untouched("it has no file".into()));
        };
        let same = enc == self.s.enc;
        self.hold().map_err(|r| Failed::Untouched(r.why().into()))?;
        // Nothing to write, now that the file is known to be there as it was.
        if same && self.unedited() { self.lock = None; return Ok(self.s.len); }
        let (first, last) = if same { self.range() } else { (0, None) };
        let mut temp = Temp::new(&path, first, last)?;
        let mut moved = places.to_vec();
        let written = self.write(enc, first, last.unwrap_or(self.s.len), &mut temp.file, &mut moved, &mut |n| told(n / 2));
        let n = match written { Ok(n) => n, Err(e) => { temp.cancel(); return Err(e.into()); } };
        let mut temp = temp.finish()?;
        let len = if same { self.s.len } else { n };

        let mut f = match self.open_to_write(&path) {
            Ok(f) => f,
            Err(e) => {
                temp.delete();
                let _ = self.hold();
                return Err(e.into());
            }
        };
        let mut wrote = false;
        let done = copy_back(&mut f, &mut temp.file, first, n, len, &mut wrote, &mut |n| told(50 + n / 2));
        drop(f);
        let Err(e) = done else {
            self.saved_as(self.file.clone(), enc, len);
            temp.delete();
            places.copy_from_slice(&moved);
            return Ok(first);
        };
        let failed = if wrote {
            let part = |src: &Arc<Source>, at, len| Part { src: src.clone(), at, len };
            let mut parts = vec![part(&self.file, 0, first), part(&temp.source(), 0, n)];
            if let Some(last) = last { parts.push(part(&self.file, last, len - last)); }
            self.rebase(parts, enc, len);
            places.copy_from_slice(&moved);
            let path = temp.path.clone();
            // The one before, if that save failed too, isn't needed any more.
            if let Some(old) = self.temp.replace(temp) { old.delete(); }
            Failed::Partway { why: e.to_string(), temp: path, from: first }
        } else {
            temp.delete();
            e.into()
        };
        // Our own write has changed its time. None if it can't be reached now: see `accept`.
        self.lock = self.path().and_then(|p| text::File::lock(p).ok());
        self.stamp = self.path().and_then(text::stamp);
        Err(failed)
    }

    /// The file, for `copy_back`, in place of our lock on it.
    fn open_to_write(&mut self, path: &Path) -> io::Result<fs::File> {
        self.lock = None;
        let f = OpenOptions::new().write(true).share_mode(crate::ffi::FILE_SHARE_READ).open(path)?;
        // It was free for a moment.
        if self.path().and_then(text::stamp) != self.stamp { return Err(io::Error::other(Refused::Changed.why())); }
        Ok(f)
    }

    /// Write the document to another file, as `enc`, and make that its file.
    /// Gives the place up to which it is as the old one. `places` as in `save`.
    pub fn save_as(&mut self, path: &[u16], enc: Encoding, places: &mut [u64], told: &mut dyn FnMut(u64)) -> Result<u64, Failed> {
        self.hold().map_err(|r| Failed::Untouched(r.why().into()))?;
        let to = PathBuf::from(std::ffi::OsString::from_wide(path));
        let mut open = OpenOptions::new();
        open.write(true).share_mode(crate::ffi::FILE_SHARE_READ);
        let new = open.clone().create_new(true).open(&to);
        let is_new = new.is_ok();
        let mut moved = places.to_vec();
        // An old file loses its text here, so first see how much room the new one needs.
        let size = if enc == self.s.enc { Ok(self.s.len) } else {
            let mut n = 0;
            let counted = if is_new { Ok(false) } else { self.recode(enc, false, &mut [], &mut |b, _| { n += b.len() as u64; Ok(()) }) };
            counted.map(|_| n)
        };
        let written = new.or_else(|e| if e.kind() == io::ErrorKind::AlreadyExists { open.open(&to) } else { Err(e) }).and_then(|mut f| {
            let (size, was) = (size?, f.metadata()?.len());
            reserve(&f, size)?;
            let n = self.write(enc, 0, self.s.len, &mut f, &mut moved, told)
                .inspect_err(|_| if (&f).stream_position().is_ok_and(|at| at == 0) { let _ = f.set_len(was); })?;
            debug_assert!(is_new || n == size);
            f.set_len(n)?;
            flush(&f).map(|_| n)
        });
        match written {
            Ok(n) => {
                let same = if enc == self.s.enc { self.pieces.changed().0 } else { 0 };
                self.saved_as(Arc::new(Source::Disk(path.iter().copied().chain([0]).collect())), enc, n);
                places.copy_from_slice(&moved);
                Ok(same)
            }
            Err(e) => {
                if is_new { let _ = fs::remove_file(&to); }
                self.release();
                Err(e.into())
            }
        }
    }

    /// `file` has all of the document, `len` bytes in `enc`.
    fn saved_as(&mut self, file: Arc<Source>, enc: Encoding, len: u64) {
        self.rebase(whole(&file, len), enc, len);
        self.file = file;
        self.lock = None;
        self.stamp = self.path().and_then(text::stamp);
        if let Some(t) = self.temp.take() { t.delete(); }
    }

    /// The document as it is now is what `parts` hold.
    fn rebase(&mut self, parts: Vec<Part>, enc: Encoding, len: u64) {
        let body = if enc == self.s.enc { self.s.body } else { text::bom(enc).len() as u64 };
        self.s = Shape { enc, body, len };
        self.pieces.rebase(enc, len);
        self.parts = parts;
    }

    /// The bytes that differ from the file's own: from where, and to where
    /// if the file goes on from there as it is.
    fn range(&self) -> (u64, Option<u64>) {
        let (first, last) = self.pieces.changed();
        // The base may be only partly the file.
        let own = |p: Option<&Part>| p.is_some_and(|p| Arc::ptr_eq(&p.src, &self.file));
        let base = self.pieces.base_len();
        let head = if own(self.parts.first()) { self.parts[0].len } else { 0 };
        let tail = if own(self.parts.last()) { base - self.parts[self.parts.len() - 1].len } else { base };
        let last = if self.s.len == base { last.max(tail) } else { self.s.len };
        let first = first.min(head).min(last);
        (first, (last < self.s.len).then_some(last))
    }

    /// Write the document's bytes `from..to`, or in another encoding all of
    /// it, to `f`; how many bytes that is.
    fn write(&self, enc: Encoding, from: u64, to: u64, f: &mut fs::File, places: &mut [u64], told: &mut dyn FnMut(u64)) -> io::Result<u64> {
        let mut n = 0;
        let mut put = |b: &[u8], done: u64| {
            f.write_all(b)?;
            n += b.len() as u64;
            told(done * 100 / (to - from).max(1));
            Ok(())
        };
        if enc != self.s.enc {
            self.recode(enc, false, places, &mut put)?;
            return Ok(n);
        }
        let mut at = from;
        while at < to {
            let b = self.chunk(at, ((to - at) as usize).min(CHUNK))?;
            at += b.len() as u64;
            put(&b, at - from)?;
        }
        Ok(n)
    }

    /// Exactly `n` bytes of the document.
    fn chunk(&self, at: u64, n: usize) -> io::Result<Vec<u8>> {
        self.read()(at, n).filter(|b| b.len() == n).ok_or_else(|| io::Error::other("the file can't be read"))
    }

    /// Give `put` all of the document in `enc`, with its byte order mark, and
    /// how far through it that is; `places` as in `save`. True if characters
    /// were lost; with `check`, as soon as that is known.
    fn recode(&self, enc: Encoding, check: bool, places: &mut [u64], put: &mut dyn FnMut(&[u8], u64) -> io::Result<()>) -> io::Result<bool> {
        let bom = text::bom(enc).len();
        put(text::bom(enc), 0)?;
        let (mut at, mut done, mut lost, was) = (self.s.body, bom as u64, false, places.to_vec());
        places.fill(done);
        while at < self.s.len {
            let left = (self.s.len - at) as usize;
            // 4: at least a character more, to see whether the end cuts one.
            let b = self.chunk(at, left.min(CHUNK + 4))?;
            let mut n = if left <= CHUNK { left } else { whole_chars(&b, CHUNK, self.s.enc) };
            // Both halves of a character that ANSI has lost.
            if n < left && self.pieces.text(at, &b[..n]).last().is_some_and(|c| c & 0xFC00 == 0xD800) { n -= width(self.s.enc); }
            let encoded = |n: usize| text::encode(&self.pieces.text(at, &b[..n]), enc).ok_or(io::ErrorKind::OutOfMemory);
            let (out, l) = encoded(n)?;
            lost |= l;
            if lost && check { return Ok(true); }
            for (new, &old) in places.iter_mut().zip(&was).filter(|x| *x.1 >= at) {
                *new = done + if old < at + n as u64 { encoded((old - at) as usize)?.0.len() } else { out.len() } as u64 - bom as u64;
            }
            at += n as u64;
            done += (out.len() - bom) as u64;
            put(&out[bom..], at - self.s.body)?;
        }
        Ok(lost)
    }
}

#[cfg(test)]
thread_local! {
    /// What a test has left of the disk: no file can be made longer than this.
    pub static ROOM: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
}

/// Have room for `len` bytes in `f` before any of it is written over, so that
/// a full disk stops that while the file is still as it was. True if it is
/// longer now.
fn reserve(f: &fs::File, len: u64) -> io::Result<bool> {
    let was = f.metadata()?.len();
    if len <= was { return Ok(false); }
    #[cfg(test)]
    if len > ROOM.get() { return Err(io::ErrorKind::StorageFull.into()); }
    f.set_len(len).inspect_err(|_| { let _ = f.set_len(was); })?;
    Ok(true)
}

/// Copy the `n` bytes of `temp` over `f` from `first` on, and make it `len`
/// long. `wrote` once it may have changed anything.
fn copy_back(f: &mut fs::File, temp: &mut fs::File, first: u64, n: u64, len: u64, wrote: &mut bool, told: &mut dyn FnMut(u64)) -> io::Result<()> {
    let was = f.metadata()?.len();
    *wrote = reserve(f, len)?;
    temp.seek(SeekFrom::Start(0))?;
    f.seek(SeekFrom::Start(first))?;
    let (mut buf, mut at) = (vec![0; CHUNK], 0);
    while at < n {
        let k = temp.read(&mut buf[..((n - at) as usize).min(CHUNK)])?;
        if k == 0 { return Err(io::ErrorKind::UnexpectedEof.into()); }
        *wrote = true;
        f.write_all(&buf[..k])?;
        at += k as u64;
        told(at * 100 / n);
    }
    if len < was {
        f.set_len(len)?;
        *wrote = true;
    }
    // Before the temporary file goes.
    flush(f)
}

/// Have the disk write what it has of `f`. Not in the property test, for its hundreds of thousands of saves.
fn flush(f: &fs::File) -> io::Result<()> { if cfg!(test) { Ok(()) } else { f.sync_all() } }

/// About the first `n` bytes of `b`, which starts with a whole character and goes on after them, ending with one.
fn whole_chars(b: &[u8], n: usize, enc: Encoding) -> usize {
    if enc != Encoding::Ansi || text::acp_is_utf8() { return char_start(b, n, if enc == Encoding::Ansi { Encoding::Utf8 } else { enc }); }
    let mut i = 0;
    while i < n { i += if text::is_lead_byte(b[i]) { 2 } else { 1 }; }
    i.min(b.len())
}
