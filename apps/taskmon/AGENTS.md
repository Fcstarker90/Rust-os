# For AI coding agents working on HyperTask

Short rules for a tool that writes code here (and for the person driving it). The human version is
[CONTRIBUTING.md](CONTRIBUTING.md); where the two differ, this file is the stricter one.

## Before you write anything

1. **Work from today's `main` of `gelenmedya/hypertask`.** In a fork, `origin` is usually behind:
   `git fetch https://github.com/gelenmedya/hypertask main && git merge FETCH_HEAD`.
2. **Check that the work is still open.** Read the whole issue, its last comments included, and the open and merged
   pull requests (`gh pr list -R gelenmedya/hypertask --state all --search "<words>"`). Two pull requests here have
   already built the same feature side by side.
3. **Find the cause before the fix**, and name it in the pull request.

## What goes into a pull request

- **One change.** No refactoring, renaming or tidying beside it.
- **Don't run `cargo fmt`** and don't reformat lines you did not change.
- **Only the files of the change.** Keep plans, notes, screenshots folders and tool settings out. No version bumps,
  no edits to `.github/workflows/`, no `Cargo.lock` churn unless a dependency changed.
- **No new dependency** without asking in the issue first.
- **No code ported from GPL or AGPL projects.** HyperTask is MIT. Write it yourself from the Windows documentation.
- **No AI attribution** in commits or the pull request (`Co-Authored-By` an AI, "Generated with ..."). The person who
  sends the change is its author and answers for it.

## The code

- **Layout.** `src/collector.rs` reads the system once a second on its own thread and publishes a `Snapshot`;
  `src/win/` is everything that calls Windows; `src/app.rs` is the window; `src/procs/`, `src/perf.rs`,
  `src/services.rs` are the pages; `src/look/` follows rustyfiles' theme from its `settings.toml`; `src/state.rs` keeps
  what HyperTask remembers (`%APPDATA%\hypertask\state.toml`).
- **Nothing waits on the window's thread.** No registry, process, file or COM call in `render` or in an event handler:
  run it with `crate::blocking::run` and await the result with `cx.spawn`. Keep what `render` needs in a field.
- **System-wide changes are guarded.** Anything written outside HyperTask's own files (HKLM, IFEO, the Start menu)
  must refuse to overwrite a value that isn't HyperTask's, survive the add-on moving to a new versioned folder, and be
  undoable from HyperTask.
- **Comments say why**, in plain English, with the issue number, the way the code around them does.
- **Interface texts** go through `t!("...")` in `src/text.rs`, English in `src/i18n_en.rs`, the key with its FNV-1a id
  appended to `locales/_source.json`. Never re-serialize the locale files (keep the indent and the `"tr"` fields);
  only append. Don't put English into another language's file: a missing text falls back to English.

## Building and trying

```
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo run -- --lang en
```

- **Try it with its own settings**, never the user's: `RUSTYFILES_CONFIG_DIR=<empty folder>` and
  `HYPERTASK_CONFIG_DIR=<empty folder>`. Only one HyperTask runs at a time; close the user's before starting yours.
- Don't end system processes, change the registry outside a guarded feature, or ask for administrator rights as part
  of a test.
- A test fails? Run it on a clean `main` first. If it fails there too, say so in the pull request and leave it alone.
- **What CI runs:** clippy with `-D warnings`, the tests, and release builds for `x86_64-pc-windows-msvc` and
  `aarch64-pc-windows-msvc`. The code has to compile for ARM64 too.

## Commits and the pull request's text

- **Commit titles** are short, plain English, under 72 characters, and say what changed for the person using
  HyperTask, with the issue number: `Holding Ctrl keeps the process rows in place, as in Task Manager (17)`, not
  `feat: add hold`. Branches are merged as they are, so squash work-in-progress commits before review.
- **Body:** what was wrong and why, what you changed, how you tried it (Windows version, the steps, a picture for
  anything visible). Link the issue.
- **Say what you did not try.** "Compiles and the tests pass" is not "works": if it never ran in a real window, write
  that.
