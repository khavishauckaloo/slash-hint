//! Messages between the shells and the daemon.
//!
//! One JSON object per line, at most 64 KB. Every message has a "type"; requests also
//! have "v", the protocol version, and a "request_id" that comes back with the answer.
//! docs/protocol.md lists them all.
//!
//! A shell that cannot write JSON easily may set "encoding": "percent" and send its
//! text percent-encoded, and "reply": "plain" to get "<id> TAB <text>" back.
//!
//! Outside the daemon a cursor counts characters, because that is what the shells do.

use serde_json::{Map, Value, json};

use crate::core::tokenizer::Shell;

pub const VERSION: u32 = 1;
pub const MOST: usize = 64 * 1024;

/// A line with the cursor in it, as a byte position.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub buffer: String,
    pub cursor: usize,
    pub cwd: String,
    pub path: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Hello {
        path: String,
        names: String,
    },
    /// `fixes`: this shell can replace the whole line.
    Suggest {
        ask: Ask,
        fixes: bool,
    },
    Complete {
        ask: Ask,
        limit: usize,
        native: bool,
    },
    Ran {
        command: String,
        cwd: String,
        failed: bool,
        skip: bool,
    },
    Feedback {
        text: String,
        accepted: bool,
        category: String,
    },
    Bye,
    Status,
    Reload,
    Clear,
    Import,
    Refresh,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub shell: Option<Shell>,
    /// The process number of the shell, or 0 for the command line.
    pub session: i32,
    pub plain: bool,
    pub body: Body,
}

pub fn encode(message: &Value) -> Vec<u8> {
    let mut data = message.to_string().into_bytes();
    data.push(b'\n');
    data
}

/// What is wrong with a message. A short code, never the input.
type Checked<T> = Result<T, String>;

struct Fields {
    data: Map<String, Value>,
    percent: bool,
}

impl Fields {
    fn get<T>(&self, name: &str, read: impl Fn(&Value) -> Option<T>) -> Checked<Option<T>> {
        match self.data.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => read(value).map(Some).ok_or_else(|| format!("bad-{name}")),
        }
    }

    fn text(&self, name: &str) -> Checked<Option<String>> {
        let text = self.get(name, |value| value.as_str().map(str::to_owned))?;
        Ok(if self.percent { text.map(|text| unquote(&text)) } else { text })
    }

    fn number(&self, name: &str) -> Checked<Option<i64>> {
        self.get(name, Value::as_i64)
    }

    fn flag(&self, name: &str) -> Checked<Option<bool>> {
        self.get(name, Value::as_bool)
    }

    fn cwd(&self) -> Checked<String> {
        let cwd = need(self.text("cwd")?, "cwd")?;
        if cwd.starts_with('/') { Ok(cwd) } else { Err("bad-cwd".into()) }
    }

    fn ask(&self) -> Checked<Ask> {
        let buffer = need(self.text("buffer")?, "buffer")?;
        let cursor = need(self.number("cursor")?, "cursor")?;
        let cursor = usize::try_from(cursor).ok().and_then(|cursor| to_bytes(&buffer, cursor));
        let id = need(self.text("request_id")?, "request_id")?;
        if id.len() > 64 {
            return Err("bad-request_id".into());
        }
        let path = self.text("path")?.unwrap_or_default();
        Ok(Ask { cursor: cursor.ok_or("bad-cursor")?, buffer, cwd: self.cwd()?, path, id })
    }
}

fn need<T>(value: Option<T>, name: &str) -> Checked<T> {
    value.ok_or_else(|| format!("missing-{name}"))
}

/// Decode and check one request. Unknown fields are ignored, so that a newer adapter
/// can still talk to an older daemon.
pub fn request(line: &[u8]) -> Checked<Request> {
    if line.len() > MOST {
        return Err("too-long".into());
    }
    let data: Value = serde_json::from_slice(line).map_err(|_| "not-json")?;
    let Value::Object(data) = data else { return Err("not-an-object".into()) };
    let percent = data.get("encoding").is_some_and(|encoding| encoding == "percent");
    let fields = Fields { data, percent };
    if fields.data.get("v") != Some(&VERSION.into()) {
        return Err("wrong-version".into());
    }
    let shell = match fields.text("shell")? {
        Some(name) => Some(Shell::from_name(&name).ok_or("bad-shell")?),
        None => None,
    };
    let session = fields.number("session")?.unwrap_or(0);
    let session = i32::try_from(session).map_err(|_| "bad-session")?;
    let plain = fields.text("reply")?.is_some_and(|reply| reply == "plain");
    let body = match need(fields.text("type")?, "type")?.as_str() {
        "hello" => Body::Hello {
            path: fields.text("path")?.unwrap_or_default(),
            names: fields.text("names")?.unwrap_or_default(),
        },
        "suggest" => {
            Body::Suggest { ask: fields.ask()?, fixes: fields.flag("fixes")?.unwrap_or(false) }
        }
        "complete" => Body::Complete {
            ask: fields.ask()?,
            limit: fields.number("limit")?.unwrap_or(100).clamp(1, 200) as usize,
            native: fields.flag("native")?.unwrap_or(false),
        },
        "ran" => {
            let status = need(fields.number("status")?, "status")?;
            Body::Ran {
                command: need(fields.text("command")?, "command")?,
                cwd: fields.cwd()?,
                failed: status != 0,
                // 127 is "command not found" and 130 is Ctrl+C: not worth repeating.
                skip: matches!(status, 126 | 127 | 130),
            }
        }
        "feedback" => Body::Feedback {
            text: need(fields.text("text")?, "text")?,
            accepted: need(fields.flag("accepted")?, "accepted")?,
            category: fields.text("category")?.unwrap_or_default(),
        },
        "bye" => Body::Bye,
        "status" => Body::Status,
        "reload" => Body::Reload,
        "clear" => Body::Clear,
        "import" => Body::Import,
        "refresh" => Body::Refresh,
        _ => return Err("unknown-type".into()),
    };
    Ok(Request { shell, session, plain, body })
}

pub fn error(code: &str) -> Value {
    json!({"type": "error", "code": code})
}

/// "caf%C3%A9" is "café".
fn unquote(text: &str) -> String {
    let (mut out, mut rest) = (Vec::with_capacity(text.len()), text.as_bytes());
    while let Some((&byte, after)) = rest.split_first() {
        let digit = |at: usize| char::from(*after.get(at)?).to_digit(16);
        if let (b'%', Some(high), Some(low)) = (byte, digit(0), digit(1)) {
            out.push((high * 16 + low) as u8);
            rest = &after[2..];
        } else {
            out.push(byte);
            rest = after;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Characters to bytes, or None past the end.
pub fn to_bytes(text: &str, characters: usize) -> Option<usize> {
    let ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
    ends.into_iter().nth(characters)
}

/// Bytes to characters.
pub fn to_characters(text: &str, bytes: usize) -> usize {
    text[..bytes].chars().count()
}
