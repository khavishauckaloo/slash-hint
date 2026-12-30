//! Find the word that was meant: "gti stauts" becomes "git status".
//!
//! Only a word that cannot be right is touched: a command the shell would not find, a
//! subcommand Slash Hint knows the command does not have, or a folder that is not
//! there. The line is offered, never changed by itself.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use super::candidate::{Candidate, Kind, Source};
use super::context::{Context, Kind as Place};
use super::engine::Engine;
use super::quoting::{escape, printable};
use super::tokenizer::{Kind as Token, tokenize};
use crate::sources::contextual::{git_folder, read};
use crate::sources::filesystem::expand;
use crate::sources::programs::{builtins, starting};

/// A slip of the finger should not end in one of these.
const NEVER: [&str; 13] = [
    "rm", "dd", "shred", "mkfs", "fdisk", "wipefs", "reboot", "poweroff", "halt", "shutdown",
    "kill", "killall", "pkill",
];

/// Used this often, a word is right whatever the files say.
const TRUSTED: f64 = 3.0;

/// Letters to add, drop, change or swap with a neighbour, up to `most` + 1.
pub fn distance(one: &str, two: &str, most: usize) -> usize {
    let (one, two): (Vec<char>, Vec<char>) = (one.chars().collect(), two.chars().collect());
    if one.len().abs_diff(two.len()) > most {
        return most + 1;
    }
    let (mut older, mut before) = (Vec::new(), (0..=two.len()).collect::<Vec<_>>());
    for i in 1..=one.len() {
        let mut row = vec![i; two.len() + 1];
        for j in 1..=two.len() {
            let same = one[i - 1] == two[j - 1];
            row[j] = (before[j] + 1).min(row[j - 1] + 1).min(before[j - 1] + usize::from(!same));
            if i > 1 && j > 1 && one[i - 1] == two[j - 2] && one[i - 2] == two[j - 1] {
                row[j] = row[j].min(older[j - 2] + 1);
            }
        }
        if row.iter().all(|cost| *cost > most) {
            return most + 1;
        }
        older = std::mem::replace(&mut before, row);
    }
    before[two.len()]
}

/// The one name `word` was meant to be, or None. Two equally likely names are no
/// answer. Names without a weight do not count.
pub fn closest<'a>(
    word: &str,
    names: impl Iterator<Item = &'a str>,
    weight: impl Fn(&str) -> f64,
) -> Option<&'a str> {
    let most = if word.chars().count() < 8 { 1 } else { 2 };
    let sorted = |text: &str| {
        let mut letters: Vec<char> = text.chars().collect();
        letters.sort_unstable();
        letters
    };
    // Smaller is better: how far away, another first letter, how seldom used.
    let mut best: Option<((usize, bool, f64), &str)> = None;
    let mut tie = false;
    for name in names {
        if name == word || name.len().abs_diff(word.len()) > most {
            continue;
        }
        // Of two letters only "sl" for "ls" is a slip.
        if word.len() < 3 && sorted(name) != sorted(word) {
            continue;
        }
        let away = distance(word, name, most);
        if away > most {
            continue;
        }
        let weight = weight(name);
        if weight <= 0.0 {
            continue;
        }
        let rank = (away, name.chars().next() != word.chars().next(), -weight);
        match &best {
            Some((known, same)) if *same == name || rank > *known => {}
            Some((known, _)) if rank == *known => tie = true,
            _ => (best, tie) = (Some((rank, name)), false),
        }
    }
    best.filter(|_| !tie).map(|(_, name)| name)
}

/// A part of the line and what should be there.
type Fix = (Range<usize>, String);
type Step = fn(&Engine, &Context) -> Option<Fix>;

impl Engine {
    /// The whole line put right, or None.
    pub fn fix(&self, ctx: &Context) -> Option<Candidate> {
        if !self.settings.corrections
            || !ctx.at_end()
            || ctx.quote.is_some()
            || ctx.kind == Place::Nothing
        {
            return None;
        }
        let steps: [(Kind, Step); 3] = [
            (Kind::Command, Engine::fix_command),
            (Kind::Subcommand, Engine::fix_subcommand),
            (Kind::Directory, Engine::fix_folder),
        ];
        let (mut now, mut first) = (ctx.clone(), None);
        for (kind, step) in steps {
            if let Some((place, text)) = step(self, &now) {
                let mut line = now.buffer.clone();
                line.replace_range(place, &text);
                now = now.with_line(&line);
                first = first.or(Some(kind));
            }
        }
        let (line, kind) = (now.buffer, first?);
        let text = line[ctx.segment..].to_owned();
        printable(&line).then(|| Candidate {
            description: "Did you mean this?".into(),
            context: 1.0,
            quality: 1.0,
            score: 1.0,
            confidence: 1.0,
            ..Candidate::new(&text, (line.clone(), line.len()), kind, Source::Fix)
        })
    }

    fn fix_command(&self, ctx: &Context) -> Option<Fix> {
        let done = ctx.words.first();
        let word = done.unwrap_or(&ctx.prefix).as_str();
        let programs = self.programs.names(&ctx.place.path);
        let own = &ctx.place.names;
        if word.len() < 2
            || !word.is_ascii()
            || !word.starts_with(|c: char| c.is_ascii_alphabetic())
            || self.programs.exists(word, ctx)
            || self.index.used(&[word]).0 >= TRUSTED
        {
            return None;
        }
        // Still being typed: anything that starts like this may be coming.
        let shell = ctx.place.shell;
        if done.is_none()
            && (word.len() < 3
                || starting(&programs, word).next().is_some()
                || own.iter().any(|name| name.starts_with(word))
                || builtins(shell).any(|name| name.starts_with(word)))
        {
            return None;
        }
        let built: HashSet<&str> = builtins(shell).collect();
        let names = programs.iter().chain(own.iter()).map(String::as_str);
        let names = names.chain(built.iter().copied()).filter(|name| !NEVER.contains(name));
        // Among thousands of programs some name is always close, so only the ones
        // that people type count: known here, built in, or used before.
        let meant = closest(word, names, |name| {
            let known = self.registry.commands.contains_key(name)
                || built.contains(name)
                || own.contains(name);
            self.index.used(&[name]).0 + if known { 5.0 } else { 0.0 }
        })?;
        Some((place(ctx, word, 0)?, meant.into()))
    }

    fn fix_subcommand(&self, ctx: &Context) -> Option<Fix> {
        let typing = !ctx.prefix.is_empty();
        let words: Vec<&str> =
            ctx.words.iter().chain(typing.then_some(&ctx.prefix)).map(String::as_str).collect();
        let (mut node, mut path) = (self.registry.get(ctx.command())?, vec![ctx.command()]);
        let mut rest = words.get(1..)?.iter().copied().enumerate();
        let (at, word) = loop {
            let (at, word) = rest.next()?;
            // The value of an option could look like a subcommand.
            if node.sub.is_empty() || word.starts_with('-') {
                return None;
            }
            match node.child(word) {
                Some(child) => node = child,
                None => break (at, word),
            }
            path.push(word);
        };
        let last = typing && at + 2 == words.len();
        path.truncate(2);
        let used = |name: &str| self.index.used(&[path.as_slice(), &[name]].concat()).0;
        if !node.args.is_empty()
            || word.len() < 3
            || !word.is_ascii()
            || last && node.sub.iter().any(|(name, _)| name.starts_with(word))
            || used(word) >= TRUSTED
            || self.is_extra(ctx, word)
        {
            return None;
        }
        let names = node.sub.iter().map(|(name, _)| name.as_str());
        let meant = closest(word, names, |name| used(name) + 1.0)?;
        let command = place(ctx, &ctx.words[0], 0)?;
        Some((place(ctx, word, command.end)?, meant.into()))
    }

    /// Subcommands somebody added: git-something in PATH, or an alias of git.
    fn is_extra(&self, ctx: &Context, word: &str) -> bool {
        if self.programs.has(&ctx.place.path, &format!("{}-{word}", ctx.command())) {
            return true;
        }
        if ctx.command() != "git" {
            return false;
        }
        let home = self.env.home();
        let mut files = vec![home.join(".gitconfig"), home.join(".config/git/config")];
        files.extend(git_folder(&ctx.place.cwd).map(|folder| folder.join("config")));
        files.iter().any(|file| {
            let text = read(file, 200_000);
            let mut names = text.lines().filter_map(|line| Some(line.split_once('=')?.0.trim()));
            names.any(|name| name.eq_ignore_ascii_case(word))
        })
    }

    /// The last part of the path after "cd", when nothing starts like it.
    fn fix_folder(&self, ctx: &Context) -> Option<Fix> {
        if ctx.words != ["cd"] || ctx.prefix.len() < 3 || ctx.prefix.ends_with('/') {
            return None;
        }
        let real = expand(&ctx.prefix, &ctx.place.cwd, self.env.home())?;
        if real.is_dir() {
            return None;
        }
        let typed = real.file_name()?.to_str()?.to_lowercase();
        let items = self.listing.read(real.parent().unwrap_or(Path::new("/")));
        let folders = items.iter().filter(|item| item.dir && printable(&item.name));
        let names: Vec<(String, &str)> =
            folders.map(|item| (item.name.to_lowercase(), item.name.as_str())).collect();
        if names.iter().any(|(low, _)| low.starts_with(&typed)) {
            return None;
        }
        let meant = closest(&typed, names.iter().map(|(low, _)| low.as_str()), |_| 1.0)?;
        let mut same = names.iter().filter(|(low, _)| low == meant);
        let (Some((_, name)), None) = (same.next(), same.next()) else { return None };
        let start = ctx.start + ctx.raw.rfind('/').map_or(0, |at| at + 1);
        Some((start..ctx.cursor, escape(name, ctx.place.shell, None) + "/"))
    }
}

/// Where a plain, unquoted word is in the current command.
fn place(ctx: &Context, word: &str, after: usize) -> Option<Range<usize>> {
    let tokens = tokenize(&ctx.buffer[..ctx.cursor], ctx.place.shell);
    let here = |token: &&super::tokenizer::Token| {
        token.kind == Token::Word && token.start >= ctx.segment.max(after) && token.raw == word
    };
    tokens.iter().find(here).map(|token| token.start..token.end)
}
