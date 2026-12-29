# Plan: a large-file mode (sections of the file in the edit control)

> **Status (2026-12-24, issue 4): built, all four phases.** Files over 32 MB open a section at a time, can be edited and saved, and every command works on the whole document. The "What … built" sections below say what was done and where it departs from the design further down, which is kept for the reasons it gives; CLAUDE.md §4 "Large files" says how the code works, and §7 item 11 what is left. This is v2 work (`main`) only; `v1` doesn't get it.

Handover for a new Claude session. Read the repo's `CLAUDE.md` first: its build traps (§3), invariants (§4), startup-performance rules (§5), testing setup (§6) and git rules (§8) all apply here.

## What phases 0 and 1 built

**Phase 0** (release build of `17d09c1`, time from launch to a ready window and peak private memory, one machine): 4 MB 218 ms / 24 MB, 16 MB 363 / 74, 32 MB 541 / 141, 64 MB 918 / 273, 100 MB 1.3 s / 421, 500 MB 5.5 s / 2070, over 2 GB refused. That is about 10 ms and 4 MB of memory per MB of file. With Word Wrap on: 1 MB 1.6 s, 4 MB 6.0 s, 8 MB 11.7 s. So the limit is **32 MB** (`large_file_mb` in the config file), the largest size that still opens in about half a second.

**Phase 1:** `src/sections.rs` (the model, pure) and `src/large.rs` (the window's side). A 2.3 GB file opens in the time of an empty window plus about 30 ms, with 17 MB of memory, 7 MB of it private.

Where it departs from the design below:
- **No blocks, and no table of them.** A section is cut around whatever byte is wanted, starting and ending at the nearest line start, so nothing has to be scanned first, and the scroll bar, Ctrl+End and Find work at once. The scan only counts the line breaks before each MB (8 bytes per MB of file) and checks UTF-8. Editing will need more: dirty text has to live somewhere, so phase 2 has to choose between the block array below and a list of edits over the file.
- **Positions are byte offsets** in the file, not UTF-16 positions in the document, as those would need the whole file decoded.
- **No handle is kept open**, not even one that shares everything: Windows then refuses another program's rename of a new file over this one ("Access is denied", tried on NTFS), which is how many editors save. Each read opens the file. So nothing stops the file changing underneath; the watcher asks about it as for any file. Phase 2 can't rely on clean blocks staying as they were: it has to check the stamp before every read it will save from, or lock the file once there are unsaved changes.
- **The section** is 1 MB, or 64 KB with Word Wrap on, not 3 MB and 256 KB: setting it takes 35 to 45 ms at either size, which is what the user sees as a hitch every 8,000 lines or so. It is always set whole, with `WM_SETTEXT`. (Since 2026-12-29 it is 256 KB without Word Wrap, and only a few screens' worth of lines while the scroll bar is dragged: `CLAUDE.md` §4 and §5.)
- **The scroll bar** goes by bytes, also once the scan is done. Going by lines would only make the thumb jump when it finishes.
- **NULs** show as spaces, as in every file.

## What phase 2 built

`src/pieces.rs` (the edits), `src/document.rs` (reading, the lock, saving) and the editing half of `src/large.rs`. Where it departs from the design below:

- **A piece table, not dirty blocks:** a list of runs of the file and of text added since. Only what is typed or pasted takes memory, and nothing has to be scanned or cut into blocks first. `sections.rs` reads it as it reads a file, so viewing, Find and Go To needed little change.
- **Positions** are bytes in the document as Save would write it. Undo keeps what it needs to give back the very bytes, NULs included, so undoing everything gives back the file byte for byte.
- **The file is locked while it has unsaved edits**, and only then (the user's decision, 2026-12-24): other programs can read it, but not write, rename over or delete it. An edit is refused, saying why, if the file can't be locked or has changed since it was opened. There is no fallback that shares writing.
- **Save writes from the first changed byte on** (the user's decision, 2026-12-24; it was phase 4). The temporary file holds only those bytes, so the free space needed is the size of that range, not of the file. It is in place before the first byte of the original is overwritten, and its name says where it joins on. If the copy back stops, the document reads from the original's start and the temporary file. Moving the tail in place with only the edits stored was turned down as less reliable.
- **Sections with Word Wrap** from 256K characters on, for files loaded whole too (phase 4's last item). Their text is held in memory.
- **The history** is cleared by a save in another encoding, and by one that loses characters in ANSI. A save in the same encoding keeps it.

## What phase 3 built

`src/large/whole.rs` (the window's side), `src/replace.rs` and `pieces::Draft` (Replace All), and `plugins/vim/src/far.rs` (Vim keys). Where it departs from the design below:

- **Replace All makes a second list of pieces, not a temporary file:** it is worked out beside the document, which is exchanged for it at the end. So it needs no disk space, stopping it halfway needs no undoing, and undo is the same exchange back. The cost is memory per match (some 80 bytes, less for matches close together), so it is refused above 256 MB of that: some three million matches far apart.
- **Undo across a save.** The plan was to drop such a step when a save had overwritten the original. Instead each is worked out anew over the file as it will be, with the text that will be gone from it read into memory first, up to the large file size.
- **The selection** is kept as two places in the document, and the control shows what it has of it. Commands that only delete don't read what they delete.
- **One limit on text taken into memory** for a command: what a file loaded whole may have (`large_file_mb`), and at least 4 MB. Copy, Cut, Tab on lines, moving lines and Vim's operators keep to it. Above it they are refused before anything changes.
- **Plugins** see the whole document through places (byte offsets) and can have any part of it, up to that limit, in place of the section. The Vim engine still knows only text, a caret and a key: it says when it needs more text, and is asked again with more.
- **Regex mode** looks at the document a stretch at a time, and a match that the stretch's end could change is left for the next one, so nothing depends on where it was cut.

## The idea

The user's idea: a new, modern loader streams the file and loads sections of it, and the section is shown in the existing edit control. The edit control stops being where the document lives.

Verdict: doable and realistic, and the usual way editors handle big files. The streaming loader is the easy part. Most of the work is in everything that today assumes the edit control's text *is* the document: Save, Find, Replace All, Go To, Ln/Col, undo, Select All and both plugins.

## Where things stand (at `19c0ef0`)

- **Loading** (`load_file_as` in `main.rs`): `text::stamp`, then `text::read_file` (one `ReadFile` into a buffer the size of the file, refused above `MAX_FILE_SIZE`, about 2 GB), `text::detect` over the whole buffer, `text::decode` to UTF-16, then `set_document`, which does one `WM_SETTEXT`.
- **Memory:** the bytes and the UTF-16 text while decoding, then the UTF-16 text and the control's own copy during `WM_SETTEXT`. For ASCII or UTF-8 text that peaks at about four times the file's size (to confirm in phase 0).
- **What's slow** (figures from CLAUDE.md §5):
  - A 22 MB file opens in about 210 ms, so whole-file loading is fine at that size.
  - With Word Wrap on, a 2 MB file takes 1.4–2.2 s to open, a 22 MB one more than 10 s, and a zoom step on 22 MB wrapped about 34 s.
  - One character typed over Select All in 22 MB takes 35–49 ms.
  - Typing near the start of a huge file should be slow, because the control moves the rest of its buffer on every keystroke. Not measured yet.
- **Code that assumes the control holds the whole document:**
  - `with_text`, and everything that reads through it: Find, Replace, Replace All, `recorded()` (undo), Tab/Shift+Tab, Ctrl+Backspace, Save's `text::encode`.
  - `EM_FILELINEFROMCHAR`, `EM_FILELINEINDEX` and `EM_GETFILELINECOUNT` for the status bar's Ln/Col and for Go To.
  - `HostApi::text` and the rest of the plugin API.
  - `lines.dll`, which numbers lines from the control's own line count.

## Recommended shape: two modes

- **Below a size limit**, load the whole file exactly as today. Every feature, test and startup figure stays as it is. The limit is somewhere around 16–64 MB; phase 0 sets it. It could be lower with Word Wrap on, since that's where the control gets slow first.
- **Above the limit**, use **large-file mode**: the control holds only a section of a few MB.

The new loader is the single entry point and makes the choice. Using sections for every file would make small files worse in several ways and gain nothing.

## Design

### `src/document.rs`: the model

A new module with no window state, so it can be tested on its own like `undo.rs`.

- **Blocks.** The file is split into blocks of about 1 MB of bytes, each cut just after a line break. Cutting after `\n` is safe in every encoding we read:
  - In UTF-8 and UTF-16, a `\n` never sits inside a character, and cutting after it never splits a surrogate pair.
  - Cutting after the `\n` keeps a CRLF pair whole.
  - In Windows' double-byte ANSI code pages (932, 936, 949, 950), trail bytes are all 0x40 or above, so 0x0A is never the second byte of a character.
  - Files with bare CR line endings need a look at the next byte at a block's end.
- **A very long line** (minified JSON, say) gets cut at a character boundary once it passes a limit such as 4 blocks:
  - UTF-8: not before a continuation byte.
  - UTF-16: not between a high and a low surrogate.
  - Double-byte ANSI: walk from the block's start with `IsDBCSLeadByteEx`.
  - The block is marked as continuing the line, so line counts don't count the cut as a break.
- **Clean and dirty blocks.** A clean block is read from the file when needed. A dirty block holds its edited text in memory as UTF-16.
- **Positions.** Each block records its byte range, its line count and its length in UTF-16 units. Adding these up converts a position in the control into a whole-document position (`u64`), and a line in the section into a line in the file. With a few thousand blocks a plain array of running totals is enough; no tree is needed.

### The background scan

When a large file opens, a thread reads it once from start to end. It:
- finds the block boundaries;
- counts each block's lines and UTF-16 length;
- checks strict UTF-8, carrying a partial sequence across chunks;
- notes NULs;
- posts its progress to the window ("Indexing 43%" in the status bar).

Like `watch.rs`, it never touches `App`. The first section is read and shown before the scan finishes, so the first screen of a 2 GB file appears in about the time of an empty window plus one 1 MB read. Go To, Ctrl+End and the scroll bar beyond the scanned part wait for the scan, or work by byte offset until it's done.

**Encoding detection.** BOMs settle it at once. Otherwise detect from the first block (including `IsTextUnicode`) and let the scan confirm UTF-8. If the scan finds invalid UTF-8 later on, the file should have been ANSI. What to do then is an open decision (below).

### The section in the edit control

- **What it holds:** a few blocks around the caret, about 3 MB. With Word Wrap on it holds less, perhaps 256 KB, which also fixes the slow Word Wrap described above.
- **Moving it:** when the caret or the top visible line gets near either end of the section, n7e pad:
  1. writes the section's edits back into its blocks;
  2. loads the next blocks;
  3. sets the text, under `undo_busy` and `WM_SETREDRAW` off;
  4. puts the caret, the selection and the top line back where they were.

  Phase 1 should measure whether `WM_SETTEXT` of the whole section, or an `EM_REPLACESEL` at each end, is faster and flickers less.
- **Keys:** Ctrl+Home, Ctrl+End, Page Up/Down and the arrow keys at either end of the section are caught in `edit_subclass`, so the section moves before the control handles the key.
- **Scroll bar:** n7e pad draws its own vertical bar for the whole document and pushes the control's own bar out of view. `layout()` already does that for bars that aren't needed. The thumb goes by line once the scan is done, by byte before. Dragging the thumb jumps the section.

### Opening and holding the file

Clean blocks are read on demand, so the file must not change underneath n7e pad. The proposal:
- Keep the handle open with `FILE_SHARE_READ | FILE_SHARE_DELETE`, without `FILE_SHARE_WRITE`, so other programs can't write the file in place while it's open.
- A save that renames a new file over it still works. The handle keeps reading the old data, and the watcher's stamp check offers the reload as it does today.
- If another program already has the file open for writing (a live log), that open fails. Fall back to sharing writes and opening read-only. A file that only grows is safe to show, because appended data doesn't move anything already indexed.

This is a difference from the original, for the README's "Differences by design".

Our own save needs write access, and a second handle opened for writing would be refused by our own share mode. So open the backing handle for read and write where the file allows it, and save through that same handle.

### Saving

Saving goes through a temporary file:
1. Write the whole document to a temporary file in `%TEMP%`. Clean blocks are copied byte for byte when the encoding is unchanged; dirty blocks are encoded with `text::encode`.
2. Copy the temporary file back over the original in place, through the backing handle (write, then `SetEndOfFile`). This keeps ACLs, attributes and hard links, as CLAUDE.md §4 "Saving" requires.
3. Delete the temporary file.

Details:
- The save records each block's new byte offset as it writes, so no rescan is needed afterwards.
- If the copy back fails partway, keep the temporary file and tell the user where it is, since it's then the only complete copy.
- The temporary file needs free space about the size of the document.
- The ANSI-loss prompt only needs to check dirty blocks when the encoding hasn't changed.
- **NULs:** clean blocks keep their NULs, because they're copied byte for byte. Edited blocks still turn NULs into spaces, as today. This differs from the original (open decision).

## What has to change

| Area | Where | Change |
|---|---|---|
| Loading | `load_file_as`, `text::read_file` | Choose the mode by size. Large files open the backing handle, read the first section and start the scan. `MAX_FILE_SIZE` can go up in large-file mode, because the control's limit no longer applies |
| Ln/Col | `update_status` | Add the section's starting line |
| Go To | `goto_proc`, `goto_line` | Use the scan's line counts and move the section |
| Find | `search`, `logic::find_next` | Search the section first. Without a match there, search the other blocks chunk by chunk (decoding each, overlapping by the pattern's length minus one), with progress and Esc to cancel, then move the section to the match. Keep `find_in` as plain loops (§5) |
| Replace All | `on_find_msg`, `logic::replace_all` | Stream the result into a temporary file that becomes the new backing; undo switches back to the old one, which is cheap. After a save has overwritten the original, that undo step has to go (or the old content has to be kept) |
| Save | `write_to` | As in "Saving" above |
| Undo | `undo.rs`, `recorded()`, `undo_redo()` | Store whole-document positions (`u64`) rather than positions in the control. Undo and redo move the section to the edit before applying it. `History` itself barely changes: positions are only numbers to it, and `MAX_UNITS` already bounds the memory |
| Word Wrap | `toggle_wrap` | Reload the section at the wrap size |
| Changes by other programs | `ask_reload`, `watch.rs` | Unchanged for rename-over saves; in-place writes are blocked by the share mode. Growth only, in a shared-write fallback, could be shown without asking |
| Plugins | `plugin_api`, `plugins.rs` | `lines.dll` needs the section's starting line. Vim's `G`, `gg`, `/`, `?`, `n` and `:%s` need a way to ask the host to move the section. Add new fields at the end of `HostApi` with the `size` check, as `edit_window` was (CLAUDE.md §4 Plugins) |
| Status | status bar | Show that large-file mode is on, and the scan's progress |

## Phases

0. **Measure first** (release build, `tools/bench.ps1` and a timing script, generated files):
   - opening time, peak memory and the time to type one character near the start, for 100 MB, 500 MB and 1.5 GB files;
   - Word Wrap opening and a zoom step at 2 and 10 MB.

   The results set the size limit and confirm what's actually slow.
1. **Read-only large-file mode:** opening, the scan, the section and moving it, the scroll bar, Go To, Ln/Col, Find, and `lines.dll`'s starting line. Typing in large-file mode is refused with a status message (or `ES_READONLY`). This is useful on its own for logs, and it's the lower-risk half.
2. **Editing:** dirty blocks, Save through the temporary file, undo in whole-document positions, and the ANSI-loss prompt.
3. **Whole-document operations:** streaming Replace All, a selection beyond the section, and Vim's search, ranges and operators over the whole document (`G`, `gg` and `:500` came with phase 1). Built 2026-12-24.
4. **Speed-ups:**
   - save only from the first changed byte onwards (good for appending to logs) (built with phase 2);
   - tune the section size;
   - consider sections for smaller files when Word Wrap is on (built with phase 2).

Each phase is benchmarked against the commit before it, per CLAUDE.md §5, and gets its own entry there.

## Testing

- **`document.rs` property test,** in the style of `src/tests/history.rs`: random edits, section moves and saves against a plain `Vec<u16>`, checking every saved file byte for byte against the reference text encoded whole.
- **Unit tests for block cutting** in every encoding:
  - a multi-byte UTF-8 character at a boundary;
  - a surrogate pair at a boundary;
  - CRLF falling on a boundary, and bare CR line endings;
  - a double-byte ANSI line with no breaks;
  - a single line longer than the long-line limit.
- **End-to-end tests** (`tests/gui.rs`): an environment variable that lowers the size limit, as `N7E_PAD_CONFIG` moves the config file, lets them use large-file mode on small fixtures, so CI never needs a huge file. Cover: open, scroll to the end, Go To, Find across blocks, edit at both ends, save, undo across a section move, Word Wrap, a rename-over from another program, and a refused in-place write.
- **Monkey test:** a `monkey_large` variant with the low limit, checking as `monkey` does that Save writes exactly the on-screen text and that undoing everything gives back the starting file.

## Risks

- **Moving the section** is where the real risk is:
  - keeping the caret, selection and top line steady;
  - no flicker;
  - IME composition while the section moves;
  - selections that cross the section's edge;
  - re-entrancy: `WM_SETTEXT` from inside `edit_subclass` must not be taken for a change from outside (`undo_busy`, `edit_depth`; CLAUDE.md §4).
- **Word Wrap:** rows on screen aren't known beyond the section, so the scroll bar goes by file lines, and the thumb may jump a little as the section moves.
- **Disk space:** Save and Replace All need free space about the size of the document for the temporary file.
- **Size of the work:** phases 1 and 2 together are probably bigger than any single feature so far, larger than the undo history.

## Decisions

The user's (2026-12-23, issue 4): viewing only first is fine; and the limit must be low, as a file of 100 MB to 2 GB "should always be fast and not take much mem". The rest were proposed to the user on the issue with these defaults.

1. **Two modes:** sections only above the size limit.
2. **Read-only first:** phase 1 ships on its own.
3. **Locking:** none while viewing: other programs may write, rename over or delete the file, and a change is asked about as for any file. Locked against all of those while there are unsaved edits (the user, 2026-12-24).
4. **Selection beyond the section:** the whole document's, with a limit on what Copy takes (phase 3).
5. **NULs:** shown as spaces. Saving keeps them in what wasn't edited, as all of that is copied byte for byte; what is typed or pasted has none (the default proposed on the issue).
6. **Plugins:** two new `HostApi` fields: `first_line`, for `lines.dll`, and `load_line`, for Vim's `G`, `gg` and `:500` (the user's wish on trying phase 1, 2026-12-24). Phase 3 added the fields for the whole document (`places` to `replace_all`).
7. **Invalid UTF-8 found late by the scan:** the file switches to ANSI and the section is loaded again.
