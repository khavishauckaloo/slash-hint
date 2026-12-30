//! Split a command line the way a shell would, without running or expanding it.
//!
//! Two dialects are enough: POSIX-like (bash, zsh) and fish. They differ in what a
//! backslash means inside quotes. Positions are bytes, and always fall between two
//! characters.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Shell {
    Fish,
    Zsh,
    #[default]
    Bash,
}

impl Shell {
    /// In the order they are offered.
    pub const ALL: [Shell; 3] = [Shell::Fish, Shell::Zsh, Shell::Bash];

    pub fn name(self) -> &'static str {
        match self {
            Shell::Fish => "fish",
            Shell::Zsh => "zsh",
            Shell::Bash => "bash",
        }
    }

    pub fn from_name(name: &str) -> Option<Shell> {
        Shell::ALL.into_iter().find(|shell| shell.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Word,
    Operator,
    Redirect,
    Comment,
}

#[derive(Clone, Debug)]
pub struct Token<'a> {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    pub raw: &'a str,
    /// The word without its quotes and backslashes.
    pub value: String,
    /// The quote still open at the end, if any.
    pub quote: Option<char>,
    /// Ends in a backslash with nothing after it.
    pub dangling: bool,
}

const OPERATORS: [&str; 10] = ["&&", "||", "|&", ";;", ";", "|", "&", "(", ")", "\n"];
const REDIRECTS: [&str; 11] = ["&>>", "&>", "<<<", "<<", ">>", ">&", "<&", ">|", ">?", ">", "<"];

pub fn tokenize(text: &str, shell: Shell) -> Vec<Token<'_>> {
    let (mut tokens, mut at) = (Vec::new(), 0);
    while let Some(&byte) = text.as_bytes().get(at) {
        if byte == b' ' || byte == b'\t' {
            at += 1;
            continue;
        }
        let token = if byte == b'#' {
            let end = text[at..].find('\n').map_or(text.len(), |size| at + size);
            plain(text, Kind::Comment, at, end)
        } else if let Some((kind, end)) = symbol(text, at) {
            plain(text, kind, at, end)
        } else {
            word(text, at, shell == Shell::Fish)
        };
        at = token.end;
        tokens.push(token);
    }
    tokens
}

fn plain(text: &str, kind: Kind, start: usize, end: usize) -> Token<'_> {
    let raw = &text[start..end];
    Token { kind, start, end, raw, value: String::new(), quote: None, dangling: false }
}

fn symbol(text: &str, at: usize) -> Option<(Kind, usize)> {
    let rest = &text[at..];
    // "2>" is a redirection; "2" on its own is a word.
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = rest.len() - after.len();
    if let Some(found) = REDIRECTS.iter().find(|symbol| after.starts_with(**symbol)) {
        return Some((Kind::Redirect, at + digits + found.len()));
    }
    let found = OPERATORS.iter().find(|symbol| rest.starts_with(**symbol))?;
    Some((Kind::Operator, at + found.len()))
}

fn word(text: &str, start: usize, fish: bool) -> Token<'_> {
    let (mut value, mut quote, mut dangling) = (String::new(), None, false);
    let mut chars = text[start..].char_indices().peekable();
    let mut end = text.len();
    while let Some((offset, c)) = chars.next() {
        let next = chars.peek().map(|(_, c)| *c);
        match (quote, c) {
            (Some('\''), '\\') if fish && matches!(next, Some('\\' | '\'')) => {
                value.extend(chars.next().map(|(_, c)| c));
            }
            (Some(open), _) if c == open => quote = None,
            (Some('"'), '\\') if next.is_none() => dangling = true,
            (Some('"'), '\\') if next.is_some_and(|c| escaped_in_double(c, fish)) => {
                value.extend(chars.next().map(|(_, c)| c));
            }
            (Some(_), _) => value.push(c),
            (None, '\\') => match chars.next() {
                None => dangling = true,
                Some((_, '\n')) => {} // an escaped line break joins two lines
                Some((_, c)) => value.push(c),
            },
            (None, '\'' | '"') => quote = Some(c),
            (None, '$') if next == Some('(') => {
                if offset == 0 {
                    // "$(" opens a new command. The "$" goes with the bracket.
                    return plain(text, Kind::Operator, start, start + 2);
                }
                end = start + offset;
                break;
            }
            (None, ' ' | '\t' | ';' | '|' | '&' | '(' | ')' | '\n' | '<' | '>') => {
                end = start + offset;
                break;
            }
            (None, _) => value.push(c),
        }
    }
    Token { kind: Kind::Word, start, end, raw: &text[start..end], value, quote, dangling }
}

fn escaped_in_double(c: char, fish: bool) -> bool {
    matches!(c, '"' | '\\' | '$' | '\n') || (c == '`' && !fish)
}
