//! Put the sources, the ranking and the confidence together.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use super::candidate::{Candidate, Kind, Source};
use super::confidence::{confidence, rounded};
use super::context::{Context, Kind as Place};
use super::quoting::printable;
use super::ranking::{Ranker, Verdicts, order};
use crate::sources::commands::{self, Position, Registry};
use crate::sources::contextual::Contextual;
use crate::sources::filesystem::{self, Listing, expand, inspect};
use crate::sources::history::{self, HistoryIndex, age};
use crate::sources::programs::{self, Programs};
use crate::utils::config::Settings;
use crate::utils::env::Env;

/// Whole commands in the popup, so that they do not crowd out the rest.
pub const HISTORY_ROWS: usize = 3;

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64())
}

/// Everything needed to answer. It is shared by the threads that do the answering, and
/// no lock in it is held while the disk is read.
pub struct Engine {
    pub env: Env,
    pub settings: Settings,
    pub registry: Arc<Registry>,
    pub index: Arc<HistoryIndex>,
    pub listing: Listing,
    pub programs: Programs,
    contextual: Contextual,
    ranker: Ranker,
    /// What was accepted and dismissed, by the command line it would have made.
    pub feedback: Mutex<HashMap<String, Verdicts>>,
    /// The time, in seconds.
    pub clock: fn() -> f64,
}

impl Engine {
    pub fn new(settings: Settings, env: &Env) -> Engine {
        Engine {
            env: env.clone(),
            registry: Arc::new(Registry::load()),
            index: Arc::new(HistoryIndex::new(settings.max_entries)),
            listing: Listing::default(),
            programs: Programs::default(),
            contextual: Contextual::new(env),
            ranker: Ranker::new(settings.ranking),
            feedback: Mutex::default(),
            clock: now,
            settings,
        }
    }

    pub fn judge(&self, key: &str, accepted: bool) {
        let mut feedback = self.feedback.lock().unwrap();
        let count = feedback.entry(key.to_owned()).or_default();
        *(if accepted { &mut count.0 } else { &mut count.1 }) += 1.0;
    }

    fn gather(&self, ctx: &Context, position: &Position) -> Vec<Candidate> {
        let (mut out, now) = (Vec::new(), (self.clock)());
        history::lines(&self.index, ctx, now, &mut out);
        history::values(&self.index, ctx, position, now, &mut out);
        let past = out.len();
        commands::candidates(ctx, position, &mut out);
        self.contextual.candidates(ctx, position, &mut out);
        filesystem::candidates(&self.listing, self.env.home(), ctx, position, &mut out);
        programs::candidates(&self.programs, &self.registry, ctx, position, &mut out);
        self.add_usage(&mut out[past..], position, now);
        out
    }

    /// Let past use lift a known word: "status" after many a "git status".
    fn add_usage(&self, candidates: &mut [Candidate], position: &Position, now: f64) {
        let mut head: Vec<&str> = position.words.iter().take(2).map(String::as_str).collect();
        if head.is_empty() && position.wants != "executable" {
            return;
        }
        head.push("");
        for candidate in candidates {
            let word = candidate.text.trim_end_matches('/').split(", ").next().unwrap_or_default();
            *head.last_mut().unwrap() = word;
            let (count, last) = self.index.used(&head);
            if count > 0.0 {
                candidate.count = count;
                candidate.age = age(now, last);
            }
        }
    }

    /// Mark a past command that cannot work here: a program that is gone, or "cd" to a
    /// folder that does not exist.
    fn check(&self, candidate: &mut Candidate, ctx: &Context) {
        if candidate.source != Source::History {
            inspect(candidate);
            return;
        }
        let then = ctx.with_line(&candidate.buffer);
        let words = then.words.iter().chain([&then.prefix]).map(String::as_str);
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        let Some(command) = words.first() else { return };
        candidate.valid = self.programs.exists(command, ctx)
            && match words[..] {
                ["cd", folder] if folder != "-" => {
                    expand(folder, &ctx.place.cwd, self.env.home()).is_none_or(|path| path.is_dir())
                }
                _ => self.fix(&then).is_none(), // a typo from long ago is still a typo
            };
    }

    /// Rank, look closer at the best few, and rank again if that changed them.
    fn rank(&self, candidates: Vec<Candidate>, ctx: &Context, closer: usize) -> Vec<Candidate> {
        let mut ranked = {
            let feedback = self.feedback.lock().unwrap();
            let verdict = |key: &str| feedback.get(key).copied().unwrap_or_default();
            self.ranker.rank(candidates, verdict)
        };
        for candidate in ranked.iter_mut().take(closer) {
            let before = candidate.valid;
            self.check(candidate, ctx);
            if before && !candidate.valid {
                candidate.score *= 0.3;
            }
        }
        ranked.sort_by(order);
        ranked
    }

    /// The one prediction to show inline, or None when there is no good one.
    pub fn suggest(&self, ctx: &Context, dismissed: &[String]) -> Option<Candidate> {
        let line = ctx.buffer.as_str();
        let typed = line[ctx.segment..].trim_start().chars().count();
        if !ctx.at_end() || typed < self.settings.min_chars || !printable(line) {
            return None;
        }
        let refused = |key: &str| dismissed.iter().any(|refused| refused == key);
        if let Some(fix) = self.fix(ctx).filter(|fix| !refused(fix.key())) {
            return Some(fix);
        }
        let mut found = self.gather(ctx, &self.registry.locate(ctx));
        found.retain(|candidate| {
            // Inline text can only add to what is there, so everything else drops out.
            candidate.buffer.starts_with(line)
                && candidate.key() != line.trim_end()
                && candidate.cursor == candidate.buffer.len()
                // Turning down "echo hello world" turns down "echo hello" too.
                && !dismissed.iter().any(|refused| refused.starts_with(candidate.key()))
                && printable(&candidate.buffer)
        });
        let mut rivals: HashMap<Source, HashSet<String>> = HashMap::new();
        for candidate in found.iter().filter(|candidate| candidate.fits >= 0.9) {
            rivals.entry(candidate.source).or_default().insert(candidate.key().to_owned());
        }
        let letters = ctx.prefix.chars().count();
        let mut good = self.rank(found, ctx, 8);
        good.truncate(8);
        for candidate in &mut good {
            let rivals = rivals.get(&candidate.source).map_or(0, HashSet::len);
            candidate.confidence = confidence(candidate, rivals, letters);
        }
        good.retain(|candidate| candidate.confidence >= self.settings.min_confidence);
        // When "install" is the best next word and "install firefox" was run before,
        // show the longer one. It can still be taken word by word.
        let best = good.first()?;
        let longer = good.iter().skip(1).find(|candidate| {
            candidate.source == Source::History
                && candidate.valid
                && candidate.buffer.starts_with(&best.buffer)
        });
        Some(longer.unwrap_or(best).clone())
    }

    /// Everything worth listing in the popup, best first.
    pub fn complete(&self, ctx: &Context, native: Vec<Candidate>, limit: usize) -> Vec<Candidate> {
        if ctx.kind == Place::Nothing && !ctx.buffer[..ctx.cursor].trim().is_empty() {
            return Vec::new();
        }
        let position = self.registry.locate(ctx);
        let mut found = self.gather(ctx, &position);
        found.extend(native);
        let typed = ctx.buffer.trim_end();
        found.retain(|candidate| candidate.key() != typed && printable(&candidate.buffer));
        if found.iter().all(|candidate| candidate.kind == Kind::History)
            && !ctx.prefix.is_empty()
            && ctx.at_end()
            && ctx.quote.is_none()
            && self.finished(ctx, &position)
        {
            // "docker ps" is complete, so offer what can follow it.
            let after = ctx.with_line(&format!("{} ", ctx.buffer));
            let mut more = self.gather(&after, &self.registry.locate(&after));
            self.options_too(&after, &mut more);
            more.retain(|row| row.key() != typed && row.source != Source::History);
            found.append(&mut more);
        } else if position.wants.is_empty() || ctx.prefix.is_empty() {
            self.options_too(ctx, &mut found);
        }
        let mut rows = Vec::from_iter(self.fix(ctx));
        let mut lines = 0;
        for mut candidate in self.rank(found, ctx, 30) {
            if candidate.kind == Kind::History {
                lines += 1;
                if lines > HISTORY_ROWS || !candidate.valid {
                    continue;
                }
            }
            candidate.confidence = rounded(candidate.score);
            rows.push(candidate);
        }
        rows.truncate(limit);
        rows
    }

    fn finished(&self, ctx: &Context, position: &Position) -> bool {
        match (position.wants, position.node) {
            ("subcommand", Some(node)) => node.child(&ctx.prefix).is_some(),
            ("executable", _) => self.programs.exists(&ctx.prefix, ctx),
            _ => false,
        }
    }

    /// Options after a blank, listed below the arguments that belong there.
    fn options_too(&self, ctx: &Context, out: &mut Vec<Candidate>) {
        if !ctx.prefix.is_empty() || ctx.kind != Place::Argument {
            return;
        }
        let position = self.registry.locate(ctx);
        if position.wants != "text" {
            let start = out.len();
            commands::options(ctx, &position, 0.35, 0.35, out);
            self.add_usage(&mut out[start..], &position, (self.clock)());
        }
    }
}
