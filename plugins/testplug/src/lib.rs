//! A plugin for the end-to-end tests (`tests/gui.rs`), never shipped.
//!
//! What it does depends on `N7E_TESTPLUG`, read when the host loads it:
//! - `refuse`: `n7e_plugin_init` returns null.
//! - `old`: returns a `PluginApi` with the wrong version.
//! - `short`: returns a `PluginApi` whose `size` is too small.
//! - `v1`: loads, with a `PluginApi` as small as before `on_command` was added.
//! - anything else: loads, and turns every typed `!` into `?`, so a test can
//!   see that messages reach a plugin and that plugins run in load order.
//!   A typed `^` puts "all" in place of what `HostApi::text` gives, as a
//!   plugin would that has never heard of large files.

use n7e_plugin_api::msg::WM_CHAR;
use n7e_plugin_api::*;

static mut HOST: *const HostApi = core::ptr::null();

const API: PluginApi = PluginApi {
    size: core::mem::size_of::<PluginApi>() as u32,
    version: API_VERSION,
    name: Utf8::new("Test plugin"),
    on_message,
    on_document_loaded,
    shutdown,
    on_command: None,
    on_menu: None,
    on_closing: None,
    find_label: Utf8::EMPTY,
    find: None,
};
static GOOD: PluginApi = API;
static OLD: PluginApi = PluginApi { version: API_VERSION + 1000, ..API };
static SHORT: PluginApi = PluginApi { size: 8, ..API };
static V1: PluginApi = PluginApi { size: core::mem::offset_of!(PluginApi, on_command) as u32, ..API };

/// # Safety
/// `host` must outlive the plugin.
#[no_mangle]
pub unsafe extern "C" fn n7e_plugin_init(host: *const HostApi, _api_version: u32) -> *const PluginApi {
    HOST = host;
    match std::env::var("N7E_TESTPLUG").as_deref() {
        Ok("refuse") => core::ptr::null(),
        Ok("old") => &OLD,
        Ok("short") => &SHORT,
        Ok("v1") => &V1,
        _ => &GOOD,
    }
}

extern "C" fn on_message(m: u32, w: usize, _l: isize, result: *mut isize) -> bool {
    if m == WM_CHAR && w == b'!' as usize {
        let h = unsafe { &*HOST };
        (h.call_edit)(h.ctx, WM_CHAR, b'?' as usize, 0);
        unsafe { *result = 0 };
        return true;
    }
    if m == WM_CHAR && w == b'^' as usize {
        let h = unsafe { &*HOST };
        let n = (h.text)(h.ctx).len;
        let all: Vec<u16> = "all".encode_utf16().collect();
        (h.replace)(h.ctx, 0, n, Utf16::new(&all));
        unsafe { *result = 0 };
        return true;
    }
    false
}

extern "C" fn on_document_loaded() {}
extern "C" fn shutdown() {}
