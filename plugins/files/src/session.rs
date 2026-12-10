//! The session file, `<name>.n7es`: pure, so it can be tested without a
//! window. All numbers are little-endian.
//!
//! ```text
//! "N7ES"  u32 version (1)  u32 count
//! count records:
//!   u32 flags (CURRENT, MODIFIED, HAS_STAMP, HAS_TEXT)  u32 encoding
//!   u64 stamp time  u64 stamp size  u64 selection start  u64 selection end  u64 top line
//!   u32 path length, then the path: UTF-16LE code units
//!   if HAS_TEXT: u64 text length, then the text: UTF-16LE code units
//! ```
//!
//! Text is kept as the edit control holds it, code unit for code unit, so
//! nothing is lost, unpaired surrogates included. A file with anything after
//! the last record, or too short for what it says it holds, is refused.

use std::io::{self, Write};

const MAGIC: &[u8; 4] = b"N7ES";
const VERSION: u32 = 1;

const CURRENT: u32 = 1;
const MODIFIED: u32 = 2;
const HAS_STAMP: u32 = 4;
const HAS_TEXT: u32 = 8;

/// One document of a session. `S` is `&[u16]` when writing and `&[u8]` (the
/// raw UTF-16LE bytes, see `units`) as parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rec<S> {
    /// Empty for Untitled.
    pub path: S,
    /// Kept for documents with unsaved changes and for Untitled ones.
    pub text: Option<S>,
    /// `n7e_plugin_api::ENCODING_*`.
    pub encoding: u32,
    /// The file's (last-write time, size) when the text was last in step with it.
    pub stamp: Option<(u64, u64)>,
    pub sel: (u64, u64),
    pub top: u64,
    /// The document shown.
    pub current: bool,
    pub modified: bool,
}

/// Write a session. `w` should be buffered: this makes many small writes.
pub fn write<W: Write>(w: &mut W, docs: &[Rec<&[u16]>]) -> io::Result<()> {
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    w.write_all(&(docs.len() as u32).to_le_bytes())?;
    for d in docs {
        let flags = if d.current { CURRENT } else { 0 } | if d.modified { MODIFIED } else { 0 }
            | if d.stamp.is_some() { HAS_STAMP } else { 0 } | if d.text.is_some() { HAS_TEXT } else { 0 };
        w.write_all(&flags.to_le_bytes())?;
        w.write_all(&d.encoding.to_le_bytes())?;
        let (time, size) = d.stamp.unwrap_or((0, 0));
        for n in [time, size, d.sel.0, d.sel.1, d.top] { w.write_all(&n.to_le_bytes())?; }
        let path_len = u32::try_from(d.path.len()).map_err(|_| io::Error::other("path too long"))?;
        w.write_all(&path_len.to_le_bytes())?;
        put_units(w, d.path)?;
        if let Some(t) = d.text {
            w.write_all(&(t.len() as u64).to_le_bytes())?;
            put_units(w, t)?;
        }
    }
    Ok(())
}

fn put_units<W: Write>(w: &mut W, s: &[u16]) -> io::Result<()> {
    let mut buf = [0u8; 8192];
    for chunk in s.chunks(buf.len() / 2) {
        for (i, c) in chunk.iter().enumerate() { buf[2 * i..2 * i + 2].copy_from_slice(&c.to_le_bytes()); }
        w.write_all(&buf[..chunk.len() * 2])?;
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a session file at all.
    NotASession,
    /// Written by a later n7e pad.
    NewerVersion,
    /// Cut short, or not what it says it is.
    Damaged,
}

/// Read a session. Its paths and texts are left as bytes in `b`, to be
/// turned into code units one at a time by `units`.
pub fn parse(b: &[u8]) -> Result<Vec<Rec<&[u8]>>, Error> {
    let mut r = Reader(b);
    if r.take(4).ok() != Some(&MAGIC[..]) { return Err(Error::NotASession); }
    match r.u32()? {
        VERSION => {}
        v if v > VERSION => return Err(Error::NewerVersion),
        _ => return Err(Error::Damaged),
    }
    let count = r.u32()?;
    // Pushed one by one: a damaged count mustn't reserve a huge Vec.
    let mut docs = Vec::new();
    for _ in 0..count {
        let flags = r.u32()?;
        let encoding = r.u32()?;
        let (time, size, s, e, top) = (r.u64()?, r.u64()?, r.u64()?, r.u64()?, r.u64()?);
        let path_len = r.u32()? as u64;
        let path = r.units(path_len)?;
        let text = if flags & HAS_TEXT != 0 { let n = r.u64()?; Some(r.units(n)?) } else { None };
        docs.push(Rec {
            path, text, encoding,
            stamp: (flags & HAS_STAMP != 0).then_some((time, size)),
            sel: (s, e), top,
            current: flags & CURRENT != 0,
            modified: flags & MODIFIED != 0,
        });
    }
    if !r.0.is_empty() { return Err(Error::Damaged); }
    Ok(docs)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: u64) -> Result<&'a [u8], Error> {
        if n > self.0.len() as u64 { return Err(Error::Damaged); }
        let (a, b) = self.0.split_at(n as usize);
        self.0 = b;
        Ok(a)
    }
    fn u32(&mut self) -> Result<u32, Error> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> Result<u64, Error> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn units(&mut self, n: u64) -> Result<&'a [u8], Error> { self.take(n.checked_mul(2).ok_or(Error::Damaged)?) }
}

/// UTF-16LE bytes as code units; None if there isn't the memory (a session
/// can hold big documents, and running out must not abort the editor).
pub fn units(b: &[u8]) -> Option<Vec<u16>> {
    let mut v = Vec::new();
    v.try_reserve_exact(b.len() / 2).ok()?;
    v.extend(b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
    Some(v)
}

/// The session's name from a file name: the part before `.n7es` (ASCII case
/// ignored); None for other files.
pub fn session_name(file: &[u16]) -> Option<&[u16]> {
    let ext: Vec<u16> = ".n7es".encode_utf16().collect();
    if file.len() <= ext.len() { return None; }
    let (stem, tail) = file.split_at(file.len() - ext.len());
    (lower(tail).eq(ext.iter().copied())).then_some(stem)
}

/// ASCII-lowercased UTF-16.
pub fn lower(s: &[u16]) -> impl Iterator<Item = u16> + '_ {
    s.iter().map(|&c| if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c })
}

/// The status-bar report after opening a session, from the file names of
/// documents whose files have gone and of those that couldn't be read (kept
/// in the session); empty if there is nothing to say.
pub fn report(missing: &[Vec<u16>], unreadable: &[Vec<u16>]) -> Vec<u16> {
    let mut s: Vec<u16> = Vec::new();
    for (head, names) in [("Not found, so not opened: ", missing), ("Couldn't be read, kept in the session: ", unreadable)] {
        if names.is_empty() { continue; }
        if !s.is_empty() { s.extend("; ".encode_utf16()); }
        s.extend(head.encode_utf16());
        for (i, n) in names.iter().enumerate() {
            if i > 0 { s.extend(", ".encode_utf16()); }
            s.extend_from_slice(n);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }

    fn bytes(docs: &[Rec<&[u16]>]) -> Vec<u8> {
        let mut v = Vec::new();
        write(&mut v, docs).unwrap();
        v
    }

    /// Parsed back into code units, for comparing with what was written.
    fn back(b: &[u8]) -> Vec<Rec<Vec<u16>>> {
        parse(b).unwrap().into_iter().map(|r| Rec {
            path: units(r.path).unwrap(), text: r.text.map(|t| units(t).unwrap()),
            encoding: r.encoding, stamp: r.stamp, sel: r.sel, top: r.top, current: r.current, modified: r.modified,
        }).collect()
    }

    fn sample() -> (Vec<u16>, Vec<u16>, Vec<u16>) {
        // An unpaired surrogate, a NUL-free CRLF and LF mix, and a lone CR.
        let mut text = w("draft\r\nline\nend\r");
        text.push(0xD800);
        text.extend(w("\u{1F600}x"));
        (w("C:\\a\\one.txt"), text, w("C:\\b\\two.log"))
    }

    #[test]
    fn round_trip() {
        let (p1, t, p2) = sample();
        let docs = [
            Rec { path: &p1[..], text: Some(&t[..]), encoding: 1, stamp: Some((132_000_000_000_000_000, 42)), sel: (3, 9), top: 7, current: false, modified: true },
            Rec { path: &[][..], text: Some(&t[..2]), encoding: 5, stamp: None, sel: (0, 0), top: 0, current: true, modified: true },
            Rec { path: &p2[..], text: None, encoding: 2, stamp: Some((u64::MAX, u64::MAX)), sel: (u64::MAX, 1), top: 99, current: false, modified: false },
            Rec { path: &p2[..], text: Some(&[][..]), encoding: 4, stamp: None, sel: (0, 0), top: 0, current: false, modified: true },
        ];
        let got = back(&bytes(&docs));
        assert_eq!(got.len(), docs.len());
        for (g, d) in got.iter().zip(&docs) {
            assert_eq!(g.path, d.path);
            assert_eq!(g.text.as_deref(), d.text);
            assert_eq!((g.encoding, g.stamp, g.sel, g.top, g.current, g.modified),
                       (d.encoding, d.stamp, d.sel, d.top, d.current, d.modified));
        }
    }

    #[test]
    fn empty_session() {
        assert_eq!(back(&bytes(&[])), []);
        assert_eq!(bytes(&[]), b"N7ES\x01\0\0\0\0\0\0\0");
    }

    #[test]
    fn every_cut_is_refused() {
        let (p1, t, _) = sample();
        let b = bytes(&[Rec { path: &p1[..], text: Some(&t[..]), encoding: 5, stamp: Some((1, 2)), sel: (1, 2), top: 3, current: true, modified: true }]);
        for n in 0..b.len() {
            assert!(parse(&b[..n]).is_err(), "cut at {n}");
        }
        let mut more = b.clone();
        more.push(0);
        assert_eq!(parse(&more), Err(Error::Damaged), "a byte too many");
    }

    #[test]
    fn foreign_and_newer_files() {
        assert_eq!(parse(b"hello world"), Err(Error::NotASession));
        assert_eq!(parse(b""), Err(Error::NotASession));
        assert_eq!(parse(b"N7ES\x02\0\0\0\0\0\0\0"), Err(Error::NewerVersion));
        assert_eq!(parse(b"N7ES\0\0\0\0\0\0\0\0"), Err(Error::Damaged), "version 0 is damage, not a later version");
        // A count far beyond what the file holds: refused, not allocated.
        assert_eq!(parse(b"N7ES\x01\0\0\0\xff\xff\xff\xff"), Err(Error::Damaged));
    }

    #[test]
    fn huge_lengths_are_refused() {
        let mut b = bytes(&[Rec { path: &[][..], text: Some(&[][..]), encoding: 5, stamp: None, sel: (0, 0), top: 0, current: false, modified: true }]);
        // The text length is the last 8 bytes: make it overflow when doubled.
        let n = b.len();
        b[n - 8..].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(parse(&b), Err(Error::Damaged));
        b[n - 8..].copy_from_slice(&(u64::MAX / 2).to_le_bytes());
        assert_eq!(parse(&b), Err(Error::Damaged));
    }

    /// Random bytes, and random damage to a good file, never panic.
    #[test]
    fn fuzz_never_panics() {
        let (p1, t, p2) = sample();
        let good = bytes(&[
            Rec { path: &p1[..], text: Some(&t[..]), encoding: 5, stamp: Some((1, 2)), sel: (1, 2), top: 3, current: true, modified: true },
            Rec { path: &p2[..], text: None, encoding: 1, stamp: None, sel: (0, 0), top: 0, current: false, modified: false },
        ]);
        // The knobs work as in the host's property tests (CLAUDE.md §6).
        let iters: usize = std::env::var("N7E_FUZZ_ITERS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000);
        let v = std::env::var("N7E_FUZZ_SEED").unwrap_or_default();
        let v = v.trim();
        let seed = if v.eq_ignore_ascii_case("random") {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
        } else if let Some(h) = v.strip_prefix("0x") {
            u64::from_str_radix(h, 16).expect("N7E_FUZZ_SEED")
        } else if !v.is_empty() {
            v.parse().expect("N7E_FUZZ_SEED")
        } else {
            0x9E37_79B9_7F4A_7C15
        };
        println!("fuzz_never_panics: N7E_FUZZ_SEED={seed:#x} iterations={iters}");
        // xorshift never leaves 0.
        let mut x = seed.max(1);
        let mut next = move || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x };
        for _ in 0..iters {
            let mut b = good.clone();
            for _ in 0..(next() % 4 + 1) {
                let i = (next() % b.len() as u64) as usize;
                b[i] = next() as u8;
            }
            if next() % 3 == 0 { b.truncate((next() % b.len() as u64) as usize); }
            if let Ok(docs) = parse(&b) {
                for d in docs { units(d.path).unwrap(); d.text.map(units); }
            }
            let junk: Vec<u8> = (0..next() % 64).map(|_| next() as u8).collect();
            let _ = parse(&junk);
        }
    }

    #[test]
    fn names() {
        assert_eq!(session_name(&w("work.n7es")), Some(&w("work")[..]));
        assert_eq!(session_name(&w("Work.N7ES")), Some(&w("Work")[..]));
        assert_eq!(session_name(&w("a.b.n7es")), Some(&w("a.b")[..]));
        assert_eq!(session_name(&w(".n7es")), None);
        assert_eq!(session_name(&w("work.tmp")), None);
        assert_eq!(session_name(&w("work.n7esx")), None);
    }

    #[test]
    fn open_report() {
        let r = |m: &[&str], u: &[&str]| String::from_utf16(&report(&m.iter().map(|s| w(s)).collect::<Vec<_>>(),
                                                                       &u.iter().map(|s| w(s)).collect::<Vec<_>>())).unwrap();
        assert_eq!(r(&[], &[]), "");
        assert_eq!(r(&["a.txt", "b.log"], &[]), "Not found, so not opened: a.txt, b.log");
        assert_eq!(r(&[], &["c.txt"]), "Couldn't be read, kept in the session: c.txt");
        assert_eq!(r(&["a.txt"], &["c.txt"]), "Not found, so not opened: a.txt; Couldn't be read, kept in the session: c.txt");
    }
}
