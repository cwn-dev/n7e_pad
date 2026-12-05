<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="n7e pad" width="420">
  </picture>
</p>

A Rust rewrite of Windows 10 Notepad. Same menus, shortcuts and file handling as the original, in a single ~400 KB executable with no dependencies.

<p align="center">
  <img src="docs/screenshots/main.png" alt="n7e pad with a text file open and the status bar showing line, column, zoom, line endings and encoding" width="700">
</p>

## Features

- The original's menu layout, keyboard shortcuts and dialogs.
- Starts about as fast as the system Notepad and loads large files faster (22 MB in ~210 ms against ~280 ms).
- CRLF, LF and CR line endings are kept as they are.
- UTF-8, UTF-16 and ANSI are detected on open and preserved on save.
- Files are saved in place, so permissions, attributes and hard links are kept.
- Find, Replace (Replace All is a single undo step) and Go To.
- Zoom, word wrap, font selection and a status bar.
- Printing and Page Setup.
- Optional Vim keys, off by default (see [Vim keys](#vim-keys)).

<table>
  <tr>
    <td><img src="docs/screenshots/edit-menu.png" alt="The Edit menu"></td>
    <td><img src="docs/screenshots/find.png" alt="The Replace dialog"></td>
  </tr>
</table>

## Install

Download `n7e_pad-<version>-x86_64-windows.exe` (or the `.zip`) from the Releases page and run it. There is no installer. Preferences are stored in `HKCU\Software\NotepadRs`.

```powershell
n7e_pad.exe "C:\path\to\file.txt"
```

To build it yourself, see [Building from source](#building-from-source).

## Vim keys

Turn them on with the **Vim keys** box in **Help > About Notepad**. The setting takes effect immediately and is remembered. The editor then starts in Normal mode with a block cursor; the status bar shows the mode, any half-typed command, and the `:` or `/` line as you type it. If the status bar is hidden, the command line appears in the title bar instead.

| | Supported |
|---|---|
| Modes | Normal, Insert (`i a I A o O`), Visual (`v`), Visual Line (`V`), `Esc` / `Ctrl+[` |
| Motions | `h j k l`, arrows, `w b e W B E`, `0 ^ $`, `gg G`, `{ }`, `%`, `f F t T ; ,`, `Enter + -`, counts (`3w`) |
| Operators | `d c y > < g~ gu gU` with any motion or text object, doubled for whole lines (`dd`, `>>`) |
| Text objects | `iw aw iW aW`, `i" a" i' a'`, `i( a( ib`, `i[ a[`, `i{ a{ iB`, `i< a<` |
| Edits | `x X s S D C Y r J ~ p P`, `.` repeat, `u` undo |
| Search | `/ ? n N * #` (plain text, wraps around) |
| Scrolling | `Ctrl+D Ctrl+U Ctrl+B`, `zz zt zb` |
| Ex commands | `:w :q :q! :wq :x`, `:N` (go to line), `:s/a/b/g` with `%`, `N,M` or `'<,'>` ranges, `:d`, `:y`, `:set wrap` / `nowrap` |

Limits, mostly set by the Windows edit control underneath:

- Undo is one level deep. `u` undoes the last change (an insert and its typing count as one), and `u` again or `Ctrl+R` redoes it.
- One unnamed register, separate from the Windows clipboard. `Ctrl+C`, `Ctrl+V`, `Ctrl+X` and `Ctrl+Z` keep their Windows meaning, and every Notepad shortcut (`Ctrl+F`, `Ctrl+S`, …) still works.
- Search and `:s` match plain text, not regular expressions.
- No macros, marks, named registers, Replace mode or visual block mode.

## Not implemented yet

- Encoding selection in the Open and Save As dialogs. Files keep their detected encoding; new files are saved as UTF-8.
- Custom header and footer in Page Setup. Printing uses the file name as the header and "Page N" as the footer.
- Wrap-around in Find, and the Send Feedback menu item.
- Hiding known extensions in the title bar (the original shows `file`, this shows `file.txt`).

---

## Technical details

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
| `src/vim.rs` | The optional Vim keys: a key-by-key engine with no Win32 calls, and its tests |
| `src/text.rs` | File I/O, encoding detection and conversion |
| `src/tests/`, `tests/` | Unit and fuzz tests; end-to-end and monkey tests of the built app |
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
