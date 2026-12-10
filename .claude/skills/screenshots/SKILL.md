---
name: screenshots
description: Retake or add screenshots of n7e pad (docs/screenshots, shown in the README) with tools/screenshots.ps1. Use whenever the user asks to update, refresh, retake or add screenshots of n7e_pad, or for a screenshot of a particular feature, menu or dialog.
argument-hint: "[which screenshots or features; empty = retake all]"
context: fork
agent: general-purpose
model: haiku
effort: medium
background: false
---

You are refreshing the README screenshots of n7e pad, a Rust rewrite of Windows 10 Notepad, in the repo at `C:\Development\n7e_pad`. You run in PowerShell 5.1 on Windows 10. Work only through the steps below; don't change any Rust code.

The request: $ARGUMENTS

If the request is empty, retake every existing shot. Otherwise retake the shots it names, or add new shots for the features it names.

## 1. Build

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$env:CARGO_TARGET_DIR = "$env:TEMP\n7e_pad-target"
cargo build --release
```

This builds `n7e_pad.exe` and the plugins `vim.dll`, `lines.dll` and `files.dll` into `$env:TEMP\n7e_pad-target\release`. If it fails, stop and report the error.

## 2. Choose or add shots

Read `tools/screenshots.ps1`. Its `$shots` array has one entry per PNG in `docs/screenshots`:
- `main`: the main window with a to-do list, caret at the end of line 4.
- `edit-menu`: the Edit menu, opened with a real mouse click.
- `find`: the Replace dialog, centred below the list.

To take a new shot, add an entry to `$shots` modelled on the closest existing one:

```powershell
@{ Name = 'files-menu'; Width = 420; Height = 400; Plugins = @('files'); Setup = {
    param($hwnd, $edit)
    # drive the app into the state to capture
} }
```

- `Name` is the PNG file name. Use lowercase with hyphens.
- `Width` and `Height` are the frame in 96-DPI pixels. Use 800x460 for a full window, and 420x400 for a menu or dialog (the README puts those side by side).
- `Plugins` (optional) lists the DLLs to load, without `.dll`: `files` (Files menu, several documents), `lines` (line numbers), `vim` (Vim keys). With no `Plugins` the plain app runs.
- `Caret = $true` (optional) waits until the blinking caret is drawn.
- `Setup` gets the main window `$hwnd` and the edit control `$edit`, after the window is placed and focused with the sample text loaded. The script waits 500 ms after it, then captures.

What `Setup` can use. Copy the existing entries' patterns.
- Select text: `[void][Win]::SendMessage($edit, $EM_SETSEL, [IntPtr]$start, [IntPtr]$end)`. Find positions with `$text.IndexOf('...')`.
- Run a menu command: post it, `[void][Win]::PostMessage($hwnd, $WM_COMMAND, [IntPtr]<id>, $Z)`. Post rather than send any command that opens a dialog. Ids: New 1, Open 2, Save As 4, Find 21, Replace 23, Go To 24, Time/Date 26, Status Bar 27, Word Wrap 32, Font 33, Zoom In 34, Zoom Out 35, About 65, Redo 1002, Close 1003, Last Document 1004.
- Wait for a dialog: copy the loop in `find` that calls `[Win]::OwnedDialog($hwnd)`. Then use `[Win]::GetDlgItem`, `[Win]::ChildWithText` and `[Win]::PlaceFrame` on it, and send it `$WM_CHANGEUISTATE, $HIDE_CUES` so no focus rectangles show.
- Open a menu: `[Win]::Click($hwnd, [Win]::MenuBarItemCenter($hwnd, <index>))`. The menu bar is File 0, Edit 1, Format 2, View 3, then plugin menus (Files is 4 with `files`), then Help last.
- Type text: post `WM_CHAR` (0x102) to `$edit` once per character, for example `foreach ($c in ':set number'.ToCharArray()) { [void][Win]::PostMessage($edit, 0x102, [IntPtr][int]$c, $Z) }`, then `0x0D` for Enter. With `vim` loaded the window starts in Normal mode, and line numbers are off unless you type `:set number` (load `lines` too).
- Several documents (needs `files`): post New (1), give it text with `[void][Win]::SendMessage([Win]::GetDlgItem($hwnd, 15), 0x0C, $Z, 'text')`, and Last Document (1004) switches back. The shown document's edit control is always `GetDlgItem($hwnd, 15)`, so fetch it again after a switch instead of using `$edit`.
- Real keys are not available (posted keys carry no Ctrl or Shift), so use command ids.

## 3. Take them

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\screenshots.ps1 -Scale 175 -Only <names>
```

Write `<names>` as one word with commas and no spaces, e.g. `-Only main,files-menu`.

Leave out `-Only` to take them all. `-Scale 175` switches the whole desktop to 175% for the run and puts it back afterwards. Use it **only if the request above says the display-scale change is approved**. Otherwise leave out `-Scale` and `-OutDir` your shots to `$env:TEMP\n7e_pad-shots-preview` instead of `docs/screenshots`, since shots at a lower scale aren't sharp enough for the README, and say in your report that the scale change wasn't approved. For a few seconds the mouse pointer moves to click a menu. Each shot prints a line such as `main.png: 1438x840 at 175%`. If the script throws, report it and stop; if the display scale was left changed, say so plainly.

## 4. Check every PNG you took

Open each PNG you took with the Read tool and look at it. Check that:
- the window or dialog it is meant to show is there, whole, and not covered by another window;
- the text is sharp, and the sample text is there (no error box, no "file not found" prompt);
- the background around the window is transparent with a soft shadow, not white or black.

If a shot is wrong, fix its `Setup` (or the size) and retake just that one with `-Only`. Give up after three tries on one shot and report what you saw.

## 5. Update the README for new shots

Skip this step for previews outside `docs/screenshots`. Existing shots need no README change. For a new shot, add an `<img>` to `README.md` next to the text about that feature, in the same style as the existing ones:

```html
<img src="docs/screenshots/files-menu.png" alt="The Files menu listing three open documents" width="387">
```

The `width` is exactly half the PNG's pixel width, rounded down (the script prints the size). If you changed the sizes of the `main`, `edit-menu` or `find` shots, update their widths too.

## 6. Report

Don't commit or push. Reply with:
- each PNG taken, with its size, and whether it is new;
- any change to `tools/screenshots.ps1` or `README.md`, in one line each;
- anything that didn't work.
