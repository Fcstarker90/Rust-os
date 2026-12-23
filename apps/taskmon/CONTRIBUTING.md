# Contributing to HyperTask

Thanks for wanting to help. HyperTask is a small add-on, so a focused pull request that shows it works is usually
merged within days.

## Where to start

- **Bugs and requests:** [open an issue](https://github.com/gelenmedya/hypertask/issues/new/choose).
- **Something to work on:** any open issue. If it is big, say in the issue that you are on it, so two people don't
  build the same thing (it has happened here already).

## Building

You need [Rust](https://rustup.rs) (stable) and the Visual Studio Build Tools with the "Desktop development with C++"
workload. HyperTask is Windows only.

```
cargo run                      # a debug build, with a console for the log
cargo test                     # the tests
cargo clippy --all-targets -- -D warnings
```

Try your change with settings of its own, so it neither reads your rustyfiles look nor writes your HyperTask state:

```
$env:RUSTYFILES_CONFIG_DIR = "$env:TEMP\rf-test"; $env:HYPERTASK_CONFIG_DIR = "$env:TEMP\ht-test"
cargo run -- --lang en
```

Close your own HyperTask first: only one runs at a time, and a second start just brings the open window forward.

## Pull requests

Working with an AI coding tool? Point it at [AGENTS.md](AGENTS.md) first: the same rules, written for it.

- **One change per pull request.** No renaming or tidying beside it.
- **Say what was wrong and how you tried the fix**, with a screenshot for anything visible (blur process names you
  don't want to share). If you could not try something (no Windows 11, no ARM machine), say so.
- **CI must pass:** `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, and release builds for
  x64 and ARM64. Code that only works on x64 needs a `cfg`.
- **Nothing waits on the window's thread.** Every system call that can block runs on the collector thread or through
  `blocking::run`; the window only draws snapshots. This is the point of HyperTask, so a change that reads the
  registry or a process inside `render` won't be taken.
- **New settings are off by default**, and anything that changes the system for everyone (HKLM, services, other
  programs' files) refuses to overwrite what isn't HyperTask's and can be undone from HyperTask.
- **No new dependency** without asking in the issue first. `Cargo.lock` changes only when a dependency does.
- **Commit titles** are short, plain English sentences about what changed for the person using HyperTask, under 72
  characters, with the issue number in parentheses: `Holding Ctrl keeps the process rows in place (17)`.
- **Code comments** explain *why*, in plain English. Please don't reformat code you didn't change.
- **Tests** for logic that can break: parsing, sorting, what counts as ours.
- **Your own code, or code under a license compatible with MIT.** Don't port code from GPL or AGPL projects.

## Texts in the interface

Every text goes through `t!("...")` in `src/text.rs`, with its English in `src/i18n_en.rs` and an entry in
`locales/_source.json` (the FNV-1a id of the key, as rustyfiles computes it; a test checks the three agree). Each
language is a `locales/<code>.json` of `{"<id>": "text"}`. Add new entries at the end and keep the files' format,
`"tr"` fields included: the maintainer's translation tools read them. A text missing from a language falls back to
English, so leave other languages alone unless you speak them.

## License

HyperTask is MIT licensed. By sending a pull request you agree that your contribution is released under the same
license.
