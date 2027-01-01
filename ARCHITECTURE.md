# Architecture

One daemon per user does the thinking. Each shell has a small script that sends
the line and shows the answer. The list is a separate short program, the same one
for every shell.

```mermaid
flowchart TD
    F[fish] -- file in memory --> D
    D -- file, then a signal --> F
    Z[zsh] <-- Unix socket --> D
    B[bash] -- file in memory --> D
    T[Tab: the list] <-- Unix socket --> D
    T --> W[GTK window, optional]
    D[daemon] --> E[engine]
    E --> S[history, files, programs, command files, git, ssh, ...]
    D --> Q[(xorez-hint.db)]
```

## A key press

1. The adapter sees that the line changed and sends the text, the cursor and the
   folder. It does not wait.
2. `core/context.rs` splits the line as that shell would and finds the word under
   the cursor, the command it belongs to and what is around it. `sudo`, `env`,
   assignments and earlier commands on the line are looked through.
3. `sources/commands.rs` says what belongs at that place: a subcommand, an
   option, a branch, a Python file.
4. The sources offer candidates.
5. `core/ranking.rs` scores and merges them. `core/confidence.rs` decides whether
   the best one is good enough to show without being asked.
6. The answer goes back with the number of the request. If the line has changed
   since, the adapter ignores it.

A newer request from the same shell cancels an older one.

## The folders

| Folder | What is in it |
|---|---|
| `src/core/` | Splitting the line, context, ranking, confidence, filtering secrets. Talks to nothing outside |
| `src/sources/` | Where suggestions come from: history, files, programs, command files, hosts and branches, the shells' own completions |
| `data/commands/` | What is known about each command, as TOML. Built into the program |
| `src/communication/` | The daemon, the socket, the file mailbox and the protocol |
| `src/storage/` | SQLite and its migrations |
| `src/integrations/` | Adding the lines to a shell and removing them |
| `shell/` | The adapter of each shell, in its own language |
| `vendor/` | ble.sh, which bash needs for grey text |
| `src/ui/` | The popup: `controller.rs` runs it, `terminal.rs` and `window.rs` show it |
| `src/migrate.rs` | Carries settings and shell lines over from the old name |
| `window/` | The GTK window, a program of its own |
| `tests/` | See [TESTING.md](TESTING.md) |

## Ranking

Each candidate gets a value from 0 to 1 for seven things. The score is their
weighted average, so weights can be changed one at a time without breaking the
scale.

| | What it means |
|---|---|
| prefix | How well it fits the typed letters. A match inside a word needs three |
| context | How well it fits this place. History gets more after the command that usually comes before it |
| frequency | `1 - e^(-uses/4)` |
| recency | `e^(-days/14)` |
| directory | Share of its uses that were in this folder |
| completion | How much its source trusts it. Common subcommands are listed first |
| acceptance | How often it was accepted |

After that, a command that cannot work (the program is gone, `cd` to a missing
folder, no permission) keeps 30% of its score. Each dismissal takes away a
quarter, until it is accepted again.

Confidence is separate. A lone match for four letters is a good guess. One of
forty matches for one letter is not, even if it is the best of them. Below
`min_confidence` nothing is shown.

## Typos

`core/corrections.rs` looks only at words that cannot be right: a command the shell
would not find, a subcommand that the command does not have, a folder after `cd` that is
not there. One letter may be missing, extra, wrong or swapped, two in words of eight
letters or more. Commands are compared only with names that are known, built in or used
before. If two names are equally close, nothing is offered. Aliases, functions,
`git-something` programs and git aliases are not typos, and neither is a word you have
used three times. It never offers `rm`, `dd` and similar as a correction.

## Staying out of the way

- Adapters never wait for the daemon while you type.
- One loop waits for shells, files and signals. It sleeps when nothing happens.
- The searching happens in threads with a limit of 250 ms, because a network folder can hang.
- The shells' own completions run in a separate process and are stopped after
  600 ms. The popup opens without them, and they are added below when they arrive.
- Folder listings and programs are cached and checked by modification time.
- Database writes are collected and saved five seconds later.

Typical times on a small two-core machine:

| | Target | Measured |
|---|---:|---:|
| Known command | 5 ms | under 0.01 ms |
| Inline, 20,000 commands in history | 5 ms | 0.1 ms |
| Folder with 5,000 files | 10 ms | 1.2 ms |
| 3,000 programs in `PATH` | 10 ms | 0.8 ms |
| `Tab`, from starting the program to its answer | 15 ms | 1.5 ms |

`bash tools/test.sh --speed` prints them for yours.

## Decisions

| Problem | Choice | Why |
|---|---|---|
| fish cannot open a socket | Files in memory, watched with inotify | Writing a file never blocks, so a dead daemon cannot freeze the shell. A named pipe would |
| Telling fish that an answer is there | `SIGURG` | A program that does not expect it ignores it |
| Waking fish | Only while it waits for a key | A signal in the middle of drawing makes fish complain on the screen |
| Drawing the list | In the terminal | It works over SSH, in tmux, on X11 and on Wayland |
| A window for the list | Optional, X11 only | Wayland does not tell a program where other windows are |
| The window | Its own program | GTK takes long to load, and `Tab` in the terminal should not wait for it |
| SQLite | Built into the program | One file to install, and the same version everywhere |
| Knowledge about commands | TOML files | A new command needs no code |
| A command that may hold a secret | Dropped whole | Cutting out the right part is easy to get wrong |
| Colours | Fixed | One look, the same as the website and Xorez Terminal |

## Known limits

- It does not know what a command means. "find big files" gives nothing.
- Only one line at a time gets grey text.
- After a pipe or `&&`, history is matched from the last command on.

## Release

Change `version` in `Cargo.toml`, add a section to
[CHANGELOG.md](CHANGELOG.md) and push a `v*` tag. The release workflow runs the
tests, builds the `.deb` for amd64 and arm64 and publishes both. See [CONTRIBUTING.md](CONTRIBUTING.md).
