<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <img src="assets/logo.svg" alt="n7e pad" width="420">
  </picture>
</p>

# notepad-rs

A Rust version of Windows 10 Notepad (`C:\Windows\System32\notepad.exe`, 10.0.19041). No external crates are used.

## What's here

| Path | Contents |
|---|---|
| `src/main.rs` | Window, menus, accelerators, commands, find/replace, Go To dialog |
| `src/text.rs` | File I/O, encoding detection and conversion |
| `src/print.rs` | Page Setup and printing |
| `src/settings.rs` | Saved preferences (`HKCU\Software\NotepadRs`) |
| `src/ffi.rs` | Hand-written Win32 bindings |
| `build.rs` | Embeds the app manifest (visual styles, Per-Monitor v2 DPI) and icon without `rc.exe` |
| `assets/` | Logo, wordmark and app icon (`tools/make-icon.ps1` regenerates `n7e.ico`) |
| `tools/` | Benchmark, screenshot and UI Automation test scripts, plus the Ghidra export script |
| `CLAUDE.md` | Handover notes for future AI-assisted development: decisions, traps, how to test |

The Rust code is a new implementation. It was written from what a Ghidra 12.2 decompilation showed about how Notepad works, not translated line by line. The decompiled C itself is not in this repository.

## Behaviour carried over from the original
- A stock `Edit` control (control id 15) with the extended styles the original sets: mixed line endings, line-ending conversion on paste, and native zoom.
- Line endings are detected from the file and kept as they are when saving: CRLF, LF or CR.
- Encoding is detected in the original's order: UTF-8 BOM → UTF-16 LE/BE BOM → `IsTextUnicode` → strict UTF-8 → ANSI.
- The status bar's Ln/Col is driven by a `SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE)` on the caret, like the original.
- Same menu layout, command ids and keyboard shortcuts.
- Command line: a single path, an extension-less name falling back to `name.txt`, an offer to create a missing file, and `/p` to print.
- Files are saved in place, so their permissions, attributes and hard links are kept.

## Why it starts fast
- No crates, LTO, `panic=abort`, and a stripped binary.
- At startup only kernel32, user32, gdi32, comctl32 and advapi32 are imported. comdlg32 and shell32 are loaded on first use. Drag-and-drop uses `WS_EX_ACCEPTFILES`, so shell32 isn't needed to start.
- The status bar and its caret hook are only created when the status bar is visible.
- Files are read in one go and decoded in a single `MultiByteToWideChar` call. Find reads the edit buffer directly through `EM_GETHANDLE`, without copying it.

## Build
Requires the Rust `stable-x86_64-pc-windows-gnu` toolchain. Visual Studio is not needed.

```powershell
$env:CARGO_TARGET_DIR = "$env:TEMP\notepad-rs-target"   # keeps paths under MAX_PATH
cargo build --release
```

## Future additions
- **Encoding picker in Open/Save As** (deferred on 2026-12-04). Add an "Encoding:" combo box (Auto-Detect, ANSI, UTF-16 LE, UTF-16 BE, UTF-8, UTF-8 with BOM) like the original's. Options:
  - an `OFN_ENABLEHOOK | OFN_ENABLETEMPLATEHANDLE` child dialog built in memory, like the Go To dialog; or
  - `IFileDialogCustomize::AddComboBox` (COM, loaded only when the dialog opens).

  On Save, write with the chosen `Encoding` in `text::encode`. On Open, skip `text::detect` when a specific encoding is chosen. The status bar already shows the current encoding.

## Not implemented yet
- The encoding drop-down in Open/Save As (see above). Files keep their detected encoding, and new files are saved as UTF-8.
- Custom header and footer fields in Page Setup. Printing uses the file name as the header and "Page N" as the footer.
- Wrap-around in Find, and the Send Feedback menu item.
- Hiding known extensions in the title bar. The original shows `big`, this shows `big.txt`.
