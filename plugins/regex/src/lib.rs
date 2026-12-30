//! Regex mode for n7e pad's Find and Replace: `plugins\regex.dll`.
//!
//! The plugin offers the host a search mode (`PluginApi::find_label` and
//! `find`): the host adds a "Regex mode" check box to the Find and Replace
//! dialogs and, while it is ticked, asks `find` for every match. `engine.rs`
//! is the regular expression engine; this file only adapts it to the ABI.

mod engine;
#[cfg(test)]
mod tests;

use engine::Regex;
use n7e_plugin_api::*;
use std::sync::Mutex;

static PLUGIN: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Regex mode"),
    on_message,
    on_document_loaded,
    shutdown,
    on_command: None,
    on_menu: None,
    on_closing: None,
    find_label: Utf8::new("Re&gex mode"),
    find: Some(find),
};

/// # Safety
/// `host` must outlive the plugin.
#[no_mangle]
pub unsafe extern "C" fn n7e_plugin_init(host: *const HostApi, api_version: u32) -> *const PluginApi {
    // Uses no host function: the host calls `find`.
    if host.is_null() || api_version != API_VERSION || (*host).version != API_VERSION { return core::ptr::null(); }
    &PLUGIN
}

extern "C" fn on_message(_: u32, _: usize, _: isize, _: *mut isize) -> bool { false }
extern "C" fn on_document_loaded() {}
extern "C" fn shutdown() {}

/// The last pattern compiled, kept for the next call: Replace All asks once
/// per match. `out` holds the text `FindResult::text` points into.
struct Cache {
    pattern: Vec<u16>,
    icase: bool,
    regex: Result<Regex, engine::Error>,
    out: Vec<u16>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

extern "C" fn find(q: *const FindQuery, r: *mut FindResult) -> u32 {
    if q.is_null() || r.is_null() || unsafe { (*q).size as usize } < core::mem::size_of::<FindQuery>() { return FIND_NONE; }
    let (q, r) = unsafe { (&*q, &mut *r) };
    let (t, pattern, repl) = unsafe { (q.text.as_slice(), q.pattern.as_slice(), q.replacement.as_slice()) };
    let icase = q.flags & FIND_MATCH_CASE == 0;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if !cache.as_ref().is_some_and(|c| c.pattern == pattern && c.icase == icase) {
        *cache = Some(Cache { pattern: pattern.to_vec(), icase, regex: Regex::new(pattern, icase), out: Vec::new() });
    }
    let Cache { regex, out, .. } = cache.as_mut().unwrap();
    out.clear();
    let re = match regex {
        Ok(re) => re,
        Err(e) => {
            out.extend(format!("Invalid regular expression: {}.", e.0).encode_utf16());
            r.text = Utf16::new(out);
            return FIND_BAD_PATTERN;
        }
    };
    let replace = q.flags & FIND_REPLACE != 0;
    let n = if replace { re.slots() } else { 2 };
    let not_empty = q.flags & FIND_NOT_EMPTY != 0;
    let m = if q.flags & FIND_DOWN == 0 { re.find_back(t, q.from, n) } else if q.flags & FIND_PARTIAL == 0 { re.find(t, q.from, not_empty, n) } else {
        match re.find_part(t, q.from, not_empty, n) {
            Ok(m) if !t.is_empty() => Some(m),
            m => { r.start = m.err().unwrap_or(0); return FIND_MORE; }
        }
    };
    let Some(m) = m else { return FIND_NONE };
    if replace { engine::expand(repl, t, &m, out); }
    r.start = m[0];
    r.end = m[1];
    r.text = Utf16::new(out);
    FIND_FOUND
}
