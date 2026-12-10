//! The plugin ABI of n7e pad.
//!
//! n7e pad loads every `plugins\*.dll` next to `n7e_pad.exe` at startup. A
//! plugin is a DLL that exports one C function:
//!
//! ```c
//! const PluginApi *n7e_plugin_init(const HostApi *host, uint32_t api_version);
//! ```
//!
//! It returns a pointer to a `PluginApi` that stays valid until the process
//! exits, or null to refuse to load (for example on a version it doesn't know).
//!
//! Only C types cross the boundary, because Rust has no stable ABI: a plugin
//! can be written in Rust, C, Zig or anything else that can export a C
//! function. The rules:
//!
//! - **Versions.** Both structs start with `size` and `version`. The host
//!   skips a plugin whose `version` differs from its own [`API_VERSION`] or
//!   whose `size` is too small for the fields every plugin has; a plugin
//!   should do the same with the `HostApi` it is given. Fields marked "added
//!   later" are used only when `size` covers them.
//! - **Memory.** Neither side frees the other's memory. Strings cross as
//!   (pointer, length) pairs and the receiver copies what it wants to keep.
//! - **Threads.** Everything happens on the UI thread. Host functions may only
//!   be called from inside a callback.
//! - **Re-entrancy.** The host never calls a plugin back while one of its
//!   callbacks is running, even if a host function it calls shows a dialog.
//! - **Keystrokes.** `on_message` only sees messages sent to the edit control
//!   from outside it. The control sends itself messages too (`WM_PASTE` for
//!   Ctrl+V); those never reach plugins.
//! - **Crashes.** A plugin runs in the editor's process with no sandbox. If it
//!   crashes or panics, the editor goes down with it.
#![no_std]

use core::ffi::c_void;

/// The ABI version described by this crate. Bumped on any incompatible change.
pub const API_VERSION: u32 = 1;

/// UTF-16 text: `len` code units at `ptr`, not NUL-terminated.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Utf16 {
    pub ptr: *const u16,
    pub len: usize,
}

impl Utf16 {
    pub const EMPTY: Utf16 = Utf16 { ptr: core::ptr::null(), len: 0 };
    pub const fn new(s: &[u16]) -> Utf16 { Utf16 { ptr: s.as_ptr(), len: s.len() } }
    /// # Safety
    /// `ptr` must point to `len` readable code units for the lifetime chosen.
    pub unsafe fn as_slice<'a>(self) -> &'a [u16] {
        if self.ptr.is_null() || self.len == 0 { &[] } else { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// UTF-8 text: `len` bytes at `ptr`, not NUL-terminated.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Utf8 {
    pub ptr: *const u8,
    pub len: usize,
}

impl Utf8 {
    pub const fn new(s: &str) -> Utf8 { Utf8 { ptr: s.as_ptr(), len: s.len() } }
    /// # Safety
    /// `ptr` must point to `len` readable bytes for the lifetime chosen.
    pub unsafe fn as_slice<'a>(self) -> &'a [u8] {
        if self.ptr.is_null() || self.len == 0 { &[] } else { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// `HostApi::scroll` kinds.
pub const SCROLL_LINES: u32 = 0;
/// Put the caret's line in the middle of the window.
pub const SCROLL_CENTER: u32 = 1;
/// Put the caret's line at the top of the window.
pub const SCROLL_TOP: u32 = 2;
/// Put the caret's line at the bottom of the window.
pub const SCROLL_BOTTOM: u32 = 3;

/// `HostApi::set_caret` shapes.
pub const CARET_BAR: u32 = 0;
/// A block one character cell wide.
pub const CARET_BLOCK: u32 = 1;

/// `HostApi::set_status` flag: this text is a prompt the user is typing into.
/// With the status bar hidden, the host shows it in the title bar instead.
pub const STATUS_PROMPT: u32 = 1;

/// What the host offers a plugin. Positions are UTF-16 indices into the text.
#[repr(C)]
pub struct HostApi {
    /// `size_of::<HostApi>()` as the host was built.
    pub size: u32,
    pub version: u32,
    /// Pass this back as the first argument of every function below.
    pub ctx: *mut c_void,

    // ---- read
    /// The whole document. Valid only until the plugin changes the text or
    /// its callback returns, whichever comes first.
    pub text: extern "C" fn(ctx: *mut c_void) -> Utf16,
    /// The caret position (the moving end of the selection).
    pub caret: extern "C" fn(ctx: *mut c_void) -> usize,
    /// The selection as (start, end), start <= end.
    pub selection: extern "C" fn(ctx: *mut c_void, start: *mut usize, end: *mut usize),
    /// The document's line ending: CRLF, LF or CR. Valid for the callback.
    pub line_ending: extern "C" fn(ctx: *mut c_void) -> Utf16,
    /// How many whole lines the window shows at the current font and zoom.
    pub visible_lines: extern "C" fn(ctx: *mut c_void) -> usize,

    // ---- change
    /// Replace `[start, end)` with `text` as one undoable step (or part of
    /// the open group's, see `undo_group`). The caret ends up after the new text.
    pub replace: extern "C" fn(ctx: *mut c_void, start: usize, end: usize, text: Utf16),
    /// Select from `anchor` to `caret` (equal values just place the caret)
    /// and scroll the caret into view.
    pub set_selection: extern "C" fn(ctx: *mut c_void, anchor: usize, caret: usize),
    /// Undo the last step. The host keeps many (Edit > Undo); a host without
    /// `redo` had the edit control's single level, where a second undo redoes.
    pub undo: extern "C" fn(ctx: *mut c_void),
    /// Save as File > Save does (may show dialogs). Returns true if saved.
    pub save: extern "C" fn(ctx: *mut c_void) -> bool,
    /// Close the window as File > Exit does; `discard` drops unsaved changes
    /// without asking.
    pub close: extern "C" fn(ctx: *mut c_void, discard: bool),
    /// `SCROLL_LINES` scrolls by `lines`; the others ignore it.
    pub scroll: extern "C" fn(ctx: *mut c_void, kind: u32, lines: isize),
    /// Turn word wrap on or off.
    pub set_wrap: extern "C" fn(ctx: *mut c_void, on: bool),

    // ---- show
    /// Show text in the first status-bar part (copied). `flags`: `STATUS_PROMPT`.
    pub set_status: extern "C" fn(ctx: *mut c_void, text: Utf16, flags: u32),
    /// `CARET_BAR` or `CARET_BLOCK`. The host keeps the shape when the edit
    /// control recreates its caret (focus, font and zoom changes).
    pub set_caret: extern "C" fn(ctx: *mut c_void, shape: u32),

    // ---- pass through
    /// Handle a message as if no plugin had seen it, n7e pad's own handling
    /// included (Ctrl+Backspace deletes a word), and return the result. Use it
    /// to type a key (`WM_CHAR`) or to act after the control has handled a
    /// message.
    pub call_edit: extern "C" fn(ctx: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize,

    // ---- added later: check `size` before using these
    /// The edit control's window (an `HWND`), for drawing in it. Word Wrap
    /// replaces the control, so ask again in each callback. Messages sent to
    /// it reach n7e pad and the plugins, unless sent from inside a callback.
    pub edit_window: extern "C" fn(ctx: *mut c_void) -> *mut c_void,
    /// Redo the step the last `undo` undid, if nothing has changed since.
    pub redo: extern "C" fn(ctx: *mut c_void),
    /// `open` true: from now on every change, the plugin's own and the user's
    /// typing alike, joins one undo step, until it is called with `open`
    /// false. Use it to make a command and the typing after it come out as
    /// one step, as Vim's `cw` does. Groups don't nest. The host also ends the
    /// group on undo and redo and when a document is opened or created, and
    /// Save starts a new step within it.
    pub undo_group: extern "C" fn(ctx: *mut c_void, open: bool),

    // ---- documents (added later: check `size`). A window holds several
    // documents and shows one, the current one, which every function above
    // works on. Indices run from 0 in the order they were opened, and change
    // when one is closed: ask again in each callback.
    /// How many documents are open (at least 1).
    pub doc_count: extern "C" fn(ctx: *mut c_void) -> usize,
    /// The index of the document shown.
    pub doc_current: extern "C" fn(ctx: *mut c_void) -> usize,
    /// Document `i`'s full path; empty for Untitled or an index out of range.
    /// Valid until the callback returns.
    pub doc_path: extern "C" fn(ctx: *mut c_void, i: usize) -> Utf16,
    /// Document `i` has unsaved changes.
    pub doc_modified: extern "C" fn(ctx: *mut c_void, i: usize) -> bool,
    /// Show document `i`. Plugins hear `on_document_loaded` once the callback returns.
    pub switch_doc: extern "C" fn(ctx: *mut c_void, i: usize),
    /// Add a menu titled `title` to the menu bar, before Help, and return it
    /// (an `HMENU`; null if none could be made). Fill it with `AppendMenuW`,
    /// giving items ids from `*first_id` to `*first_id + 255`: choosing one
    /// calls `on_command` with the id less `*first_id`. Other ids may be the
    /// host's own commands, such as `CMD_LAST_DOC`. The host calls `on_menu`
    /// before showing it, and before showing a submenu put in it. Call it from a
/// callback, not from `n7e_plugin_init`.
    pub add_menu: extern "C" fn(ctx: *mut c_void, title: Utf16, first_id: *mut u32) -> *mut c_void,

    // ---- a document's state, and opening and closing documents (added
    // later: check `size`), for keeping sessions.
    /// Document `i`'s whole text. Valid until the plugin changes any text or
    /// its callback returns, whichever comes first. A null `ptr` means it
    /// couldn't be read (an empty document has a non-null `ptr`).
    pub doc_text: extern "C" fn(ctx: *mut c_void, i: usize) -> Utf16,
    /// Document `i`'s encoding, an `ENCODING_*` value (what Save would write).
    pub doc_encoding: extern "C" fn(ctx: *mut c_void, i: usize) -> u32,
    /// Document `i`'s file as last loaded, saved or asked about (see `Stamp`).
    /// False, leaving `*stamp` alone, for Untitled or a file that couldn't be read.
    pub doc_stamp: extern "C" fn(ctx: *mut c_void, i: usize, stamp: *mut Stamp) -> bool,
    /// Document `i`'s selection as (anchor, caret), the caret being the end
    /// that moves, and the first line in view. Null pointers are skipped.
    pub doc_selection_top: extern "C" fn(ctx: *mut c_void, i: usize, anchor: *mut usize, caret: *mut usize, top: *mut usize),
    /// Open a document beside the others (or in place of an empty, unchanged
    /// Untitled one) and show it; see `OpenDoc`. Returns its index, or
    /// `usize::MAX` if it couldn't be opened, quietly: no message is shown.
    /// A file to load that is already open is shown, and its index returned,
    /// as it is; a document given its text always gets an index of its own.
    pub open_doc: extern "C" fn(ctx: *mut c_void, doc: *const OpenDoc) -> usize,
    /// Close every document, leaving one empty Untitled. `discard` false asks
    /// about each with unsaved changes first, as closing the window does, and
    /// returns false, closing nothing, if the user cancels. `discard` true
    /// drops unsaved changes without asking.
    pub close_all: extern "C" fn(ctx: *mut c_void, discard: bool) -> bool,
}

/// A file's last-write time (a `FILETIME` as one number) and size in bytes,
/// as the host compares them to notice another program's change.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Stamp {
    pub time: u64,
    pub size: u64,
}

/// What `HostApi::open_doc` opens.
#[repr(C)]
pub struct OpenDoc {
    /// `size_of::<OpenDoc>()` as the plugin was built.
    pub size: u32,
    /// The full path; empty for Untitled.
    pub path: Utf16,
    /// The text to show. With `modified` false and a path, an empty `text`
    /// means load the file: then `encoding` is used if the file's stamp is
    /// still `stamp`, and otherwise detected afresh, and a file that can't be
    /// read fails the call.
    pub text: Utf16,
    /// An `ENCODING_*` value; `ENCODING_DETECT` (or an unknown one) means UTF-8
    /// for text given here.
    pub encoding: u32,
    /// The file's stamp when `text` was last in step with it. Once shown, the
    /// document asks about the file if it has changed since, as for any
    /// change another program makes. Ignored unless `has_stamp`.
    pub has_stamp: bool,
    pub stamp: Stamp,
    /// The text has unsaved changes (the title shows `*`).
    pub modified: bool,
    /// The selection to restore, from `anchor` to `caret` (the end that
    /// moves), and the first line to scroll into view.
    pub anchor: usize,
    pub caret: usize,
    pub top: usize,
}

/// Encodings, numbered as in the Open and Save As dialogs' Encoding box.
pub const ENCODING_DETECT: u32 = 0;
pub const ENCODING_ANSI: u32 = 1;
pub const ENCODING_UTF16LE: u32 = 2;
pub const ENCODING_UTF16BE: u32 = 3;
pub const ENCODING_UTF8_BOM: u32 = 4;
pub const ENCODING_UTF8: u32 = 5;

/// A host command a plugin's menu item can carry: show the last document
/// shown (Ctrl+Tab).
pub const CMD_LAST_DOC: u32 = 1004;

/// What a plugin offers the host.
#[repr(C)]
pub struct PluginApi {
    /// `size_of::<PluginApi>()` as the plugin was built.
    pub size: u32,
    pub version: u32,
    /// Shown in Help > About.
    pub name: Utf8,
    /// A message sent to the edit control from outside it. Return true if
    /// handled, with `*result` set; false lets later plugins and then the
    /// edit control handle it.
    pub on_message: extern "C" fn(msg: u32, wparam: usize, lparam: isize, result: *mut isize) -> bool,
    /// A document was opened or created, or another one is now shown (also
    /// called once after loading).
    pub on_document_loaded: extern "C" fn(),
    /// The window is closing, or the Windows session is ending. Called once;
    /// the host calls the plugin for nothing after it.
    pub shutdown: extern "C" fn(),

    // ---- added later: the host checks `size` before using these
    /// An item of a menu from `HostApi::add_menu` was chosen: its id less `first_id`.
    pub on_command: Option<extern "C" fn(id: u32)>,
    /// A menu from `HostApi::add_menu` (an `HMENU`), or a submenu directly in
    /// one, is about to be shown.
    pub on_menu: Option<extern "C" fn(menu: *mut c_void)>,
    /// The user is closing the window, or the Windows session is ending.
    /// Return true to have the host close without asking to save unsaved
    /// changes, which a plugin may do only once it has put every unsaved
    /// change somewhere safe (a session file written to disk). The first
    /// plugin to return true ends the round; with none, the host asks as usual.
    pub on_closing: Option<extern "C" fn() -> bool>,
}

// The host and plugins keep these in statics; they only hold pointers to
// static data and functions, and are used on one thread.
unsafe impl Sync for HostApi {}
unsafe impl Sync for PluginApi {}

/// The exported entry point's name, NUL-terminated for `GetProcAddress`.
pub const INIT_SYMBOL: &[u8] = b"n7e_plugin_init\0";

/// The entry point's type.
pub type InitFn = unsafe extern "C" fn(host: *const HostApi, api_version: u32) -> *const PluginApi;

/// Window messages and keys a plugin is likely to see in `on_message`.
pub mod msg {
    pub const WM_KEYDOWN: u32 = 0x0100;
    pub const WM_CHAR: u32 = 0x0102;
    pub const WM_LBUTTONDOWN: u32 = 0x0201;
    pub const WM_LBUTTONUP: u32 = 0x0202;
    pub const VK_SHIFT: i32 = 0x10;
    pub const VK_CONTROL: i32 = 0x11;
    pub const VK_END: i32 = 0x23;
    pub const VK_HOME: i32 = 0x24;
    pub const VK_LEFT: i32 = 0x25;
    pub const VK_UP: i32 = 0x26;
    pub const VK_RIGHT: i32 = 0x27;
    pub const VK_DOWN: i32 = 0x28;
    pub const VK_DELETE: i32 = 0x2E;

    /// Between plugins, not the host: register this name with
    /// `RegisterWindowMessageA` and send the message to the edit window
    /// (`HostApi::edit_window`) to choose how line numbers show, with
    /// `NUMBERS_*` flags in `wparam`. `lines.dll` answers 1; with no plugin
    /// showing line numbers the answer is 0. `lines.dll` numbers lines until
    /// told otherwise; Vim keys send it at the first document (numbers off,
    /// as in Vim, unless the vimrc sets them) and for `:set number` and
    /// `:set relativenumber`.
    pub const LINE_NUMBERS_MSG: &[u8] = b"n7e_line_numbers\0";
    /// Number the lines.
    pub const NUMBERS_ON: usize = 1;
    /// Number them by distance from the caret's line, which shows its own
    /// number with `NUMBERS_ON`, or 0 without.
    pub const NUMBERS_RELATIVE: usize = 2;
}
