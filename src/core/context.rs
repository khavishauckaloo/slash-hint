//! Work out what is being typed: which command, which word, and where in it.

use std::collections::HashSet;
use std::sync::Arc;

use super::tokenizer::{Kind as Token, Shell, Token as Piece, tokenize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    Command,
    Option,
    Argument,
    Redirection,
    #[default]
    Nothing,
}

/// Commands that run the command after them, with their options that take a value.
const WRAPPERS: [(&str, &str); 16] = [
    ("sudo", "-u -g -h -p -C -r -t -T -U -D -R --user --group --host --prompt --chdir"),
    ("doas", "-u -C"),
    ("env", "-u -C -S --unset --chdir"),
    ("nice", "-n"),
    ("ionice", "-c -n -p"),
    ("time", ""),
    ("nohup", ""),
    ("command", ""),
    ("builtin", ""),
    ("exec", "-a"),
    ("setsid", ""),
    ("stdbuf", "-i -o -e"),
    ("watch", "-n --interval"),
    ("xargs", "-I -n -P -L -d -a -s"),
    ("strace", "-e -o -p"),
    ("systemd-run", "-p -u --unit"),
];
const KEYWORDS: [&str; 13] =
    ["if", "then", "else", "elif", "while", "until", "do", "not", "and", "or", "!", "begin", "{"];

/// Where the line is typed.
#[derive(Clone, Debug, Default)]
pub struct Place {
    pub shell: Shell,
    pub cwd: String,
    pub path: String,
    /// Aliases and functions of this shell.
    pub names: Arc<HashSet<String>>,
    /// The command that ran before this one.
    pub previous: String,
}

#[derive(Clone, Debug, Default)]
pub struct Context {
    pub buffer: String,
    pub cursor: usize,
    pub place: Place,
    pub kind: Kind,
    /// The command and its finished words.
    pub words: Vec<String>,
    /// The current word up to the cursor, unquoted.
    pub prefix: String,
    /// The same, as typed.
    pub raw: String,
    pub quote: Option<char>,
    /// Where the current word starts,
    pub start: usize,
    /// and ends, which can be past the cursor.
    pub end: usize,
    /// Where the current command starts.
    pub segment: usize,
}

impl Context {
    /// The name of the command, without its folder.
    pub fn command(&self) -> &str {
        self.words.first().map_or("", |word| base_name(word))
    }

    pub fn at_end(&self) -> bool {
        self.cursor == self.buffer.len()
    }

    /// The same place with another line, and the cursor at its end.
    pub fn with_line(&self, line: &str) -> Context {
        analyse(line, line.len(), self.place.clone())
    }
}

pub fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn is_wrapper(word: &str) -> bool {
    WRAPPERS.iter().any(|(name, _)| *name == word)
}

/// "A=1" and "A+=1" in front of a command.
pub fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else { return false };
    let name = name.strip_suffix('+').unwrap_or(name);
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `cursor` is a byte position; one outside the line or inside a character is pulled in.
pub fn analyse(buffer: &str, cursor: usize, place: Place) -> Context {
    let cursor = buffer.floor_char_boundary(cursor);
    let shell = place.shell;
    let mut ctx = Context {
        buffer: buffer.into(),
        cursor,
        place,
        start: cursor,
        end: cursor,
        segment: cursor,
        ..Context::default()
    };
    let mut tokens = tokenize(&buffer[..cursor], shell);
    if tokens.last().is_some_and(|last| last.kind == Token::Comment) {
        return ctx;
    }
    if let Some(current) = tokens.pop_if(|last| last.kind == Token::Word && last.end == cursor) {
        ctx.start = current.start;
        ctx.raw = current.raw.into();
        ctx.end = word_end(buffer, &current, shell);
        ctx.quote = current.quote;
        ctx.prefix = current.value;
        if current.dangling {
            return ctx; // half an escape: wait for the next key
        }
    }
    let first = tokens.iter().rposition(|token| token.kind == Token::Operator);
    let segment = &tokens[first.map_or(0, |at| at + 1)..];
    ctx.segment = segment.first().map_or(ctx.start, |token| token.start);
    if segment.last().is_some_and(|token| token.kind == Token::Redirect) {
        ctx.kind = Kind::Redirection;
        ctx.words = words(segment);
        return ctx;
    }
    let (words, complete) = unwrap(words(segment));
    ctx.words = words;
    let dash = ctx.prefix.starts_with('-');
    ctx.kind = if !complete {
        // The value of a wrapper's own option.
        if dash { Kind::Option } else { Kind::Argument }
    } else if ctx.words.is_empty() {
        if is_assignment(&ctx.prefix) { Kind::Nothing } else { Kind::Command }
    } else if dash && ctx.quote.is_none() && !ctx.words.iter().any(|word| word == "--") {
        Kind::Option
    } else {
        Kind::Argument
    };
    ctx
}

fn word_end(buffer: &str, current: &Piece, shell: Shell) -> usize {
    let here = |token: &Piece| token.start == current.start && token.kind == Token::Word;
    match tokenize(buffer, shell).iter().find(|token| here(token)) {
        // With a quote left open the word would swallow the rest of the line.
        Some(token) if token.quote.is_none() => token.end,
        _ => current.end,
    }
}

fn words(segment: &[Piece]) -> Vec<String> {
    let (mut found, mut skip) = (Vec::new(), false);
    for token in segment {
        if token.kind == Token::Redirect {
            skip = true;
        } else if !std::mem::take(&mut skip) {
            found.push(token.value.clone());
        }
    }
    found
}

/// Drop "sudo -u root", "env A=b" and the like from the front. The answer is false
/// when a wrapper still wants something before its command starts.
fn unwrap(mut words: Vec<String>) -> (Vec<String>, bool) {
    while let Some(head) = words.first() {
        if is_assignment(head) || KEYWORDS.contains(&head.as_str()) {
            words.remove(0);
            continue;
        }
        let Some((_, takes)) = WRAPPERS.iter().find(|(name, _)| name == head) else { break };
        let mut at = 1;
        while words.get(at).is_some_and(|word| word.starts_with('-')) {
            if takes.split(' ').any(|option| option == words[at]) {
                at += 1;
                if at == words.len() {
                    return (words, false);
                }
            }
            at += 1;
        }
        words.drain(..at.min(words.len()));
    }
    (words, true)
}
