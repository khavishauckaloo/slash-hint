# Protocol, version 1

One JSON object per line, in UTF-8, over the Unix socket
`$XDG_RUNTIME_DIR/slash-hint/daemon.sock`. A request is at most 64 KB.

fish and bash write the same requests to files instead. See
[shell-integration.md](shell-integration.md).

## Every request

| Field | | |
|---|---|---|
| `v` | required | `1` |
| `type` | required | See below |
| `shell` | | `fish`, `zsh` or `bash` |
| `session` | | Process id of the shell |
| `encoding` | | `percent`: text fields are percent-encoded |
| `reply` | | `plain`: answer with `<request_id>` TAB `<text>` instead of JSON |

Fields the daemon does not know are ignored.

## Suggestions

```json
{"v":1,"type":"suggest","shell":"zsh","session":4242,"request_id":"17",
 "buffer":"sudo apt ins","cursor":12,"cwd":"/home/user"}
```
```json
{"type":"suggestion","request_id":"17","suffix":"tall firefox",
 "kind":"HISTORY","confidence":0.83,"description":"Used 2 times"}
```

A shell that can replace the line sends `"fixes": true`. For a typo it then gets
the whole line put right in `fix`, and an empty `suffix`. In a plain answer `fix`
is a third field after another TAB.

`suffix` is empty when nothing is good enough. `cursor` counts characters.

`complete` takes the same fields, plus `limit` and `native` (ask the shells'
completions too). Each suggestion has the whole line as it would become:

```json
{"type":"suggestions","request_id":"18","suggestions":[
 {"text":"install","buffer":"sudo apt install ","cursor":17,"kind":"SUBCOMMAND",
  "description":"Install software packages","score":0.61,"confidence":0.61}]}
```

Kinds: `COMMAND`, `SUBCOMMAND`, `OPTION`, `FILE`, `DIRECTORY`, `HISTORY`,
`EXECUTABLE`, `HOST`, `ARGUMENT`.

A new `suggest` or `complete` on the same connection cancels the one before it,
which then gets no answer.

## The rest

| `type` | Fields | |
|---|---|---|
| `hello` | `path`, `names` | A shell opened. `names`: its aliases and functions |
| `ran` | `command`, `cwd`, `status` | A command finished |
| `feedback` | `text`, `accepted`, `category` | A suggestion was accepted or dismissed |
| `bye` | | The shell closed |
| `status` | | What the daemon is doing |
| `reload`, `refresh`, `import`, `clear` | | As the commands of the same name |

These answer `{"type":"ok"}`, except `status`.

## Errors

```json
{"type":"error","code":"bad-cursor"}
```

Codes: `too-long`, `not-json`, `not-an-object`, `wrong-version`, `unknown-type`,
`missing-<field>`, `bad-<field>`. The text you sent is never repeated in an error.
After `too-long` the connection is closed.
