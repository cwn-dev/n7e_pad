# Brief: turn Vim keys into a plugin DLL (`plugins\vim.dll`)

> **Status: built on 2026-12-05 on branch `vim-mode`, merged into `main` (v2) on 2026-12-07.** This brief is kept as the record of the design. CLAUDE.md (§4 "Plugins", §5, §6) and `plugin_api/src/lib.rs` describe what was actually built. Differences from the brief: the spike worked as expected (a trivial `cdylib` was 236 KB); `HostApi` has `call_edit` (any message to the edit control, which covers typing a key and acting after the control's own handling) instead of a separate key-passing function; the host keeps the caret shape itself, so plugins get no focus/font callback; a test-only plugin (`plugins/testplug`) covers the refuse, wrong-version and short-struct cases.

Handover for a new Claude session. Read the repo's `CLAUDE.md` first: its build traps (§3), startup-performance rules (§5), testing setup (§6) and git rules (§8) all apply here.

## Goal

Replace the built-in, About-box-switched Vim keys with a small plugin system:

- n7e pad looks for `plugins\*.dll` next to `n7e_pad.exe` at startup and loads what it finds.
- The Vim feature moves out of the exe into its own DLL. Putting `plugins\vim.dll` next to the exe turns Vim keys on; removing it turns them off.
- The "Vim keys" checkbox in the About dialog goes away. About could list the loaded plugins instead (nice to have).

Decided so far: the user asked what this would involve and has not yet approved building it. **Step 1 below (the toolchain spike) comes first, and its result should be reported before the rest is built.**

## Where things stand

- Branch `vim-mode` (pushed to Forgejo `origin/vim-mode`, worktree `C:\Development\n7e_pad-vim`) holds the built-in Vim feature in commit `143a012`. Build on this branch, or a branch from it.
- `src/vim.rs` (~1,600 lines including its unit tests) is a **pure engine with no Win32 calls**: `Vim::feed(key: u16, &Ctx { t: &[u16], caret, nl, page }) -> Out { effects: Vec<Effect>, pass: bool }`. Effects are `Edit(s, e, text)`, `Select(anchor, caret)`, `Undo`, `Save`, `Quit(force)`, `SaveQuit`, `Scroll(..)`, `Replay(keys)`, `Wrap(bool)`. Arrow keys arrive as private-use codes `K_LEFT..K_END`. It also exposes `status()`, `reset()`, `mouse_select()`, `mouse_click()`, `mode`, `cmdline`, and `pub fn clamp`.
- The Win32 glue is in `src/main.rs`, in the "vim mode" section (about 280 lines):
  - `vim_message()` intercepts edit-control messages: `WM_CHAR`, `WM_KEYDOWN` (arrows, Home/End, Del in Normal and Visual), mouse down/up, and `WM_SETFOCUS`/`WM_SETFONT`/`EM_SETZOOM` for the caret.
  - `vim_key()` reads the text with `with_text` (`EM_GETHANDLE`, no copy) and calls `feed`. In Insert mode it passes an empty slice, because the engine only records the key.
  - `vim_apply()` carries out the effects (`EM_REPLACESEL` with undo on, `EM_SETSEL`, `WM_UNDO`, `save()`, `WM_CLOSE`, `EM_LINESCROLL`, replaying keys for `.`).
  - `vim_refresh()` puts the mode or command line in status-bar part 0, or in the title bar when the status bar is hidden.
  - `vim_caret()` draws the block caret with `CreateCaret`.
  - `set_vim()`, `about_template()`, `about_proc()`: the About dialog and its checkbox.
  - The setting is `Settings.vim` (registry value `VimMode`) in `src/settings.rs`.
- **Keep in the host, not the plugin:** `edit_call()` and `App.edit_depth`. The edit control undoes typed text by sending itself `WM_CHAR` backspaces. Only messages arriving while `edit_depth == 0` are real keystrokes; otherwise `u` silently does nothing. The host should only offer plugins those outside messages, so plugins never need to know about this. CLAUDE.md §4 "Calling the stock edit proc" has the details.
- Tests that cover Vim today:
  - The engine unit tests at the bottom of `src/vim.rs`.
  - In `tests/gui.rs`: `vim_keys_are_off_by_default_and_switched_in_about`, `vim_commands_edit_and_save` and `vim_undo_reverts_whole_commands`. These enable Vim through the `VimMode` registry value or the About checkbox, so they must change to "plugin present".
  - `monkey_vim` in `tests/monkey.rs`.

## Proposed design

### Crates (a Cargo workspace)

| Crate | Kind | Contents |
|---|---|---|
| `n7e_pad` | bin | The app. Loses `vim.rs`; gains `plugins.rs` (loader and dispatch) and the host side of the API |
| `n7e_plugin_api` | lib, **no dependencies** | Only `#[repr(C)]` structs, `extern "C"` function-pointer types and constants shared by host and plugins |
| `plugins/vim` | `cdylib` → `vim.dll` | `vim.rs` (the engine, unchanged where possible) plus a thin adapter to the API |

Release profile settings (`lto`, `panic = "abort"`, `strip`, and so on) are workspace-wide; keep them in the root `Cargo.toml`.

### ABI (C, versioned)

Rust has no stable ABI, so only C types cross the boundary. A side benefit: plugins could be written in C or Zig.

- The plugin exports one symbol: `extern "C" fn n7e_plugin_init(host: *const HostApi, api_version: u32) -> *const PluginApi` (null means refused). Both structs start with `size` and `version` fields so either side can reject a mismatch.
- **`HostApi`** (host → plugin, function pointers plus an opaque `ctx`):
  - Read: borrow the text as `(*const u16, len)`, valid **only during the current callback**; caret; selection; line ending; visible lines.
  - Change: replace a range (undoable, via `EM_REPLACESEL`); set the selection; undo; save; close (normal or discarding changes); scroll (lines, center, top, bottom); toggle word wrap.
  - Show: set status text (copied by the host); set the caret shape (block or bar).
  - Keys: pass a key straight to the edit control as if typed. Needed for `.` replay of Insert-mode text.
- **`PluginApi`** (plugin → host):
  - `name`.
  - `on_message(msg, wparam, lparam) -> handled`, called only for messages from outside the control.
  - `on_document_loaded`, `on_focus_or_font_changed`, `shutdown`.
- **Memory rule:** neither side frees the other's memory. Strings cross as `(ptr, len)` and are copied by the receiver. No Rust types (`Vec`, `String`, `Box`) in the ABI.

### Loading

- Get the exe path from `GetModuleFileNameW` and enumerate `<exe dir>\plugins\*.dll` with `FindFirstFileW`.
- Load each by **full path** with `LoadLibraryExW(path, 0, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)`, so nothing is ever picked up from the working directory or PATH. Then `GetProcAddress("n7e_plugin_init")`.
- A DLL that is missing the export or has the wrong version is skipped with no error box at startup. About can show it as "not loaded".
- Keep it off the startup critical path (CLAUDE.md §5):
  - With no `plugins` folder, the cost must stay one failed directory lookup.
  - With `vim.dll` present, measure. If it adds noticeably, load plugins after the window is shown (post a message to self), before the first key matters.

## Steps

1. **Spike: can the GNU toolchain build and load the DLL?** (~10 minutes; report before continuing.)
   - Build a trivial `cdylib` exporting one `extern "C"` function with `stable-x86_64-pc-windows-gnu`.
   - Load it from the exe with `LoadLibraryExW` and call it.
   - Expected to work without MSVC or `dlltool`, because exporting functions needs no import library, but this hasn't been checked. CLAUDE.md §3 explains why `raw-dylib` and `dlltool` are off-limits on this machine.
   - Note the DLL's size. Each Rust DLL carries its own std, so expect roughly 150–300 KB for `vim.dll`.
2. Convert to a workspace and add `n7e_plugin_api`.
3. **Host side.** Move the generic parts of the Vim glue into host services behind `HostApi`: applying edits and selections, undo, save, close, scroll, status text, caret shape, title-bar fallback. Then:
   - Add `plugins.rs` with the loader and dispatch.
   - Route edit-control messages to plugins in load order, only when `edit_depth == 0`.
   - Call plugins on document load, focus and font changes.
   - Remove the About checkbox, `Settings.vim` and the `VimMode` read and write (an old `VimMode` value in the registry is simply ignored).
4. **Vim plugin.** Move `vim.rs` with its unit tests into `plugins/vim`, plus an adapter that calls `feed`, turns the effects into `HostApi` calls and keeps the block-caret, status and mouse-to-Visual behaviour of today.
5. **Tests.**
   - Engine unit tests run in the plugin crate.
   - The GUI and monkey tests need `vim.dll` in `plugins\` beside the test copy of the exe. Cargo does not build another workspace member's `cdylib` for an integration test, so add a helper that builds it once (or a `build.rs` or xtask) and copies it next to `env!("CARGO_BIN_EXE_n7e_pad")`. Tests must also be able to run without it.
   - Add tests that:
     - The app runs normally with no `plugins` folder, and with a `plugins` folder holding a bad DLL (missing export, wrong version, not a DLL).
     - Vim keys work when `vim.dll` is present and are absent when it isn't.
     - The three existing Vim GUI tests, rewritten for "plugin present".
6. **CI and release.** `.github/workflows/ci.yml` and the release workflow must build `vim.dll` and ship `plugins\vim.dll` in the release zip. Check `tools/forgejo-release.ps1` and the `/release` skill too, if they have landed on `main` by then; another session was writing them.
7. **Docs.** README: install plugins by copying DLLs into `plugins\`, remove the About instructions, add the plugin API outline. CLAUDE.md: the code map, the ABI rules, the loading rules, and a §5 entry with startup timings.

## Checks before calling it done

- `cargo test` (workspace) passes, including the monkey tests with and without the plugin.
- `tools/bench.ps1`, 20 runs each with `N7E_PAD_SETTINGS_KEY` set so real settings aren't touched. Compare `main` against this branch with no `plugins` folder and with `plugins\vim.dll`, and record the numbers in CLAUDE.md §5.
- A strings scan of the exe still shows comdlg32 and shell32 only as UTF-16 strings, not as imports.
- A visual check with a `tools/snap.ps1`-style capture, using a throwaway `N7E_PAD_SETTINGS_KEY`: block caret in Normal mode, mode text in the status bar, command line in the title bar when the status bar is hidden.

## Known costs and risks (tell the user about these)

- **Crashes:** `panic = "abort"` is workspace-wide and can't be set per crate, so a panic in a plugin ends the editor, as it would today.
- **Trust:** plugins run as full native code with no sandbox. Anyone who can write next to the exe could already replace the exe, so little new risk is added. Full-path loading prevents loading from PATH or the working directory.
- **Size:** about 80 KB comes off the exe, and `vim.dll` adds its own copy of std.
- **Out of scope for v1** (each is more API to keep stable): plugin menu items and commands, plugin settings UI, hot reload, unloading.

## Rules from CLAUDE.md worth repeating

- Build with `$env:CARGO_TARGET_DIR = "$env:TEMP\n7e_pad-target"` (MAX_PATH), and prepend `$env:USERPROFILE\.cargo\bin` to PATH.
- No crates and no `raw-dylib`. New Win32 functions are declared by hand in `ffi.rs`.
- Commit messages go in a file used with `git commit -F`, with **no Claude/AI attribution**; commits are signed by the repo config. Don't push without the user's go-ahead.
- In PowerShell, `[IO.File]` methods resolve relative paths against the process directory, not `Set-Location`. Always pass absolute paths to them, or you may edit the wrong checkout.
