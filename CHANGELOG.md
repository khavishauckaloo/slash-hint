# Changelog

## 1.0.0

Initial release, renamed from Slash Hint, with amethyst colours. Installing it
replaces Slash Hint and keeps your settings and what it learned. Run
`xorez-hint setup` once afterwards.

### Features

- The rest of a command in grey while you type, in fish 4, zsh and bash. Bash
  needs ble.sh for it, which is included and turned on only if you say yes.
- A list on `Tab` in fish, zsh and bash, with descriptions and mouse support. It
  follows your typing, and can be a GTK window on X11.
- Typos put right: `gti stauts` becomes `git status`, if you take it.
- 39 commands described, and the completions of fish and bash for the others.
- Files, branches, hosts, services, packages, npm scripts and make targets.
- Learns from what you run, on your computer only. Commands that look as if they
  hold a secret are not stored.
- `xorez-hint doctor` finds problems and says how to fix them.
- If the daemon stops, the shell goes on without it.
- Written in Rust. The list opens about 2 ms after `Tab`, and the daemon takes about
  12 MB of memory.

### Installing and removing

- A `.deb` for Ubuntu that needs nothing else, and an installer from source that needs no password.
- `xorez-hint uninstall` gives your shell files back as they were.

### Requirements

- Linux. The packages are for 64-bit PCs (amd64) and 64-bit ARM (arm64). Tested on Ubuntu 24.04 and 26.04.
