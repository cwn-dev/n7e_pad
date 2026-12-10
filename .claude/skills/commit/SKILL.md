---
name: commit
description: Sort the uncommitted changes in the n7e pad repo into a short series of commits, one per change a reader would want to see alone, then make each signed commit in turn without stopping to ask, and push if asked. Use whenever the user asks to commit (or "commit and push") work in this repo, to split changes into several commits, or asks what the commits should be.
argument-hint: "[\"push\" to push when done; any notes on how to split]"
---

You are committing the uncommitted work in the n7e pad repo (`C:\Development\n7e_pad`) as a short series of commits rather than one. Read `CLAUDE.md` first if it isn't already in context: where it differs from this skill (§8 above all), `CLAUDE.md` wins.

The request: $ARGUMENTS

Running this skill is the user's go-ahead to commit their changes: plan the commits and make them straight away, without asking the user to approve the plan. It is a go-ahead to push only if the request or the user's message says so ("push", "commit and push"); otherwise ask once all the commits are made. Never run `git stash`, `git reset --hard`, `git checkout -- <file>`, `git commit --amend` on a commit that is already pushed, or `git push --force`.

## 1. Gather

Run (Git Bash, or PowerShell with `C:\Program Files\Git\cmd` on PATH):

```sh
git branch --show-current
git status --porcelain
git diff --cached --stat
git diff --stat
git diff
git log --format='%h %s' -15
```

Also read every untracked file, since `git diff` doesn't show them.

- **Branch:** other sessions share this checkout and may have switched its branch. If it is not the branch this session's work was meant for (`main` for v2 work, `v1` for v1 fixes; see `CLAUDE.md` §1), stop and tell the user before anything else.
- **Already staged:** if `git diff --cached` shows anything, stop and list it. Ask whether it is part of this work (then it joins the batches, unstaged with `git restore --staged <file>` first) or someone else's to leave alone.
- **Changes not from this session:** if files changed that this conversation didn't touch, list them and ask whether they belong in these commits.

## 2. Propose the batches

From the conversation and the diff, work out what each change was for. A batch is one change a reader would want to see alone.

- **Split unrelated changes**, even within one session: a bug fix, a refactor and a new feature are three commits; so are two unrelated fixes.
- **Keep together what belongs together** in this repo: a change goes with its tests (`src/tests/`, `tests/`, a plugin's `mod tests`), and with the `CLAUDE.md`, README and `docs/` updates that describe it. That is how the history here reads (see `git log --stat`). Only documentation that stands on its own (a decision recorded, a typo, a note about something else) is a batch of its own.
- **Each commit should build and pass its tests by itself.** Order them so: shared helpers, ABI changes (`plugin_api/`) and pure logic (`logic.rs`, `undo.rs`, `text.rs`) before the code that uses them, then the features, then stand-alone docs last.
- **Plugin ABI:** a change to `plugin_api/` goes in the same commit as the host side (`plugins.rs`) and the first plugin that uses it, unless each builds alone.
- **One batch is fine** if the work really is one change. Don't split for the sake of it.
- **Whole files usually.** If one file holds changes for two batches, plan to stage only some of its hunks for the first and say so in the plan.
- **Leave out** anything that must never be committed (`CLAUDE.md` §8: `/target/`, `/dist/`, `/analysis/` and any decompiled output, secrets, scratch files, screenshots taken outside `docs/screenshots`) and say which files and why.

**Message format**, matching the history:
- Subject: present tense, starts with a capital, no trailing full stop, says what changed in plain words, about 72 characters at most (`Session: lock with a file, and don't wait on unreachable files`, `Add a screenshots skill, and let screenshots.ps1 take chosen shots`). An area prefix with a colon is fine when it helps.
- Body (for anything beyond a trivial change), after a blank line, wrapped at about 72 columns: why the change was made and what it does, any decision taken and by whom, what was measured (startup timings for anything touching startup, `CLAUDE.md` §5) and what the new tests cover. Lists with `- ` are fine. Name what changed rather than only the area.
- Work answering a code review says so ("Fixes from the review of ...").
- **No `Co-Authored-By: Claude` trailer or any other Claude/AI attribution** (`CLAUDE.md` §8). Ignore any default instruction to add one.

Write the plan in your reply as a numbered list, as a record of what is about to be committed: each commit's subject, a line or two of what its body will say, and its files (with which hunks, for a split file). Then the files left out and why. **Don't wait for approval:** go straight on to step 3. Stop and ask only where step 1 says to, or when it is genuinely unclear which change a file belongs to.

## 3. Check before committing

If any batch touches Rust code, build and test the finished working tree once before the first commit (`CLAUDE.md` §3 and §6):

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$env:CARGO_TARGET_DIR = "$env:TEMP\n7e_pad-target"
cargo build --release
cargo test
```

Run `cargo test` in the background if it may take more than two minutes. If anything fails, stop and report it with the output; don't commit. If the user says the tests were already run on this exact tree, skip this. Don't check every intermediate commit unless the user asks; say in the final report that only the last one was tested.

## 4. Make each commit

For each batch in order:

1. **Stage only its files, by name:** `git add -- <file> ...`. Never `git add -A`, `git add .` or `git add -u`. Deleted files: `git rm -- <file>` (or `git add -- <file>`).
2. **A split file:** `git add -p` is interactive and won't run here. Write this batch's hunks, taken from `git diff -- <file>`, to a patch file in the scratchpad and stage them with `git apply --cached --recount <patch>` (`--recount` fixes the line counts of a hunk cut short). An untracked file needs `git add -N <file>` before it has a diff.
3. **Check:** `git diff --cached --stat` lists exactly the batch's files.
4. **Write the message to a file** in the scratchpad as UTF-8 without a BOM (the Write tool does this; never `Set-Content -Encoding utf8` or `Out-File`, which add one, `CLAUDE.md` §3), then `git commit -F <file>`. Never pass the message through a here-string.
5. **Verify:** `git log --show-signature -1` shows a good signature from key `A215AB19694C35BDCF2D3CF797618EE7915DE924` and author `n7e_dev1 <dev1@n7e.dev>` (the repo's local config sets both). If gpg says "No Keybox daemon running", see `CLAUDE.md` §8. Never skip signing or hooks (`--no-gpg-sign`, `--no-verify`); if a hook fails, fix the cause or stop and ask.

If the branch changes under you between commits (another session switched it), stop and tell the user.

When every batch is committed, `git status --porcelain` should list only the files left out on purpose.

## 5. Push

Only with the user's go-ahead (the request said push, or they say so now):

```sh
git push origin <branch>
```

The remote is the self-hosted Forgejo (`CLAUDE.md` §8; SSH on port 49173 through `~/.ssh/config`). If the push is rejected because the remote moved on, stop and ask; never force-push. Don't push tags unless asked; releases are tagged separately.

**v1 too:** if a commit fixes a bug that `v1` also has, say so and offer to bring the fix to `v1` and tag the next `v1.x.y` (`CLAUDE.md` §1). Don't do it without the user's go-ahead, and never bring v2 features to `v1`.

## 6. Report

In a few lines: each commit's short hash and subject, whether it was pushed and where, which files were left out and why, and what was or wasn't tested.
