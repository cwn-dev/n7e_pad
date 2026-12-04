<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="n7e pad" width="420">
  </picture>
</p>

<p align="center"><b>The Notepad you know, rebuilt in Rust, and a little quicker to open.</b></p>

<p align="center">
  <img src="docs/screenshots/main.png" alt="n7e pad with a shopping list open, showing the status bar with line, column, zoom, line endings and encoding" width="700">
</p>

## What is it?

n7e pad is a from-scratch Rust rewrite of classic Windows 10 Notepad. It looks the same, the menus and keyboard shortcuts are where your fingers expect them, and it handles your files the same way. The difference is that it's small and starts fast.

If you've ever just wanted to jot something down without waiting, this is for you.

## Highlights

- 🪟 **Feels like home.** Same menus, same shortcuts (Ctrl+F, F3, Ctrl+G, F5 for the time and date…), same dialogs.
- ⚡ **Quick to start.** Opens an empty window in about the same time as Windows' own Notepad, and opens big files faster: a 22 MB file loads in roughly 210 ms against Notepad's 280 ms.
- 💾 **Respects your files.** Windows (CRLF), Unix (LF) and old Mac (CR) line endings are kept exactly as they were. UTF-8, UTF-16 and ANSI files are detected automatically and saved back in the same encoding.
- 🔒 **Saves in place.** File permissions, attributes and hard links survive a save.
- 🔍 **Find, Replace and Go To**, with Replace All undoable in a single step.
- 🔎 **Zoom**, word wrap, a choice of font, and a status bar showing where you are.
- 🖨️ **Printing and Page Setup.**
- 📦 **One small file.** A single ~400 KB `.exe` with nothing to install and no dependencies.

## A look around

<table>
  <tr>
    <td><img src="docs/screenshots/edit-menu.png" alt="The Edit menu, with Undo, Cut, Copy, Paste, Find, Replace, Go To, Select All and Time/Date"></td>
    <td><img src="docs/screenshots/find.png" alt="The Replace dialog searching for the word plumber"></td>
  </tr>
  <tr>
    <td align="center">The familiar Edit menu</td>
    <td align="center">Find and Replace</td>
  </tr>
</table>

## Getting it

Grab `notepad-rs.exe` from this repository's **Releases** page, put it wherever you like, and run it. There's no installer, and the app only writes its preferences (font, window position and so on) to `HKCU\Software\NotepadRs`.

You can also open a file straight from the command line:

```powershell
notepad-rs.exe "C:\path\to\notes.txt"
```

Or build it yourself; see [Building from source](#building-from-source) below.

## What's not there yet

A few things from the original are still on the to-do list:

- Choosing an encoding in the Open and Save As dialogs. For now, files keep the encoding they were opened with and new files are saved as UTF-8.
- Custom headers and footers in Page Setup. Printouts use the file name as the header and "Page N" as the footer.
- Find wrapping around to the top or bottom, and the Send Feedback menu item.
- Hiding known file extensions in the title bar. The original shows `notes`, n7e pad shows `notes.txt`.

---

## Under the hood

The rest of this page is for the curious and for anyone who wants to work on the code.

### How it was made

The Rust code is a new implementation. It was written from what a Ghidra 12.2 decompilation of `C:\Windows\System32\notepad.exe` (version 10.0.19041) showed about how Notepad works, not translated line by line. The decompiled C itself is not in this repository. No external crates are used.

### Behaviour carried over from the original

- A stock `Edit` control (control id 15) with the extended styles the original sets: mixed line endings, line-ending conversion on paste, and native zoom.
- Line endings are detected from the file and kept as they are when saving: CRLF, LF or CR.
- Encoding is detected in the original's order: UTF-8 BOM → UTF-16 LE/BE BOM → `IsTextUnicode` → strict UTF-8 → ANSI.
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
$env:CARGO_TARGET_DIR = "$env:TEMP\notepad-rs-target"   # keeps paths under MAX_PATH
cargo build --release
```

The executable ends up in `$env:CARGO_TARGET_DIR\release\notepad-rs.exe`.

### What's where

| Path | Contents |
|---|---|
| `src/main.rs` | Window, menus, accelerators, commands, find/replace, Go To dialog |
| `src/text.rs` | File I/O, encoding detection and conversion |
| `src/print.rs` | Page Setup and printing |
| `src/settings.rs` | Saved preferences (`HKCU\Software\NotepadRs`) |
| `src/ffi.rs` | Hand-written Win32 bindings |
| `build.rs` | Embeds the app manifest (visual styles, Per-Monitor v2 DPI) and icon without `rc.exe` |
| `assets/` | Logo, wordmark and app icon (`tools/make-icon.ps1` regenerates `n7e.ico`) |
| `docs/screenshots/` | The screenshots on this page |
| `tools/` | Benchmark, screenshot and UI Automation test scripts, plus the Ghidra export script |
| `CLAUDE.md` | Handover notes for future AI-assisted development: decisions, traps, how to test |

### Planned: encoding picker in Open/Save As

Deferred on 2026-12-04. The idea is an "Encoding:" combo box (Auto-Detect, ANSI, UTF-16 LE, UTF-16 BE, UTF-8, UTF-8 with BOM) like the original's. Options:

- an `OFN_ENABLEHOOK | OFN_ENABLETEMPLATEHANDLE` child dialog built in memory, like the Go To dialog; or
- `IFileDialogCustomize::AddComboBox` (COM, loaded only when the dialog opens).

On Save, write with the chosen `Encoding` in `text::encode`. On Open, skip `text::detect` when a specific encoding is chosen. The status bar already shows the current encoding.
