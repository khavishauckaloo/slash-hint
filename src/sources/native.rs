//! Completions the shells already have, for the many commands Slash Hint has no file
//! for.
//!
//! fish and bash-completion are asked in a separate process that is stopped when it
//! takes too long. The command line is handed over as an argument, never as code:
//! fish's "complete -C" and bash's COMP_WORDS exist for exactly this. Neither runs the
//! command being completed, though a completion script may call helpers of its own, the
//! same ones Tab would call in that shell.

use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::core::candidate::{Candidate, Kind, Source, fit, replace, replace_open};
use crate::core::context::{Context, Kind as Place};
use crate::core::quoting::{escape, is_plain, printable};
use crate::core::tokenizer::Shell;
use crate::utils::env::Env;
use crate::utils::process::{Stop, capture};

const FISH: &str = include_str!("native.fish");
const BASH: &str = include_str!("native.bash");

/// The value and its description.
pub type Row = (String, String);
type Rows = Arc<Vec<Row>>;
/// The line, the folder and PATH.
type Key = (String, String, String);

pub struct Native {
    env: Env,
    timeout: Duration,
    cache: Mutex<HashMap<Key, (Instant, Rows)>>,
}

const KEEP: usize = 100;
const FRESH: Duration = Duration::from_secs(10);
const MOST: usize = 400;

impl Native {
    pub fn new(env: &Env, timeout: Duration) -> Native {
        Native { env: env.clone(), timeout, cache: Mutex::default() }
    }

    /// fish first, because it describes what it offers.
    fn ways(&self, ctx: &Context, line: &str) -> Vec<Command> {
        let mut ways = Vec::new();
        if let Some(fish) = self.env.which("fish") {
            let mut command = Command::new(fish);
            command.args(["--no-config", "-c", FISH, "--", line, &ctx.place.cwd]);
            command.arg(self.env.home().join(".config/fish/completions"));
            ways.push(command);
        }
        if let Some(bash) = self.env.which("bash")
            && self.env.system.join("usr/share/bash-completion").is_dir()
        {
            let mut command = Command::new(bash);
            command.args(["--norc", "--noprofile", "-c", BASH, "slash-hint", &ctx.place.cwd, line]);
            command.args(&ctx.words).arg(&ctx.prefix);
            ways.push(command);
        }
        ways
    }

    /// What the shells offer for the current word.
    pub fn fetch(&self, ctx: &Context, stop: &Stop) -> Arc<Vec<Row>> {
        let right = matches!(ctx.kind, Place::Argument | Place::Option);
        if !right || ctx.words.is_empty() || ctx.quote.is_some() {
            return Arc::default();
        }
        // Some completion scripts "eval" the words they are given, so only plain ones
        // are passed on. Anything with a $, a quote, a bracket or a blank is not
        // completed here.
        let plain = |word: &String| word.chars().all(|c| is_plain(c) || c == '~');
        if !ctx.words.iter().chain([&ctx.prefix]).all(plain) {
            return Arc::default();
        }
        // Rebuild the line from the words, so that sudo and pipes are left out.
        let words = ctx.words.iter().chain([&ctx.prefix]);
        let line = words.map(|word| escape(word, Shell::Fish, None)).collect::<Vec<_>>().join(" ");
        let key = (line, ctx.place.cwd.clone(), ctx.place.path.clone());
        if let Some((when, rows)) = self.cache.lock().unwrap().get(&key)
            && when.elapsed() < FRESH
        {
            return rows.clone();
        }
        let answers = self.ways(ctx, &key.0).into_iter().map(|way| self.run(way, ctx, stop));
        let rows = Arc::new(answers.into_iter().find(|rows| !rows.is_empty()).unwrap_or_default());
        if !stop.stopped() {
            let mut cache = self.cache.lock().unwrap();
            if cache.len() >= KEEP {
                cache.clear();
            }
            cache.insert(key, (Instant::now(), rows.clone()));
        }
        rows
    }

    fn run(&self, mut command: Command, ctx: &Context, stop: &Stop) -> Vec<Row> {
        command.env_clear().env("TERM", "dumb").env("GIT_OPTIONAL_LOCKS", "0");
        let path = &ctx.place.path;
        command.env("PATH", if path.is_empty() { self.env.get("PATH") } else { path });
        for name in ["HOME", "USER", "LANG", "LC_ALL", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME"]
            .into_iter()
            .chain(["XDG_DATA_HOME", "XDG_CACHE_HOME"])
        {
            if !self.env.get(name).is_empty() {
                command.env(name, self.env.get(name));
            }
        }
        capture(&mut command, false, self.timeout, stop)
            .map_or(Vec::new(), |done| parse(&done.text))
    }
}

fn parse(text: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for line in text.lines().take(MOST) {
        let (value, about) = line.split_once('\t').unwrap_or((line, ""));
        let value = value.trim_end();
        let known = rows.iter().any(|(known, _)| known == value);
        if !value.is_empty() && !known && printable(value) && printable(about) {
            rows.push((value.into(), about.into()));
        }
    }
    rows
}

pub fn candidates(ctx: &Context, rows: &[Row], out: &mut Vec<Candidate>) {
    for (index, (value, about)) in rows.iter().enumerate() {
        let option = value.starts_with('-');
        if !ctx.prefix.is_empty() && option != ctx.prefix.starts_with('-') {
            continue;
        }
        let Some(fits) = fit(&ctx.prefix, value) else { continue };
        let folder = value.ends_with('/');
        let text = escape(&value.replace('\\', ""), ctx.place.shell, None);
        let open = folder || value.ends_with('=');
        let line = if open { replace_open(ctx, &text) } else { replace(ctx, &text) };
        let kind = if option {
            Kind::Option
        } else if folder {
            Kind::Directory
        } else if ctx.words.len() == 1 && !about.is_empty() {
            Kind::Subcommand
        } else {
            Kind::Argument
        };
        out.push(Candidate {
            description: about.clone(),
            fits,
            context: 0.85,
            quality: (0.75 - index as f64 / 500.0).max(0.4),
            ..Candidate::new(value, line, kind, Source::Shell)
        });
    }
}
