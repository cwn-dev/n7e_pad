# Build and test n7e pad, as CI does. Called by both .github/workflows/ci.yml (GitHub)
# and .forgejo/workflows/ci.yml (Forgejo); those differ only in what their servers
# support (the artifact upload), so every build and test step lives here, once.
# Runs locally too (pwsh tools/ci.ps1), with CARGO_TARGET_DIR set as in CLAUDE.md 3.
#
# Matches the local toolchain (CLAUDE.md 3): stable Rust, x86_64-pc-windows-gnu,
# no MSVC.
#
# Test layers (CLAUDE.md 6):
#   unit + fuzz  src/tests/   pure logic, encodings, settings; randomised properties
#   vim engine   plugins/vim/src/engine.rs   key sequences against a plain buffer
#   line numbers plugins/lines/src/lib.rs    pure helpers (digits, line starts)
#   end-to-end   tests/gui.rs drives the real exe with window messages; it builds
#                the plugin DLLs itself (tests/common/mod.rs, plugin_build_dir)
#   large files  tests/large.rs  files over the size limit, shown a section at a time
#   menu bar     tests/menu.rs   the Alt menu-bar test
#   watcher      tests/watch.rs  changes other programs make to the open file
#   monkey       tests/monkey.rs random keystrokes and commands against the exe
# Everything runs twice: debug (overflow checks on) and release (what ships).
# fuzz.yml runs much longer randomised campaigns nightly (GitHub only).
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)

$env:CARGO_TERM_COLOR = 'always'
$env:RUSTFLAGS = '-D warnings'
$env:RUST_BACKTRACE = '1'
$toolchain = 'stable-x86_64-pc-windows-gnu'

# Runs one step in a collapsible log group; a native command's failure stops the run.
function Step([string]$name, [scriptblock]$body) {
    "::group::$name"
    $global:LASTEXITCODE = 0
    & $body
    if ($LASTEXITCODE) { "::endgroup::"; throw "$name failed (exit code $LASTEXITCODE)" }
    "::endgroup::"
}

Step 'Install Rust (GNU toolchain)' {
    rustup toolchain install $toolchain --profile minimal
    if ($LASTEXITCODE) { return }
    # For this run only: an override goes into settings all runs on the machine share.
    $env:RUSTUP_TOOLCHAIN = $toolchain
    rustc --version --verbose
}

Step 'Unit and fuzz tests (debug, overflow checks)' { cargo test --locked --bin n7e_pad }

Step 'Plugin tests and Vim fuzz (debug, overflow checks)' {
    cargo test --locked -p n7e_vim -p n7e_lines -p n7e_move_lines -p n7e_regex
}

Step 'End-to-end tests (debug build of the exe)' {
    cargo test --locked --test gui --test large --test menu --test monkey --test watch
}

# The seed is random here so every run explores new inputs; it is printed with
# any failure for replay (N7E_FUZZ_SEED=<seed>).
Step 'All tests (release build)' {
    $env:N7E_FUZZ_SEED = 'random'
    $env:N7E_FUZZ_ITERS = '50000'
    cargo test --release --locked
    Remove-Item Env:N7E_FUZZ_SEED, Env:N7E_FUZZ_ITERS
}

# Default workspace members: n7e_pad.exe, vim.dll, lines.dll, move_lines.dll,
# regex.dll and sessions.dll. The workflows upload these.
Step 'Release build' { cargo build --release --locked }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$exe = Join-Path $target 'release/n7e_pad.exe'

# CLAUDE.md 5: comdlg32 and shell32 must load lazily, so their names may appear
# only as UTF-16 strings (LoadLibraryExW), never as ASCII import-table entries.
Step 'Check startup imports' {
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
    $bad = [regex]::Matches($text, '(?i)(comdlg32|shell32)\.dll') | ForEach-Object Value
    if ($bad) { throw "Static import found: $($bad -join ', ')" }
    "{0:N0} bytes, no static comdlg32/shell32 import" -f (Get-Item $exe).Length
}

# Informational: the runners' timings are noisy, so this never fails the run.
"::group::Startup time"
try { & ./tools/bench.ps1 -Exe $exe -Runs 15 } catch { "Benchmark failed: $_" }
$global:LASTEXITCODE = 0
"::endgroup::"
