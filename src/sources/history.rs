//! What you ran before: shell history files, and an index of it in memory.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use super::commands::Position;
use crate::core::candidate::{Candidate, Kind, Source, fit, replace};
use crate::core::context::{Context, base_name, is_wrapper};
use crate::core::quoting::{escape, printable};
use crate::core::tokenizer::{Kind as Token, Shell, tokenize};
use crate::utils::env::Env;

// --- the three file formats ---------------------------------------------------

/// A command and when it was run, if the file says.
pub type Line = (String, Option<i64>);

/// - cmd: git status
///   when: 1700000000
pub fn parse_fish(text: &str) -> Vec<Line> {
    let mut found: Vec<Line> = Vec::new();
    for line in text.lines() {
        if let Some(command) = line.strip_prefix("- cmd: ") {
            found.push((unescape_fish(command), None));
        } else if let (Some(when), Some(last)) = (line.strip_prefix("  when: "), found.last_mut()) {
            last.1 = when.trim().parse().ok();
        }
    }
    found
}

fn unescape_fish(command: &str) -> String {
    let (mut out, mut chars) = (String::with_capacity(command.len()), command.chars().peekable());
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some('n')) => out.push('\n'),
            ('\\', Some('\\')) => out.push('\\'),
            _ => {
                out.push(c);
                continue;
            }
        }
        chars.next();
    }
    out
}

/// zsh stores some bytes as 0x83 followed by the byte with one bit flipped.
pub fn unmetafy(data: &[u8]) -> Vec<u8> {
    let (mut out, mut bytes) = (Vec::with_capacity(data.len()), data.iter());
    while let Some(&byte) = bytes.next() {
        match (byte, bytes.as_slice().first()) {
            (0x83, Some(next)) => {
                out.push(next ^ 32);
                bytes.next();
            }
            _ => out.push(byte),
        }
    }
    out
}

/// Plain lines, or ": 1700000000:0;git status" with EXTENDED_HISTORY. A backslash
/// at the end of a line continues the command.
pub fn parse_zsh(text: &str) -> Vec<Line> {
    let (mut found, mut pending) = (Vec::new(), String::new());
    for line in text.lines() {
        if let Some(start) = line.strip_suffix('\\') {
            pending.push_str(start);
            pending.push('\n');
            continue;
        }
        pending.push_str(line);
        let whole = std::mem::take(&mut pending);
        if let Some((when, command)) = extended(&whole) {
            found.push((command.to_owned(), Some(when)));
        } else if !whole.is_empty() {
            found.push((whole, None));
        }
    }
    found
}

fn extended(line: &str) -> Option<(i64, &str)> {
    let (stamp, command) = line.strip_prefix(": ")?.split_once(';')?;
    let (when, took) = stamp.trim_start().split_once(':')?;
    took.parse::<u64>().ok()?;
    Some((when.parse().ok()?, command))
}

/// Plain lines, with "#1700000000" above each when HISTTIMEFORMAT is set.
pub fn parse_bash(text: &str) -> Vec<Line> {
    let (mut found, mut stamp) = (Vec::new(), None);
    for line in text.lines().filter(|line| !line.is_empty()) {
        let digits = line.strip_prefix('#').filter(|rest| rest.len() >= 9);
        match digits.and_then(|digits| digits.parse().ok()) {
            Some(when) => stamp = Some(when),
            None => found.push((line.to_owned(), stamp.take())),
        }
    }
    found
}

/// The history file of a shell, if it has one.
pub fn file(shell: Shell, env: &Env) -> Option<PathBuf> {
    let home = env.home();
    let options = match shell {
        Shell::Fish => vec![env.folder("XDG_DATA_HOME", ".local/share").join("fish/fish_history")],
        Shell::Zsh => {
            let base = env.folder("ZDOTDIR", "");
            vec![base.join(".zsh_history"), base.join(".zhistory"), home.join(".histfile")]
        }
        Shell::Bash => vec![home.join(".bash_history")],
    };
    options.into_iter().find(|path| path.is_file())
}

/// Every command in a history file, oldest first. The file is only read.
pub fn read(shell: Shell, path: &Path, limit: u64) -> io::Result<Vec<Line>> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let (mut file, mut data) = (BufReader::new(file), Vec::new());
    if size > limit {
        // Keep the newest part of a huge file.
        file.seek(SeekFrom::Start(size - limit))?;
        file.read_until(b'\n', &mut data)?;
        data.clear();
    }
    file.read_to_end(&mut data)?;
    Ok(match shell {
        Shell::Fish => parse_fish(&String::from_utf8_lossy(&data)),
        Shell::Zsh => parse_zsh(&String::from_utf8_lossy(&unmetafy(&data))),
        Shell::Bash => parse_bash(&String::from_utf8_lossy(&data)),
    })
}

// --- the index ------------------------------------------------------------------

/// How often, and when last.
pub type Use = (f64, f64);

#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub count: f64,
    pub last: f64,
    pub failures: f64,
    /// Uses in each folder.
    pub folders: HashMap<String, f64>,
}

/// One command that was run.
#[derive(Clone, Debug, Default)]
pub struct Run {
    pub text: String,
    pub when: i64,
    pub folder: String,
    pub shell: Shell,
    pub failed: bool,
    pub previous: String,
}

/// Rows as they come from the database.
#[derive(Debug, Default)]
pub struct Rows {
    /// text, count, last used, failures
    pub commands: Vec<(String, f64, f64, f64)>,
    /// text, folder, count
    pub folders: Vec<(String, String, f64)>,
    /// text, next text, count
    pub follows: Vec<(String, String, f64)>,
}

/// Between the words of a head; no command has it.
const GAP: char = '\0';

/// The commands in a line and what they were given, for counting: "sudo apt install
/// x" gives "apt", "apt install" and "apt install x".
fn heads(text: &str) -> HashSet<String> {
    let (mut found, mut words) = (HashSet::new(), Vec::new());
    let mut finish = |words: &mut Vec<String>| {
        if let Some((first, rest)) = words.split_first() {
            let name = base_name(first);
            found.insert(name.to_owned());
            found.extend(rest.iter().map(|word| format!("{name}{GAP}{word}")));
            if let Some((second, rest)) = rest.split_first() {
                found.extend(rest.iter().map(|word| format!("{name}{GAP}{second}{GAP}{word}")));
            }
        }
        words.clear();
    };
    for token in tokenize(text, Shell::Bash) {
        if token.kind != Token::Word {
            finish(&mut words);
        } else if !words.is_empty()
            || !(is_wrapper(&token.value)
                || token.value.starts_with('-')
                || token.value.contains('='))
        {
            words.push(token.value);
        }
    }
    finish(&mut words);
    found
}

#[derive(Default)]
struct Known {
    entries: BTreeMap<String, Entry>,
    uses: BTreeMap<String, Use>,
    follows: HashMap<String, HashMap<String, f64>>,
}

impl Known {
    fn add(&mut self, text: &str, count: f64, last: f64, failures: f64) -> &mut Entry {
        for head in heads(text) {
            let used = self.uses.entry(head).or_default();
            *used = (used.0 + count, used.1.max(last));
        }
        let entry = self.entries.entry(text.to_owned()).or_default();
        entry.count += count;
        entry.last = entry.last.max(last);
        entry.failures += failures;
        entry
    }

    fn trim(&mut self, limit: usize) {
        let mut all: Vec<_> = std::mem::take(&mut self.entries).into_iter().collect();
        all.sort_by(|(_, a), (_, b)| {
            (b.count > 1.0).cmp(&(a.count > 1.0)).then(b.last.total_cmp(&a.last))
        });
        all.truncate(limit);
        self.uses.clear();
        for (text, entry) in all {
            self.add(&text, entry.count, entry.last, entry.failures).folders = entry.folders;
        }
    }
}

/// Every known command, sorted, so that a prefix is found without a scan.
///
/// The daemon reads it from worker threads while new commands come in, hence the
/// lock. It is never held while touching the disk.
pub struct HistoryIndex {
    limit: usize,
    known: RwLock<Known>,
}

impl HistoryIndex {
    pub fn new(limit: usize) -> HistoryIndex {
        HistoryIndex { limit, known: RwLock::default() }
    }

    pub fn len(&self) -> usize {
        self.known.read().unwrap().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, text: &str) -> Option<Entry> {
        self.known.read().unwrap().entries.get(text).cloned()
    }

    pub fn load(&self, rows: Rows) {
        let mut known = self.known.write().unwrap();
        for (text, count, last, failures) in rows.commands {
            known.add(&text, count, last, failures);
        }
        for (text, folder, count) in rows.folders {
            if let Some(entry) = known.entries.get_mut(&text) {
                entry.folders.insert(folder, count);
            }
        }
        for (before, after, count) in rows.follows {
            known.follows.entry(before).or_default().insert(after, count);
        }
    }

    pub fn record(&self, run: &Run) {
        let mut known = self.known.write().unwrap();
        let failures = f64::from(u8::from(run.failed));
        let entry = known.add(&run.text, 1.0, run.when as f64, failures);
        if !run.folder.is_empty() {
            *entry.folders.entry(run.folder.clone()).or_default() += 1.0;
        }
        if !run.previous.is_empty() && run.previous != run.text {
            let after = known.follows.entry(run.previous.clone()).or_default();
            *after.entry(run.text.clone()).or_default() += 1.0;
        }
        if known.entries.len() > self.limit + self.limit / 10 {
            known.trim(self.limit);
        }
    }

    pub fn clear(&self) {
        *self.known.write().unwrap() = Known::default();
    }

    /// How often these words were used together, one after the other.
    pub fn used(&self, head: &[&str]) -> Use {
        let key = head.join("\0");
        self.known.read().unwrap().uses.get(&key).copied().unwrap_or_default()
    }

    /// What followed these words before.
    pub fn arguments(&self, head: &[&str]) -> Vec<(String, Use)> {
        let start = head.join("\0") + "\0";
        let known = self.known.read().unwrap();
        let rows = known.uses.range(start.clone()..);
        rows.map_while(|(key, used)| Some((key.strip_prefix(&start)?, used)))
            .filter(|(word, _)| !word.contains(GAP))
            .map(|(word, used)| (word.to_owned(), *used))
            .collect()
    }

    /// The share of times this command came right after the previous one.
    pub fn after(&self, previous: &str, text: &str) -> f64 {
        share_after(&self.known.read().unwrap(), previous, text)
    }
}

fn share_after(known: &Known, previous: &str, text: &str) -> f64 {
    let Some(following) = known.follows.get(previous) else { return 0.0 };
    following.get(text).map_or(0.0, |count| count / following.values().sum::<f64>())
}

// --- candidates -------------------------------------------------------------------

const MOST: usize = 40;

/// Whole commands that start with what is typed. After "a && b" or "a | b" only the
/// last command counts, and only at the end of the line.
pub fn lines(index: &HistoryIndex, ctx: &Context, now: f64, out: &mut Vec<Candidate>) {
    let (base, typed) = ctx.buffer.split_at(ctx.segment);
    if !ctx.at_end() || typed.trim().is_empty() {
        return;
    }
    let known = index.known.read().unwrap();
    let mut found: Vec<(&String, &Entry)> = known
        .entries
        .range(typed.to_owned()..)
        .take_while(|(text, _)| text.starts_with(typed))
        .filter(|(text, _)| text.trim_end().len() > typed.trim_end().len())
        .collect();
    // The most used ones, and the most recent ones.
    let mut shown = best(&mut found, MOST, |entry| (entry.count, entry.last));
    for row in best(&mut found, MOST / 2, |entry| (entry.last, entry.count)) {
        if !shown.iter().any(|(text, _)| *text == row.0) {
            shown.push(row);
        }
    }
    for (text, entry) in shown {
        let uses: f64 = entry.folders.values().sum();
        let here = entry.folders.get(&ctx.place.cwd).map_or(0.0, |count| count / uses);
        let buffer = format!("{base}{text}");
        let cursor = buffer.len();
        out.push(Candidate {
            description: match entry.count as u64 {
                0 | 1 => "Used once".into(),
                count => format!("Used {count} times"),
            },
            fits: 0.9 + 0.1 * typed.len() as f64 / text.len() as f64,
            context: 0.65 + 0.35 * share_after(&known, &ctx.place.previous, text),
            quality: 0.6 * (1.0 - entry.failures / (entry.count + entry.failures).max(1.0)),
            count: entry.count,
            age: age(now, entry.last),
            here,
            ..Candidate::new(text, (buffer, cursor), Kind::History, Source::History)
        });
    }
}

fn best<'a>(
    rows: &mut [(&'a String, &'a Entry)],
    most: usize,
    by: impl Fn(&Entry) -> (f64, f64),
) -> Vec<(&'a String, &'a Entry)> {
    if rows.len() > most {
        rows.select_nth_unstable_by(most, |(_, a), (_, b)| by(b).partial_cmp(&by(a)).unwrap());
    }
    rows[..most.min(rows.len())].to_vec()
}

pub fn age(now: f64, last: f64) -> Option<f64> {
    (last > 0.0).then_some(now - last)
}

/// Single words given to the same command before.
pub fn values(
    index: &HistoryIndex,
    ctx: &Context,
    position: &Position,
    now: f64,
    out: &mut Vec<Candidate>,
) {
    let kind = match position.wants {
        "host" => Kind::Host,
        "option" => Kind::Option,
        "unknown" => Kind::Argument,
        _ => return,
    };
    if ctx.quote.is_some() || position.words.is_empty() {
        return;
    }
    let head: Vec<&str> = position.words.iter().take(2).map(String::as_str).collect();
    for (word, (count, last)) in index.arguments(&head) {
        let fits = match kind {
            Kind::Option => word.starts_with('-'),
            Kind::Host => is_host(&word),
            // Files are checked on disk instead.
            _ => count >= 2.0 && !word.contains(['/', '.']) && !word.starts_with('-'),
        };
        if !fits || ctx.words.contains(&word) || !printable(&word) {
            continue;
        }
        let Some(fits) = fit(&ctx.prefix, &word) else { continue };
        let line = replace(ctx, &escape(&word, ctx.place.shell, None));
        out.push(Candidate {
            description: "Used before".into(),
            fits,
            context: 0.9,
            count,
            age: age(now, last),
            ..Candidate::new(&word, line, kind, Source::Used)
        });
    }
}

/// A name or user@name, but not a plain number.
fn is_host(word: &str) -> bool {
    word.chars().all(|c| c.is_alphanumeric() || "_.@-".contains(c))
        && !word.starts_with('-')
        && word.contains(|c: char| c.is_ascii_alphabetic())
}
