# Plan: several files in one window, a Files menu, and sessions (v2, `main` only)

> **Status: approved on 2026-12-10. Both parts are built**: Part 1 (several documents, the plugin API for them and for menus, `files.dll`, Ctrl+Tab and File > Close) and Part 2 (sessions in `files.dll`); see CLAUDE.md §4. Where Part 2 departs from the text below: `open_doc` takes an `OpenDoc` struct that also carries the selection and top line, and the Sessions submenu is the Files menu's second item.
>
> **Superseded the same day (2026-12-10):** the user found named sessions too complex. There is now **one session**, saved when the window closes and restored when n7e pad starts, and the Files menu just lists the open documents (no Sessions submenu, Save Session As, Close Session or Last Document item). See CLAUDE.md §4 "The session". Part 2 below is kept as the record of what was first built.

## Context

The user wants tab-like editing without tabs: one n7e pad window holds several open files, and a **Files** menu lists them and switches between them. On top of that come **sessions**: named, saved sets of open files that come back later, **unsaved text and Untitled documents included** (like Windows 11 Notepad). A window holds one session at a time; File > New Window gives another.

Decisions (2026-12-10, answers to questions in this session):
- One window, many files, switched in place.
- A session keeps paths *and* unsaved text.
- Split: the **host** learns to hold several documents (a plugin can't: the document's edit control, undo history, encoding, file watcher and close prompts all live in `App`). The **Files menu and sessions are a plugin**, `files.dll`, through new plugin API.

Today `App` (`src/main.rs:75`) holds exactly one document, and the plugin API (`plugin_api/src/lib.rs`) has no menus, no commands and no way to open or list files. CLAUDE.md §4 deferred "plugin menu items and commands"; this plan adds them.

## Answers to the user's two questions

- **Model:** Opus 5.5 for both parts. Part 1 rebuilds the host's core state (undo, watcher, Word Wrap's control swap, close prompts, plugin re-entrancy), and Part 2 stores unsaved text, where a mistake loses the user's work. Sonnet 5.5 could write Part 2's menu and file format from this plan, but the savings don't justify the data-loss risk.
- **Effort: high** for both parts. The design questions are settled here, so what's left is careful implementation, and high gives that. xhigh and max cost much more and mostly buy extra exploration this plan has already done. Use xhigh only for one bounded job: a review of Part 2's session-file writer and close path (`/code-review xhigh`) before it is committed, since that is where unsaved text could be lost. Medium is too low for Part 1: it moves state that undo, the watcher and the plugins rely on.
- **Two sessions: yes, one after the other, never side by side.** Part 2 needs Part 1's documents and API, and both edit `plugin_api/src/lib.rs`, `src/plugins.rs`, `src/main.rs` and `plugins/files/`. Part 1 runs in this session, which already holds the context. Part 2 runs in a fresh session once Part 1 is committed, starting from `docs/files-and-sessions-plan.md` (this plan, saved to the repo).
- **Clash to avoid:** `docs/large-files-plan.md` (proposed, not started) also changes where the document lives. Don't run it at the same time as this work. Doing this first leaves it a clean `Doc` to hang its section model on.

## Part 1 (this session): several documents, and the Files menu

### Host: documents (`src/main.rs`)
- **Stash, don't rename.** Add `struct Doc { edit, path, encoding, eol, bars, disk, undo }`, plus `App.docs: Vec<Doc>` and `App.cur: usize`. The current document's fields stay on `App`, so the hundreds of `a.edit` and `a.path` uses stay as they are, and `docs[cur]` is an empty placeholder. `swap_doc(i)` `mem::swap`s those seven fields between `App` and `docs[i]`. New invariant for CLAUDE.md §4: a new per-document field on `App` goes into `Doc` and `swap_doc` too, like Word Wrap's carry-over list.
- **One edit control per document**, with only the current one shown. Text, selection, scroll, zoom, EOL mode and the modified flag then come along for free, and switching is instant even for big wrapped files. Create each with the existing `create_edit()`. The current one gets `ID_EDIT` (15); hidden ones get id 0 (`SetWindowLongPtrW(GWLP_ID)`), so `GetDlgItem(hwnd, 15)` and UI Automation find the right control.
- **`switch_doc(i)`:** close any open undo group, `unlock_text()`, `ShowWindow(SW_HIDE)` the old control, swap, show the new one. Bring it up to date on the way in: if its wrap style differs from `a.s.wrap`, rebuild it with `toggle_wrap()`'s body split out as `rewrap()`. Then `layout()`, `watch()` (the watcher's first look asks about a change made on disk while the document was in the background), `update_title()`, `update_status(true)`, `SetFocus`, `plugins::document_loaded()`.
- **Font:** `apply_font()` (`main.rs:228`) deletes the old `HFONT`, so it must send `WM_SETFONT` to every document's control first. Hidden controls would otherwise keep a deleted font. Known cost: a big wrapped hidden document is laid out again on a font or DPI change.
- **Commands** (departures from the original; add them to the README's "Differences by design"):
  - Open, drag-and-drop and New add a document instead of replacing one.
  - An empty, unmodified Untitled current document is reused.
  - Opening a path that is already open switches to it.
  - The command line still opens a new process, as now.
  - New **File > Close** (`IDM_CLOSE` = 1003, Ctrl+F4): `check_save()`, then destroy the control and switch to a neighbour. Closing the last document leaves a fresh Untitled.
- **Ctrl+Tab** (user's decision, 2026-12-10) switches back and forth between the last two documents: pressing it again returns to where you were.
  - It is a host accelerator, `IDM_LASTDOC` = 1004, so plugins never see it, like every other shortcut. Accelerators come before the edit control, so it never types a tab.
  - `App.last_doc` is updated by `switch_doc` and adjusted when a document closes. If the last document has been closed, Ctrl+Tab goes to the next one in list order; with a single document it does nothing.
  - It is listed as `&Last Document\tCtrl+Tab` in the plugin's Files menu, as item 0. The item carries the host's own command id, exported as `n7e_plugin_api::CMD_LAST_DOC`, so the host handles it directly and it needs no `on_command` round trip.
- **Window close and `WM_QUERYENDSESSION`:** `check_save()` for each modified document in turn, switching to it first so the user sees what they're asked about. Cancel stops.
- **Watcher, `ask_reload`, `check_file`:** unchanged; they act on the current document. Documents in the background are checked when switched to.

### Plugin API (`plugin_api/src/lib.rs`, `src/plugins.rs`)
Add fields at the end of both structs, as the ABI rules allow (keep `API_VERSION` 1):
- **`HostApi`:** `doc_count()`, `doc_current()`, `doc_path(i) -> Utf16` (empty means Untitled; valid for the callback), `doc_modified(i) -> bool`, `switch_doc(i)`, and `add_menu(title: Utf16, first_id: *mut u32) -> HMENU`. `add_menu` inserts a popup before Help and gives the calling plugin 256 command ids. The host knows which plugin is calling because `each()` records the index of the plugin it is running. Like every host function, `add_menu` can't be called from `n7e_plugin_init`; call it at the first `on_document_loaded`.
- **`PluginApi`:** `on_command(id)` (`id` relative to `first_id`; `WM_COMMAND` routes ids in a plugin's range to it) and `on_menu(hmenu)` (`WM_INITMENUPOPUP` for that plugin's popup, so it can rebuild the list).
- **Size checks:** `plugins.rs:105` currently refuses a `PluginApi` smaller than the host's own. Change it to accept the old size, and check `size` before calling the new callbacks. vim.dll and lines.dll keep working unchanged.
- **Docs:** `on_document_loaded` now also means "switched to another document".

### `plugins/files/` (new crate `n7e_files`, `files.dll`)
- Copy `plugins/lines` for the crate layout. Add it to the workspace `members` and `default-members`, and to `plugin_build_dir()` in `tests/common/mod.rs`.
- At the first `on_document_loaded`: `add_menu("F&iles")`.
- `on_menu`: empty the popup, then add one item per document: `&1 name.txt` with ` *` when modified, a check mark on the current one, and the full path when two documents share a name. Untitled shows as "Untitled".
- `on_command(i)`: `switch_doc(i)`. Put the label-making function in a pure helper and unit-test it.

### Other plugins and tests
- **`plugins/lines/src/lib.rs` `attach()`:** with several controls, switching back to one that is already subclassed would subclass it twice and loop forever. Skip `SetWindowLongPtrW` when the control's `GWLP_WNDPROC` is already `subclass`; `prev` is the host's `edit_subclass` for every control.
- **`tests/common/mod.rs:380`:** finds the edit control with `FindWindowExW(…, "Edit")`, which may now return a hidden one. Use `GetDlgItem(hwnd, 15)`.
- **New `tests/gui.rs` cases** (with `files.dll` installed, commands sent as `WM_COMMAND` from its fixed id base):
  - Open two files; each document keeps its text, unsaved edit, selection and undo history across switches.
  - Opening an open path switches to it.
  - `IDM_LASTDOC` goes back and forth between the last two documents, and still behaves once one of them is closed. Ctrl+Tab itself goes through the accelerator table like the existing shortcuts; a posted key carries no Ctrl state, so check the real key by hand with `snap.ps1 -Keys "^{TAB}"`.
  - Close prompts only for a modified document; closing the last one leaves Untitled.
  - Window close asks about each modified document, and Cancel stops it.
  - Word Wrap toggled on one document applies to another on switching.
  - A file changed on disk while in the background is asked about on switching.
  - lines.dll's strip and Vim keys still work after a switch.

## Part 2 (next session): sessions, in `files.dll`

> **Reminder for the session doing Part 2 (the user asked for it, 2026-12-10):** before committing Part 2, stop and remind the user to run `/code-review xhigh` on the session-file writer and the close path. Tell them at the start of that session too.
- **Storage:** `~\.n7e_pad\<name>.n7es` (user's decision, 2026-12-10), one file per session.
  - `~` means `%HOME%`, else `%USERPROFILE%`, the same rule vim.dll uses to find the vimrc. Because the end-to-end tests set `HOME` to the exe's folder, they never touch the user's real sessions.
  - The folder is created on the first save.
  - Written to `<name>.tmp`, then `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`, so a crash never leaves half a session. It is our own file, so the in-place rule for documents doesn't apply.
  - Each document record holds: path (empty for Untitled), encoding, disk stamp (time and size), selection, top line, current flag.
  - Text is stored only for modified documents and Untitled ones with text, as length-prefixed UTF-16LE. That is lossless, unpaired surrogates included.
  - The parser and writer are pure and unit-tested.
- **New API:**
  - `doc_text(i)`, `doc_encoding(i)`, `doc_stamp(i)`, `doc_selection_top(i)`.
  - `open_doc(path, text, encoding, stamp, modified) -> index`: an empty `text` that isn't modified loads the file from disk.
  - `close_all(discard) -> bool`.
  - `PluginApi::on_closing() -> bool`: the host's `WM_CLOSE` and `WM_QUERYENDSESSION` skip the save prompts when it returns true. A plugin may return true only after the session file is written.
- **UI:** a Sessions submenu under Files: Save Session As… (the common Save dialog in the sessions folder, with comdlg32 loaded lazily in the plugin), a list of saved sessions, and Close Session.
  - Opening a session replaces this window's documents, after the usual prompts. For a second session, use File > New Window.
  - The active session is saved on window close and at logoff (`shutdown`).
  - A named mutex, `Local\n7e_pad_session_<name>`, refuses to open a session that is already open in another window.
- **On restore:** a document whose file changed while the session was closed is asked about by the existing watcher, through the stored stamp. A file that has gone, with no stored text, is skipped and reported in the status bar.
- **`shortcut:` notes:** no periodic autosave, so a crash loses edits made since the session was last saved. No session restored automatically at startup.

## Not doing (not asked for)
- Ctrl+Shift+Tab, and cycling through more than the last two documents.
- Sending files opened from Explorer to an existing window (single instance).
- A per-document zoom setting; zoom simply stays with each control.
- The session's name in the title bar.

## Verification
- `cargo test` with `CARGO_TARGET_DIR` set as in CLAUDE.md §3, debug and release; the new gui tests and files.dll's unit tests pass.
- `tools/bench.ps1 -Runs 20`, two rounds, before and after, for an empty window and the 22 MB file, with and without `files.dll`. Record the figures in CLAUDE.md §5. Startup should do no new work beyond an empty `Vec` and, with the plugin, one `AppendMenuW` and `DrawMenuBar`. Check the imports: no new DLLs.
- Check by eye with `tools/snap.ps1`: the Files menu with three files, one modified; switching with Word Wrap on; lines.dll's strip after a switch.
- Update CLAUDE.md (§2 command ids, §4 the `Doc` invariant and the new API, §6 tests) and README (Differences by design, plugins). Save this plan as `docs/files-and-sessions-plan.md` for Part 2's session. Also save a project memory pointing at that file and the `/code-review xhigh` reminder, so the reminder reaches any later session in this repo.
