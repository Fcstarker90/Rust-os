# Contributing — working together on this repo

This repository has two maintainers with push access (`Fcstarker90` and
`iiSFAH`). Both work **directly on GitHub**: clone once, commit often, push
often — the other person sees your progress as soon as you push. This file
is the shared workflow that keeps that from turning into collisions.

## Setup (once per machine)

```powershell
git clone https://github.com/Fcstarker90/Rust-os.git
cd Rust-os

# Attribute commits to YOUR GitHub account (use the private no-reply
# address shown at https://github.com/settings/emails):
git config user.name "<your GitHub display name>"
git config user.email "<your-id>+<your-username>@users.noreply.github.com"
```

Build artifacts (`target/`, disk images, the staged game folder) are
gitignored and rebuilt locally — see `AGENTS.md` for the exact commands,
and `README.md` for staging your own GTA III copy (game files are
copyrighted and intentionally **not** in this repo).

## Day-to-day loop

```powershell
git pull --rebase        # start from the latest main — every session
# ... work ...
cargo +nightly-x86_64-pc-windows-gnu test
git add -A
git commit -m "Short imperative summary"
git push origin main
```

Rules that prevent conflicts:

1. **Pull before you start, push when you finish a chunk.** Small, frequent
   commits beat one giant end-of-day commit. If your push is rejected
   ("non-fast-forward"), someone pushed first — run `git pull --rebase`,
   resolve if needed, push again. Never force-push `main`.
2. **Claim work before starting it** — open an issue (or comment on one)
   saying you're taking it, so you don't both build the same thing.
   Watch the repo to get notified of new commits/issues.
3. **Coordinate file ownership.** This codebase is split by crate
   (`kernel/`, `win32k/`, `ldr/`, …) — if you're editing a file the other
   person touched in the last day or two, ping them first (issue comment
   is enough). Different crates = zero conflict risk.
4. **Keep `main` green.** CI (host tests + kernel/bootloader builds) runs
   on every push — if you break it, fix it before starting new work.
   Track end-of-module state in `STATE.md` / `ABI_MAP.md` as usual.

## Bigger changes: branches + pull requests

For large or risky work, use a branch instead of committing straight to
`main`:

```powershell
git checkout -b ahmed/<short-topic>   # or fcstarker90/<short-topic>
# ... work, commit, push the branch ...
git push -u origin ahmed/<short-topic>
```

Then open a Pull Request on GitHub. `CODEOWNERS` automatically requests
review from both maintainers, and CI checks run on the PR. The other
maintainer reviews and merges — `main` stays clean and both of you see
exact progress (diffs, CI status, review comments) live on the PR page.

## Live progress dashboard

- **Commits:** the repo's commit list updates on every push.
- **CI:** the Actions tab shows test/build status per push and PR.
- **Tasks:** GitHub Issues — claim, comment progress, close on merge.
- **Local mirror:** `git fetch` + `git status` shows how far behind/ahead
  you are (`main...origin/main [ahead N]` / `[behind N]`).
