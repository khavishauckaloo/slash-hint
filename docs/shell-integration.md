# Shell integration

Each shell allows different things, so there is no common adapter. This page says
what each one does and why.

## fish

`shell/adapter.fish`, loaded from `~/.config/fish/conf.d/slash-hint.fish`.
`config.fish` is not changed.

**Seeing the line.** fish has no event for "the line changed". Since version 4.0 a
key can run an editing function and a command one after the other, so every key of
fish that edits the line also runs `__slash_hint_changed`. The list comes from
`bind --preset`, so it fits your fish version and vi mode. Keys you set yourself
are left alone.

**Reaching the daemon.** fish cannot open a socket, and starting a program on every
key would be slow. It can write a file. Requests go to a private folder in memory
(`$XDG_RUNTIME_DIR/slash-hint/sessions`), which the daemon watches with inotify.
A named pipe would be more usual, but opening one blocks when nobody reads it, so
a dead daemon would freeze the shell. Writing a file never blocks.

**Getting the answer.** The daemon writes a reply and sends `SIGURG`. A program that
does not expect that signal ignores it, so it can do no harm even if the process
number was reused. It is sent while fish waits for a key. fish can still handle it in
the middle of one of our functions, so those first raise the number of the request: an
answer to the line as it was is then never taken for one to the line as it is.

**Showing it.** fish has no way to set its own suggestion, so the adapter draws the
text after the cursor and puts the cursor back, with line wrapping off for that
moment. fish does it itself, between keys, so nothing else can draw at the same
time. fish's own suggestions are off while the daemon runs and come back
at the next prompt when it does not.

fish 3 cannot combine an editing function with a command in one key, so there it has
only the popup and learning.

## zsh

`shell/adapter.zsh`, loaded from `.zshrc`.

- `zsh/net/socket` connects to the daemon, and `zle -F` calls back when an answer
  arrives. No program is started.
- The hook `line-pre-redraw` sees every change, whatever key or plugin made it.
- The suggestion goes in `POSTDISPLAY`, which zsh shows after the line and never runs.
- Keys are set at the first prompt, after your plugins. Each one remembers what it did
  before and does that when there is nothing to accept.
- `zsh-autosuggestions` draws in the same place. It is paused while the daemon
  is connected and comes back when it is not.
- If the daemon stops answering, the adapter disconnects after 40 requests, before
  the socket is full and could block. It tries again at the next prompt.

## bash

`shell/adapter.bash`, loaded from `.bashrc`.

Readline has no way to show text after the cursor and no hook for changes. So plain
bash has the popup and learning.

- `Tab` is two keys in one: the first opens the popup, the second is Readline's own
  completion, switched on only when the popup had nothing.
- Commands are read from `history 1` before each prompt and written to the same folder
  fish uses.

With ble.sh, Slash Hint is the first of its suggestion sources. ble.sh asks for a
suggestion and waits, so it is given 60 ms. There are two ways to have it:

- **The included one.** `slash-hint setup` asks, and then `.bashrc` says
  `source adapter.bash blesh`. The adapter loads ble.sh itself, and turns off the colours
  and marks it would add, unless you have a `~/.blerc`. `Enter` runs several pasted
  lines at once, as in plain bash, where ble.sh would want `Ctrl+J`.
- **Your own**, loaded before the Slash Hint lines. The included one is then not
  used, whatever `.bashrc` says.

The included one is in `vendor/blesh.tar.gz`. `tools/update-blesh.sh` builds it from a
fixed commit of its source.

## When the daemon is not there

| | What happens |
|---|---|
| Stopped or crashed | No suggestions. `Tab` is the shell's own again. systemd starts it again after a crash |
| Running but stuck | Typing is not affected. `Tab` waits half a second, then does the shell's own completion |
| Started again | Shells that are open pick it up at the next prompt |
| Slash Hint deleted | The lines in your shell file do nothing |

## Adding a shell

Add an adapter to `shell/` and the shell to `Shell` in `src/core/tokenizer.rs`. The
compiler then shows every place that has to know about it.
An adapter has to do five things: send the line, show the answer, accept it, run
`slash-hint popup` on Tab, and report commands that ran.
