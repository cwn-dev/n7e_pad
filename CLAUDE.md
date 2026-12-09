# CLAUDE.md — handover notes for n7e pad

This file tells future Claude sessions how to work on this project: what it is, how to build and test it, why it was built this way, and what's left to do. Read it before changing anything.

## 1. What this is

**n7e pad** (crate and executable `n7e_pad`) is a Rust rewrite of Windows 10 Notepad: `C:\Windows\System32\notepad.exe`, version 10.0.19041, from Windows 10 IoT Enterprise LTSC 2021. It is a native Win32 GUI app with no external crates.

### Two branches: v1 and v2 (decided 2026-12-07)
- **`v1`** stays true to Windows 10 Notepad: fast and reliable. It takes bug fixes only, no new features or modernisation. It was branched from `main` at `bf3fb3e`, after release tag `v1.1.3`.
- **`main`** is where **v2** is developed, modernising the app a bit. v2 may depart from the original's behaviour where the user asks for it; record each departure in the README's "Differences by design".
- **A bug found on `main` that `v1` also has** is fixed on `v1` too (cherry-pick, or rewrite if the code has diverged), and a new v1 release is tagged on `v1` (next after the latest `v1.x.y`). Pushing and tagging still need the user's go-ahead (§8). Never bring v2 features into `v1`.

The owner's requirements, in priority order:
1. Behave like the original Notepad: same menus, shortcuts and file handling. This is absolute on `v1`; on `main` it is the default unless a v2 change says otherwise.
2. **Stay fast, especially at startup.** This is an explicit requirement on both branches. Don't add anything that slows startup without measuring it (§6).

The Forgejo repo is `craig/n7e_pad` (§8). The crate and executable were renamed from `notepad-rs` to `n7e_pad` on 2026-12-04. On 2026-12-05 the window class and manifest assembly name became `n7e_pad` and the registry key became `HKCU\Software\n7e_pad`. Preferences under the old `HKCU\Software\NotepadRs` key are deliberately not migrated (the user decided they need not carry over).

## 2. How it was produced (and the rule that follows from it)

1. Ghidra 12.2, run headless, decompiled the original binary. Ghidra lives at `C:\Users\Craig\Desktop\ghidra_12.2_PUBLIC`; the export script is `tools/ExportDecomp.java`. That produced C for all 457 functions, plus the imports and strings.
2. `tools/dumpres.ps1` dumped the original's string table, menu tree and command ids.
3. The Rust code was then **written fresh** from those findings. It was **not** translated from the decompiled C.

**Rule:** don't translate decompiled Microsoft code line by line into this repo, and never commit the decompiled output. A local `analysis/` folder may exist and is gitignored. Use decompiled code only to learn *how* something works, then write it yourself. The user accepted this approach.

To re-run the analysis, use `analyzeHeadless.bat <projdir> np -import notepad.exe -scriptPath tools -postScript ExportDecomp.java <outdir>`. It takes a few minutes.

### What the decompiled code showed (and the Rust code copies)
| Finding | Where it lives in the Rust code |
|---|---|
| The text area is a stock `"Edit"` control, child id `0xF`, with no extended window style | `create_edit()` in `main.rs` |
| `EM_SETEXTENDEDSTYLE` (0x150A) is called with `ES_EX_ALLOWEOL_ALL` (3), `ES_EX_CONVERT_EOL_ON_PASTE` (4) and `ES_EX_ZOOMABLE` (0x10). It is also called with flag `8`, whose meaning is unknown; it isn't copied | `create_edit()` |
| Zoom uses the edit control's own `EM_GETZOOM`/`EM_SETZOOM` (0x4E0/0x4E1) messages, not font scaling | `zoom_percent()`, `set_zoom()` |
| Line endings use `EM_SETENDOFLINE`/`EM_GETENDOFLINE` (0x150C/0x150D). The control keeps LF and CR natively, so **nothing is converted on load or save** | `set_document()` |
| Status-bar Ln/Col is driven by `SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE)` on the caret, scoped to the process | `caret_event()`, `show_status()` |
| Encoding is detected in this order: UTF-8 BOM, then FF FE, then FE FF, then `IsTextUnicode` (ignored for files under 100 bytes that only pass its statistics test), then strict UTF-8, then ANSI. See `FUN_140008074` in the decompilation | `text::detect()` |
| Message loop order: a first accelerator table, then `IsDialogMessage` for the Find dialog, then the `SlipUpAcc` table, then translate and dispatch. The first table's handle is never set (the only `LoadAcceleratorsW` fills the second), so in effect `IsDialogMessage` comes first and shortcuts don't fire while the Find dialog has focus | `main()` loop, with one table |
| Saving as ANSI converts with `GetACP()`, `WC_NO_BEST_FIT_CHARS` (0x400) and `lpUsedDefaultChar`, so a character Windows would swap for a look-alike (Ł → L) counts as lost and brings up the prompt. UTF-8 takes flags 0. On a UTF-8 ACP (65001) the original's call fails and it prompts on every ANSI save; ours converts as UTF-8 | `text::encode()` |
| The command line is the whole remainder of `GetCommandLineW` after the quote-aware program name, as one path with quotes stripped; `/p` means print. Runs of spaces are kept | `logic::split_cmdline()` |
| Loaded text has every NUL replaced with a space | `logic::nul_to_space()`, called from `text::decode()` |
| Open and Save As use `IFileOpenDialog`/`IFileSaveDialog` + `IFileDialogCustomize`: visual group 2 "&Encoding:" (string 46) holding combo 1, items Auto-Detect (0, Open only), ANSI (1), UTF-16 LE (2), UTF-16 BE (3), UTF-8 (5), UTF-8 with BOM (4) in that order, plus GB18030 (6) when the ACP is 936 (not copied). Open makes the group prominent and starts on Auto-Detect; Save As selects the current encoding, else `iDefaultEncoding` (default 5, UTF-8). `FOS_FORCEFILESYSTEM`; Save As uses `SetSaveAsItem` for an existing path. If COM fails (not Cancel) it falls back to `GetOpenFileNameW` with hook + dialog template 15; see `FUN_140008240`, `FUN_140008794`, `FUN_140008af8` | `filedlg.rs`. The fallback here is the plain dialog with no picker |
| Find / Replace pass `FR_SHOWWRAPAROUND` (0x40000, Windows 10 1809+ comdlg32) for the "Wrap around" box, plus `FR_WRAPAROUND` (0x100000) and `FR_MATCHCASE` from settings; Find sets `FR_DOWN` unless `fReverse`, Replace always. Each FINDMSGSTRING message stores direction, match case and wrap back. `fReverse`, `fWrapAround`, `fMatchCase` are saved only if Find/Replace was used this session. A wrapped hit puts string 55 " Found next from the top" (down) or 54 " Found next from the bottom" (up) in status-bar part 0; a normal hit and closing the dialog clear it, a failed search leaves it. See `FUN_14001c898` | `search()`, `open_find()`, `on_find_msg()`, `logic::find_next()`, `settings.rs` |
| Command ids are listed below | `IDM_*` constants, which match the original exactly |

Command ids: New 1, Open 2, Save 3, Save As 4, Page Setup 5, Print 6, Exit 7, New Window 8, Undo 16, Find 21, Find Next 22, Replace 23, Go To 24, Select All 25, Time/Date 26, Status Bar 27, Search with Bing 28 (not in n7e pad, see §7), Find Previous 29, Word Wrap 32, Font 33, Zoom In 34, Zoom Out 35, Restore Zoom 36, Help 64, About 65, Cut 768, Copy 769, Paste 770, Delete 771. n7e pad's own commands (v2, `main` only) are numbered from 1000, clear of the original's: Outdent 1000 (Shift+Tab, no menu item).

## 3. Build environment (has several traps)

- **Toolchain:** `stable-x86_64-pc-windows-gnu`, installed with rustup in `%USERPROFILE%\.cargo`. There is **no Visual Studio or MSVC on this machine**; the GNU toolchain was chosen so that none is needed. `cargo` may not be on PATH in a fresh shell, so prepend `$env:USERPROFILE\.cargo\bin`.
- **MAX_PATH:** the project may sit in a very deep folder (the Claude scratch workspace), and build scripts then fail with "The system cannot find the path specified (os error 3)". Always set a short target directory:
  ```powershell
  $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
  $env:CARGO_TARGET_DIR = "$env:TEMP\n7e_pad-target"
  cargo build --release
  ```
- **Don't use `#[link(kind = "raw-dylib")]`.** On the GNU target it needs `dlltool`, which needs an assembler (`as`), and the toolchain doesn't ship one. We link normally against the MinGW import libraries bundled in `lib/rustlib/x86_64-pc-windows-gnu/lib/self-contained/`. Those cover kernel32, user32, gdi32, comctl32, comdlg32, shell32, advapi32, ole32, winspool and others. If you need a DLL that isn't covered, load it lazily (see below).
- **No `windres` or `rc.exe`.** `build.rs` writes a COFF object with a `.rsrc` section by hand: the manifest (RT_MANIFEST id 1: Common Controls v6, PerMonitorV2 DPI, longPathAware and the Win10 supportedOS), the app icon (RT_GROUP_ICON id 1 plus one RT_ICON per size, split out of `assets/n7e.ico`) and version info (RT_VERSION id 1, added 2026-12-08: ProductName `n7e_pad`, FileDescription "n7e_pad text editor", which Task Manager shows as the process name; file and product version come from the same `RELEASE_VERSION`/`CARGO_PKG_VERSION` as About). `rsrc_section()` builds the type → id → language tree from a list of resources, so adding one means pushing another `Res`. The plugin DLLs carry no version info. Each data entry gets an `IMAGE_REL_AMD64_ADDR32NB` relocation. Don't take Microsoft's icon.
- **PowerShell 5.1 quirks:**
  - Piping a here-string into a native exe doesn't work, so use `git commit -F <file>`.
  - An empty string argument needs `'""'`.
  - `2>&1` wraps stderr lines in error records, so pipe through `% { "$_" }`.
  - `Get-Content -Raw` reads BOM-less UTF-8 as ANSI (mangling `§`, `→`, `—`), and `Set-Content -Encoding utf8` adds a BOM. Edit files with the editor tools, or `[IO.File]::ReadAllText`/`WriteAllText` with `New-Object Text.UTF8Encoding $false`. Write commit message files the same way, or the subject starts with a BOM. For the same reason, keep `.ps1` scripts ASCII (`$([char]0xE9)` for é).
  - Variables are case-insensitive, so a `$H` height parameter clashes with a `$h` window handle.

## 4. Code map

| File | Responsibility |
|---|---|
| `src/main.rs` | `App` state (one global), window procedure, menus and accelerators, commands, find/replace, Go To dialog (in-memory `DLGTEMPLATE`), status bar, word wrap, file open/save flow, command line |
| `src/logic.rs` | Pure text logic with no window state, split out so it can be tested: `find_in`, `replace_all`, `prev_word_start` (Ctrl+Backspace), `shift`/`shift_text` (Tab and Shift+Tab on lines), zoom steps, `split_cmdline`, `print_lines`/`wrap_len`, `nul_to_space`, `fold_table`. **Put new logic here, not in `main.rs`, and test it** |
| `src/plugins.rs` | Plugin loader (`load()`), dispatch (`dispatch()`, `document_loaded()`, `shutdown()`) and the host side of the plugin API (the static `HOST` and its `h_*` functions). See "Plugins" below |
| `plugin_api/` | Crate `n7e_plugin_api`: the plugin ABI. Only `#[repr(C)]` structs, `extern "C"` function-pointer types and constants; `no_std`, no dependencies. Its crate docs are the ABI reference |
| `plugins/vim/` | Crate `n7e_vim`, built as `vim.dll`. `engine.rs` is the pure Vim engine: `Vim::feed(key, &Ctx { t, caret, nl, page, clip })` returns `Effect`s (`Edit`, `Select`, `Undo`, `Save`, `Quit`, `Scroll`, `Replay`, `Wrap`, `Clip`); no Win32 calls (the `"+`/`"*` registers read the clipboard through `Ctx::clip` and write it with `Effect::Clip`), unit-tested against a plain buffer at the bottom of the file; arrow keys arrive as `K_*` private-use codes. Its module doc lists the rules that keep it safe in big files: step by characters (`next_char`/`prev_char`, so surrogate pairs stay whole), count lines from the cursor (`line_down`/`line_up`/`breaks`), cap counts (`MAX_COUNT`). `lib.rs` is the adapter: turns edit-control messages into keys and effects into `HostApi` calls, makes the clipboard calls itself (`clipboard`, `set_clipboard`; the plugin API has none), and sends the status only when it changes |
| `plugins/testplug/` | Crate `n7e_testplug` (`testplug.dll`), for the end-to-end tests only: misbehaves on request through `N7E_TESTPLUG` (refuse, wrong version, short struct), otherwise turns typed `!` into `?`. Not a default workspace member and never shipped |
| `src/text.rs` | `read_file`, `detect`, `decode`, `encode`, `write_file`. `Encoding` enum: Ansi, Utf16Le, Utf16Be, Utf8, Utf8Bom. `decode` turns NULs into spaces (as the original does; the edit control would otherwise stop at the first one and Save would truncate the file). `encode` returns `None` on conversion failure so an empty file is never written |
| `src/filedlg.rs` | Open / Save As with the Encoding combo: hand-written COM vtables (only the called slots are named; the rest are `usize` padding, so **count slots carefully** if you add one), ole32 and `SHCreateItemFromParsingName` loaded with `lazy_fn!`, `CoInitializeEx` on first use. `picker_id`/`from_picker_id` map `Encoding` to the original's numbers. Returns `Outcome::Unavailable` so `main.rs` falls back to the plain dialogs |
| `src/tests/` | Unit and property-fuzz tests (§6). `tests/` holds the end-to-end and monkey tests of the built exe |
| `src/print.rs` | `page_setup()`, `print(interactive)`: wraps lines with `GetTextExtentExPointW`, expands tabs to `logic::TAB_WIDTH` (4), header is the file name and footer is "Page N" |
| `src/settings.rs` | Preferences in `HKCU\Software\n7e_pad` (or `N7E_PAD_SETTINGS_KEY`, §6): font, wrap, status bar, window position, margins (in thousandths of an inch). `sanitize()` clamps everything read from the registry; `main()` also drops a saved position that isn't on any monitor |
| `src/ffi.rs` | Hand-written Win32 types, functions and constants; the `wz!("…")` macro (compile-time UTF-16 string stored in a static); the `lazy_fn!` macro |
| `build.rs` | Resource object: manifest, app icon and version info (see §3) |
| `tools/` | Benchmark, screenshot, UI Automation and Ghidra helper scripts (§6), plus `context-menu.ps1`, the user-facing script that adds or removes Explorer's "Edit with n7e pad" verb for files (§7) |
| `docs/screenshots/` | PNGs used by the README, made by `tools/screenshots.ps1 -Scale 175` (§6): captured at 175% display scale and shown at half their pixel width, so they are sharp on 2x screens, with the real window shadow on a transparent background. Retake them with that script after a UI change, and keep the README `width`s at half the PNG widths |
| `assets/` | Branding: `icon.svg` (master icon), `logo.svg` / `logo-dark.svg` (icon + wordmark, for the README), `wordmark.svg`, `icon-512.png` (repo avatar) and `n7e.ico`. The `.ico` and PNG are generated by `tools/make-icon.ps1` (GDI+, pixel-snapped at small sizes); edit the geometry in both the script and the SVGs. The wordmark is hand-drawn monoline geometry (strokes, circles, arcs), not a font, so there are no font-licence questions. Palette: flat indigo `#4F46E5` (no gradients; the "7" is `#818CF8` in the dark logo), text `#0F172A` / `#64748B` (dark: `#F8FAFC` / `#94A3B8`). `logo.svg` also holds the dark colours, in its own `@media (prefers-color-scheme: dark)` block, so keep it in step with `logo-dark.svg`. The README's `<picture>` alone fails when GitHub's theme and the OS setting disagree: GitHub picks the image from its light/dark *mode*, and under "sync with system" that means the OS setting, whatever theme is assigned to it. With a dark day theme on a light OS, it showed the light logo on a dark page (2026-12-07). Chrome, Edge and Firefox test media queries inside an `<img>` SVG against the page's `color-scheme`, which GitHub and Forgejo set from the theme actually shown, so `logo.svg` turns dark there. `logo-dark.svg` stays static because GitHub forces it for an explicit Dark theme, and Safari tests the OS setting instead. Still wrong: a light night theme on a dark OS (the `<source>` matches on the OS setting). |

### Conventions and invariants
- **Global state:** `app()` returns `&'static mut App` from an `UnsafeCell` static. The UI is single-threaded, so that is sound in practice. Re-entrancy through `SendMessage` is real, so **don't hold an `app()` borrow across a call that can re-enter the window procedure** if you can avoid it: call `app()` again afterwards.
- **`unsafe`:** nearly all of it is Win32 FFI and can't go. Put it around the FFI calls rather than whole functions, so safe code isn't hidden inside (`command()`, `text::encode()`). The two hazards the compiler can't check are `app()`'s aliased `&mut` (above) and `with_text`'s closure rule (below). Making `app()` sound would mean moving `App`'s fields into `Cell`s; not judged worth it (2026-12-05).
- **Wide strings:** use `wz!("literal")` for constants; it is evaluated at compile time with no allocation. Use `wide(&str)` for strings built at runtime.
- **Reading the text:** `with_text(|&[u16]| …)` borrows the edit control's buffer directly through `EM_GETHANDLE` and `LocalLock`, without copying. Don't send messages that change the text inside that closure.
- **Selection:** use `get_sel()`, which passes pointers to `EM_GETSEL`. The packed return value of `EM_GETSEL` truncates at 65535.
- **Undo:** text changes go through `EM_REPLACESEL(TRUE, …)` so they can be undone. Replace All builds the new text once and does a single `EM_REPLACESEL`, giving one undo step and avoiding O(n²) work.
- **Tab and Shift+Tab** (v2, 2026-12-08): Shift+Tab is an accelerator for `IDM_OUTDENT`, so, like every other shortcut, plugins never see it and the Find dialog keeps it for moving focus back. Tab stays a `WM_CHAR` that plugins see first, because an accelerator would type tabs in Vim's Normal mode; `edit_subclass` indents whenever text is selected (with none, Tab types a tab). Both go through `logic::shift` (Vim keys' `>` and `<` rules) and one `EM_REPLACESEL`.
- **Tab width** (v2, 2026-12-08): 4 columns (`logic::TAB_WIDTH`) on screen, in print and for Shift+Tab; the Vim plugin's `<` has its own 4. The original keeps the control's default of 8. The control turns `EM_SETTABSTOPS` into pixels from the font and zoom it has at that moment and keeps those pixels through later changes, so `set_tab_stops()` runs after every `WM_SETFONT`, `EM_SETZOOM` and Ctrl+wheel (in `edit_subclass`, and in `create_edit()`, whose font comes before the subclass). `tabs_are_four_characters_wide` checks every zoom level.
- **Scroll bars** (v2, 2026-12-09) are in view only when there is something to scroll. The control only greys out a bar it doesn't need, and once `ShowScrollBar` hides one the control stops updating its range, so it never comes back. So the control keeps both bars, and `layout()` makes it one bar wider or taller (`GetSystemMetricsForDpi`), pushing an unneeded bar just past the visible area. `edit_call` runs `layout()` again after any outermost message that changes `scroll_needed()` (read with `GetScrollInfo`; `App.bars` is what `layout()` last used). The control sits under the status bar (`HWND_BOTTOM`, `WS_CLIPSIBLINGS`), which covers a pushed-out horizontal bar.
- **Line numbers:** use the `EM_FILELINE*` messages, which count physical lines even when word wrap is on. Use `EM_GETCARETINDEX` for the caret; selection start and end can't tell you which end the caret is at.
- **Word wrap** recreates the edit control, because wrapping depends on its window styles. `toggle_wrap()` carries over the text, selection, modified flag, zoom and EOL mode. **Undo history is lost**, as in the original. Any new state stored on the control must also be carried over there.
- **Saving** opens the file with `OPEN_ALWAYS`, writes it and calls `SetEndOfFile`. This writes in place and keeps the file's ACLs, attributes and hard links. Don't switch to write-temp-then-rename without thinking about that.
- **Out of memory:** a failed allocation aborts a Rust program, and the unsaved document goes with it. So copies the size of the document use `try_reserve_exact` and fail over to the original's "Not enough memory" box (`out_of_memory()`), leaving the document alone: `text::encode` (Save), Word Wrap's copy, Tab/Shift+Tab's new lines, and `text::read_file` (Open, reported as too large). Do the same for any new document-sized copy. Still infallible: `text::decode` (Open has already dealt with unsaved changes by then) and Replace All's new text. `replace_sel` takes its buffer by value, so Replace All hands the result over without another copy.
- **Settings** are saved by `save_settings()` on `WM_CLOSE`, and on `WM_ENDSESSION` because logoff and shutdown end the process without a `WM_CLOSE`.
- **Unsaved-changes flag:** the edit control's `EM_GETMODIFY` is the single source of truth. The title bar shows `*` when modified; `App.title_dirty` only avoids redundant `SetWindowText` calls.
- **Calling the stock edit proc:** always go through `edit_call()`, which counts nesting in `App.edit_depth`. The edit control **undoes typed text by sending itself `WM_CHAR` backspaces**; plugins only get messages while `edit_depth == 0`, otherwise Vim's Normal mode swallowed those backspaces and `u` silently did nothing. Found by `vim_undo_reverts_whole_commands`. Plugins never need to know about this.
- **Vim and undo:** the control's undo is one level that toggles. An insert command and the typing after it come out as one step only if the typing starts where the command's `EM_REPLACESEL` ended, which is why `O` breaks the line *above* at its end (except on line 1). `cw`/`cc` (delete, then type at the same place) also merge.
- **Block caret:** a plugin asks for one with `set_caret(CARET_BLOCK)`; the host stores it in `App.caret_block` and `apply_caret()` redraws it with `CreateCaret` after `WM_SETFOCUS`, `WM_SETFONT`, `EM_SETZOOM` and Ctrl+wheel, since the control recreates its caret on those. Vim's Visual and Insert modes ask for the normal thin caret.

### Plugins
- **ABI:** C only, versioned (`API_VERSION` in `plugin_api`). The DLL exports `n7e_plugin_init(host, api_version) -> *const PluginApi`; null refuses. Both structs start with `size` and `version`; the host skips a plugin whose `version` differs or whose `size` is smaller than its own `PluginApi`. Adding a field at the end of either struct is compatible only if the reader checks `size` first; anything else bumps `API_VERSION`.
- **Memory:** neither side frees the other's memory. Strings cross as `Utf16`/`Utf8` (pointer, length) and are copied by the receiver. No `Vec`, `String` or `Box` in the ABI.
- **Text borrowing:** `HostApi::text` locks the edit buffer (`EM_GETHANDLE` + `LocalLock`) and keeps it locked in `App.text_lock`; `unlock_text()` runs before every host function that changes the text and when each callback returns. A plugin must not keep the slice across a change.
- **No re-entry:** every callback (message, document loaded, shutdown) goes through `plugins::each()`, which calls no plugin while `App.in_plugin` is set; `guarded()` sets it around each callback. So when a host function shows a dialog (Save's encoding prompt, say), messages meanwhile skip the plugins instead of reaching one that is mid-callback.
- **`call_edit`** sends the message to the edit control through `edit_subclass` (the plugins are skipped, as one is running), so n7e pad's own handling still applies: a `.`-replayed Ctrl+Backspace deletes a word instead of typing a DEL character (`vim_dot_replays_ctrl_backspace`).
- **Shutdown** runs once, at `WM_DESTROY` or `WM_ENDSESSION` (logoff), and clears `App.plugins`, so nothing reaches a plugin after it (the edit control still gets messages while it is destroyed).
- **Out of memory:** `h_replace` copies the plugin's text with `try_reserve_exact`, like the host's own document-sized copies (above). Vim's `p` refuses a paste it can't allocate (`E342`).
- **Loading:** `GetModuleFileNameW` gives the exe folder; `FindFirstFileW("<dir>\plugins\*.dll")` lists files (directories and 8.3-alias matches skipped), sorted by ASCII-lowercased name; each is loaded **by full path** with `LoadLibraryExW(LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)` under `SetThreadErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX)`, so a bad file never shows a system error box. Unusable DLLs are freed again and listed in About as "not loaded". Plugins load synchronously in `main()` after the edit control and font exist, before the first document, because measuring showed no cost (§5).
- **Status and title:** `set_status` writes status-bar part 0 (kept in `App.plugin_status` and re-shown by `update_status(true)`). With the status bar hidden, text flagged `STATUS_PROMPT` goes in the title bar (`App.status_title`) and the title comes back when the prompt ends.
- **Profiles are workspace-wide**, so `panic = "abort"` applies to plugins too: a plugin panic ends the editor, as a Vim panic did before. Each Rust plugin DLL carries its own copy of `std` (`vim.dll` is about 310 KB).
- **Out of scope for v1** (each is more API to keep stable): plugin menu items and commands, plugin settings UI, hot reload, unloading.
- The old `VimMode` registry value is no longer read or written; one left in the registry is ignored.

## 5. Startup-performance decisions (don't regress these)

1. **No crates.** Release profile: `lto = true`, `codegen-units = 1`, `panic = "abort"`, `opt-level = 3`, `strip = true`. The binary is about 410 KB, mostly Rust's `std` formatting.
2. **Only core DLLs are imported at load time:** KERNEL32, USER32, GDI32, COMCTL32, ADVAPI32, plus what `std` brings in (msvcrt, ntdll). **comdlg32, shell32 and ole32 load lazily** through `lazy_fn!`. It calls `LoadLibraryExW(…, LOAD_LIBRARY_SEARCH_SYSTEM32)` and caches the `GetProcAddress` result in an `AtomicUsize`. Check after any change with `tools/` or a strings scan of the exe: comdlg32 and shell32 should appear only as UTF-16 strings, not as ASCII import entries.
3. **`WS_EX_ACCEPTFILES` replaces `DragAcceptFiles`**, which would load shell32 at startup. `DragQueryFileW` is lazy.
4. **The status bar is created lazily**, along with `InitCommonControlsEx` and the caret WinEvent hook, and only when it's visible. The hook is removed when the status bar is hidden.
5. **The case-folding table for Find** (64K `u16`, built with `CharLowerBuffW`) is built on the first case-insensitive search, not at startup.
6. **Loading a file** takes one `ReadFile` into a buffer of the right size, `MultiByteToWideChar` (a sizing call, then the conversion) and one `WM_SETTEXT`, with no line-ending conversion. Pure-ASCII and UTF-8 files go through `str::from_utf8` validation. `IsTextUnicode` is skipped unless the first 4 KB contains a NUL byte. Measured and not worth doing (2026-12-07, 22 MB ASCII file, release build): skipping the sizing call by converting into a buffer as long as the input. The sizing call takes 2 ms of `decode`'s 30 ms; most of the rest is Windows mapping in the fresh 44 MB buffer, which a plain widening loop pays too (16 ms).
7. **Find** tests the first character before comparing the whole pattern, in both directions. Keep `find_in` as plain `while` loops: as iterators with closures it ran three times slower (45 ms instead of 14 ms for a miss in 22 MB). Find Previous used to compare the whole pattern at every position: 61 ms, now 9 ms.

**Baseline** (`tools/bench.ps1`, launch until `WaitForInputIdle` and the main window exists; the times include about 50 ms of `Start-Process` overhead):

| | system notepad.exe | n7e_pad |
|---|---|---|
| Empty window | 82 ms median | 77 ms median |
| 22 MB file (400k lines) | 279 ms | 209 ms |

**Plugins** (`src/plugins.rs`): with no `plugins` folder the cost is one `GetModuleFileNameW` and one failed `FindFirstFileW`; with plugins present they load synchronously before the window is shown. Measured on 2026-12-05 with `tools/bench.ps1 -Runs 20`, two rounds each, `N7E_PAD_SETTINGS_KEY` set to a throwaway key. The machine was faster that day than for the baseline above, so compare within this table:

| Empty window, median | Round 1 | Round 2 |
|---|---|---|
| `main` before plugins | 46.8 ms | 45.7 ms |
| plugins branch, no `plugins` folder | 46.5 ms | 46.7 ms |
| plugins branch, `plugins\vim.dll` | 46.7 ms | 46.4 ms |

No measurable difference, so loading was not moved after the window is shown. Sizes: `main`'s exe 412 KB; the old built-in-Vim exe 492 KB; the plugin-host exe 434 KB plus `vim.dll` 319 KB. Avoid Unicode case mapping (`to_lowercase`) in the host: it pulled in about 8 KB of tables.

**Vim keys in a big file** (2026-12-07, the engine alone, release build, cursor at the end of a 22 MB, 400k-line buffer): `dd` and `yy` took 40 ms, and `G`, `$`, `D`, `>>`, Ctrl+D/U/B and `:w` 20 to 25 ms, because they counted lines from the top of the document. All of them now take under 0.05 ms. Typing in Insert mode makes no host calls beyond the key itself, and the status is sent only when it changes.

**4-column tabs** (2026-12-08, release builds of the change and of the commit before it, `tools/bench.ps1 -Runs 20`, two rounds): startup is unchanged, because the tab stops are set before any text is loaded. Empty window: 65.5 / 66.8 ms before, 64.8 / 69.2 ms after. 22 MB file: 221 / 215 ms before, 219 / 225 ms after. The cost is in zoom and font changes: `EM_SETTABSTOPS` makes the control lay the text out again, so each of them now does that twice. Per zoom step, word wrap off: 40 → 68 ms (100 KB), 78 → 156 ms (22 MB). Word wrap on: 79 → 159 ms (100 KB), 0.79 → 1.5 s (1 MB), 15.6 → about 34 s (22 MB). No way round it was found. The control keeps the tab stops' pixels through zoom and font changes, `EM_SETTABSTOPS` lays the text out whatever the order, and leaving out the `InvalidateRect` saves nothing.

**Scroll bars only when needed** (2026-12-09, release builds of the change and of the commit before it, `tools/bench.ps1`, two rounds): empty window 76.3 / 76.2 ms before, 76.1 / 75.0 ms after (20 runs); 22 MB file 212 / 208 ms before, 210 / 224 ms after (20 runs, noisy). With Word Wrap on, a 2 MB file opened in 3.00 / 2.95 s before and 1.77 / 1.78 s after (5 runs); why it got faster wasn't looked into. A 22 MB file with Word Wrap on takes more than the script's 10 s either way. The cost is elsewhere: when a wrapped document crosses into needing the vertical bar (a big paste into a short one, say), the control lays it out once more at the narrower width.

Re-run this after any change that touches startup or loading. Adding a crate, a COM call or a new static import at startup needs a measurement to justify it.

## 6. Testing

`cargo test` runs four layers of automated tests (set `CARGO_TARGET_DIR` as in §3). CI (`.github/workflows/ci.yml`) runs them all on every push, in debug (overflow checks on) and in release.

| Layer | Where | What it covers |
|---|---|---|
| Unit | `src/tests/unit.rs` | `logic`, `text` (detect/decode/encode, files on disk, hard links), `settings::sanitize`, `wz!`, the Go To dialog template (actually instantiated) |
| Vim engine | `plugins/vim/src/engine.rs` (`mod tests`; `cargo test -p n7e_vim`) | Key sequences against a plain buffer (`Buf`, which checks every edit and selection is in bounds and doesn't split a surrogate pair): motions, operators, text objects, `.` repeat, Visual mode, registers (`Buf::clip` stands in for the clipboard), search, ex commands, emoji, huge counts. `fuzz_random_keys` feeds random keystrokes to random text (5000 cases by default, about 5 s per million in release); it found the `ß`→`SS` cursor bug on its first long run |
| Property fuzzing | `src/tests/fuzz.rs` | Random input against reference implementations and invariants: find/replace vs naive versions, decode never leaves a NUL, UTF-16/UTF-8/ANSI round trips, Ctrl+Backspace always progresses, Tab/Shift+Tab on lines vs a line-by-line version that cuts by columns, command-line round trips, print wrapping, settings clamping |
| End-to-end | `tests/gui.rs` | Launches the real exe and drives it with window messages: every encoding and line-ending kept on save, the ANSI-loss prompt (also for look-alikes such as Ł), NUL handling, missing-file prompt (Yes/No/Cancel), close prompts, Replace (only a selected match, then the next), Replace All (one undo step), a tab as wide as 4 spaces (large font, every zoom level, after Word Wrap), Tab and Shift+Tab on lines (Shift+Tab through its command: the caret's line, selected lines, one undo step, the caret's end kept), Find Next/Previous/not found, wrap-around (status text, saved options), Go To (incl. out of range), scroll bars in view only when needed (and wholly out of view otherwise), word wrap state carry-over, settings persistence (also saved at logoff, `WM_ENDSESSION`), the saved window position reopening exactly (normal and maximized), junk/off-screen registry values, plugins (Vim keys only with `vim.dll`, editing, `:w`, `:q!`, `u` after each kind of change, `.` replaying Ctrl+Backspace; a plugin gets keystrokes; empty, non-DLL, export-less, refusing, wrong-version and short-struct DLLs are skipped quietly and listed as not loaded in About) |
| Monkey | `tests/monkey.rs` | Thousands of random keystrokes, selections and menu commands; checks the app stays alive and responsive with no error box, and that Save writes exactly the on-screen text. `monkey_vim` does the same with `plugins\vim.dll` loaded (no `:`, so it can't type `:q`, and no `*`, Ctrl+C, Ctrl+X or Ctrl+V, so it never touches the real clipboard) |

**Plugins in the end-to-end tests:** Cargo doesn't build another member's `cdylib` for an integration test, so `plugin_build_dir()` in `tests/common/mod.rs` runs `cargo build -p n7e_vim -p n7e_testplug` once per test binary, in its own target folder (`<target>\plugin-tests`) so it never waits on the outer cargo's lock, in the same profile as the tests. `Install` copies the exe into a temp folder with the chosen `plugins\` files, so tests with and without plugins can run side by side; tests that don't use `Install` run the exe from the target folder, which has no `plugins` folder.

Knobs: `N7E_FUZZ_ITERS` (cases per property, default 10000), `N7E_MONKEY_STEPS` (default 1500), `N7E_FUZZ_SEED` (number, `0x…` or `random`; each test prints its seed, so replay a failure with that value). The Vim engine's `fuzz_random_keys` reads the same two. `.github/workflows/fuzz.yml` runs 2M cases per property (and for the engine) and 20k monkey steps nightly with random seeds. A 1M-case run takes about 10 s in release.

Why no cargo-fuzz: libFuzzer needs nightly, MSVC and external crates (§3, §5 rule them out), so fuzzing is done with the in-repo property tests instead.

How the end-to-end tests work (`tests/common/mod.rs`): only messages Windows marshals between processes are used (WM_GETTEXT/WM_SETTEXT, WM_CHAR, WM_COMMAND, EM_SETSEL, EM_GETSEL with null pointers). Commands that open a modal dialog must be **posted** (`command_async`), or the test blocks. Each instance gets its own registry key through **`N7E_PAD_SETTINGS_KEY`** (the app reads `HKCU\Software\<value>` instead of `n7e_pad`), so tests never touch real settings; they don't use the clipboard. The Open / Save As tests (`choose_encoding`, `submit_file_dialog` in `tests/common`) find the Encoding combo as the dialog's only *direct* `ComboBox` child, and the file name as the first visible nested `Edit`. Traps found while writing them: the file dialog only takes a combo choice on **`CBN_SELENDOK`** (`CB_SETCURSEL` + `CBN_SELCHANGE` alone is ignored); an MB_OK message box's button has id `IDCANCEL`, not `IDOK`; a dialog can close while you query it (use `try_get_text`); and `nul.txt` (any reserved device name, even with an extension) can't be used as a fixture name. These tests need an interactive desktop, which GitHub's Windows runners have.

Scripted checks and helpers, all in `tools/`:

- `bench.ps1 -Exe <exe> [-File <path>] [-Runs N]` measures startup time and prints the window title.
- `screenshots.ps1 [-Scale 175]` retakes the README screenshots (main window, Edit menu, Replace dialog) from the release build. It drives the app with window messages and its own settings key, captures each window over a white and then a black backdrop window and works out every pixel's alpha from the difference (so the shadow and the translucent inactive border come out right), and crops all three to the same shadow margins. `-Scale` switches the main display's scale through the undocumented `DisplayConfigSetDeviceInfo` type -4 (what the Settings app uses) and restores it in a `finally`. It changes the whole desktop, so ask the user first. 175% is the most this VM's 1609×1121 display offers without signing out. The Edit menu needs a real mouse click (a posted `WM_NCLBUTTONDOWN` doesn't open it), so the pointer moves briefly. The click is refused if another window covers the point.
- `snap.ps1 -Exe <exe> -File <path> -Out <png> [-Keys "<SendKeys>"]` launches the app, sends keystrokes and saves a PNG of the window. Read the PNG to check the UI visually. Example keys: `"^{END}"`, `"^{ADD}"` (zoom in), `"^s"` (save). It kills the process afterwards. **Computer-use tools can't target this exe**, because it isn't a Start-menu app, so use this script.
- `uia.ps1` dumps the UI Automation tree; the edit control's text shows up as the Pane name. The status-bar parts are *not* exposed to UI Automation, so use `snap.ps1` for those.
- Save round-trip check: copy a fixture, open it with `snap.ps1` using keys such as `"^{END}x{ENTER}^s"`, then hex-dump the file. Confirmed so far: LF files stay LF, including new lines typed with Enter; UTF-16 LE keeps its BOM and CRLF.

The fixtures used so far are generated on the fly: UTF-8 with LF and non-ASCII text, UTF-16 LE with BOM, ANSI (`caf\xE9`), and a 22 MB CRLF file.

**Not covered by any test yet:** Print, Page Setup, Font dialog, the plain fallback Open/Save As dialogs, drag-and-drop (WM_DROPFILES needs an HDROP in the target process), `/p` (would print to the real default printer), clipboard commands and the Vim plugin's clipboard registers (`"+`/`"*`; their Win32 side was checked by hand on 2026-12-08, and such a check overwrites the real clipboard, so ask the user first; Visual-mode Ctrl+C, Ctrl+X and Ctrl+V, added 2026-12-08, are `"+y`, `"+d` and `"+p` in the engine, unit-tested there, and take the same Win32 path), moving the window to a monitor with a different DPI, the Shift+Tab key itself (a posted key carries no Shift state, so the test sends `IDM_OUTDENT`; the key was checked by hand with `snap.ps1` on 2026-12-08), and the out-of-memory paths (Save, Open, Word Wrap, Tab and Shift+Tab keep the document when memory runs out). The window-position test only catches the creep it guards against (saved workspace coordinates read as screen ones; see `main()`) when the taskbar is at the top or left. `tools/context-menu.ps1` isn't in CI either, because it writes to the real `HKCU\Software\Classes`. It was checked by hand on Windows 10 on 2026-12-07 with `Shell.Application`: the verb is listed for a file but not for a folder, opens the file with its path quoted, and `-Uninstall` (run twice) removes it.

## 7. Known gaps and future work

Highest value first:
1. Encoding picker leftovers (the picker itself was added on 2026-12-05): no GB18030 item for the 936 code page, no `iDefaultEncoding` setting (new files are always UTF-8, the original's default), and the COM-failure fallback has no picker (the original's uses a hook + template). The ANSI-loss prompt is our own Yes/No/Cancel wording, not the original's string 27 (OK/Cancel).
2. `.LOG`: the original appends the time and date when it opens a file whose text starts with `.LOG` (seen in the decompiled loader next to the NUL→space loop). Not implemented.
3. Find: no whole-word option (the original hides it too, with `FR_HIDEWHOLEWORD`). The original also treats a Select All selection as "search from the top"; not copied.
4. The About box is an in-memory dialog (icon, version, the list of plugins from `logic::plugin_list`). There is deliberately no Send Feedback item (see below).
5. Possible speed-up: the Find case-insensitive search is a naive O(n·m) scan with a fast first-character check, which is fine for normal files.
6. Known lossy edges, documented by tests rather than fixed: an odd trailing byte in a UTF-16 file is dropped; unpaired surrogates become U+FFFD when saved as UTF-8 (no warning, unlike ANSI); text starting with U+FEFF saved as UTF-8 without BOM reads back as UTF-8 with BOM.
7. Vim keys: plain-text search only (no regex), single-level undo (the control's), no macros, marks, Replace mode or visual block. Registers (added 2026-12-08) lack the read-only ones (`".` `":` `"/` `"%`), `:registers`, Insert-mode `Ctrl+R`, a register for `:d`/`:y`, and `.` stepping `"1p` on to `"2p`. Two `shortcut:`s: clipboard text ending in a line break always puts as lines, even our own charwise `"+y` (`fetch`), and a delete within a line by `%`, `/`, `?`, `n`, `N`, `{` or `}` skips `"1` (`store`). On the first line, `u` after `O` removes the typed text but leaves the new empty line. `Ctrl+F` stays Notepad's Find, so Vim's page-down is missing; `Ctrl+B` is there. Visual `p` with an empty register (so Ctrl+V with no text on the clipboard) keeps the selection, where Vim deletes it anyway (decided 2026-12-08). Since Search with Bing went, `Ctrl+E` reaches the plugin, but the engine has no scroll-line keys (`Ctrl+E`, `Ctrl+Y`) yet. `j`/`k` keep the column in UTF-16 units, so an emoji earlier in one line shifts it by one on the next. A count larger than the number of matches makes `n` stop on the first match instead of going round again (marked `shortcut:` in `search_n`). `:` ranges and `'<,'>` still count lines from the top of the document, once per command.
8. Explorer context menu (`tools/context-menu.ps1`, added 2026-12-07): it registers a static verb at `HKCU\Software\Classes\*\shell\n7e_pad` (`*` means files only). Windows 11 shows static verbs only under "Show more options". Getting into its short top-level menu needs package identity (a signed sparse package, Windows 10 2004+) plus a COM DLL implementing `IExplorerCommand`, declared through the manifest's `windows.fileExplorerContextMenus` extension. Not done.

**Decided not to do** (the user, 2026-12-05; listed under "Differences by design" in the README):
- Hiding known extensions in the title bar. The original follows Explorer's setting; n7e pad always shows the extension.
- Custom header and footer in Page Setup (the original's `&f &p &d &t &l &c &r` codes). Printing keeps the file name header and "Page N" footer.
- Send Feedback menu item. Listed under "Differences by design" in the README.
- Search with Bing (Edit menu, Ctrl+E). Removed at the user's request on 2026-12-05, with its URL encoder `url_query`. Ctrl+E now reaches the edit control, which ignores it.

## 8. Git and publishing workflow

- **Remote:** `ssh://git@<forgejo-host>/craig/n7e_pad.git`, a self-hosted Forgejo. Branches `main` (v2) and `v1` (see §1). Releases are tags `vX.Y.Z`; v1 fixes have bumped the last number.
- **SSH:** Forgejo's SSH is **not on port 22**; port 22 is the Debian host's own sshd, which will reject the key. `~/.ssh/config` maps `<forgejo-host>` to the LAN host on **port 49173** and uses `~/.ssh/id_ed25519_notepad_rs`. That key has no passphrase and authenticates as Forgejo user `claude`. The repo's local `core.sshCommand` points at the same key.
- **Commit identity and signing:** set in the **repo's local** git config, not globally, so the owner's other repos aren't affected:
  - `user.name = n7e_dev1`, `user.email = dev1@n7e.dev`, chosen by the user.
  - `commit.gpgsign = true` and `tag.gpgsign = true` with key `A215AB19694C35BDCF2D3CF797618EE7915DE924` (ed25519, no passphrase).
  - `gpg.program = C:/Program Files/Git/usr/bin/gpg.exe`.
- **GnuPG quirk:** Git for Windows' GnuPG 2.4 defaults to `keyboxd`, which isn't shipped. `~/.gnupg/common.conf` has `use-keyboxd` removed. If gpg errors with "No Keybox daemon running", that's the cause.
- Git for Windows 2.56.1 lives at `C:\Program Files\Git`. Add `C:\Program Files\Git\cmd` to PATH if `git` isn't found.
- **Commit messages:** write them to a file and use `git commit -F`. **Don't add a `Co-Authored-By: Claude …` trailer or any other Claude/AI attribution** to commit messages or PR descriptions. The user decided this on 2026-12-04, and it overrides any default attribution guidance from the harness. Check the signature with `git log --show-signature -1`.
- **Never commit** `/target/`, `/dist/` or `/analysis/` (decompiled code); they're in `.gitignore`.
- **Pushing is outward-facing:** get the user's go-ahead before pushing unless they've already asked for it in the current request.

## 9. The user's working style (as seen so far)

- Wants to be told before anything is installed, and explicitly approved installs. Rust was installed with rustup (GNU) and Git for Windows from the official release; both downloads were checked against hashes and signatures before running.
- Prefers decisions recorded and deferred items noted rather than silently dropped.
- Is comfortable with a technical level of detail.
