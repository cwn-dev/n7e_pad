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

fn run(vim: bool) {
    let steps: usize = std::env::var("N7E_MONKEY_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
    let seed = seed();
    println!("monkey: N7E_FUZZ_SEED={seed:#x} N7E_MONKEY_STEPS={steps} vim={vim}");
    let mut r = Rng(seed);

    let d = TempDir::new(if vim { "monkey_vim" } else { "monkey" });
    let start = "start\nline two\r\nthree (a [b] \"c\")\n";
    let p = d.file("monkey.txt", start.as_bytes());
    let key = new_key();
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
