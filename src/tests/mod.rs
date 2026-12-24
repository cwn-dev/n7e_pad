//! In-crate tests. `n7e_pad` is a binary crate, so its unit tests live here
//! rather than in `tests/`, which only sees the built exe (see `tests/gui.rs`).
//!
//! - `unit`: example-based tests of `logic`, `text`, `settings` and helpers.
//! - `history`: the undo history (`undo.rs`), examples and a property test.
//! - `document`: the same with edits (`pieces.rs`), and saving it
//!   (`document.rs`), good and failing, against a plain copy of the text.
//! - `sections`: large files' sections, line index and search (`sections.rs`),
//!   against the same file read whole; examples and property tests.
//! - `fuzz`: randomised property tests. They run a few thousand cases by
//!   default; set `N7E_FUZZ_ITERS` for a longer run and `N7E_FUZZ_SEED`
//!   (a number, or `random`) to change or reproduce a run.

mod document;
mod fuzz;
mod history;
mod sections;
mod unit;

/// UTF-16 from a `&str`, without a terminator.
pub fn w(s: &str) -> Vec<u16> { s.encode_utf16().collect() }

/// Small, fast, deterministic PRNG (xorshift64*). Good enough for test input.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng { Rng(seed.max(1)) }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12; x ^= x << 25; x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in `0..n` (`n > 0`).
    pub fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize }
    pub fn chance(&mut self, one_in: usize) -> bool { self.below(one_in) == 0 }
    pub fn pick<T: Copy>(&mut self, xs: &[T]) -> T { xs[self.below(xs.len())] }
}
