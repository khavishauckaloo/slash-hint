//! Commands that can be run: programs in PATH, builtins, aliases and functions.
//!
//! Programs are found by looking at folders. None of them is ever started.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::commands::{Position, Registry};
use crate::core::candidate::{Candidate, Kind, Source, fit, replace};
use crate::core::context::Context;
use crate::core::quoting::{escape, printable};
use crate::core::tokenizer::Shell;
use crate::utils::platform::is_program;

const COMMON: &str = "cd echo exit export read set source test true false type jobs fg bg wait \
    kill pwd command exec eval return trap ulimit umask alias history";
const BASH: &str = "bind builtin declare dirs disown enable help let local logout mapfile popd \
    pushd shopt unalias unset hash times";
const ZSH: &str = "autoload bindkey builtin declare dirs disown emulate hash local logout popd \
    print pushd rehash setopt typeset unalias unset unsetopt vared whence zle zmodload zstyle";
const FISH: &str = "abbr and argparse begin bind builtin commandline complete contains count emit \
    fish_add_path fish_config funced funcsave function functions math not or popd printf pushd \
    random set_color status string switch time";

pub fn builtins(shell: Shell) -> impl Iterator<Item = &'static str> {
    let own = match shell {
        Shell::Bash => BASH,
        Shell::Zsh => ZSH,
        Shell::Fish => FISH,
    };
    COMMON.split_whitespace().chain(own.split_whitespace())
}

type Names = Arc<Vec<String>>;
/// The folders of a PATH with their times of change.
type Stamp = Vec<(String, (i64, i64))>;

struct Known {
    checked: Instant,
    stamp: Stamp,
    names: Names,
}

#[derive(Default)]
struct Cache {
    folders: HashMap<String, ((i64, i64), Names)>,
    paths: HashMap<String, Known>,
}

/// The programs of each PATH, sorted. Folders are read again when they change, which
/// is checked every two seconds at most.
pub struct Programs {
    cache: Mutex<Cache>,
    pub check: Duration,
}

impl Default for Programs {
    fn default() -> Programs {
        Programs { cache: Mutex::default(), check: Duration::from_secs(2) }
    }
}

impl Programs {
    pub fn names(&self, path: &str) -> Names {
        let fresh = |known: &&Known| known.checked.elapsed() < self.check;
        if let Some(known) = self.cache.lock().unwrap().paths.get(path).filter(fresh) {
            return known.names.clone();
        }
        let mut stamp: Stamp = Vec::new();
        for folder in path.split(':').filter(|folder| folder.starts_with('/')) {
            if stamp.iter().all(|(known, _)| known != folder)
                && let Ok(info) = fs::metadata(folder)
            {
                stamp.push((folder.into(), (info.mtime(), info.mtime_nsec())));
            }
        }
        if let Some(known) = self.cache.lock().unwrap().paths.get_mut(path)
            && known.stamp == stamp
        {
            known.checked = Instant::now();
            return known.names.clone();
        }
        let mut all: Vec<String> = Vec::new();
        for (folder, changed) in &stamp {
            all.extend(self.folder(folder, *changed).iter().cloned());
        }
        all.sort_unstable();
        all.dedup();
        let names = Arc::new(all);
        let mut cache = self.cache.lock().unwrap();
        if cache.paths.len() >= 16 {
            cache.paths.clear(); // every virtual environment has its own PATH
        }
        let known = Known { checked: Instant::now(), stamp, names: names.clone() };
        cache.paths.insert(path.into(), known);
        names
    }

    fn folder(&self, folder: &str, changed: (i64, i64)) -> Names {
        if let Some((when, names)) = self.cache.lock().unwrap().folders.get(folder)
            && *when == changed
        {
            return names.clone();
        }
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let programs = entries.filter(|entry| is_program(&entry.path()));
        let names = programs.filter_map(|entry| entry.file_name().into_string().ok());
        let names = Arc::new(names.filter(|name| printable(name)).collect::<Vec<_>>());
        self.cache.lock().unwrap().folders.insert(folder.into(), (changed, names.clone()));
        names
    }

    pub fn has(&self, path: &str, name: &str) -> bool {
        self.names(path).binary_search_by(|known| known.as_str().cmp(name)).is_ok()
    }

    /// Whether the shell would find this command.
    pub fn exists(&self, command: &str, ctx: &Context) -> bool {
        command.contains('/') // checked with the other paths
            || ctx.place.names.contains(command)
            || builtins(ctx.place.shell).any(|name| name == command)
            || self.has(&ctx.place.path, command)
    }

    /// How many PATHs are remembered.
    pub fn len(&self) -> usize {
        self.cache.lock().unwrap().paths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn refresh(&self) {
        *self.cache.lock().unwrap() = Cache::default();
    }
}

/// The names in a sorted list that start like this.
pub fn starting<'a>(names: &'a [String], prefix: &'a str) -> impl Iterator<Item = &'a String> {
    let at = names.partition_point(|name| name.as_str() < prefix);
    names[at..].iter().take_while(move |name| name.starts_with(prefix))
}

pub fn candidates(
    programs: &Programs,
    registry: &Registry,
    ctx: &Context,
    position: &Position,
    out: &mut Vec<Candidate>,
) {
    let typed = ctx.prefix.as_str();
    if position.wants != "executable" || typed.is_empty() || typed.contains('/') {
        return;
    }
    if ctx.quote.is_some() {
        return;
    }
    // Later ones win: an alias hides the program of the same name.
    let mut found: HashMap<String, String> = HashMap::new();
    let names = programs.names(&ctx.place.path);
    // Only the start of a name counts here; thousands of programs would otherwise
    // match in the middle.
    for prefix in [typed, &typed.to_lowercase()] {
        found.extend(starting(&names, prefix).map(|name| (name.clone(), "Program".into())));
    }
    let shell = ctx.place.shell;
    for name in builtins(shell).filter(|name| name.starts_with(typed)) {
        found.insert(name.into(), format!("Built into {}", shell.name()));
    }
    for name in ctx.place.names.iter().filter(|name| name.starts_with(typed) && printable(name)) {
        found.insert(name.clone(), "Alias or function".into());
    }
    for (name, about) in found {
        let node = registry.get(&name);
        let known = node.is_some() || about.starts_with("Built");
        let kind = if known { Kind::Command } else { Kind::Executable };
        let described = node.map(|node| node.description.clone()).filter(|text| !text.is_empty());
        out.push(Candidate {
            description: described.unwrap_or(about),
            fits: fit(typed, &name).unwrap_or(0.8),
            context: 0.9,
            quality: if node.is_some() {
                0.75
            } else if name.len() < 12 {
                0.35
            } else {
                0.2
            },
            ..Candidate::new(
                &name,
                replace(ctx, &escape(&name, shell, None)),
                kind,
                Source::Executables,
            )
        });
    }
}
