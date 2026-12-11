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
- Undo and redo many steps back and forth (Ctrl+Z, Ctrl+Y).
- Several files open in one window, listed in a Files menu, with Ctrl+Tab back to the last one.
- A session: close n7e pad and start it again, and every document comes back, unsaved text and Untitled documents included.
- Zoom, word wrap, font selection and a status bar.
- Plugins: DLLs dropped into a `plugins` folder next to the exe. Vim keys come as one (see [Vim keys](#vim-keys) and [Plugins](#plugins)).

<p align="center">
  <img src="docs/screenshots/edit-menu.png" alt="The Edit menu" width="387">
  <img src="docs/screenshots/find.png" alt="The Replace dialog" width="387">
</p>

## Versions

n7e pad comes in two lines:

- **v1** stays as close as possible to Windows 10 Notepad. It gets bug fixes when needed, but no new features. It lives on the `v1` branch, and its releases are tagged `v1.x.y`.
- **v2** adds some modernisations on top of the original. Where v2 behaves differently from the original, it is listed under [Differences by design](#differences-by-design). v2 is developed on the `main` branch.

A bug fixed in v2 that v1 also has is fixed in v1 too, with a new v1 release.

If you clone the repository and build the `main` branch, you get the latest v2 features, including ones not yet in a release. Check out the `v1` branch instead for the faithful Notepad. See [Building from source](#building-from-source).

### New in v2

- **Vim keys**: Normal, Insert and Visual modes, motions, operators, text objects, registers (`"+` is the Windows clipboard), `.` repeat, search and `:` commands, with a block cursor and the mode shown in the status bar. See [Vim keys](#vim-keys).
- **Plugins**: DLLs dropped into a `plugins` folder next to the exe add features; Vim keys is the first. See [Plugins](#plugins).
- **Undo and redo** go back up to 10,000 steps and forward again: **Edit > Undo** (Ctrl+Z) and **Edit > Redo** (Ctrl+Y or Ctrl+Shift+Z). Typing comes back a word at a time, a run of Backspaces or Deletes as one step, and every other change (paste, cut, Replace All, Tab on lines) as one step each. Undoing back to the last save clears the `*` in the title, and Word Wrap no longer loses the history.
- **Several files in one window**: **File > Open** and **File > New** open a document beside the others instead of replacing the one shown, and **File > Close** (Ctrl+F4) closes it. The **Files** menu (the `files.dll` plugin) lists them, with `*` on those with unsaved changes; choose one to show it. **Ctrl+Tab** goes back to the last document shown, and pressing it again returns. Each document keeps its own selection, scroll position, zoom and undo history.
- **Settings in a text file**: preferences live in `.n7e_pad\config` in your user folder, plain `name=value` lines you can edit. See [Settings](#settings).
- **Spaces for Tab**: Tab types spaces up to the next tab stop, and indenting adds 4 spaces, unless the config file says `tabs_to_spaces=false`. See [Settings](#settings).
- **The session**: closing n7e pad saves its documents, unsaved text and Untitled documents included, without asking, and the next start opens them all again. See [Plugins](#plugins).

## Install

Download `n7e_pad-<version>-x86_64-windows.zip` from the Releases page, unzip it anywhere and run `n7e_pad.exe`. There is no installer. The zip also holds `plugins\vim.dll` (Vim keys), `plugins\lines.dll` (line numbers) and `plugins\files.dll` (the Files menu); delete any of them to turn it off, or download the bare `n7e_pad-<version>-x86_64-windows.exe` instead for a plain Notepad. Preferences are stored in a plain-text file, `.n7e_pad\config` in your user folder (see [Settings](#settings)).

```powershell
n7e_pad.exe "C:\path\to\file.txt"
```

To build it yourself, see [Building from source](#building-from-source).

### Settings

n7e pad remembers the font, Word Wrap, the status bar, the window's position and size, and the Find options in `%USERPROFILE%\.n7e_pad\config` (in `%HOME%` instead, if that is set), the folder that also holds `files.dll`'s session. It is plain text, one `name=value` per line:

```ini
# Lines starting with # or ; are comments.
font=Consolas
font_size=11
word_wrap=true
status_bar=true
tabs_to_spaces=true
window_x=182
window_y=182
window_width=1207
window_height=790
window_maximized=false
```

You can edit it in any text editor, n7e pad included, even while n7e pad is open: when a window closes it writes only the settings you changed in that window, and keeps every other line, comments too. Delete a line and that setting is back at its default next time (a window may write the line again, with the default value). Names it doesn't know and values it can't read are ignored, and out-of-range values fall back to the defaults. Delete the file to go back to the defaults. A change you make in the file takes effect in windows opened after it.

One setting has no menu item, so the file is the place to change it: `tabs_to_spaces`. While it is `true`, the default, Tab types spaces up to the next tab stop (tab stops are every 4 columns) instead of a tab character, and Tab with text selected, like Vim keys' `>`, indents each line with 4 spaces. Set it to `false` for tab characters, as in the original. Either way, tabs already in a file stay tabs, and Shift+Tab removes either kind of indentation.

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

## Vim keys

Vim keys are a plugin, `vim.dll`. They are on when `plugins\vim.dll` sits next to `n7e_pad.exe` and off when it doesn't; **Help > About n7e_pad** lists the plugins that loaded. A change takes effect the next time the editor starts. With Vim keys on, the editor starts in Normal mode with a block cursor; the status bar shows the mode, any half-typed command, and the `:` or `/` line as you type it. If the status bar is hidden, the command line appears in the title bar instead.

| | Supported |
|---|---|
| Modes | Normal, Insert (`i a I A o O`), Visual (`v`), Visual Line (`V`), `Esc` / `Ctrl+[` |
| Motions | `h j k l`, arrows, `w b e W B E`, `0 ^ $`, `gg G`, `{ }`, `%`, `f F t T ; ,`, `Enter + -`, counts (`3w`) |
| Operators | `d c y > < g~ gu gU` with any motion or text object, doubled for whole lines (`dd`, `>>`) |
| Text objects | `iw aw iW aW`, `i" a" i' a'`, `i( a( ib`, `i[ a[`, `i{ a{ iB`, `i< a<` |
| Edits | `x X s S D C Y r J ~ p P`, `.` repeat, `u` undo, `Ctrl+R` redo (both with counts) |
| Registers | `"x` before a yank, delete, change or put: `"a`–`"z` (`"A`–`"Z` append), `"0` (last yank), `"1`–`"9` (deletes of a line or more), `"-` (smaller deletes), `"_` (discard), `"+` and `"*` (the Windows clipboard) |
| Search | `/ ? n N * #` (plain text, wraps around) |
| Scrolling | `Ctrl+D Ctrl+U Ctrl+B`, `zz zt zb` |
| Ex commands | `:w :q :q! :wq :x`, `:N` (go to line), `:s/a/b/g` with `%`, `N,M` or `'<,'>` ranges, `:d`, `:y`, `:set` |
| Options | `:set` with `wrap`, `number` (`nu`), `relativenumber` (`rnu`), `ignorecase` (`ic`), `smartcase` (`scs`), each turned off with `no` in front (`:set nornu`); several at once (`:set ic scs`) |

**vimrc.** At startup Vim keys read the `set` lines of your vimrc, the first of `_vimrc`, `vimfiles\vimrc` and `.vimrc` found in `%HOME%` (or `%USERPROFILE%` when `HOME` isn't set), so an existing Vim setup carries over. Everything else in it (mappings, `syntax`, plugins, options n7e pad doesn't have) is skipped without a message.

`number` and `relativenumber` need `plugins\lines.dll`, which shows the numbers. As in Vim, both start off, so with Vim keys on there are no line numbers until your vimrc or a `:set` asks for them. `set number` numbers each line; `set relativenumber` numbers lines by their distance from the caret's, with 0 on its own line; both together show the caret's line's own number instead of the 0.

Limits, mostly set by the Windows edit control underneath:

- `u` undoes one command at a time, as Vim does (an insert and its typing count as one), and `Ctrl+R` redoes. The history is the editor's, so Edit > Undo and Redo and `Ctrl+Z` step through the same changes. It has no branches (`g-`, `:undolist`).
- Yanks and deletes reach the Windows clipboard only through `"+` or `"*`. In Normal and Insert mode `Ctrl+C`, `Ctrl+X`, `Ctrl+V` and `Ctrl+Z` keep their Windows meaning. In Visual mode the first three copy, cut or paste over the selection as `"+y`, `"+d` and `"+p` do, `Ctrl+Z` undoes, and each returns to Normal mode. Every Notepad shortcut (`Ctrl+F`, `Ctrl+S`, …) still works.
- Search and `:s` match plain text, not regular expressions.
- `:set` has only the on/off options above: no `:set nu!` toggles, `:set nu?` or values such as `tabstop=4`. In a vimrc, a `set` inside an `if` block always runs. There is no `expandtab` either: `>` and Tab in Insert mode follow the editor's own `tabs_to_spaces` setting (see [Settings](#settings)), spaces unless it is turned off.
- No macros, marks, Replace mode or visual block mode. No read-only registers (`".`, `":`, `"/`, `"%`), `:registers` or `Ctrl+R` in Insert mode.

## Plugins

At startup n7e pad loads every `*.dll` in the `plugins` folder next to `n7e_pad.exe`, in file-name order. To install a plugin, copy its DLL there; to remove it, delete it. Without a `plugins` folder nothing is loaded and startup is unchanged. A DLL that isn't a usable plugin is skipped without an error message and shows as "not loaded" in **Help > About n7e_pad**.

Plugins are ordinary native code running inside the editor, with no sandbox, so only install ones you trust. If a plugin crashes, the editor closes with it.

Line numbers are a plugin too, `lines.dll`: with `plugins\lines.dll` in place, each line's number is shown in a shaded strip left of the text. With Word Wrap on, only the first row of each line gets one. With Vim keys on, the numbers follow Vim's `number` and `relativenumber` options, which start off (see [Vim keys](#vim-keys)): put `set number` in your vimrc to keep them.

The Files menu is a plugin too, `files.dll`: it lists the documents open in the window, numbered, with a check mark on the one shown, `*` on those with unsaved changes and the full path where two have the same name; choose one to show it. File > Open, New and Close and Ctrl+Tab (back to the last document shown) are the editor's own and work without the plugin.

`files.dll` also keeps **the session**, so you can close n7e pad and pick up where you left off:

- Closing n7e pad saves its documents in `%USERPROFILE%\.n7e_pad\session.n7es` (or `%HOME%\.n7e_pad` if `HOME` is set) and asks nothing, since nothing is lost; so does logging off. Each document's path, encoding, selection and scroll position are kept, and so is the text of every document with unsaved changes and of every Untitled one. The files themselves aren't saved.
- The next start opens them all again, showing the one you had in front. A file given on the command line (or with Explorer's Open with) opens beside them.
- There is one session, and the first window has it. Windows opened while it is open (**File > New Window**, starting n7e pad again, or n7e pad on another PC or sign-in that shares the folder) are ordinary windows: they don't restore the session, and closing them asks about unsaved changes as usual.
- A file that another program changed while n7e pad was closed is asked about when its document is shown, as for any change made elsewhere. A file that has been deleted or moved, with no unsaved text kept for it, is left out; one that can't be reached or read just then (its USB stick is unplugged, its network share is offline, another program has it locked) stays in the session for next time. The status bar names both. A share that doesn't answer holds up startup by two seconds at most.
- If the session file can't be written, closing says so and asks about each unsaved document as usual. If it can't be read at startup (damaged, say), that is said too, and it is left alone: the window then asks as usual and doesn't write over it. Move or delete the file to start afresh.
- The session is saved only on closing and logoff: there is no saving every few minutes yet, so if n7e pad or Windows crashes, what was typed since n7e pad was last closed is lost.

Writing one: a plugin exports a single C function, `n7e_plugin_init`, and talks to the editor through two tables of function pointers, so it can be written in Rust, C, Zig or anything else that builds a DLL. The editor gives the plugin:

- read access to the text, caret, selection, line ending and visible line count, and whether Tab types spaces;
- undoable edits, selection, undo and redo (and grouping several changes into one undo step), save, close, scrolling and word wrap;
- the first status-bar part (or the title bar for a prompt) and the caret shape;
- a way to pass a message on to the edit control, for example to type a key;
- the edit control's window, for drawing in it;
- the list of open documents (path, unsaved changes, text, encoding, selection), showing one, and opening one with text of its own;
- a menu of its own on the menu bar.

The plugin gets the keystrokes and mouse clicks sent to the text area, a call when a document is opened or shown, calls when its menu opens and when one of its items is chosen, and a call when the window is closing, where a plugin that has kept every unsaved change can spare the save questions. The ABI and its rules on versions and memory are documented in [`plugin_api/src/lib.rs`](plugin_api/src/lib.rs); [`plugins/vim`](plugins/vim) is a complete example and [`plugins/files`](plugins/files) a short one with a menu. Settings pages and unloading are not part of the API yet.

## Differences by design

- Plugins: DLLs in a `plugins` folder next to `n7e_pad.exe` add features, and Vim keys come as one (see [Plugins](#plugins)). Help > About lists them. Without a `plugins` folder, n7e pad behaves like the original.
- Tabs are 4 characters wide. The original's are 8.
- A scroll bar appears only when there is something to scroll. The original always shows both, greyed out when they aren't needed (only the vertical one with Word Wrap on).
- Tab with text selected indents the selected lines instead of replacing the selection. Shift+Tab removes one level of indentation (a tab, or up to 4 spaces) from the current line or every selected line. In the original, both type a tab over the selection.
- Tab types spaces, up to the next tab stop, instead of a tab character, and indenting a line adds 4 spaces. `tabs_to_spaces=false` in the config file (see [Settings](#settings)) brings back the tab character. Tabs already in a file are left as they are. The original always types a tab.
- The editor calls itself n7e_pad, not Notepad: in the title bar (`Untitled - n7e_pad`), message boxes, Help > About n7e_pad and the Go To warning.
- There is no Search with Bing item (Ctrl+E) in the Edit menu.
- There is no Send Feedback item in the Help menu.
- The title bar always shows the file's extension (`file.txt`), even when Explorer hides known extensions.
- There is no printing: the File menu has no Page Setup or Print (Ctrl+P) items, and the command line has no `/p` switch.
- Undo goes back up to 10,000 steps, and Edit > Redo (Ctrl+Y, Ctrl+Shift+Z) goes forward again. Undoing back to the saved text clears the modified mark, and Word Wrap keeps the history. The original has one level of undo, where a second Undo redoes, and Word Wrap clears it.
- When another program changes the open file, n7e pad asks whether to reload it: at once if n7e pad is in front, otherwise when you switch back to it. Yes loads the new version. No keeps your text and marks it unsaved (`*` in the title bar), so Save writes it over the other program's version. Saving over a change you haven't been asked about asks first. The original never notices.
- One window holds several documents. File > Open, File > New and dropping a file on the window open a document beside the others, without asking to save the one shown; an empty, unchanged Untitled document is used instead. Opening a file that is already open shows it (choosing an encoding in the Open dialog reloads it in that encoding), and Save As won't save over a file another document in the window has open. File > Close (Ctrl+F4) closes the document shown, and Ctrl+Tab shows the last one shown. Closing the window asks about each document with unsaved changes (unless `files.dll` keeps them in its session, below). Opening a file from Explorer or the command line still starts a new window. The original holds one document, and Open and New replace it after asking to save it.
- Preferences are kept in a plain-text file, `.n7e_pad\config` in your user folder (see [Settings](#settings)), not in the registry, and a window that closes writes only the settings changed in it, so one closed later doesn't undo them. The original keeps them in `HKCU\Software\Microsoft\Notepad`, and v1 in `HKCU\Software\n7e_pad`, written whole by the window closed last. Settings saved there by an older n7e pad aren't carried over.
- The session (with `files.dll`): closing n7e pad, or logging off, doesn't ask to save its documents, because their unsaved text is saved in the session file instead, and the next start opens them all again (see [Plugins](#plugins)). If the session file can't be written, it says so and asks about each document as usual. Other windows open at the same time ask as usual. The original has no session: it asks on closing and starts empty.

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
- Command line: a single path, an extension-less name falling back to `name.txt`, and an offer to create a missing file.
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
git clone https://github.com/cwn-dev/n7e_pad.git
cd n7e_pad
git checkout main                                     # latest v2 features; use v1 for the faithful Notepad
$env:CARGO_TARGET_DIR = "$env:TEMP\n7e_pad-target"   # keeps paths under MAX_PATH
cargo build --release
```

The executable ends up in `$env:CARGO_TARGET_DIR\release\n7e_pad.exe`, with the plugins, `vim.dll`, `lines.dll` and `files.dll`, beside it. To use a plugin, make a `plugins` folder next to the exe and copy its DLL into it.

`cargo test` runs the unit tests, randomised property ("fuzz") tests, and end-to-end tests that launch the app and drive it like a user would. The end-to-end tests need a normal desktop session and give every window a config file of its own (`N7E_PAD_CONFIG`), so your settings aren't touched. See `CLAUDE.md` §6 for the details and for running longer fuzz campaigns.

### What's where

| Path | Contents |
|---|---|
| `src/main.rs` | Window, menus, accelerators, commands, find/replace, Go To dialog |
| `src/plugins.rs` | Loads `plugins\*.dll` and implements the editor's side of the plugin API |
| `src/logic.rs` | Find/replace, word deletion, indenting, command-line parsing and other pure text logic |
| `plugin_api/` | The plugin ABI: C-compatible structs and constants shared by the editor and plugins |
| `plugins/vim/` | The Vim keys plugin (`vim.dll`): a key-by-key engine with no Win32 calls, its tests, and the adapter to the plugin API |
| `plugins/lines/` | The line numbers plugin (`lines.dll`) |
| `plugins/files/` | The Files menu plugin (`files.dll`), with the session and its file format (`session.rs`) |
| `plugins/testplug/` | A plugin used only by the end-to-end tests |
| `src/text.rs` | File I/O, encoding detection and conversion |
| `src/filedlg.rs` | Open and Save As dialogs with the Encoding box (COM, loaded on first use) |
| `src/tests/`, `tests/` | Unit and fuzz tests; end-to-end and monkey tests of the built app |
| `src/settings.rs` | Saved preferences (`~\.n7e_pad\config`) |
| `src/ffi.rs` | Hand-written Win32 bindings |
| `build.rs` | Embeds the app manifest (visual styles, Per-Monitor v2 DPI) and icon without `rc.exe` |
| `assets/` | Logo, wordmark and app icon (`tools/make-icon.ps1` regenerates `n7e.ico`) |
| `docs/screenshots/` | The screenshots on this page |
| `tools/` | The Explorer context-menu script; benchmark, screenshot and UI Automation test scripts; the Ghidra export script |
| `CLAUDE.md` | Handover notes for future AI-assisted development: decisions, traps, how to test |
