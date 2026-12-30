//! Keep secrets out of storage.
//!
//! A command that looks as if it holds a password, key or token is dropped whole,
//! not trimmed. Losing a harmless command now and then is the price.

use std::sync::LazyLock;

use regex::{Regex, RegexSet, RegexSetBuilder};

use super::quoting::printable;

const NAMES: &str = "(?:pass(?:wd|word|phrase)?|pwd|secret|token|api[-_]?key|access[-_]?key|\
    private[-_]?key|credentials?|auth|bearer|client[-_]?secret|cookie)";

static PATTERNS: LazyLock<RegexSet> = LazyLock::new(|| {
    let patterns = [
        // --password x, --api-key=x, --github-token x
        &format!(r"(?:^|\s)--?[\w-]*{NAMES}[\w-]*(?:[= ]\s*)\S"),
        // PASSWORD=x, export GITHUB_TOKEN=x, set -x API_KEY x
        &format!(r"(?:^|[\s;&])\w*{NAMES}\w*\s*=\s*\S"),
        &format!(r"(?:^|\s)set\s+(?:-\S+\s+)*\w*{NAMES}\w*\s+\S"),
        // Authorization: Bearer x, X-Api-Key: x, "password": "x"
        &format!(r#"[\w-]*{NAMES}[\w-]*["']?\s*:\s*\S"#),
        // https://user:password@host
        r"\w+://[^/\s:@]+:[^/\s@]+@",
        r"-----BEGIN",
        // curl -u user:password
        r"\bcurl\b.*\s(?:-u|--user)[ =]?\s*\S+:\S",
        // mysql -psecret, sshpass -p x, htpasswd -b
        r"\b(?:mysql|mysqldump|mysqladmin|mariadb)\b.*\s-p\S",
        r"\bsshpass\b",
        r"\bhtpasswd\b.*\s-\w*b",
        r"\bopenssl\b.*\spass:",
        r"\b(?:chpasswd|passwd)\b.*(?:<<<|\|)|\|\s*(?:sudo\s+)?(?:chpasswd|passwd)\b",
        r"\bdocker\s+login\b.*\s-p",
        r"\becho\b.*\|\s*sudo\s+-S",
        r"[?&](?:key|sig|signature|token|access_token|api_key)=\S",
    ];
    RegexSetBuilder::new(patterns).case_insensitive(true).size_limit(1 << 26).build().unwrap()
});

/// Shapes that are a secret wherever they appear. These are case-sensitive.
static SHAPES: LazyLock<RegexSet> = LazyLock::new(|| {
    let shapes = [
        r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
        r"\bgh[pousr]_\w{20,}",
        r"\bgithub_pat_\w{20,}",
        r"\bglpat-[\w-]{16,}",
        r"\bsk-[\w-]{16,}",
        r"\bsk_(?:live|test)_\w{10,}",
        r"\bxox[abeoprs]-[\w-]{10,}",
        r"\bAIza[\w-]{30,}",
        r"\bnpm_\w{30,}",
        r"\bpypi-[\w-]{20,}",
        r"\beyJ[\w-]{10,}\.[\w-]{10,}",
        r"\bhf_\w{20,}",
    ];
    RegexSet::new(shapes.map(ascii)).unwrap()
});

/// "\w" with only the letters a key can have, which is much faster to match.
fn ascii(pattern: &str) -> String {
    pattern.replace(r"[\w-]", "[0-9A-Za-z_-]").replace(r"\w", "[0-9A-Za-z_]")
}

/// "git log --author me" has nothing to do with "auth".
static AUTHOR: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)author(iz)?").unwrap());

fn entropy(text: &str) -> f64 {
    let mut counts = [0_u32; 256];
    text.bytes().for_each(|byte| counts[usize::from(byte)] += 1);
    let share = |count: &u32| f64::from(*count) / text.len() as f64;
    -counts.iter().filter(|count| **count > 0).map(|c| share(c) * share(c).log2()).sum::<f64>()
}

/// A long mix of upper case, lower case and digits reads as a key. Commit and
/// container ids are plain hex, and paths have slashes.
fn looks_random(word: &str) -> bool {
    let has = |test: fn(&u8) -> bool| word.as_bytes().iter().any(test);
    word.len() >= 24
        && !word.starts_with('-')
        && word.matches('/').count() <= 1
        && has(u8::is_ascii_digit)
        && has(u8::is_ascii_uppercase)
        && has(u8::is_ascii_lowercase)
        && entropy(word) > 4.0
}

pub fn has_secret(command: &str) -> bool {
    let named = AUTHOR.replace_all(
        command,
        |found: &regex::Captures| {
            if found.get(1).is_some() { "auth" } else { "x" }
        },
    );
    let mut words = command.split(|c: char| !c.is_ascii_alphanumeric() && !"+/_=-".contains(c));
    PATTERNS.is_match(&named) || SHAPES.is_match(command) || words.any(looks_random)
}

/// What follows -m is a message: private, and no use as a prediction.
static MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?s)^((?:sudo\s+)?git\s+(?:-\S+\s+)*(?:commit|tag|stash|merge|notes)\b(?:\s+[^\s"'-][^\s"']*|\s+--?[\w-]+)*?\s+(?:-[a-zA-Z]*m|--message)(?:=|\s*))(["']?).*"#,
    )
    .unwrap()
});

/// The form a command is stored in: outer blanks removed, message text cut.
pub fn normalise(command: &str) -> String {
    let command = command.trim();
    // Almost every command is spared the pattern.
    if !command.contains("git") {
        return command.into();
    }
    let Some(found) = MESSAGE.captures(command) else { return command.into() };
    let (head, quote) = (&found[1], if found[2].is_empty() { "\"" } else { &found[2] });
    let gap = if head.ends_with('=') { "" } else { " " };
    format!("{}{gap}{quote}", head.trim_end())
}

/// What may be stored: no secrets, no exclusions, nothing typed after a space.
pub struct Filter {
    exclude: Vec<Regex>,
}

impl Filter {
    const LONGEST: usize = 1000;

    pub fn new(exclude: &[Regex]) -> Filter {
        Filter { exclude: exclude.to_vec() }
    }

    pub fn allows(&self, command: &str) -> bool {
        let text = command.trim();
        !text.is_empty()
            && !command.starts_with(char::is_whitespace)
            && text.len() <= Self::LONGEST
            && printable(text)
            && !self.exclude.iter().any(|pattern| pattern.is_match(text))
            && !has_secret(text)
    }
}
