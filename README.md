<p align="center">
  <img src=".github/icon.png" width="128" alt="Xorez Hint icon">
</p>

<h1 align="center">Xorez Hint</h1>

<p align="center"><i>Your shell, a few keys ahead.</i></p>

<p align="center">
  <a href="https://github.com/khavishauckaloo/xorez-hint/actions/workflows/tests.yml"><img src="https://github.com/khavishauckaloo/xorez-hint/actions/workflows/tests.yml/badge.svg" alt="Tests"></a>
  <a href="https://github.com/khavishauckaloo/xorez-hint/releases/latest"><img src="https://img.shields.io/github/v/release/khavishauckaloo/xorez-hint?color=4682b4" alt="Latest release"></a>
  <a href="https://github.com/khavishauckaloo/xorez-hint/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-Apache%202.0-blue" alt="Apache License 2.0"></a>
  <img src="https://img.shields.io/badge/platform-Linux-lightgrey" alt="Linux">
</p>

<p align="center">
  <a href="#installing"><b>Install</b></a>
  &nbsp;&middot;&nbsp;
  <a href="#getting-started"><b>Walk through it</b></a>
  &nbsp;&middot;&nbsp;
  <a href="#features"><b>Features</b></a>
  &nbsp;&middot;&nbsp;
  <a href="https://github.com/khavishauckaloo/xorez-hint/releases"><b>Releases</b></a>
  &nbsp;&middot;&nbsp;
  <a href="TESTING.md"><b>Testing</b></a>
  &nbsp;&middot;&nbsp;
  <a href="ARCHITECTURE.md"><b>Architecture</b></a>
</p>

<p align="center">
  <img src="docs/screenshots/popup.png" width="720" alt="Subcommands of git listed under the prompt">
</p>

## Contents

- [What it does](#what-it-does)
- [Systems tested](#systems-tested)
- [Installing](#installing)
- [Getting started](#getting-started)
- [Features](#features)
- [Keys](#keys)
- [Command line](#command-line)
- [Settings](#settings)
- [Updating](#updating)
- [Troubleshooting](#troubleshooting)
- [Your data](#your-data)
- [Uninstalling](#uninstalling)
- [For developers](#for-developers)

## What it does

Xorez Hint finishes your commands. It shows the rest of the line in grey while
you type, and lists what can come next when you press `Tab`. It works in fish,
zsh and bash, inside the terminal you already use.

It learns from what you run, on your computer only. It never runs anything for
you, and if it stops, your shell carries on without it.

It has the same dark look as [my website](https://khavishauckaloo.github.io) and
[Xorez Terminal](https://github.com/khavishauckaloo/xorez-terminal), which is
the terminal in the pictures. You do not need that one to use it.

[Watch a short demo](docs/demo.mp4) (31 seconds, no sound).

## Systems tested

| System | Status |
|---|:---:|
| Ubuntu 26.04 | ✅ Tested |
| Ubuntu 24.04 | ✅ Tested |
| Other distributions | ⚠️ Not tried |

| Shell | List on `Tab` | Grey text | Learning |
|---|:---:|:---:|:---:|
| fish 4 | ✅ | ✅ | ✅ |
| fish 3 | ✅ | fish keeps its own | ✅ |
| zsh 5.3 or newer | ✅ | ✅ | ✅ |
| bash 4.4 or newer | ✅ | ✅ with ble.sh, included | ✅ |

There are packages for 64-bit PCs (amd64) and 64-bit ARM (arm64), and they need nothing
else installed. There is no 32-bit package, and no Windows or macOS version.

## Installing

### Package (Ubuntu)

Download the one for your computer. `dpkg --print-architecture` says which it is.

| Computer | Package |
|---|---|
| Intel or AMD, 64-bit | [xorez-hint_amd64.deb](https://github.com/khavishauckaloo/xorez-hint/releases/latest/download/xorez-hint_amd64.deb) |
| ARM, 64-bit | [xorez-hint_arm64.deb](https://github.com/khavishauckaloo/xorez-hint/releases/latest/download/xorez-hint_arm64.deb) |

Then, in the folder it is in:

```bash
sudo apt install ./xorez-hint_$(dpkg --print-architecture).deb
xorez-hint setup
```

### From source

```bash
git clone https://github.com/khavishauckaloo/xorez-hint.git
cd xorez-hint
bash scripts/install.sh
```

This builds it and installs it for your user only, without a password. It needs a C
compiler and Rust 1.93 or newer. Ubuntu 26.04 has both:
`sudo apt install build-essential cargo`. Use one method or the other, not both.

`xorez-hint setup` shows the lines it would add to each shell and asks before
adding them. Then open a new terminal.

### Grey text in bash

Bash cannot show grey text by itself. [ble.sh](https://github.com/akinomyoga/ble.sh)
can, so a copy of it comes with Xorez Hint, and `setup` asks if you want it. If you
said no and changed your mind:

```bash
xorez-hint setup --blesh
```

ble.sh takes over the line you type on, and new terminals take about half a second longer
to open. Its other features, such as colours while you type, are off unless you turn them on
in `~/.blerc`. If you already use your own ble.sh, that one is kept.

To go back to plain bash, run `xorez-hint setup --remove --shell bash`, then
`xorez-hint setup --shell bash`.

## Getting started

### 1. Take a suggestion

Type the start of something you run often, such as `git st`. Press `Right` to
take the grey text, or `Ctrl+Right` for one word of it. `Escape` hides it.

<p align="center">
  <img src="docs/screenshots/inline.png" alt="sudo apt ins, with the rest of the command in grey">
</p>

### 2. Open the list

Press `Tab`. Move with the arrow keys and press `Enter` to choose. Keep typing
and the list follows. Choosing fills in the line. Press `Enter` again to run it.

<p align="center">
  <img src="docs/screenshots/branches.png" alt="The branches of a repository after git switch">
</p>

### 3. Mistype something

`gti stauts` shows `→ git status`. Press `Right` or `Tab` to take it.

<p align="center">
  <img src="docs/screenshots/typo.png" alt="gti stauts, with git status in grey behind an arrow">
</p>

### 4. Keep working

A command you run once can be suggested the next time. What you use often, used
lately or used in the same folder comes first.

## Features

### Knows what belongs where

- After `git switch` it lists branches, after `ssh` your hosts, after
  `systemctl restart` services, after `cd` only folders.
- It sees through `sudo`, pipes, `&&` and quotes.
- File names with spaces are filled in the way your shell needs them.
- 39 commands are described, among them git, apt, docker, systemctl, ssh, npm
  and python. For others it asks the completions of fish and bash.

<p align="center">
  <img src="docs/screenshots/files.png" alt="Python files listed after python3">
</p>

### Typos

- A command that does not exist, a wrong subcommand, or a folder after `cd` that
  is not there.
- Your aliases, functions and git aliases are never taken for typos.
- It never suggests `rm`, `dd` and similar as a correction.

### Quick

- Written in Rust. `Tab` has its answer about 2 ms after you press it.
- The daemon takes about 12 MB of memory and does nothing while you do nothing.

### Stays quiet

- When nothing fits well enough, it shows nothing.
- What you hide with `Escape` is not shown again in that shell, and ranks lower
  after that.
- It does not suggest a program that is not installed.

### Shows its reasons

`xorez-hint explain` prints what a line would get, with the score of each.

<p align="center">
  <img src="docs/screenshots/explain.png" alt="Suggestions for git p with their scores">
</p>

## Keys

**While typing**

| Keys | What it does |
|---|---|
| `Right`, `End`, `Ctrl+F` or `Ctrl+E` | Take the whole suggestion |
| `Ctrl+Right` or `Alt+F` | Take one word |
| `Escape` | Hide it |
| `Tab` | Open the list |

**In the list**

| Keys | What it does |
|---|---|
| `Up`, `Down`, `Tab`, `Shift+Tab` | Move |
| `Page Up`, `Page Down` | Move faster |
| `Enter` or `Right` | Fill in the selected one |
| `Escape` | Close |
| Mouse | Point to select, click to fill in |

When only one thing fits, `Tab` fills it in at once.

In fish, a key you set yourself is never replaced, not even `Tab`. In zsh the
keys above are, and do what they did before when there is nothing to take.

## Command line

```
xorez-hint <command>
```

| Command | What it does |
|---|---|
| `setup` | Choose shells. `--blesh` adds grey text to bash, `--remove` turns it off again |
| `doctor` | Check everything and say how to fix what is wrong |
| `status` | What the daemon is doing |
| `start`, `stop`, `restart` | Control the daemon |
| `reload` | Read the settings file again |
| `refresh` | Look for new programs and files now |
| `privacy on\|off` | Stop learning, or start again |
| `import` | Add newer commands from the shells' history files |
| `clear` | Forget everything learned |
| `explain "git ch"` | Show the suggestions for a line, with scores |
| `daemon` | Run the daemon in this terminal |
| `uninstall` | Remove it |
| `--version`, `--help` | Print and exit |

`xorez_hint_off` turns it off in the shell you are in, until you open a new one.

## Settings

There is no need for a settings file. To change something, create
`~/.config/xorez-hint/config.toml` with only the lines you want, then run
`xorez-hint reload`.

```toml
[suggestions]
ghost = true            # the grey text
min_chars = 2           # letters before the first suggestion
min_confidence = 0.5    # 0 to 1; higher shows fewer, surer ones
corrections = true      # put typos right

[popup]
rows = 8
renderer = "terminal"   # or "gtk", see below

[completion]
native = true           # also ask the completions of fish and bash
timeout_ms = 600        # and give up on them after this long

[history]
max_entries = 20000
import = true           # read the shells' history once, at the first start

[privacy]
learn = true
exclude = ["^gpg ", "internal\\.example\\.com"]     # regular expressions

[ranking]               # how much each thing counts
prefix = 0.25
context = 0.25
frequency = 0.15
completion = 0.15
recency = 0.10
directory = 0.10
acceptance = 0.10
```

**The popup as a window.** With `renderer = "gtk"` the list is a small GTK window
next to the cursor. This works on X11, in terminals that set `WINDOWID`. Wayland
does not tell a program where other windows are, so there the list is drawn in
the terminal, and `xorez-hint doctor` says so. It needs:

```bash
sudo apt install libgtk-4-1 libadwaita-1-0 librsvg2-common
```

If you build it yourself, install `libgtk-4-dev` and `libadwaita-1-dev` first.

## Updating

**Coming from Slash Hint?** Install the Xorez Hint package, run `xorez-hint setup`
once and open a new terminal. Your settings and what it learned are kept.

Install the newer `.deb` the same way. The daemon restarts by itself. Open a new
terminal to get the new keys as well.

From source, run `git pull`, then `bash scripts/install.sh` again.

## Troubleshooting

Start with `xorez-hint doctor`.

| Problem | Fix |
|---|---|
| Nothing happens in a terminal that was already open | Open a new one |
| No grey text in bash | Run `xorez-hint setup --blesh`, then open a new terminal |
| `Tab` in bash does the old thing | Something later in `~/.bashrc` sets `Tab`. Move the Xorez Hint lines to the end |
| Two grey texts in zsh | A plugin other than zsh-autosuggestions draws there too. Turn one of them off. zsh-autosuggestions is paused by itself |
| Grey text stays on the old line after `Ctrl+C` in zsh | It was never part of the command. zsh does not say when a line is dropped |
| Grey text stops at the edge in fish | Press `Right` to see all of it |
| No grey text in a command over several lines | Use `Tab` there |

## Your data

| What | Where |
|---|---|
| Commands you ran, how often, when and in which folder | `~/.local/state/xorez-hint/xorez-hint.db` |
| Copies of shell files made by `xorez-hint setup` | `~/.local/state/xorez-hint/backups/` |
| Requests between shell and daemon, in memory only | `$XDG_RUNTIME_DIR/xorez-hint/` |

Only you can read these files. A command that looks as if it holds a password,
key or token is not stored at all, and neither is one that starts with a space.
The text of git commit messages is cut off before storing.

No filter recognises every secret. If you type them on the command line, use
`xorez-hint privacy on` first, or add a pattern to `exclude`.
[docs/security.md](docs/security.md) has the details.

## Uninstalling

```bash
xorez-hint uninstall             # gives your shell files back as they were
sudo apt remove xorez-hint       # if you installed the package
```

What it learned is kept. Add `--purge` to the first command to delete that too.
ble.sh keeps its own files in `~/.cache/blesh` and `~/.local/state/blesh`, which you can
delete if you used it only through Xorez Hint.

## For developers

Rust, and one small script per shell in the language of that shell, because a shell
cannot load anything else. The optional window uses GTK 4 and libadwaita.

- [ARCHITECTURE.md](ARCHITECTURE.md): how the code fits together
- [TESTING.md](TESTING.md): what is tested and how to run it
- [CONTRIBUTING.md](CONTRIBUTING.md): what to run before committing, and how to add a command
- [CHANGELOG.md](CHANGELOG.md): what changed in each version
- [docs/shell-integration.md](docs/shell-integration.md): how each shell is reached
- [docs/protocol.md](docs/protocol.md): the messages between shell and daemon
- [docs/security.md](docs/security.md): what is stored, and what is refused

```bash
bash scripts/dev.sh doctor       # run without installing
bash tools/test.sh --quick       # the tests that need no shell
bash tools/test.sh fish          # those with "fish" in the name
bash scripts/build-deb.sh        # build dist/*.deb
```

Part of Xorez. Built by [Khavish Auckaloo](https://khavishauckaloo.github.io).

## License

[Apache License 2.0](LICENSE) © 2026 Khavish Auckaloo.

The included ble.sh is by Koichi Murase and has the
[BSD 3-Clause License](vendor/blesh-LICENSE.md).
