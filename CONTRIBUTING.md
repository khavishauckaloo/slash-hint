# Working on Slash Hint

[ARCHITECTURE.md](ARCHITECTURE.md) describes the code.

Run this before every commit. If it passes, CI should pass.

```bash
cargo fmt --all --check && cargo clippy --workspace --all-targets && bash tools/test.sh --coverage
```

## Setting up

```bash
git clone https://github.com/khavishauckaloo/slash-hint.git
cd slash-hint
bash scripts/dev.sh doctor
```

It needs Rust 1.93 or newer, and for the window
`sudo apt install libgtk-4-dev libadwaita-1-dev`. [TESTING.md](TESTING.md) has what the
tests need. To use your copy in a
shell, stop the installed daemon, then:

```bash
bash scripts/dev.sh daemon --verbose     # in one terminal
bash scripts/dev.sh setup --shell fish   # in another; it points fish at this copy
```

## Before you commit

| When | Do this |
|---|---|
| Always | `bash tools/test.sh --coverage` |
| You added, removed or renamed a test | `UPDATE=1 cargo test the_list_of_tests`, then commit `TESTING.md` |
| You added a command or a setting | Add it to the README. A test compares them |
| ble.sh has a newer version you want | `bash tools/update-blesh.sh <commit>`, and change the commit in that script |
| You changed how something looks | Replace the picture in `docs/screenshots/` and `.github/app/` |

## Teaching it a command

Add a file to `data/commands/`, named after the command. No code has to change.

```toml
description = "What the command is for"
args = ["file*"]                        # each argument in turn; * means and the rest
options = [
  "-o, --output <path> | Save to this file",
  "--level <choice:low,high> | How much",
]

options_first = true                    # only if they must come before the subcommand

[sub]                                   # everyday ones first
build = "Build the project"

[in.build]                              # args, options and sub of a subcommand
options = ["--release | Without debug information"]
```

Types: `path`, `dir`, `file`, `file:py,txt`, `text`, `choice:a,b`, `branch`, `remote`,
`host`, `unit`, `package`, `installed`, `npm-script`, `make-target`, `module`, `user`,
`executable`, `none`. A new type is one function in `src/sources/contextual.rs`.

## What CI runs

On every push to `main` and every pull request, on both amd64 and arm64 (the lint only
once):

1. Every test in fish, zsh and bash on Ubuntu 26.04. Together they have to run
   every line.
2. A `.deb` is built on Ubuntu 24.04, then installed with `apt`, used, updated and
   removed again on 24.04 and 26.04.
3. An ordinary user installs from source, with the Rust that Ubuntu has, and uninstalls.
4. `cargo fmt`, `cargo clippy` and `shellcheck`.

## Versions

`MAJOR.MINOR.PATCH`:

- **PATCH**: a bug fixed, nothing new
- **MINOR**: something new that does not break what was there
- **MAJOR**: something that breaks for existing users

Changes to documentation, CI or tests do not need a new version.

## Making a release

1. Change `version` in `Cargo.toml` and run `cargo check`, which updates `Cargo.lock`.
2. Add a section at the top of `CHANGELOG.md`. It becomes the release notes, so
   write it for the people who use it.
3. Commit, then push a tag:

```bash
git tag -a v1.0.1 -m "Slash Hint 1.0.1"
git push origin v1.0.1
```

The workflow stops if the tag and the version differ, or if a test fails.
