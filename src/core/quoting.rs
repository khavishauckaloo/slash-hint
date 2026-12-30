//! Turn a file name or value into text that is safe to put on a command line.

use super::tokenizer::Shell;

/// False for text that could move the cursor or disguise itself on screen.
pub fn printable(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

/// Characters no shell gives a meaning. Outside ASCII there are none that have one.
pub fn is_plain(c: char) -> bool {
    !c.is_ascii() || c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)
}

/// Escape a value for use inside the given open quote, or outside any.
pub fn escape(value: &str, shell: Shell, quote: Option<char>) -> String {
    let fish = shell == Shell::Fish;
    let mut out = String::with_capacity(value.len() + 4);
    for (at, c) in value.char_indices() {
        match quote {
            Some('\'') if fish && matches!(c, '\\' | '\'') => out.extend(['\\', c]),
            Some('\'') if c == '\'' && !fish => out.push_str(r"'\''"),
            // History expansion reaches inside double quotes, so step outside them.
            Some('"') if c == '!' && !fish => out.push_str("\"'!'\""),
            Some('"') if matches!(c, '"' | '\\' | '$') || (c == '`' && !fish) => {
                out.extend(['\\', c]);
            }
            None if !is_plain(c) && !(c == '~' && at > 0) => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    out
}
