//! The Save Session As dialog: `IFileSaveDialog`, as the host's File > Save
//! As uses, because only its `SetFolder` reliably starts it in the sessions
//! folder. `GetSaveFileNameW` opens in the last folder used in any of the
//! program's file dialogs instead, whatever `lpstrInitialDir` or `lpstrFile`
//! say (seen on Windows 10, 2026-12-10); it remains the fallback if COM fails.
//! ole32 and shell32 are loaded only when the dialog is wanted.
//!
//! The COM calls go through vtable slot numbers (IUnknown 0-2, IModalWindow
//! 3, IFileDialog from 4), as listed in the host's `src/filedlg.rs`.

use super::{GetProcAddress, LoadLibraryExW, H, LOAD_LIBRARY_SEARCH_SYSTEM32};
use core::ffi::c_void;
use core::ptr::null_mut;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

pub enum Outcome {
    Chosen(PathBuf),
    Cancelled,
    /// COM couldn't make the dialog: use the plain one.
    Unavailable,
}

type This = *mut c_void;
type HRESULT = i32;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
const CLSID_FILE_SAVE_DIALOG: Guid = Guid(0xC0B4E2F3, 0xBA21, 0x4773, [0x8D, 0xBA, 0x33, 0x5E, 0xC9, 0x46, 0xEB, 0x8B]);
const IID_IFILE_SAVE_DIALOG: Guid = Guid(0x84BCCD23, 0x5FDE, 0x4CDB, [0xAE, 0xA4, 0xAF, 0x64, 0xB8, 0x3D, 0x78, 0xAB]);
const IID_ISHELL_ITEM: Guid = Guid(0x43826D1E, 0xE718, 0x42EE, [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE]);

#[repr(C)]
struct FilterSpec { name: *const u16, spec: *const u16 }

// Slots.
const RELEASE: usize = 2;
const SHOW: usize = 3;
const SET_FILE_TYPES: usize = 4;
const GET_OPTIONS: usize = 10;
const SET_OPTIONS: usize = 9;
const SET_FOLDER: usize = 12;
const SET_FILE_NAME: usize = 15;
const SET_TITLE: usize = 17;
const GET_RESULT: usize = 20;
const SET_DEFAULT_EXTENSION: usize = 22;
/// IShellItem::GetDisplayName.
const GET_DISPLAY_NAME: usize = 5;

const FOS_OVERWRITEPROMPT: u32 = 0x2;
const FOS_FORCEFILESYSTEM: u32 = 0x40;
const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
const HR_CANCELLED: HRESULT = 0x8007_04C7u32 as i32;

/// An owned interface pointer.
struct Com(This);
impl Com {
    /// The function in vtable slot `i`.
    unsafe fn slot(&self, i: usize) -> usize { *(*(self.0 as *const *const usize)).add(i) }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            let release: unsafe extern "system" fn(This) -> u32 = core::mem::transmute(self.slot(RELEASE));
            release(self.0);
        }
    }
}

/// `name` from System32's `dll`, or 0.
unsafe fn proc(dll: &str, name: &[u8]) -> usize {
    let d: Vec<u16> = dll.encode_utf16().chain([0]).collect();
    let m = LoadLibraryExW(d.as_ptr(), 0, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if m == 0 { 0 } else { GetProcAddress(m, name.as_ptr()) }
}

fn ok(hr: HRESULT) -> Option<()> { (hr >= 0).then_some(()) }

/// Save dialog titled `title`, for `*.n7es`, starting in `dir` with `name`.
pub fn save(owner: H, dir: &Path, name: &[u16], title: &str) -> Outcome {
    unsafe {
        let (init, create, free, item_from) = (
            proc("ole32.dll", b"CoInitializeEx\0"),
            proc("ole32.dll", b"CoCreateInstance\0"),
            proc("ole32.dll", b"CoTaskMemFree\0"),
            proc("shell32.dll", b"SHCreateItemFromParsingName\0"),
        );
        if init == 0 || create == 0 || free == 0 || item_from == 0 { return Outcome::Unavailable; }
        let init: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT = core::mem::transmute(init);
        let create: unsafe extern "system" fn(*const Guid, This, u32, *const Guid, *mut This) -> HRESULT = core::mem::transmute(create);
        let free: unsafe extern "system" fn(*mut c_void) = core::mem::transmute(free);
        let item_from: unsafe extern "system" fn(*const u16, This, *const Guid, *mut This) -> HRESULT = core::mem::transmute(item_from);

        // Apartment-threaded, as the host's dialogs: S_FALSE if already so.
        init(null_mut(), 2);
        let mut p: This = null_mut();
        if create(&CLSID_FILE_SAVE_DIALOG, null_mut(), 1 /* CLSCTX_INPROC_SERVER */, &IID_IFILE_SAVE_DIALOG, &mut p) < 0 || p.is_null() {
            return Outcome::Unavailable;
        }
        let d = Com(p);
        let call = |i: usize| d.slot(i);
        let set_up = || -> Option<()> {
            let (fname, fspec) = (wide("n7e_pad sessions (*.n7es)"), wide("*.n7es"));
            let types = [FilterSpec { name: fname.as_ptr(), spec: fspec.as_ptr() }];
            let f: unsafe extern "system" fn(This, u32, *const FilterSpec) -> HRESULT = core::mem::transmute(call(SET_FILE_TYPES));
            ok(f(d.0, 1, types.as_ptr()))?;
            let f: unsafe extern "system" fn(This, *const u16) -> HRESULT = core::mem::transmute(call(SET_DEFAULT_EXTENSION));
            ok(f(d.0, wide("n7es").as_ptr()))?;
            let f: unsafe extern "system" fn(This, *const u16) -> HRESULT = core::mem::transmute(call(SET_TITLE));
            ok(f(d.0, wide(title).as_ptr()))?;
            let mut opts = 0u32;
            let f: unsafe extern "system" fn(This, *mut u32) -> HRESULT = core::mem::transmute(call(GET_OPTIONS));
            ok(f(d.0, &mut opts))?;
            let f: unsafe extern "system" fn(This, u32) -> HRESULT = core::mem::transmute(call(SET_OPTIONS));
            ok(f(d.0, opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT))?;
            // SetFolder, unlike SetDefaultFolder, wins over the last folder used.
            let folder: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
            let mut item: This = null_mut();
            ok(item_from(folder.as_ptr(), null_mut(), &IID_ISHELL_ITEM, &mut item))?;
            let item = Com(item);
            let f: unsafe extern "system" fn(This, This) -> HRESULT = core::mem::transmute(call(SET_FOLDER));
            ok(f(d.0, item.0))?;
            let n: Vec<u16> = name.iter().copied().chain([0]).collect();
            let f: unsafe extern "system" fn(This, *const u16) -> HRESULT = core::mem::transmute(call(SET_FILE_NAME));
            ok(f(d.0, n.as_ptr()))
        };
        if set_up().is_none() { return Outcome::Unavailable; }
        let show: unsafe extern "system" fn(This, H) -> HRESULT = core::mem::transmute(call(SHOW));
        let hr = show(d.0, owner);
        if hr == HR_CANCELLED { return Outcome::Cancelled; }
        if hr < 0 { return Outcome::Unavailable; }
        let mut item: This = null_mut();
        let get: unsafe extern "system" fn(This, *mut This) -> HRESULT = core::mem::transmute(call(GET_RESULT));
        if get(d.0, &mut item) < 0 || item.is_null() { return Outcome::Cancelled; }
        let item = Com(item);
        let mut s: *mut u16 = null_mut();
        let name_of: unsafe extern "system" fn(This, u32, *mut *mut u16) -> HRESULT = core::mem::transmute(item.slot(GET_DISPLAY_NAME));
        if name_of(item.0, SIGDN_FILESYSPATH, &mut s) < 0 || s.is_null() { return Outcome::Cancelled; }
        let mut n = 0;
        while *s.add(n) != 0 { n += 1; }
        let path = PathBuf::from(OsString::from_wide(core::slice::from_raw_parts(s, n)));
        free(s.cast());
        Outcome::Chosen(path)
    }
}

fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
