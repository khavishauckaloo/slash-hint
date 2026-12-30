# Security and privacy

## What it never does

- **Run a command for you.** There is no code that runs what you type or what is
  suggested. Accepting puts text on the line, without a line break.
- **Use the network.** The daemon opens one Unix socket and no port. Under systemd it is
  also not allowed to open anything else (`RestrictAddressFamilies=AF_UNIX`).
- **Use more rights than you have.** It runs as you, never as root.
- **Change your shell history** or your shell files without asking.

## Programs it does start

| Program | When | Input |
|---|---|---|
| `fish` or `bash` | For completions of commands it does not know, on `Tab` | The words of the line, as arguments |
| `apt-cache pkgnames` | The first time you complete a package name | None |

The first one deserves care. The line is given to `complete -C` in fish or to
bash-completion as data, never as code. Some completion scripts pass their input to
`eval`, so a line is only handed over when every word is made of plain letters,
digits and `@%+=:,./~-`. The process gets few environment variables, no
terminal and no input, and is stopped after 600 ms. A completion script may
run helpers of its own, such as `git`, exactly as when you press Tab in that shell.
Set `native = false` under `[completion]` to turn this off.

## What is stored

In `~/.local/state/slash-hint/slash-hint.db`, readable only by you:

| | |
|---|---|
| Command line | Unless a filter below stops it. The text of a git message is cut off |
| Uses, failures, last use, shell | |
| Folders it was used in | At most 20 per command |
| Which command followed which | |
| Suggestions accepted or dismissed | The line, how often, and its kind |

Not stored: output, environment variables, and lines you typed but did not run.
Those are sent to the daemon to be completed and are not kept.

## What is not stored

A command is left out completely when it

- looks as if it holds a password, key or token: options and variables with such names,
  `user:password@` in an address, `Authorization` headers, the known formats of
  GitHub, GitLab, AWS, Google, Slack, Stripe, npm, PyPI and others, private keys, and
  long random text;
- starts with a space;
- matches a pattern in `exclude`;
- ended with "command not found", or with `Ctrl+C`;
- has several lines or control characters, or is longer than 1,000 characters;
- ran while `slash-hint privacy on` or fish's private mode was on.

The same filter is used when history is imported. It drops some harmless commands too.
**It cannot recognise every secret**: `mytool hunter2` looks like any other
command.

`slash-hint clear` deletes everything learned and overwrites it in the file. Your shell's own
history is a different file and is not touched.

## Who can talk to it

- The runtime folder is `0700` and the socket `0600`.
- The daemon asks the kernel who is connecting (`SO_PEERCRED`) and refuses other users,
  even if the permissions were changed.
- If `/tmp` has to be used and the folder there belongs to somebody else, it does not start.
- Requests are checked for type and size. A bad one gets an error code.

Programs that run as you can talk to it and read its database, as they can read
your shell history.

## Text on the screen

A file name or an old command can contain characters that move the cursor or hide
text. Anything with control characters or characters that reverse the reading
direction is never suggested or shown.

## SSH

From `~/.ssh/config` only `Host` and `Include` lines are used, from `known_hosts` only
names that are not hashed. Key files are not opened.

## Logs

Logs go to the journal: `journalctl --user -u slash-hint`. They have counts and
error types, never what you type, also with `--verbose`.

## Reporting a problem

Please write to a.khavish.personal@gmail.com instead of opening an issue.
