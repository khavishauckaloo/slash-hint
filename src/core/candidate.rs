//! One possible completion.

use std::path::PathBuf;

use super::context::Context;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Command,
    Subcommand,
    Option,
    File,
    Directory,
    History,
    Executable,
    Host,
    Argument,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Command => "COMMAND",
            Kind::Subcommand => "SUBCOMMAND",
            Kind::Option => "OPTION",
            Kind::File => "FILE",
            Kind::Directory => "DIRECTORY",
            Kind::History => "HISTORY",
            Kind::Executable => "EXECUTABLE",
            Kind::Host => "HOST",
            Kind::Argument => "ARGUMENT",
        }
    }
}

/// Where a candidate came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A whole line that was run before.
    History,
    /// A single word given to the same command before.
    Used,
    /// The command files.
    Metadata,
    /// Branches, hosts, services and the like.
    Contextual,
    Filesystem,
    Executables,
    /// The shell's own completions.
    Shell,
    /// A typo put right.
    Fix,
}

/// For files: where it is.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub dir: bool,
    pub link: bool,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    /// What the popup shows.
    pub text: String,
    /// The whole command line once accepted.
    pub buffer: String,
    pub cursor: usize,
    pub kind: Kind,
    pub source: Source,
    pub description: String,
    /// How well it fits what was typed, 0 to 1.
    pub fits: f64,
    /// How well it fits this position, 0 to 1.
    pub context: f64,
    /// How much its source trusts it, 0 to 1.
    pub quality: f64,
    /// Past uses.
    pub count: f64,
    /// Seconds since the last use.
    pub age: Option<f64>,
    /// Share of its uses in this folder.
    pub here: f64,
    /// The whole line was run before.
    pub ran: bool,
    pub valid: bool,
    pub score: f64,
    pub confidence: f64,
    pub entry: Option<Entry>,
}

impl Candidate {
    pub fn new(text: &str, line: (String, usize), kind: Kind, source: Source) -> Candidate {
        Candidate {
            text: text.into(),
            buffer: line.0,
            cursor: line.1,
            kind,
            source,
            description: String::new(),
            fits: 1.0,
            context: 0.7,
            quality: 0.5,
            count: 0.0,
            age: None,
            here: 0.0,
            ran: false,
            valid: true,
            score: 0.0,
            confidence: 0.0,
            entry: None,
        }
    }

    /// Two candidates with the same key are the same line.
    pub fn key(&self) -> &str {
        self.buffer.trim_end()
    }
}

/// The command line and cursor after the current word becomes `insert`, with a
/// space after it.
pub fn replace(ctx: &Context, insert: &str) -> (String, usize) {
    let (mut line, mut cursor) = replace_open(ctx, insert);
    if !line[cursor..].starts_with(' ') {
        line.insert(cursor, ' ');
    }
    cursor += 1;
    (line, cursor)
}

/// The same without the space, for a word that can go on.
pub fn replace_open(ctx: &Context, insert: &str) -> (String, usize) {
    let (head, tail) = (&ctx.buffer[..ctx.start], &ctx.buffer[ctx.end..]);
    (format!("{head}{insert}{tail}"), head.len() + insert.len())
}

/// How well `name` completes `typed`: 1 for a prefix, less for a weaker match, and
/// None when it does not match at all.
pub fn fit(typed: &str, name: &str) -> Option<f64> {
    if typed.is_empty() {
        return Some(0.6);
    }
    if name.starts_with(typed) {
        return Some(0.95 + 0.05 * typed.len() as f64 / name.len() as f64);
    }
    // Most names stop here, without a copy in lower case.
    let same = |a: &str| a.len() == typed.len() && a.eq_ignore_ascii_case(typed);
    if name.get(..typed.len()).is_some_and(same) {
        return Some(0.8);
    }
    // One or two letters in the middle of a word mean nothing.
    if typed.chars().count() < 3 {
        return None;
    }
    let (low, want) = (name.to_lowercase(), typed.to_lowercase());
    let at = low.find(&want)?;
    match low[..at].chars().next_back() {
        None => Some(0.8),
        Some(before) if before.is_alphanumeric() => Some(0.45),
        Some(_) => Some(0.55),
    }
}
