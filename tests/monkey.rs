//! "Monkey" fuzz test of the running app: thousands of random keystrokes,
//! selections and menu commands, checking after each batch that the app is
//! alive, responsive and hasn't shown an error, and finally that saving
//! writes exactly the text on screen.
//!
//! `N7E_MONKEY_STEPS` (default 1500) and `N7E_FUZZ_SEED` (a number or
//! `random`) control the run; the seed is printed so a failure can be
//! replayed.

mod common;
use common::*;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12; x ^= x << 25; x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
}

fn seed() -> u64 {
    let v = std::env::var("N7E_FUZZ_SEED").unwrap_or_default();
    let v = v.trim();
    let s = if v.eq_ignore_ascii_case("random") {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
    } else if let Some(h) = v.strip_prefix("0x") {
        u64::from_str_radix(h, 16).unwrap()
    } else {
        v.parse().unwrap_or(0x6D6F_6E6B_6579)
    };
    s.max(1)
}

const VK_KEYS: &[usize] = &[0x25, 0x26, 0x27, 0x28, 0x24, 0x23, 0x2E, 0x21, 0x22]; // arrows, Home, End, Del, PgUp, PgDn
const CHARS: &[char] = &['a', 'Z', ' ', '\t', '\r', '\u{7F}', '\u{8}', 'é', 'Σ', '中', '.', '_', '\u{FEFF}'];
const COMMANDS: &[u16] = &[IDM_UNDO, IDM_REDO, IDM_SELECTALL, IDM_DELETE, IDM_TIMEDATE, IDM_WRAP, IDM_STATUSBAR,
                           IDM_ZOOMIN, IDM_ZOOMOUT, IDM_ZOOMRESET, IDM_OUTDENT];

/// Vim commands, motions and operators, plus Esc and Enter. No ':' so the
/// monkey can't type ":q" and close the window, and no '*', Ctrl+C, Ctrl+X or
/// Ctrl+V, so it never touches the real clipboard.
const VIM_CHARS: &[char] = &['h', 'j', 'k', 'l', 'w', 'b', 'e', 'W', 'B', 'E', '0', '^', '$', 'x', 'X', 'd', 'c', 'y',
                             'p', 'P', 'J', 'u', 'o', 'O', 'i', 'a', 'A', 'I', '~', 'r', 'v', 'V', '.', '/', '?', 'n',
                             'N', '#', '%', 'f', 't', ';', ',', 'g', 'G', '{', '}', '<', '>', 's', 'S', 'D', 'C',
                             '2', '3', '(', '"', '\u{1B}', '\u{1B}', '\r', '\u{12}', '\u{4}', '\u{15}'];

#[test]
fn monkey() { run(false); }

/// The same, with plugins\vim.dll loaded: the engine must never panic (that aborts the
/// process) and the editor must stay consistent with what is saved.
#[test]
fn monkey_vim() { run(true); }

/// A large file, of which the app has only a part and its edits (one of the
/// two monkeys; the other's is under the limit, so held in memory): saving must
/// write the whole document, checked by undoing everything and saving again,
/// which must give the file as it was, NULs and lone line breaks included;
/// and by redoing as much. Word Wrap comes and goes meanwhile.
#[test]
fn monkey_large() { run_large(false); }
#[test]
fn monkey_large_vim() { run_large(true); }

fn run_large(vim: bool) {
    let steps: usize = std::env::var("N7E_MONKEY_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500) / 6;
    let seed = seed();
    let mut r = Rng(seed ^ 0x1A26E);
    println!("monkey_large: N7E_FUZZ_SEED={seed:#x} N7E_MONKEY_STEPS={} vim={vim}", steps * 6);

    let d = TempDir::new("monkey_large");
    let mut start = Vec::new();
    // Of uneven lengths, with each kind of line break, and bytes that aren't text. Those only after
    // what the encoding is told from, and never late enough to turn it: forced below.
    let held = (r.below(2) == 0) != vim;
    let ansi = !held && r.below(3) == 0;
    while start.len() < 1_600_000 {
        let n = start.len();
        // Rarely, as the control takes several times as long to lay these out.
        let other = if r.below(16) == 0 { "é中😀 word (a [b])\t" } else { "word (a [b], \"c\")\t " };
        start.extend(format!("{n:07} ").bytes().chain(other.bytes()).take(8 + r.below(26)));
        // Cut characters are left only in an ANSI file.
        if !ansi { while std::str::from_utf8(&start[n..]).is_err() { start.pop(); } }
        if n > 100_000 && r.below(4) == 0 { start.push(0); }
        for _ in 0..if r.below(200) == 0 { 3000 } else { r.below(40) } { start.push(b'a' + r.below(26) as u8); }
        start.extend_from_slice([&b"\r\n"[..], b"\n", b"\r", b"\r\n\r\n"][r.below(4)]);
    }
    if ansi { start.insert(0, 0xE9); }
    let p = d.file("large.txt", &start);
    let key = new_key();
    if held {
        // Loaded whole, its NULs are spaces.
        for b in &mut start { if *b == 0 { *b = b' '; } }
    } else { config_set(&key, "large_file_mb", "1"); }
    let install = if vim { Some(Install::with_vim("monkey_large_exe")) } else { None };
    let args = format!("\"{}\"", p.display());
    let mut pad = match &install {
        Some(i) => i.launch(&args, Some(&key)),
        None => Pad::launch_with_key(&args, Some(&key)),
    };
    pad.wait_visible();
    let scroll = |pad: &Pad, code: usize| send(pad.hwnd, 0x0115, code, child_of_class(pad.hwnd, "ScrollBar").expect("large"));

    let mut saved = 0;
    for step in 0..steps {
        let e = pad.edit();
        match r.below(13) {
            0..=4 => {
                let c = if vim && r.below(3) != 0 { VIM_CHARS[r.below(VIM_CHARS.len())] } else if r.below(8) == 0 { '😀' } else { CHARS[r.below(CHARS.len())] };
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) { send(e, WM_CHAR, *u as usize, 1); }
            }
            5 | 6 => { send(e, WM_KEYDOWN, VK_KEYS[r.below(VK_KEYS.len())], 1); }
            7 => {
                // Anywhere, mostly near the ends of what is loaded.
                let n = send(e, WM_GETTEXTLENGTH, 0, 0);
                let a = match r.below(4) { 0 => r.below(60), 1 => n.saturating_sub(r.below(60)), _ => r.below(n + 1) };
                let b = if r.below(2) == 0 { a } else { a + r.below(200) };
                pad.set_sel(a, b as isize);
            }
            8 => pad.command([IDM_UNDO, IDM_REDO, IDM_DELETE, IDM_TIMEDATE, IDM_OUTDENT, IDM_UNDO][r.below(6)]),
            9 => match r.below(8) { 0 => pad.command(IDM_WRAP), 1 => { scroll(&pad, 6); } 2 => { scroll(&pad, 7); } i => { for _ in 0..i * 10 { scroll(&pad, 2 + r.below(2)); } } },
            10 => pad.type_text(&(0..r.below(30)).map(|_| CHARS[r.below(5)]).collect::<String>()),
            // What takes in more than is loaded, up to all of it. Most of it is undone, to have a file left.
            11 => {
                match r.below(if vim { 7 } else { 4 }) {
                    0 => pad.command(IDM_SELECTALL),
                    1 => ctrl_key(&pad, [VK_HOME, VK_END][r.below(2)], true),
                    2 => {
                        press_replace_all(&pad, ["o", "word", " ", "中"][r.below(4)], ["", "x", "éw", "word word"][r.below(4)]);
                        wait_for("Replace All", || (!get_text(child_of_class(pad.hwnd, "msctls_statusbar32").unwrap()).contains("Replacing")).then_some(()));
                        close_dialog(&pad);
                    }
                    3 => { for _ in 0..2 { ctrl_key(&pad, [VK_HOME, VK_END][r.below(2)], true); scroll(&pad, 6 + r.below(2)); } }
                    _ => pad.type_text(["dG", "ggdG", "yGp", "VG", "vgg", "VggJ", "vG~", "1000dd", "20000>>", "d/[b\r", "d?c\r", "/\t \rn", ":%s/o/é/g\r", ":%s/ word//\r",
                                         ":2,3000d\r", ":.,$y\r", "VG:s/a/A/\r", "vG\"ay\"aP", "VG>", "#n"][r.below(20)]),
                }
                match r.below(5) {
                    0 => pad.type_text("x"),
                    1 => pad.type_text("\t"),
                    2 => pad.command([IDM_DELETE, IDM_OUTDENT][r.below(2)]),
                    3 => { send(e, WM_KEYDOWN, VK_KEYS[r.below(VK_KEYS.len())], 1); }
                    _ => {}
                }
                if r.below(8) > 0 { pad.type_text("\u{1b}"); for _ in 0..2 { pad.command(IDM_UNDO); } }
            }
            _ if r.below(20) == 0 => { pad.command_async(IDM_SAVE); saved += answered(&pad); }
            _ => {}
        }
        if step % 50 == 0 || step + 1 == steps {
            assert!(pad.alive(), "step {step}: process died (seed {seed:#x})");
            assert!(pad.responsive(), "step {step}: UI hung (seed {seed:#x})");
            assert!(!pad.has_message_box(), "step {step}: unexpected message box (seed {seed:#x})");
        }
    }

    pad.type_text("\u{1b}");
    pad.command_async(IDM_SAVE);
    // A save in ANSI that lost characters starts the history again.
    let lossy = saved + answered(&pad) > 0;
    let end = std::fs::read(&p).unwrap();
    let mut n = 0;
    while pad.can_undo() { pad.command(IDM_UNDO); n += 1; }
    pad.command_async(IDM_SAVE);
    let lossy = lossy || answered(&pad) > 0;
    if !lossy { assert!(std::fs::read(&p).unwrap() == start, "undoing everything and saving doesn't give back the file (seed {seed:#x})"); }
    for _ in 0..n { pad.command(IDM_REDO); }
    pad.command_async(IDM_SAVE);
    let lossy = lossy || answered(&pad) > 0;
    if !lossy { assert!(std::fs::read(&p).unwrap() == end, "redoing what was undone and saving doesn't give back the end (seed {seed:#x})"); }
    // And what is on the screen is what the file has there.
    let shown = pad.text().replace('\0', " ").into_bytes();
    let file = std::fs::read(&p).unwrap().iter().map(|&b| if b == 0 { b' ' } else { b }).collect::<Vec<_>>();
    if !ansi { assert!(shown.is_empty() || file.windows(shown.len()).any(|w| w[0] == shown[0] && w == shown), "the section isn't what was saved (seed {seed:#x})"); }
    pad.close_discarding();
    config_delete(&key);
}

/// Wait until a posted Save is done, saying to save as ANSI all the same if it asks: 1 if it did.
fn answered(pad: &Pad) -> usize {
    let done = std::cell::Cell::new(0);
    wait_for("saved", || {
        if let Some(h) = pad.find_dialog("n7e_pad") {
            let said = get_text(dlg_item(h, 0xFFFF));
            assert!(said.contains("can't be saved in the ANSI encoding"), "{said}");
            pad.press(h, IDNO);
            wait_for("answered", || (pad.find_dialog("n7e_pad") != Some(h)).then_some(()));
            done.set(1);
        }
        (!pad.modified()).then_some(())
    });
    done.get()
}

fn run(vim: bool) {
    let steps: usize = std::env::var("N7E_MONKEY_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
    let seed = seed();
    let mut r = Rng(seed);
    // Tab types spaces or a tab, chosen by the seed; the two monkeys take
    // opposite ones, so every run fuzzes both.
    let spaces = (r.below(2) == 0) != vim;
    println!("monkey: N7E_FUZZ_SEED={seed:#x} N7E_MONKEY_STEPS={steps} vim={vim} tabs_to_spaces={spaces}");

    let d = TempDir::new(if vim { "monkey_vim" } else { "monkey" });
    let start = "start\nline two\r\nthree (a [b] \"c\")\n";
    let p = d.file("monkey.txt", start.as_bytes());
    let key = new_key();
    if !spaces { config_set(&key, "tabs_to_spaces", "false"); }
    // With Vim keys, run a copy of the exe that has plugins\vim.dll beside it.
    let install = if vim { Some(Install::with_vim("monkey_vim_exe")) } else { None };
    let args = format!("\"{}\"", p.display());
    let mut pad = match &install {
        Some(i) => i.launch(&args, Some(&key)),
        None => Pad::launch_with_key(&args, Some(&key)),
    };
    pad.wait_visible();

    for step in 0..steps {
        let e = pad.edit();
        match r.below(10) {
            0..=4 => {
                let c = if vim && r.below(3) != 0 { VIM_CHARS[r.below(VIM_CHARS.len())] } else { CHARS[r.below(CHARS.len())] };
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) { send(e, WM_CHAR, *u as usize, 1); }
            }
            5 | 6 => {
                let vk = VK_KEYS[r.below(VK_KEYS.len())];
                send(e, WM_KEYDOWN, vk, 1);
                send(e, WM_KEYUP, vk, 0xC000_0001u32 as isize);
            }
            7 => {
                let n = pad.text().encode_utf16().count() + 2;
                let (a, b) = (r.below(n + 1), r.below(n + 1));
                pad.set_sel(a, b as isize);
            }
            8 => pad.command(COMMANDS[r.below(COMMANDS.len())]),
            _ => {
                // Occasionally a burst of text, including long lines. With Vim keys a burst
                // can become an insert that `.` replays in one message, about 1 ms a key in
                // debug, so keep it well inside the 10 s hang timeout (a 4000-key replay
                // timed out on CI).
                let max = if r.below(20) == 0 { if vim { 500 } else { 5000 } } else { 40 };
                let n = r.below(max);
                let s: String = (0..n).map(|_| CHARS[r.below(5)]).collect();
                pad.type_text(&s);
            }
        }
        if step % 50 == 0 || step + 1 == steps {
            assert!(pad.alive(), "step {step}: process died (seed {seed:#x})");
            assert!(pad.responsive(), "step {step}: UI hung (seed {seed:#x})");
            assert!(!pad.has_message_box(), "step {step}: unexpected message box (seed {seed:#x})");
        }
    }

    // What's saved is exactly what's on screen (the file started as UTF-8).
    let on_screen = pad.text();
    pad.command(IDM_SAVE);
    assert!(!pad.has_message_box());
    let saved = String::from_utf8(std::fs::read(&p).unwrap()).expect("saved as UTF-8");
    assert!(saved == on_screen, "saved file differs from the editor (seed {seed:#x})");

    // Every change went into the undo history: undoing them all gives back the
    // file as it started (unless the history filled up and dropped the oldest
    // steps: it holds 10,000, MAX_STEPS in undo.rs), and redoing as many the
    // text as saved. (Not redoing all: the monkey's last command may have been
    // Undo, which leaves a step to redo past the saved text.)
    let mut n = 0;
    while pad.can_undo() && n < 50_000 { pad.command(IDM_UNDO); n += 1; }
    assert!(n >= 10_000 || pad.text() == start, "undoing everything doesn't give back the start (seed {seed:#x})");
    for _ in 0..n { pad.command(IDM_REDO); }
    assert!(pad.text() == on_screen, "redoing what was undone doesn't give back the end (seed {seed:#x})");
    assert!(!pad.modified(), "back where it was saved (seed {seed:#x})");
    pad.close_discarding();
    config_delete(&key);
}
