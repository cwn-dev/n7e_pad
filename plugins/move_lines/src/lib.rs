//! Move lines for n7e pad: `plugins\move_lines.dll`.
//!
//! Alt+Up and Alt+Down move the caret's line, or every line the selection
//! touches, up or down one line, keeping it selected, as one undo step.
//! Lines are the file's own (a wrapped line moves whole), each line break
//! stays as it was, and a last line with no break keeps having none.
//! Only the dedicated arrow keys count: Alt with the numeric keypad's arrows
//! types a character by its code.

use n7e_plugin_api::*;

#[link(name = "user32")]
extern "system" {
    fn GetKeyState(vk: i32) -> i16;
}

const WM_SYSKEYDOWN: u32 = 0x0104;
/// `WM_SYSKEYDOWN`'s lParam: an extended key (not the numeric keypad) with Alt down.
const EXTENDED: isize = 1 << 24;
const ALT: isize = 1 << 29;

static mut HOST: *const HostApi = core::ptr::null();

static PLUGIN: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Move lines"),
    on_message,
    on_document_loaded,
    shutdown,
    on_command: None,
    on_menu: None,
    on_closing: None,
    find_label: Utf8::EMPTY,
    find: None,
};

/// # Safety
/// `host` must outlive the plugin.
#[no_mangle]
pub unsafe extern "C" fn n7e_plugin_init(host: *const HostApi, api_version: u32) -> *const PluginApi {
    if host.is_null() || api_version != API_VERSION { return core::ptr::null(); }
    // Needs only the fields every host has, the ones before edit_window.
    if (*host).version != API_VERSION || ((*host).size as usize) < core::mem::offset_of!(HostApi, edit_window) {
        return core::ptr::null();
    }
    HOST = host;
    &PLUGIN
}

extern "C" fn on_message(m: u32, w: usize, l: isize, result: *mut isize) -> bool {
    use n7e_plugin_api::msg::{VK_CONTROL, VK_DOWN, VK_SHIFT, VK_UP};
    if m != WM_SYSKEYDOWN || l & (EXTENDED | ALT) != EXTENDED | ALT { return false; }
    let down = match w as i32 { VK_UP => false, VK_DOWN => true, _ => return false };
    if unsafe { GetKeyState(VK_SHIFT) < 0 || GetKeyState(VK_CONTROL) < 0 } { return false; }
    let h = unsafe { &*HOST };
    let mut p = Places { size: core::mem::size_of::<Places>() as u32, ..Default::default() };
    let part = h.size as usize >= core::mem::offset_of!(HostApi, line_at) && (h.places)(h.ctx, &mut p);
    unsafe { *result = 0 };
    let mut mv = moved(h, down);
    // The loaded part of a large file may end inside these lines, or the one
    // they change places with: then take them from the file.
    let whole = |m: &Move, n: usize, p: &Places| (m.start > 0 || p.from == p.start) && (m.end < n || p.to == p.end);
    let n = unsafe { (h.text)(h.ctx).as_slice() }.len();
    let loaded = |at: u64| p.from <= at && at <= p.to;
    if part && !(loaded(p.anchor) && loaded(p.caret) && mv.as_ref().is_some_and(|m| whole(m, n, &p))) {
        if !(h.reach)(h.ctx, p.anchor, p.caret) { return true; }
        // Now with a line more at either end, and another, to see that it is all of one.
        for _ in 0..2 {
            (h.places)(h.ctx, &mut p);
            if !(h.reach)(h.ctx, p.from.saturating_sub(1), p.to) { return true; }
        }
        (h.places)(h.ctx, &mut p);
        // A line too long for that stays.
        let n = unsafe { (h.text)(h.ctx).as_slice() }.len();
        mv = moved(h, down).filter(|m| whole(m, n, &p));
    }
    if let Some(mv) = mv {
        let (mut s, mut e) = (0, 0);
        (h.selection)(h.ctx, &mut s, &mut e);
        let backward = s != e && (h.caret)(h.ctx) == s;
        (h.replace)(h.ctx, mv.start, mv.end, Utf16::new(&mv.text));
        let (anchor, caret) = if backward { (mv.sel_end, mv.sel_start) } else { (mv.sel_start, mv.sel_end) };
        // Refused (a large file, or no memory), the selection stays as well.
        let now = unsafe { (h.text)(h.ctx).as_slice() };
        if now.get(mv.start..mv.end) == Some(&mv.text[..]) { (h.set_selection)(h.ctx, anchor, caret) }
    }
    // At the first or last line nothing moves, and the key does nothing else.
    true
}

/// The move of the selection's lines in the text the host gives.
fn moved(h: &HostApi, down: bool) -> Option<Move> {
    let (mut s, mut e) = (0, 0);
    (h.selection)(h.ctx, &mut s, &mut e);
    let t = unsafe { (h.text)(h.ctx).as_slice() };
    move_lines(t, s, e, down)
}

extern "C" fn on_document_loaded() {}
extern "C" fn shutdown() {}

/// Replace `start..end` with `text`, then select `sel_start..sel_end`.
#[derive(Debug, PartialEq)]
pub struct Move {
    pub start: usize,
    pub end: usize,
    pub text: Vec<u16>,
    pub sel_start: usize,
    pub sel_end: usize,
}

const CR: u16 = b'\r' as u16;
const LF: u16 = b'\n' as u16;

/// The length of the line break ending just before `p` (CRLF, LF or CR), or 0.
fn break_before(t: &[u16], p: usize) -> usize {
    match p.checked_sub(1).map(|i| t[i]) {
        Some(LF) if p >= 2 && t[p - 2] == CR => 2,
        Some(LF) | Some(CR) => 1,
        _ => 0,
    }
}

/// The length of the line break starting at `p`, or 0.
fn break_at(t: &[u16], p: usize) -> usize {
    match t.get(p) {
        Some(&CR) if t.get(p + 1) == Some(&LF) => 2,
        Some(&CR) | Some(&LF) => 1,
        _ => 0,
    }
}

fn line_start(t: &[u16], mut p: usize) -> usize {
    while p > 0 && t[p - 1] != LF && t[p - 1] != CR { p -= 1; }
    p
}

fn line_end(t: &[u16], mut p: usize) -> usize {
    while p < t.len() && t[p] != LF && t[p] != CR { p += 1; }
    p
}

/// Move the lines the selection `s..e` touches (`s <= e`) one line up or down.
/// A selection ending at the start of a line doesn't take that line along.
/// None at the first line (up) or the last (down), or out of memory.
pub fn move_lines(t: &[u16], s: usize, e: usize, down: bool) -> Option<Move> {
    // Never between the CR and LF of one line break.
    let whole = |p: usize| { let p = p.min(t.len()); if p > 0 && p < t.len() && t[p - 1] == CR && t[p] == LF { p - 1 } else { p } };
    let (s, e) = (whole(s), whole(e));
    let bs = line_start(t, s);
    // The block's last line: the one before `e` if `e` starts a line.
    let last = if e > s && e == line_start(t, e) { e - break_before(t, e) } else { e };
    let be = line_end(t, last.max(bs));
    let block = &t[bs..be];
    let (start, end, text, at, after) = if down {
        let b2 = break_at(t, be);
        if b2 == 0 { return None; }
        let ne = line_end(t, be + b2);
        let next = &t[be + b2..ne];
        let text = join(&[next, &t[be..be + b2], block])?;
        (bs, ne, text, bs + next.len() + b2, break_at(t, ne))
    } else {
        let b1 = break_before(t, bs);
        if b1 == 0 { return None; }
        let ps = line_start(t, bs - b1);
        let text = join(&[block, &t[bs - b1..bs], &t[ps..bs - b1]])?;
        (ps, be, text, ps, b1)
    };
    // The selection keeps its place in the block; one that took in the line
    // break after it takes in the break now after it.
    let sel_start = at + (s - bs);
    let sel_end = at + (e - bs).min(block.len() + after);
    Some(Move { start, end, text, sel_start, sel_end })
}

fn join(parts: &[&[u16]]) -> Option<Vec<u16>> {
    let mut v = Vec::new();
    v.try_reserve_exact(parts.iter().map(|p| p.len()).sum()).ok()?;
    for p in parts { v.extend_from_slice(p); }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply `move_lines` to `before`, where `[` and `]` mark the selection
    /// (one `|` for a caret), and give the text with the new selection marked.
    fn mv(before: &str, down: bool) -> Option<String> {
        let mut t: Vec<u16> = Vec::new();
        let (mut s, mut e) = (0, 0);
        for c in before.chars() {
            match c {
                '[' => s = t.len(),
                ']' => e = t.len(),
                '|' => { s = t.len(); e = t.len(); }
                _ => { let mut b = [0; 2]; t.extend_from_slice(c.encode_utf16(&mut b)); }
            }
        }
        let m = move_lines(&t, s, e, down)?;
        t.splice(m.start..m.end, m.text);
        let mut out = String::from_utf16(&t[..m.sel_start]).unwrap();
        if m.sel_start == m.sel_end { out.push('|'); } else {
            out.push('[');
            out += &String::from_utf16(&t[m.sel_start..m.sel_end]).unwrap();
            out.push(']');
        }
        out += &String::from_utf16(&t[m.sel_end..]).unwrap();
        Some(out)
    }

    #[test]
    fn caret_line() {
        assert_eq!(mv("a\nb|b\nc", false).as_deref(), Some("b|b\na\nc"));
        assert_eq!(mv("a\nb|b\nc", true).as_deref(), Some("a\nc\nb|b"));
        assert_eq!(mv("a\r\nb|b\r\nc\r\n", true).as_deref(), Some("a\r\nc\r\nb|b\r\n"));
        assert_eq!(mv("|\n\nx", true).as_deref(), Some("\n|\nx"));
    }

    #[test]
    fn ends_do_nothing() {
        assert_eq!(mv("a|a\nb", false), None);
        assert_eq!(mv("a\nb|b", true), None);
        assert_eq!(mv("a\nb|b\n", true).as_deref(), Some("a\n\nb|b"));
        assert_eq!(mv("|", true), None);
        assert_eq!(mv("|", false), None);
        assert_eq!(mv("[a\nb]", true), None);
    }

    #[test]
    fn last_line_without_a_break() {
        // The breaks stay where they are: the last line still has none.
        assert_eq!(mv("a\nb|", false).as_deref(), Some("b|\na"));
        assert_eq!(mv("a|\nb", true).as_deref(), Some("b\na|"));
    }

    #[test]
    fn selection() {
        assert_eq!(mv("x\na[a\nb]b\ny", false).as_deref(), Some("a[a\nb]b\nx\ny"));
        assert_eq!(mv("x\na[a\nb]b\ny", true).as_deref(), Some("x\ny\na[a\nb]b"));
        // Whole lines selected, ending at the next line's start: that line stays.
        assert_eq!(mv("x\n[a\nb\n]y\nz", true).as_deref(), Some("x\ny\n[a\nb\n]z"));
        assert_eq!(mv("x\n[a\nb\n]y\nz", false).as_deref(), Some("[a\nb\n]x\ny\nz"));
        // Moved to the end, the block has no break after it to keep selected.
        assert_eq!(mv("[a\n]y", true).as_deref(), Some("y\n[a]"));
        assert_eq!(mv("[a\r\n]y\r\n", true).as_deref(), Some("y\r\n[a\r\n]"));
    }

    #[test]
    fn mixed_breaks_stay_in_place() {
        assert_eq!(mv("a\r\nb\nc|\rd", false).as_deref(), Some("a\r\nc|\nb\rd"));
        assert_eq!(mv("a\r\nb\nc|\rd", true).as_deref(), Some("a\r\nb\nd\rc|"));
    }

    #[test]
    fn up_then_down_gives_back_the_text() {
        let t: Vec<u16> = "one\r\ntwo\nthree\rfour\r\n".encode_utf16().collect();
        for s in 0..=t.len() {
            for e in s..=t.len() {
                for down in [false, true] {
                    let Some(m) = move_lines(&t, s, e, down) else { continue };
                    let mut u = t.clone();
                    u.splice(m.start..m.end, m.text.iter().copied());
                    assert_eq!(u.len(), t.len());
                    let back = move_lines(&u, m.sel_start, m.sel_end, !down).expect("moves back");
                    u.splice(back.start..back.end, back.text);
                    assert_eq!(u, t, "{s}..{e} down={down}");
                }
            }
        }
    }
}
