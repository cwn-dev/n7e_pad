<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="n7e pad" width="420">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/cwn-dev/n7e_pad/releases/latest"><img src="https://img.shields.io/github/v/release/cwn-dev/n7e_pad?label=release" alt="Latest release"></a>
  <a href="https://github.com/cwn-dev/n7e_pad/actions/workflows/ci.yml"><img src="https://github.com/cwn-dev/n7e_pad/actions/workflows/ci.yml/badge.svg?branch=main" alt="Build and test status"></a>
  <a href="https://github.com/cwn-dev/n7e_pad/actions/workflows/fuzz.yml"><img src="https://github.com/cwn-dev/n7e_pad/actions/workflows/fuzz.yml/badge.svg?branch=main" alt="Nightly fuzz status"></a>
</p>

A Rust rewrite of Windows 10 Notepad. Same menus, shortcuts and file handling as the original, in a single ~400 KB executable with no dependencies.

<p align="center">
  <img src="docs/screenshots/main.png" alt="n7e pad with a text file open and the status bar showing line, column, zoom, line endings and encoding" width="719">
</p>

## Features

- The original's menu layout, keyboard shortcuts and dialogs.
- Starts about as fast as the system Notepad and loads large files faster (22 MB in ~210 ms against ~280 ms).
- CRLF, LF and CR line endings are kept as they are.
- UTF-8, UTF-16 and ANSI are detected on open and preserved on save, or picked in the Open and Save As dialogs' Encoding box.
- Files are saved in place, so permissions, attributes and hard links are kept.
- Find with wrap-around, Replace (Replace All is a single undo step) and Go To.
- Zoom, word wrap, font selection and a status bar.
- Printing and Page Setup.

<p align="center">
  <img src="docs/screenshots/edit-menu.png" alt="The Edit menu" width="387">
  <img src="docs/screenshots/find.png" alt="The Replace dialog" width="387">
</p>

## Install

Download `n7e_pad-<version>-x86_64-windows.exe` (or the `.zip`) from the Releases page and run it. There is no installer. Preferences are stored in `HKCU\Software\n7e_pad`.

```powershell
n7e_pad.exe "C:\path\to\file.txt"
```

To build it yourself, see [Building from source](#building-from-source).

### Explorer context menu

[`tools/context-menu.ps1`](tools/context-menu.ps1) adds **Edit with n7e pad** to Explorer's right-click menu for files (not folders). It only changes your own user's settings, so it doesn't need admin rights. Put `n7e_pad.exe` where it will stay, then run:

```powershell
powershell -ExecutionPolicy Bypass -File context-menu.ps1 -Exe "C:\Tools\n7e_pad.exe"
```

`-ExecutionPolicy Bypass` applies to that one run only. Without `-Exe`, the script uses the `n7e_pad.exe` in its own folder. The entry stores the exe's full path, so run the script again after moving the exe. To remove the entry:

```powershell
powershell -ExecutionPolicy Bypass -File context-menu.ps1 -Uninstall
```

On Windows 11 the entry is under **Show more options** (or Shift+right-click). The new short menu only lists handlers from packaged apps, which a script can't add.

## Differences by design

- The editor calls itself n7e_pad, not Notepad: in the title bar (`Untitled - n7e_pad`), message boxes, Help > About n7e_pad and the Go To warning.
- There is no Search with Bing item (Ctrl+E) in the Edit menu.
- There is no Send Feedback item in the Help menu.
- The title bar always shows the file's extension (`file.txt`), even when Explorer hides known extensions.
- Page Setup has no custom header and footer fields. Printing uses the file name as the header and "Page N" as the footer.

---

## Technical details

### How it was made

The Rust code is a new implementation. It was written from what a Ghidra 12.2 decompilation of `C:\Windows\System32\notepad.exe` (version 10.0.19041) showed about how Notepad works, not translated line by line. The decompiled C itself is not in this repository. No external crates are used.

### Behaviour carried over from the original

- A stock `Edit` control (control id 15) with the extended styles the original sets: mixed line endings, line-ending conversion on paste, and native zoom.
- Line endings are detected from the file and kept as they are when saving: CRLF, LF or CR.
- Encoding is detected in the original's order: UTF-8 BOM → UTF-16 LE/BE BOM → `IsTextUnicode` → strict UTF-8 → ANSI.
- Open and Save As are the Vista-style `IFileDialog` with an "Encoding:" combo added through `IFileDialogCustomize`, laid out as the original's. Open defaults to Auto-Detect; Save As starts on the file's current encoding (UTF-8 for a new file).
- The status bar's Ln/Col is driven by a `SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE)` on the caret, like the original.
- Same menu layout, command ids and keyboard shortcuts.
- Command line: a single path, an extension-less name falling back to `name.txt`, an offer to create a missing file, and `/p` to print.
- Files are saved in place, so their permissions, attributes and hard links are kept.

### Why it starts fast

- No crates, LTO, `panic=abort`, and a stripped binary.
- At startup only kernel32, user32, gdi32, comctl32 and advapi32 are imported. comdlg32 and shell32 are loaded on first use. Drag-and-drop uses `WS_EX_ACCEPTFILES`, so shell32 isn't needed to start.
- The status bar and its caret hook are only created when the status bar is visible.
- Files are read in one go and decoded in a single `MultiByteToWideChar` call. Find reads the edit buffer directly through `EM_GETHANDLE`, without copying it.

Measured with `tools/bench.ps1` (launch until the window is ready; times include about 50 ms of `Start-Process` overhead):

| | Windows notepad.exe | n7e pad |
|---|---|---|
| Empty window | 82 ms median | 77 ms median |
| 22 MB file (400k lines) | 279 ms | 209 ms |

### Building from source

Requires the Rust `stable-x86_64-pc-windows-gnu` toolchain. Visual Studio is not needed.

```powershell
$env:CARGO_TARGET_DIR = "$env:TEMP\n7e_pad-target"   # keeps paths under MAX_PATH
cargo build --release
```

The executable ends up in `$env:CARGO_TARGET_DIR\release\n7e_pad.exe`.

`cargo test` runs the unit tests, randomised property ("fuzz") tests, and end-to-end tests that launch the app and drive it like a user would. The end-to-end tests need a normal desktop session and use their own registry key, so your settings aren't touched. See `CLAUDE.md` §6 for the details and for running longer fuzz campaigns.

### What's where

| Path | Contents |
|---|---|
| `src/main.rs` | Window, menus, accelerators, commands, find/replace, Go To dialog |
| `src/logic.rs` | Find/replace, word deletion, command-line parsing and other pure text logic |
| `src/text.rs` | File I/O, encoding detection and conversion |
| `src/filedlg.rs` | Open and Save As dialogs with the Encoding box (COM, loaded on first use) |
| `src/tests/`, `tests/` | Unit and fuzz tests; end-to-end and monkey tests of the built app |
| `src/print.rs` | Page Setup and printing |
| `src/settings.rs` | Saved preferences (`HKCU\Software\n7e_pad`) |
| `src/ffi.rs` | Hand-written Win32 bindings |
| `build.rs` | Embeds the app manifest (visual styles, Per-Monitor v2 DPI) and icon without `rc.exe` |
| `assets/` | Logo, wordmark and app icon (`tools/make-icon.ps1` regenerates `n7e.ico`) |
| `docs/screenshots/` | The screenshots on this page |
| `tools/` | The Explorer context-menu script; benchmark, screenshot and UI Automation test scripts; the Ghidra export script |
| `CLAUDE.md` | Handover notes for future AI-assisted development: decisions, traps, how to test |
