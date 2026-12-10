//! The Files menu for n7e pad: `plugins\files.dll`.
//!
//! The host keeps the open documents (File > Open adds one, File > Close
//! closes one); this plugin lists them in a menu of its own, which it fills
//! in each time it opens, and shows the one chosen. Its first item is the
//! host's own Ctrl+Tab command, which goes back to the last document shown.

use core::ptr::null;
use n7e_plugin_api::*;

/// HWND, HMENU.
type H = isize;

#[link(name = "user32")]
extern "system" {
    fn AppendMenuW(m: H, flags: u32, id: usize, s: *const u16) -> i32;
    fn DeleteMenu(m: H, pos: u32, flags: u32) -> i32;
    fn GetMenuItemCount(m: H) -> i32;
}
const MF_STRING: u32 = 0;
const MF_GRAYED: u32 = 1;
const MF_CHECKED: u32 = 8;
const MF_BYPOSITION: u32 = 0x400;
const MF_SEPARATOR: u32 = 0x800;

/// Ids the host gave the menu: `FIRST + i` shows document `i`.
const IDS: usize = 256;

// Everything runs on the UI thread, inside the host's callbacks.
static mut HOST: *const HostApi = null();
static mut FIRST: u32 = 0;
static mut ADDED: bool = false;

static PLUGIN: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Files menu"),
    on_message,
    on_document_loaded,
    shutdown,
    on_command: Some(on_command),
    on_menu: Some(on_menu),
};

/// # Safety
/// `host` must be null or point to a `HostApi` that outlives the plugin.
#[no_mangle]
pub unsafe extern "C" fn n7e_plugin_init(host: *const HostApi, api_version: u32) -> *const PluginApi {
    if host.is_null() || api_version != API_VERSION { return null(); }
    // Needs the documents and `add_menu`, the last field.
    let need = core::mem::offset_of!(HostApi, add_menu) + core::mem::size_of::<usize>();
    if (*host).version != API_VERSION || ((*host).size as usize) < need { return null(); }
    HOST = host;
    &PLUGIN
}

fn host() -> &'static HostApi { unsafe { &*HOST } }

extern "C" fn on_message(_: u32, _: usize, _: isize, _: *mut isize) -> bool { false }
extern "C" fn shutdown() {}

/// The first document: host functions can't be called from `n7e_plugin_init`.
extern "C" fn on_document_loaded() {
    unsafe {
        if ADDED { return; }
        ADDED = true;
        let title: Vec<u16> = "F&iles".encode_utf16().collect();
        let mut first = 0;
        (host().add_menu)(host().ctx, Utf16::new(&title), &mut first);
        FIRST = first;
    }
}

extern "C" fn on_command(id: u32) {
    let h = host();
    (h.switch_doc)(h.ctx, id as usize);
}

extern "C" fn on_menu(menu: *mut core::ffi::c_void) {
    let h = host();
    let m = menu as H;
    let n = (h.doc_count)(h.ctx);
    let cur = (h.doc_current)(h.ctx);
    // shortcut: lists the first 256 documents (the ids the host gave), enough
    // for a menu; a "More..." dialog if anyone opens more.
    let docs: Vec<(Vec<u16>, bool)> = (0..n.min(IDS))
        .map(|i| (unsafe { (h.doc_path)(h.ctx, i).as_slice() }.to_vec(), (h.doc_modified)(h.ctx, i)))
        .collect();
    let docs: Vec<(&[u16], bool)> = docs.iter().map(|(p, m)| (&p[..], *m)).collect();
    unsafe {
        while GetMenuItemCount(m) > 0 && DeleteMenu(m, 0, MF_BYPOSITION) != 0 {}
        let last = z("&Last Document\tCtrl+Tab");
        AppendMenuW(m, MF_STRING | if n < 2 { MF_GRAYED } else { 0 }, CMD_LAST_DOC as usize, last.as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, null());
        for (i, mut l) in labels(&docs).into_iter().enumerate() {
            l.push(0);
            let flags = MF_STRING | if i == cur { MF_CHECKED } else { 0 };
            AppendMenuW(m, flags, FIRST as usize + i, l.as_ptr());
        }
    }
}

fn z(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

/// The file name: what follows the last `\` or `/`.
fn name(path: &[u16]) -> &[u16] {
    match path.iter().rposition(|&c| c == b'\\' as u16 || c == b'/' as u16) {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

fn same_name(a: &[u16], b: &[u16]) -> bool {
    let low = |c: u16| if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c };
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| low(x) == low(y))
}

/// Menu text for each document (path, modified): `&1 name.txt`, ` *` when
/// modified, the full path when another open file has the same name,
/// "Untitled" for a document with no file. `&` is doubled so it shows.
pub fn labels(docs: &[(&[u16], bool)]) -> Vec<Vec<u16>> {
    docs.iter().enumerate().map(|(i, &(path, modified))| {
        let n = name(path);
        let shared = !path.is_empty() && docs.iter().filter(|d| !d.0.is_empty() && same_name(name(d.0), n)).count() > 1;
        let shown: Vec<u16> = if path.is_empty() { "Untitled".encode_utf16().collect() } else if shared { path.to_vec() } else { n.to_vec() };
        let mut l: Vec<u16> = if i < 9 { format!("&{} ", i + 1) } else { format!("{} ", i + 1) }.encode_utf16().collect();
        for c in shown {
            if c == b'&' as u16 { l.push(c); }
            l.push(c);
        }
        if modified { l.extend(" *".encode_utf16()); }
        l
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
    fn run(docs: &[(&str, bool)]) -> Vec<String> {
        let paths: Vec<Vec<u16>> = docs.iter().map(|d| w(d.0)).collect();
        let docs: Vec<(&[u16], bool)> = paths.iter().zip(docs).map(|(p, d)| (&p[..], d.1)).collect();
        labels(&docs).iter().map(|l| String::from_utf16(l).unwrap()).collect()
    }

    #[test]
    fn names_numbers_and_marks() {
        assert_eq!(run(&[("C:\\a\\one.txt", false), ("", true), ("C:\\b\\two.log", true)]),
                   ["&1 one.txt", "&2 Untitled *", "&3 two.log *"]);
    }

    #[test]
    fn same_name_shows_the_path() {
        assert_eq!(run(&[("C:\\a\\x.txt", false), ("D:\\b\\X.TXT", false), ("C:\\y.txt", false), ("", false), ("", false)]),
                   ["&1 C:\\a\\x.txt", "&2 D:\\b\\X.TXT", "&3 y.txt", "&4 Untitled", "&5 Untitled"]);
    }

    #[test]
    fn ampersands_are_doubled() {
        assert_eq!(run(&[("C:\\R&D\\a&b.txt", false)]), ["&1 a&&b.txt"]);
        assert_eq!(run(&[("C:\\R&D\\a.txt", false), ("C:\\x\\a.txt", false)]), ["&1 C:\\R&&D\\a.txt", "&2 C:\\x\\a.txt"]);
    }

    #[test]
    fn tenth_and_later_have_no_access_key() {
        let docs: Vec<(String, bool)> = (0..11).map(|i| (format!("C:\\{}.txt", i), false)).collect();
        let docs: Vec<(&str, bool)> = docs.iter().map(|(p, m)| (p.as_str(), *m)).collect();
        let l = run(&docs);
        assert_eq!(l[8], "&9 8.txt");
        assert_eq!(l[9], "10 9.txt");
        assert_eq!(l[10], "11 10.txt");
    }

    #[test]
    fn forward_slashes_and_bare_names() {
        assert_eq!(run(&[("C:/a/b.txt", false), ("c.txt", false)]), ["&1 b.txt", "&2 c.txt"]);
    }
}
