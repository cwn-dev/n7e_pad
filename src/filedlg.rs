//! Open and Save As dialogs with an "Encoding:" combo box, as the original
//! has. Like the original, this uses the Vista-style `IFileOpenDialog` /
//! `IFileSaveDialog` with `IFileDialogCustomize`: a visual group labelled
//! "&Encoding:" holding one combo box. The caller falls back to the plain
//! `GetOpenFileNameW` / `GetSaveFileNameW` dialogs if COM is unavailable.
//!
//! ole32 is loaded lazily on first use (§5 of CLAUDE.md): nothing here runs
//! at startup. The COM vtables are written by hand because the project uses
//! no crates; only the slots that are called are named, the rest are padding.
#![allow(non_snake_case, non_camel_case_types, clippy::upper_case_acronyms)]

use crate::ffi::*;
use crate::text::Encoding;
use core::ffi::c_void;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicUsize, Ordering};

#[repr(C)]
pub struct GUID(u32, u16, u16, [u8; 8]);

const CLSID_FILE_OPEN_DIALOG: GUID = GUID(0xDC1C5A9C, 0xE88A, 0x4DDE, [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7]);
const CLSID_FILE_SAVE_DIALOG: GUID = GUID(0xC0B4E2F3, 0xBA21, 0x4773, [0x8D, 0xBA, 0x33, 0x5E, 0xC9, 0x46, 0xEB, 0x8B]);
const IID_IFILE_OPEN_DIALOG: GUID = GUID(0xD57C7288, 0xD4AD, 0x4768, [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60]);
const IID_IFILE_SAVE_DIALOG: GUID = GUID(0x84BCCD23, 0x5FDE, 0x4CDB, [0xAE, 0xA4, 0xAF, 0x64, 0xB8, 0x3D, 0x78, 0xAB]);
const IID_IFILE_DIALOG_CUSTOMIZE: GUID = GUID(0xE6FDD21A, 0x163F, 0x4975, [0x9C, 0x8C, 0xA6, 0x9F, 0x1B, 0xA3, 0x70, 0x34]);
const IID_ISHELL_ITEM: GUID = GUID(0x43826D1E, 0xE718, 0x42EE, [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE]);

const CLSCTX_INPROC_SERVER: u32 = 1;
const COINIT_APARTMENTTHREADED: u32 = 2;
const FOS_FORCEFILESYSTEM: u32 = 0x40;
const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
/// HRESULT_FROM_WIN32(ERROR_CANCELLED): the user pressed Cancel.
const HR_CANCELLED: i32 = 0x8007_04C7u32 as i32;

type HRESULT = i32;
type This = *mut c_void;

#[repr(C)]
struct COMDLG_FILTERSPEC { name: *const u16, spec: *const u16 }

#[repr(C)]
struct IUnknownVtbl {
    query_interface: unsafe extern "system" fn(This, *const GUID, *mut This) -> HRESULT,
    add_ref: unsafe extern "system" fn(This) -> u32,
    release: unsafe extern "system" fn(This) -> u32,
}

/// IFileDialog (IModalWindow + IFileDialog). IFileOpenDialog and
/// IFileSaveDialog only add slots after these, so this layout fits both.
#[repr(C)]
struct IFileDialogVtbl {
    base: IUnknownVtbl,
    show: unsafe extern "system" fn(This, HWND) -> HRESULT,
    set_file_types: unsafe extern "system" fn(This, u32, *const COMDLG_FILTERSPEC) -> HRESULT,
    set_file_type_index: unsafe extern "system" fn(This, u32) -> HRESULT,
    _get_file_type_index: usize,
    _advise: usize,
    _unadvise: usize,
    set_options: unsafe extern "system" fn(This, u32) -> HRESULT,
    get_options: unsafe extern "system" fn(This, *mut u32) -> HRESULT,
    _set_default_folder: usize,
    _set_folder: usize,
    _get_folder: usize,
    _get_current_selection: usize,
    set_file_name: unsafe extern "system" fn(This, *const u16) -> HRESULT,
    _get_file_name: usize,
    _set_title: usize,
    _set_ok_button_label: usize,
    _set_file_name_label: usize,
    get_result: unsafe extern "system" fn(This, *mut This) -> HRESULT,
    _add_place: usize,
    set_default_extension: unsafe extern "system" fn(This, *const u16) -> HRESULT,
    // IFileSaveDialog continues with SetSaveAsItem (slot 27).
    _close: usize,
    _set_client_guid: usize,
    _clear_client_data: usize,
    _set_filter: usize,
    set_save_as_item: unsafe extern "system" fn(This, This) -> HRESULT,
}

#[repr(C)]
struct IFileDialogCustomizeVtbl {
    base: IUnknownVtbl,
    _enable_open_drop_down: usize,
    _add_menu: usize,
    _add_push_button: usize,
    add_combo_box: unsafe extern "system" fn(This, u32) -> HRESULT,
    _add_radio_button_list: usize,
    _add_check_button: usize,
    _add_edit_box: usize,
    _add_separator: usize,
    _add_text: usize,
    _set_control_label: usize,
    _get_control_state: usize,
    _set_control_state: usize,
    _get_edit_box_text: usize,
    _set_edit_box_text: usize,
    _get_check_button_state: usize,
    _set_check_button_state: usize,
    add_control_item: unsafe extern "system" fn(This, u32, u32, *const u16) -> HRESULT,
    _remove_control_item: usize,
    _remove_all_control_items: usize,
    _get_control_item_state: usize,
    _set_control_item_state: usize,
    get_selected_control_item: unsafe extern "system" fn(This, u32, *mut u32) -> HRESULT,
    set_selected_control_item: unsafe extern "system" fn(This, u32, u32) -> HRESULT,
    start_visual_group: unsafe extern "system" fn(This, u32, *const u16) -> HRESULT,
    end_visual_group: unsafe extern "system" fn(This) -> HRESULT,
    make_prominent: unsafe extern "system" fn(This, u32) -> HRESULT,
}

#[repr(C)]
struct IShellItemVtbl {
    base: IUnknownVtbl,
    _bind_to_handler: usize,
    _get_parent: usize,
    get_display_name: unsafe extern "system" fn(This, u32, *mut *mut u16) -> HRESULT,
}

lazy_fn!("ole32.dll", CoInitializeEx(r: *mut c_void, flags: u32) -> HRESULT);
lazy_fn!("ole32.dll", CoCreateInstance(clsid: *const GUID, outer: This, ctx: u32, iid: *const GUID, out: *mut This) -> HRESULT);
lazy_fn!("ole32.dll", CoTaskMemFree(p: *mut c_void) -> ());
lazy_fn!("shell32.dll", SHCreateItemFromParsingName(path: *const u16, bc: This, iid: *const GUID, out: *mut This) -> HRESULT);

/// An owned COM interface pointer, released on drop.
struct Com<V>(*mut *const V);
impl<V> Com<V> {
    unsafe fn vt(&self) -> &V { &**self.0 }
    fn this(&self) -> This { self.0.cast() }
    unsafe fn unknown(&self) -> &IUnknownVtbl { &*(*self.0).cast::<IUnknownVtbl>() }
    unsafe fn query<W>(&self, iid: &GUID) -> Option<Com<W>> {
        let mut p: This = null_mut();
        ok((self.unknown().query_interface)(self.this(), iid, &mut p))?;
        Some(Com(p.cast()))
    }
}
impl<V> Drop for Com<V> {
    fn drop(&mut self) { unsafe { (self.unknown().release)(self.this()); } }
}

fn ok(hr: HRESULT) -> Option<()> { (hr >= 0).then_some(()) }

/// The outcome of showing a dialog.
pub enum Outcome<T> {
    Chosen(T),
    Cancelled,
    /// The COM dialog could not be created; use the plain dialog instead.
    Unavailable,
}

/// Combo box item ids. These are the original's internal encoding numbers
/// (0 = Auto-Detect, 1 = ANSI, 2 = UTF-16 LE, 3 = UTF-16 BE, 4 = UTF-8 with
/// BOM, 5 = UTF-8). The original lists UTF-8 before UTF-8 with BOM, so the
/// display order is 0, 1, 2, 3, 5, 4. It also adds GB18030 (6) when the ANSI
/// code page is 936; that encoding isn't implemented here.
pub fn picker_id(e: Encoding) -> u32 {
    match e {
        Encoding::Ansi => 1,
        Encoding::Utf16Le => 2,
        Encoding::Utf16Be => 3,
        Encoding::Utf8Bom => 4,
        Encoding::Utf8 => 5,
    }
}

/// `None` for Auto-Detect (0) and unknown ids.
pub fn from_picker_id(id: u32) -> Option<Encoding> {
    Some(match id {
        1 => Encoding::Ansi,
        2 => Encoding::Utf16Le,
        3 => Encoding::Utf16Be,
        4 => Encoding::Utf8Bom,
        5 => Encoding::Utf8,
        _ => return None,
    })
}

/// Items in display order: (id, label).
pub fn picker_items(with_auto: bool) -> impl Iterator<Item = (u32, &'static str)> {
    let auto = with_auto.then_some((0, "Auto-Detect"));
    let rest = [Encoding::Ansi, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Utf8, Encoding::Utf8Bom]
        .into_iter().map(|e| (picker_id(e), e.label()));
    auto.into_iter().chain(rest)
}

const COMBO: u32 = 1;
const GROUP: u32 = 2;

unsafe fn create(clsid: &GUID, iid: &GUID) -> Option<Com<IFileDialogVtbl>> {
    // S_FALSE (already initialised) is fine; RPC_E_CHANGED_MODE is not
    // expected on our own UI thread, but CoCreateInstance would then still
    // work in the existing apartment.
    CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
    let mut p: This = null_mut();
    ok(CoCreateInstance(clsid, null_mut(), CLSCTX_INPROC_SERVER, iid, &mut p))?;
    Some(Com(p.cast()))
}

/// File types, default extension, file-system-only, and the encoding combo
/// selected on `selected`.
unsafe fn setup(d: &Com<IFileDialogVtbl>, with_auto: bool, selected: u32) -> Option<Com<IFileDialogCustomizeVtbl>> {
    let types = [
        COMDLG_FILTERSPEC { name: wz!("Text Documents (*.txt)"), spec: wz!("*.txt") },
        COMDLG_FILTERSPEC { name: wz!("All Files (*.*)"), spec: wz!("*.*") },
    ];
    ok((d.vt().set_file_types)(d.this(), types.len() as u32, types.as_ptr()))?;
    ok((d.vt().set_file_type_index)(d.this(), 1))?;
    ok((d.vt().set_default_extension)(d.this(), wz!("txt")))?;
    let mut opts = 0u32;
    ok((d.vt().get_options)(d.this(), &mut opts))?;
    ok((d.vt().set_options)(d.this(), opts | FOS_FORCEFILESYSTEM))?;

    let c: Com<IFileDialogCustomizeVtbl> = d.query(&IID_IFILE_DIALOG_CUSTOMIZE)?;
    let v = c.vt();
    ok((v.start_visual_group)(c.this(), GROUP, wz!("&Encoding:")))?;
    let built = (|| {
        ok((v.add_combo_box)(c.this(), COMBO))?;
        for (id, label) in picker_items(with_auto) {
            ok((v.add_control_item)(c.this(), COMBO, id, wide(label).as_ptr()))?;
        }
        Some(())
    })();
    (v.end_visual_group)(c.this());
    built?;
    // The original makes the group prominent (beside the Open button) only in
    // the Open dialog; Save As puts it there anyway. Making just the combo
    // prominent would leave its label stranded above the file name box.
    if with_auto { ok((v.make_prominent)(c.this(), GROUP))?; }
    ok((v.set_selected_control_item)(c.this(), COMBO, selected))?;
    Some(c)
}

/// Show the dialog; on OK return the chosen path and combo item id.
unsafe fn run(d: &Com<IFileDialogVtbl>, c: &Com<IFileDialogCustomizeVtbl>, owner: HWND) -> Outcome<(Vec<u16>, u32)> {
    let hr = (d.vt().show)(d.this(), owner);
    if hr == HR_CANCELLED { return Outcome::Cancelled; }
    // Any other failure to show: fall back to the plain dialog, as the original does.
    if hr < 0 { return Outcome::Unavailable; }
    let mut item: This = null_mut();
    if (d.vt().get_result)(d.this(), &mut item) < 0 { return Outcome::Cancelled; }
    let item: Com<IShellItemVtbl> = Com(item.cast());
    let mut s: *mut u16 = null_mut();
    if (item.vt().get_display_name)(item.this(), SIGDN_FILESYSPATH, &mut s) < 0 || s.is_null() {
        return Outcome::Cancelled;
    }
    let mut n = 0;
    while *s.add(n) != 0 { n += 1; }
    let path = core::slice::from_raw_parts(s, n).to_vec();
    CoTaskMemFree(s.cast());
    let mut id = 0u32;
    let _ = (c.vt().get_selected_control_item)(c.this(), COMBO, &mut id);
    Outcome::Chosen((path, id))
}

/// Open dialog. `Some(enc)` means the user picked an encoding; `None` means
/// Auto-Detect.
pub fn open(owner: HWND) -> Outcome<(Vec<u16>, Option<Encoding>)> {
    unsafe {
        let Some(d) = create(&CLSID_FILE_OPEN_DIALOG, &IID_IFILE_OPEN_DIALOG) else { return Outcome::Unavailable };
        let Some(c) = setup(&d, true, 0) else { return Outcome::Unavailable };
        match run(&d, &c, owner) {
            Outcome::Chosen((p, id)) => Outcome::Chosen((p, from_picker_id(id))),
            Outcome::Cancelled => Outcome::Cancelled,
            Outcome::Unavailable => Outcome::Unavailable,
        }
    }
}

/// Save As dialog, starting at `current` (the document's path, empty for a
/// new one) with `enc` selected in the combo box.
pub fn save_as(owner: HWND, current: &[u16], enc: Encoding) -> Outcome<(Vec<u16>, Encoding)> {
    unsafe {
        let Some(d) = create(&CLSID_FILE_SAVE_DIALOG, &IID_IFILE_SAVE_DIALOG) else { return Outcome::Unavailable };
        let Some(c) = setup(&d, false, picker_id(enc)) else { return Outcome::Unavailable };
        if current.is_empty() {
            (d.vt().set_file_name)(d.this(), wz!("*.txt"));
        } else {
            // Like the original: point the dialog at the existing file so it
            // opens in that folder with the name filled in.
            let mut z = current.to_vec();
            z.push(0);
            let mut item: This = null_mut();
            let shown = SHCreateItemFromParsingName(z.as_ptr(), null_mut(), &IID_ISHELL_ITEM, &mut item) >= 0 && {
                let item: Com<c_void> = Com(item.cast());
                (d.vt().set_save_as_item)(d.this(), item.this()) >= 0
            };
            if !shown { (d.vt().set_file_name)(d.this(), z.as_ptr()); }
        }
        match run(&d, &c, owner) {
            Outcome::Chosen((p, id)) => Outcome::Chosen((p, from_picker_id(id).unwrap_or(enc))),
            Outcome::Cancelled => Outcome::Cancelled,
            Outcome::Unavailable => Outcome::Unavailable,
        }
    }
}
