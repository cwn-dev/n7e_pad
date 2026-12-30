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
- Several files open in one window, listed in a Sessions menu, with Ctrl+Tab back to the last one.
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

- **Vim keys**: Normal, Insert, Replace and Visual modes, motions, operators, text objects, registers (`"+` is the Windows clipboard), `.` repeat, search and `:` commands, with a block cursor (an underline in Replace mode) and the mode shown in the status bar. See [Vim keys](#vim-keys).
- **Plugins**: DLLs dropped into a `plugins` folder next to the exe add features; Vim keys is the first. See [Plugins](#plugins).
- **Undo and redo** go back up to 10,000 steps and forward again: **Edit > Undo** (Ctrl+Z) and **Edit > Redo** (Ctrl+Y or Ctrl+Shift+Z). Typing comes back a word at a time, a run of Backspaces or Deletes as one step, and every other change (paste, cut, Replace All, Tab on lines) as one step each. Undoing back to the last save clears the `*` in the title, and Word Wrap no longer loses the history.
- **Several files in one window**: **File > Open** and **File > New** open a document beside the others instead of replacing the one shown, and **File > Close** (Ctrl+F4) closes it. **Ctrl+W** closes it too, and on the last document closes the window, asking first about unsaved changes (also with `sessions.dll`). The **Sessions** menu (the `sessions.dll` plugin) lists them, with `*` on those with unsaved changes; choose one to show it, or middle-click it to close it as File > Close would. **Ctrl+Tab** goes back to the last document shown, and pressing it again returns. Each document keeps its own selection, scroll position, zoom and undo history.
- **Settings in a text file**: preferences live in `.n7e_pad\config` in your user folder, plain `name=value` lines you can edit. **Edit > Preferences** opens it. See [Settings](#settings).
- **Spaces for Tab**: Tab types spaces up to the next tab stop, and indenting adds 4 spaces, unless the config file says `tabs_to_spaces=false`. See [Settings](#settings).
- **Files open in the window already open**: a file opened from Explorer or the command line while n7e pad is running opens as a document in that window, which comes to the front, instead of in a new window, with the `sessions.dll` plugin, unless the config file says `open_in_existing_window=false`. See [Settings](#settings).
- **Large files**: a file over 32 MB, or of any size (over 2 GB too), opens at once and takes little memory, because only the part around what you are looking at is loaded. You can edit it and save it, and saving writes only from the first change on. In smaller files too, only a part of a long text is in the window, so cut, paste and undo stay quick. See [Large files](#large-files).
- **Double and triple click**: a double click selects just the word, without the space after it, and a triple click the whole line.
- **Move lines**: Alt+Up and Alt+Down move the current line, or the selected lines, up or down (the `move_lines.dll` plugin). See [Plugins](#plugins).
- **Regex mode**: a **Regex mode** box in the Find and Replace dialogs searches with regular expressions, and Replace with can use the groups (`$1`) (the `regex.dll` plugin). See [Plugins](#plugins).
- **The session**: closing n7e pad saves its documents, unsaved text and Untitled documents included, without asking, and the next start opens them all again. See [Plugins](#plugins).

## Install

Download `n7e_pad-<version>-x86_64-windows.zip` from the Releases page, unzip it anywhere and run `n7e_pad.exe`. There is no installer. The zip also holds `plugins\vim.dll` (Vim keys), `plugins\lines.dll` (line numbers), `plugins\move_lines.dll` (Alt+Up and Alt+Down move lines), `plugins\regex.dll` (Regex mode in Find and Replace) and `plugins\sessions.dll` (the Sessions menu and the session); delete any of them to turn it off, or download the bare `n7e_pad-<version>-x86_64-windows.exe` instead for a plain Notepad. Preferences are stored in a plain-text file, `.n7e_pad\config` in your user folder (see [Settings](#settings)).

```powershell
n7e_pad.exe "C:\path\to\file.txt"
```

To build it yourself, see [Building from source](#building-from-source).

### Settings

n7e pad remembers the font, Word Wrap, the status bar, the window's position and size, and the Find options in `%USERPROFILE%\.n7e_pad\config` (in `%HOME%` instead, if that is set), the folder that also holds `sessions.dll`'s session. It is plain text, one `name=value` per line:

```ini
# Lines starting with # or ; are comments.
font=Consolas
font_size=11
word_wrap=true
status_bar=true
tabs_to_spaces=true
open_in_existing_window=true
large_file_mb=32
window_x=182
window_y=182
window_width=1207
window_height=790
window_maximized=false
```

**Edit > Preferences** opens it in n7e pad, as a document beside the others (if it isn't there yet, it is written first with every setting's current value). You can edit it in any text editor, n7e pad included, even while n7e pad is open: when a window closes it writes only the settings you changed in that window, and keeps every other line, comments too. Delete a line and that setting is back at its default next time (a window may write the line again, with the default value). Names it doesn't know and values it can't read are ignored, and out-of-range values fall back to the defaults. Delete the file to go back to the defaults. A change you make in the file takes effect in windows opened after it.

Three settings have no menu item, so the file is the place to change them.

`open_in_existing_window`: with `plugins\sessions.dll` beside the exe, and while this is `true`, the default, a file opened from Explorer (double-click, Open with, Edit with n7e pad) or the command line while an n7e pad window is open goes to that window, the one used last if there are several, as a document beside the others; the window comes to the front, restored if it was minimized. A file already open there is shown rather than opened twice. Starting n7e pad without a file still opens a new window, and so does a file when the open window is showing a dialog or doesn't answer within 2 seconds. Set it to `false` for a new window per file, as in the original. Without `sessions.dll`, which lists the window's documents in its Sessions menu, every file opens a new window whatever this says, and the window open doesn't take files either.

`tabs_to_spaces`: while it is `true`, the default, Tab types spaces up to the next tab stop (tab stops are every 4 columns, and a CJK character or an emoji counts as 2) instead of a tab character, and Tab with text selected, like Vim keys' `>`, indents each line with 4 spaces. Set it to `false` for tab characters, as in the original. Either way, tabs already in a file stay tabs, and Shift+Tab removes either kind of indentation.

So in a file indented with tabs, indenting a line puts the 4 spaces in front of its tab. n7e pad shows the line one level deeper. Where tabs are 8 columns wide (the original Notepad, most terminals), the line looks no deeper than before. `git diff` also marks it as a space before a tab, and Python stops with a `TabError`. For such files, set `tabs_to_spaces=false`.

`large_file_mb`: a file larger than this many MB opens as a large file, a part at a time (see [Large files](#large-files)). The default is 32. Raise it, up to 2047, to have bigger files loaded into memory, which is also how much text Copy and the commands that rewrite lines take at once in a large file.

### Large files

A file over 32 MB (`large_file_mb` in the [settings](#settings)) opens about as fast as an empty window, whatever its size, and n7e pad stays at about 20 MB of memory, plus what you type: it loads only the part of the file around what is in view, a few screens of lines, and the next part as you get near its end.

- Scrolling, the scroll bar, Page Up and Page Down, Ctrl+Home and Ctrl+End, Go To, Vim keys' `G`, `gg`, `500G` and `:500`, Find Next and Find Previous (also in Regex mode), Ln/Col and the line numbers of `lines.dll` work across the whole file, with your unsaved changes in it.
- You can edit it as any other file. Undo and Redo go to where the change was, wherever you are by then.
- Select All, and a selection made with Shift, Shift+click or by dragging, go on past what is loaded, and stay as they are when you scroll away. What is highlighted is what a command takes: all of it, also what isn't in view. Deleting it, or typing or pasting over it, takes no more time or memory for 2 GB than for 2 KB.
- Replace All goes through the whole file, in Regex mode too, as one undo step. The status bar shows how far it has got, and Esc stops it: nothing has been replaced until it has got to the end.
- What needs the text in memory takes up to 32 MB of it at once (`large_file_mb`, and at least 4 MB): Copy and Cut, Tab and Shift+Tab on lines, moving lines, and Vim keys' operators (`dG`, `yG`, `>`), as they put the text in a register or rewrite it. With more than that they say so and do nothing. (Select All and Delete have no limit, nor has Vim keys' `:%s`.)
- Vim keys work across the whole file: motions, searches (`/ ? n N * #`), operators, line ranges (`:2,3d`, `:%s/a/b/g`) and Visual mode.
- The lines are counted in the background after the file opens, and again after a save from the first change on, at a few hundred MB a second. Until that has got as far as the part in view, the status bar shows `Ln …`, and Go To can't go further than the lines counted.
- A long search shows how far it has got in the status bar and leaves the window usable (with Vim keys, only Esc works meanwhile). Esc stops it.
- A Replace All with some millions of matches may be refused, as what it has to keep would take more than 256 MB of memory (one that isn't refused may need twice as much for a moment). After a save, undoing a change of more than 8 million characters from before it needs what it took out in memory; if that is over the same 32 MB, undo stops there, and the status bar says so when you save.

**Other programs and the file.** Only your changes are kept in memory; the rest is read from the file again whenever it is needed. So while there are unsaved changes, n7e pad keeps the file locked: other programs can read it, but not write to it, rename it, replace it or delete it. Saving, undoing everything or closing the document unlocks it. If another program has the file open for writing (a log, say), or has changed it since you opened it, typing does nothing and the status bar says why. A large file without unsaved changes isn't locked, and you are asked whether to reload it when it changes, as for any other file. After No, what is loaded next comes from the changed file, so line numbers may be off until you open it again.

Taking out a USB stick, or a network drive that drops, ends the lock. If the file is as it was when it is back, you can go on. If anything has changed it meanwhile, n7e pad asks whether to reload it, and says that your unsaved changes can't be saved any more if you answer No: what you didn't change was only in the file as it was. They stay on the screen, for you to copy.

**Saving** writes only from the first change on; what is before it isn't touched. What you didn't change is saved byte for byte. The new bytes go to a temporary file first, in `%TEMP%`, and from there over that part of the file. So saving needs free space for everything from the first change to the end of the file (or to the last change, if the file stays the same size): next to nothing for a change near the end, nearly the size of the file for one near the start. Save As, and saving in another encoding, write the whole file. Another encoding also empties the undo history.

If a save can't start (no space, say), the file isn't touched, and your changes stay in the window. If it stops partway, because a network drive has gone for example, the file on the disk is incomplete, but the window still has all of the text, partly from the temporary file. n7e pad says where that is and keeps it until you have saved again, over the file or as another one.

**If the computer stops during a save** (a power cut), look in `%TEMP%` for a file named after yours, such as `big.txt.from-1048576.n7e_pad.tmp`. If it ends in `.part`, your file wasn't touched yet: delete the `.part` file. Otherwise it holds all the new text from the byte in its name on, and your file is right up to there. To join them (make a copy of both first), in PowerShell:

```powershell
$from = 1048576                                             # the number in its name
$new = [IO.File]::OpenRead("$env:TEMP\big.txt.from-$from.n7e_pad.tmp")
$file = [IO.File]::OpenWrite("D:\logs\big.txt")
$file.Position = $from
$new.CopyTo($file)
$file.SetLength($file.Position)                             # not if its name goes on with -to-
$file.Close(); $new.Close()
```

A name such as `big.txt.from-1048576-to-2097152.n7e_pad.tmp` means that your file goes on as it was after the second number, so leave out the `SetLength` line. If the save was in another encoding, the number is 0 and the temporary file is the whole file.

**In a smaller file**, or a new one, a text of more than about 64,000 characters is loaded into memory whole, but the window is given only the part around what is in view. Windows' text box lays out the text after every cut, paste and undo again, which in a 10 MB file took 40 ms each time and now takes under 10. Such a file isn't locked, and Copy and the other commands have no limit. Another program that reads the text out of the window, a screen reader say, finds only that part, as in a large file.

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

Vim keys are a plugin, `vim.dll`. They are on when `plugins\vim.dll` sits next to `n7e_pad.exe` and off when it doesn't; **Help > About n7e_pad** lists the plugins that loaded. A change takes effect the next time the editor starts. With Vim keys on, the editor starts in Normal mode with a block cursor (Replace mode underlines the character it will replace); the status bar shows the mode, any half-typed command, and the `:` or `/` line as you type it. If the status bar is hidden, the command line appears in the title bar instead.

| | Supported |
|---|---|
| Modes | Normal, Insert (`i a I A o O`), Replace (`R`, with a count; Backspace puts back what it overwrote), Visual (`v`), Visual Line (`V`), `Esc` / `Ctrl+[` |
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

- `u` undoes one command at a time, as Vim does (an insert and its typing count as one), and `Ctrl+R` redoes. The history is the editor's, so Edit > Undo and Redo and `Ctrl+Z` step through the same changes, and `u` and `Ctrl+R` select what they do: the text an undo gives back keeps the selection it had before the change, highlighted, where Vim would leave only the cursor. It has no branches (`g-`, `:undolist`).
- Yanks and deletes reach the Windows clipboard only through `"+` or `"*`. In Normal and Insert mode `Ctrl+C`, `Ctrl+X`, `Ctrl+V` and `Ctrl+Z` keep their Windows meaning. In Visual mode the first three copy, cut or paste over the selection as `"+y`, `"+d` and `"+p` do, `Ctrl+Z` undoes as Edit > Undo does (`u` there lowercases, as in Vim), and each returns to Normal mode. In Replace mode (`R`) the four do nothing. Every Notepad shortcut (`Ctrl+F`, `Ctrl+S`, …) still works, except that in Visual mode Tab and Shift+Tab do nothing: there `>` and `<` indent and outdent.
- `>` and `<` in Visual mode keep the lines selected and stay in Visual mode, so pressing the key again shifts them further, where Vim returns to Normal mode. `Esc` ends the selection. To undo a shift, press `Ctrl+Z`, or `Esc` then `u`, since `u` in Visual mode lowercases.
- Search and `:s` match plain text, not regular expressions.
- `:set` has only the on/off options above: no `:set nu!` toggles, `:set nu?` or values such as `tabstop=4`. In a vimrc, a `set` inside an `if` block always runs. There is no `expandtab` either: `>`, `r` followed by Tab (outside Visual mode, where it always writes tabs, as in Vim), and Tab in Insert mode follow the editor's own `tabs_to_spaces` setting (see [Settings](#settings)), spaces unless it is turned off.
- No macros, marks or visual block mode. No read-only registers (`".`, `":`, `"/`, `"%`), `:registers` or `Ctrl+R` in Insert mode.

## Plugins

At startup n7e pad loads every `*.dll` in the `plugins` folder next to `n7e_pad.exe`, in file-name order. To install a plugin, copy its DLL there; to remove it, delete it. Without a `plugins` folder nothing is loaded and startup is unchanged. A DLL that isn't a usable plugin is skipped without an error message and shows as "not loaded" in **Help > About n7e_pad**.

Plugins are ordinary native code running inside the editor, with no sandbox, so only install ones you trust. If a plugin crashes, the editor closes with it.

Line numbers are a plugin too, `lines.dll`: with `plugins\lines.dll` in place, each line's number is shown in a shaded strip left of the text. With Word Wrap on, only the first row of each line gets one. With Vim keys on, the numbers follow Vim's `number` and `relativenumber` options, which start off (see [Vim keys](#vim-keys)): put `set number` in your vimrc to keep them.

Moving lines is a plugin too, `move_lines.dll`: with `plugins\move_lines.dll` in place, **Alt+Up** moves the line the caret is on up one line, swapping it with the line above, and **Alt+Down** moves it down; with text selected, every line the selection touches moves (a selection ending at the very start of a line leaves that line out). The moved text stays selected, or the caret stays where it was in its line, and each move is one step for Undo, which gives back the selection as it was before the move. Nothing happens at the first or last line. Lines are the file's lines, so with Word Wrap on a wrapped line moves whole. Each line break stays where it was, so a last line with no line break still has none afterwards. The arrows of the numeric keypad aren't used (Alt with them types a character by its code). With Vim keys on, the keys work in every mode, and Visual mode carries on from the moved lines.

Regex mode is a plugin too, `regex.dll`: with `plugins\regex.dll` in place, the Find and Replace dialogs have a **Regex mode** box (Alt+G) under Wrap around. While it is ticked, Find Next, Find Previous, Replace and Replace All read Find what as a regular expression. Match case and Wrap around still apply, and the box is remembered with the other Find options (`find_mode` in the config file). In Replace with, `$0` is the whole match, `$1` to `$9` its groups and `$$` a dollar sign; anything else is taken as it is. A pattern that isn't valid gets a message saying what is wrong with it. The syntax:

- `.` any character but a line break; `\d` a digit (0 to 9), `\w` a word character (a letter or digit in any script, or `_`), `\s` white space, line breaks included; `\D`, `\W` and `\S` anything else;
- `[abc]`, `[a-z]` and `[^…]` (anything but), which can hold `\d`, `\w`, `\s` and escapes;
- `*`, `+`, `?`, `{m}`, `{m,}` and `{m,n}` repeat as much as they can, and `*?`, `+?`, `??` and `{m,n}?` as little;
- `a|b` either; `( )` a group, numbered for `$1` (up to 9); `(?: )` a group without a number;
- `^` and `$` the start and end of a line, `\b` a word boundary and `\B` anywhere else;
- `\` before a punctuation character matches that character; `\t`, `\n` and `\r` a tab, line feed and carriage return (a line break in a Windows file is `\r\n`, so a pattern across lines needs both).

Lookahead, lookbehind, named groups and backreferences aren't supported yet, and a pattern using them says so. Find Previous finds the match before the caret that Find Next would have stopped on, so from the end of `hello world`, `\w+` finds `world`, not `d`. A match can be empty (`^`, `x*`): it puts the caret there, and the next search moves on. No pattern can hang the editor: a search reads the text a few times at most, so the slowest take about 2 seconds in a 22 MB file. Vim keys' `/` still searches plain text.

The Sessions menu is a plugin too, `sessions.dll`: it lists the documents open in the window, numbered, with a check mark on the one shown, `*` on those with unsaved changes and the full path where two have the same name; choose one to show it. A middle click on an item closes that document as File > Close does, asking first if it has unsaved changes. File > Open, New and Close and Ctrl+Tab (back to the last document shown) are the editor's own and work without the plugin.

`sessions.dll` also keeps **the session**, so you can close n7e pad and pick up where you left off:

- Closing n7e pad saves its documents in `%USERPROFILE%\.n7e_pad\session.n7es` (or `%HOME%\.n7e_pad` if `HOME` is set) and asks nothing, since nothing is lost; so does logging off. Each document's path, encoding, selection and scroll position are kept, and so is the text of every document with unsaved changes and of every Untitled one. The files themselves aren't saved.
- The next start opens them all again, showing the one you had in front. A file given on the command line (or with Explorer's Open with) opens beside them.
- Only the document that was shown is loaded at startup. The others are listed in the Sessions menu, with their `*`s, and each is loaded when you first go to it, so a big file left open in the background doesn't slow the start.
- There is one session, and the first window has it. Windows opened while it is open (**File > New Window**, starting n7e pad again without a file, or n7e pad on another PC or sign-in that shares the folder) are ordinary windows: they don't restore the session, and closing them asks about unsaved changes as usual.
- A file that another program changed while n7e pad was closed is asked about when its document is shown, as for any change made elsewhere. If a file with no unsaved text can't be loaded when you go to it (it has been deleted or moved, its USB stick is unplugged, another program has it locked), n7e pad says so, and you can take it off the list or leave it there to try again. If it is the one that was shown last, n7e pad starts with an empty document and the status bar says why: a deleted file is left out of the session, any other stays in it. A share that doesn't answer holds up startup by two seconds at most.
- If the session file can't be written, closing says so and asks about each unsaved document as usual. If it can't be read at startup (damaged, say), that is said too, and it is left alone: the window then asks as usual and doesn't write over it. Move or delete the file to start afresh.
- The session is saved only on closing and logoff: there is no saving every few minutes yet, so if n7e pad or Windows crashes, what was typed since n7e pad was last closed is lost.

**Upgrading from a release before the rename:** the plugin was called `files.dll` (the Files menu) before it became `sessions.dll` (the Sessions menu). The session and its files are the same, so nothing is lost, but unzipping a new release over an old install leaves the old `plugins\files.dll` in place. Delete it: with both there, two menus appear ("Files" and "Sessions", both listing the documents), the old plugin keeps the session, and the new one quietly runs without it.

Writing one: a plugin exports a single C function, `n7e_plugin_init`, and talks to the editor through two tables of function pointers, so it can be written in Rust, C, Zig or anything else that builds a DLL. The editor gives the plugin:

- read access to the text, caret, selection, line ending and visible line count, and whether Tab types spaces;
- undoable edits, selection, undo and redo (and grouping several changes into one undo step), save, close, scrolling and word wrap;
- the first status-bar part (or the title bar for a prompt) and the caret shape;
- a way to pass a message on to the edit control, for example to type a key;
- the edit control's window, for drawing in it;
- the list of open documents (path, unsaved changes, text, encoding, selection), showing one, and opening one with text of its own;
- a menu of its own on the menu bar.
- a search mode for Find and Replace: a check box in both dialogs, and while it is ticked the plugin finds the matches and their replacements.

The plugin gets the keystrokes and mouse clicks sent to the text area, a call when a document is opened or shown, calls when its menu opens and when one of its items is chosen, and a call when the window is closing, where a plugin that has kept every unsaved change can spare the save questions. The ABI and its rules on versions and memory are documented in [`plugin_api/src/lib.rs`](plugin_api/src/lib.rs); [`plugins/vim`](plugins/vim) is a complete example and [`plugins/sessions`](plugins/sessions) a short one with a menu. Settings pages and unloading are not part of the API yet.

## Differences by design

- Plugins: DLLs in a `plugins` folder next to `n7e_pad.exe` add features, and Vim keys, Alt+Up/Alt+Down moving lines and Regex mode in Find and Replace come as plugins (see [Plugins](#plugins)). Help > About lists them. Without a `plugins` folder, n7e pad behaves like the original.
- Tabs are 4 characters wide. The original's are 8.
- A scroll bar appears only when there is something to scroll. The original always shows both, greyed out when they aren't needed (only the vertical one with Word Wrap on).
- Once text is deleted or shortened so that no line is wider than the window, the view goes back to the left edge and the horizontal scroll bar goes, as in Windows 11 Notepad. The original keeps the scroll range of the widest line it has seen until the whole text is replaced.
- A double click selects just the word under the pointer, a run of punctuation or a run of spaces, without the space after it, and a triple click selects the whole line with its line break (the file's line, even when Word Wrap breaks it into rows), as in Windows 11 Notepad. Holding the button after either and dragging extends the selection by words or lines. The original's double click also takes the spaces after the word, and it has no triple click.
- Tab with text selected indents the selected lines instead of replacing the selection. Shift+Tab removes one level of indentation (a tab, or up to 4 spaces) from the current line or every selected line. In the original, both type a tab over the selection.
- Tab types spaces, up to the next tab stop, instead of a tab character, and indenting a line adds 4 spaces, in front of any tab the line starts with. `tabs_to_spaces=false` in the config file (see [Settings](#settings)) brings back the tab character. Tabs already in a file are left as they are. The original always types a tab.
- Vim keys (with `vim.dll`): `>` and `<` in Visual mode keep the lines selected, so they can be repeated, where Vim drops the selection (see [Vim keys](#vim-keys)).
- The editor calls itself n7e_pad, not Notepad: in the title bar (`Untitled - n7e_pad`), message boxes, Help > About n7e_pad and the Go To warning.
- There is no Search with Bing item (Ctrl+E) in the Edit menu.
- There is no Send Feedback item in the Help menu.
- The title bar always shows the file's extension (`file.txt`), even when Explorer hides known extensions.
- A path given with 8.3 short names (`C:\PROGRA~1\NOTESF~1.TXT`) is shown by its long name, with the case it has on disk (`Notes file.txt`), so it is the same document as the file opened by its long name. The original shows the name as typed.
- There is no printing: the File menu has no Page Setup or Print (Ctrl+P) items, and the command line has no `/p` switch.
- Undo goes back up to 10,000 steps, and Edit > Redo (Ctrl+Y, Ctrl+Shift+Z) goes forward again. Undoing back to the saved text clears the modified mark, and Word Wrap keeps the history. The original has one level of undo, where a second Undo redoes, and Word Wrap clears it.
- When another program changes the open file, n7e pad asks whether to reload it: at once if n7e pad is in front, otherwise when you switch back to it. Yes loads the new version. No keeps your text and marks it unsaved (`*` in the title bar), so Save writes it over the other program's version. Saving over a change you haven't been asked about asks first. The original never notices.
- One window holds several documents. File > Open, File > New and dropping a file on the window open a document beside the others, without asking to save the one shown; an empty, unchanged Untitled document is used instead. Opening a file that is already open shows it (choosing an encoding in the Open dialog reloads it in that encoding), and Save As won't save over a file another document in the window has open. File > Close (Ctrl+F4) closes the document shown (emptying the last one left), Ctrl+W does the same but closes the window on the last document, asking about its unsaved changes even with `sessions.dll`, and Ctrl+Tab shows the last one shown. Closing the window asks about each document with unsaved changes (unless `sessions.dll` keeps them in its session, below). With `sessions.dll`, opening a file from Explorer or the command line while a window is open opens it in that window too (unless `open_in_existing_window=false`, see [Settings](#settings)); the original, and n7e pad without `sessions.dll`, starts a new window for each. The original holds one document, and Open and New replace it after asking to save it.
- Preferences are kept in a plain-text file, `.n7e_pad\config` in your user folder (see [Settings](#settings)), not in the registry, and a window that closes writes only the settings changed in it, so one closed later doesn't undo them. The original keeps them in `HKCU\Software\Microsoft\Notepad`, and v1 in `HKCU\Software\n7e_pad`, written whole by the window closed last. Settings saved there by an older n7e pad aren't carried over.
- The Edit menu has a Preferences item, after Time/Date, which opens the config file in n7e pad (see [Settings](#settings)). The original has none: its preferences are changed only through its menus.
- The session (with `sessions.dll`): closing n7e pad, or logging off, doesn't ask to save its documents, because their unsaved text is saved in the session file instead, and the next start opens them all again (see [Plugins](#plugins)). If the session file can't be written, it says so and asks about each document as usual. Other windows open at the same time ask as usual. The original has no session: it asks on closing and starts empty.
- A file over 32 MB opens a part at a time (see [Large files](#large-files)), and a file over 2 GB opens too. The original loads any file whole, and refuses one it has no memory for. `large_file_mb` in the config file sets the size. In such a file, Copy, Cut, Tab on lines and Vim keys' operators take at most that much text at once, and say so if it is more. While it has unsaved changes it is locked against changes by other programs, where the original never locks a file. NULs in what you didn't change are kept when it is saved; in other files all of them become spaces, as in the original.
- A text of more than about 64,000 characters is given to the window a part at a time, so that cut, paste and undo stay quick (see [Large files](#large-files)). Commands still work on all of it, but another program that reads the window's text finds only that part. The original's window holds all of it.
- Regex mode (with `regex.dll`): the Find and Replace dialogs have a Regex mode box, which the original's don't (see [Plugins](#plugins)). Without the plugin they are the original's.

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

The executable ends up in `$env:CARGO_TARGET_DIR\release\n7e_pad.exe`, with the plugins, `vim.dll`, `lines.dll`, `move_lines.dll`, `regex.dll` and `sessions.dll`, beside it. To use a plugin, make a `plugins` folder next to the exe and copy its DLL into it.

`cargo test` runs the unit tests, randomised property ("fuzz") tests, and end-to-end tests that launch the app and drive it like a user would. The end-to-end tests need a normal desktop session. Every test has a config file of its own (`N7E_PAD_CONFIG`), so your settings aren't touched, and a desktop of its own, so nothing shows on screen and several test runs can go at once. See `CLAUDE.md` §6 for the details and for running longer fuzz campaigns.

### What's where

| Path | Contents |
|---|---|
| `src/main.rs` | Window, menus, accelerators, commands, find/replace, Go To dialog |
| `src/plugins.rs` | Loads `plugins\*.dll` and implements the editor's side of the plugin API |
| `src/logic.rs` | Find/replace, word deletion, indenting, command-line parsing and other pure text logic |
| `plugin_api/` | The plugin ABI: C-compatible structs and constants shared by the editor and plugins |
| `plugins/vim/` | The Vim keys plugin (`vim.dll`): a key-by-key engine with no Win32 calls, its tests, and the adapter to the plugin API |
| `plugins/lines/` | The line numbers plugin (`lines.dll`) |
| `plugins/move_lines/` | The plugin that moves lines with Alt+Up and Alt+Down (`move_lines.dll`) |
| `plugins/regex/` | Regex mode for Find and Replace (`regex.dll`): a regular expression engine with no Win32 calls (`engine.rs`), its tests, and the adapter to the plugin API |
| `plugins/sessions/` | The Sessions menu plugin (`sessions.dll`), with the session and its file format (`session.rs`) |
| `plugins/testplug/` | A plugin used only by the end-to-end tests |
| `src/text.rs` | File I/O, encoding detection and conversion |
| `src/large.rs`, `src/large/whole.rs`, `src/document.rs`, `src/pieces.rs`, `src/replace.rs`, `src/sections.rs` | Large files: the part in the window, commands on more than that, the lock and saving, the edits, Replace All, and the pure text logic |
| `src/filedlg.rs` | Open and Save As dialogs with the Encoding box (COM, loaded on first use) |
| `src/tests/`, `tests/` | Unit and fuzz tests; end-to-end and monkey tests of the built app |
| `src/settings.rs` | Saved preferences (`~\.n7e_pad\config`) |
| `src/ffi.rs` | Hand-written Win32 bindings |
| `build.rs` | Embeds the app manifest (visual styles, Per-Monitor v2 DPI) and icon without `rc.exe` |
| `assets/` | Logo, wordmark and app icon (`tools/make-icon.ps1` regenerates `n7e.ico`) |
| `docs/screenshots/` | The screenshots on this page |
| `tools/` | The Explorer context-menu script; benchmark, screenshot and UI Automation test scripts; the Ghidra export script |
| `CLAUDE.md` | Handover notes for future AI-assisted development: decisions, traps, how to test |
