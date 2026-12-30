//! Values that depend on where you are: branches, hosts, services, scripts.
//!
//! They come from reading files. Nothing is run, with one exception: the package
//! names come from "apt-cache pkgnames", a fixed command.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use super::commands::{Position, split_joined};
use crate::core::candidate::{Candidate, Kind, Source, fit, replace};
use crate::core::context::Context;
use crate::core::quoting::{escape, printable};
use crate::utils::env::Env;
use crate::utils::paths::user;
use crate::utils::process::{Stop, capture};

/// A value and what it is.
pub type Value = (String, Cow<'static, str>);
type Values = Arc<Vec<Value>>;
type Stamp = Vec<Option<SystemTime>>;

/// More than this cannot be told apart in a list anyway.
const MOST: usize = 2000;

fn changed(files: &[PathBuf]) -> Stamp {
    files.iter().map(|file| fs::metadata(file).and_then(|info| info.modified()).ok()).collect()
}

/// A result that is kept until the files it came from change.
#[derive(Default)]
struct Cached(Mutex<Option<(Stamp, Values)>>);

impl Cached {
    fn get(&self, files: &[PathBuf], build: impl Fn() -> Vec<Value>) -> Values {
        let stamp = changed(files);
        if let Some((known, values)) = &*self.0.lock().unwrap()
            && *known == stamp
        {
            return values.clone();
        }
        let values = Arc::new(build());
        *self.0.lock().unwrap() = Some((stamp, values.clone()));
        values
    }
}

pub fn read(path: &Path, limit: u64) -> String {
    let mut data = Vec::new();
    let _ = File::open(path).map(|file| file.take(limit).read_to_end(&mut data));
    String::from_utf8_lossy(&data).into_owned()
}

const USUAL: u64 = 2_000_000;

// --- git ------------------------------------------------------------------------

/// The .git folder for a place, looking upwards. Nothing in it is executed.
pub fn git_folder(cwd: &str) -> Option<PathBuf> {
    let path = Path::new(cwd).ancestors().map(|dir| dir.join(".git")).find(|path| path.exists())?;
    if path.is_dir() {
        return Some(path);
    }
    // A worktree or submodule points elsewhere.
    let text = read(&path, 4096);
    let base = path.parent()?.join(text.strip_prefix("gitdir: ")?.trim());
    let common = read(&base.join("commondir"), 4096);
    Some(if common.is_empty() { base } else { base.join(common.trim()) })
}

const REFS: [(&str, &str); 3] =
    [("heads", "Branch"), ("tags", "Tag"), ("remotes", "Remote branch")];

pub fn branches(cwd: &str) -> Vec<Value> {
    let Some(base) = git_folder(cwd) else { return Vec::new() };
    let (mut found, mut seen) = (Vec::new(), HashSet::new());
    let mut add = |name: String, about: &'static str| {
        if !name.ends_with("/HEAD") && seen.insert(name.clone()) {
            found.push((name, Cow::Borrowed(about)));
        }
        seen.len() <= MOST
    };
    for (kind, about) in REFS {
        walk(&base.join("refs").join(kind), "", &mut |name| add(name, about));
    }
    for line in read(&base.join("packed-refs"), USUAL).lines() {
        let Some((_, name)) = line.split_once(" refs/") else { continue };
        for (kind, about) in REFS {
            if let Some(name) = name.strip_prefix(kind).and_then(|rest| rest.strip_prefix('/')) {
                add(name.into(), about);
            }
        }
    }
    // The current one comes last, because you are there already.
    let head = read(&base.join("HEAD"), 4096);
    let head = head.trim().trim_start_matches("ref: refs/heads/");
    if let Some(at) = found.iter().position(|(name, _)| name == head) {
        found.remove(at);
        found.push((head.into(), "Current branch".into()));
    }
    found
}

/// The files below a folder, by their path in it, until `add` has enough.
fn walk(folder: &Path, start: &str, add: &mut impl FnMut(String) -> bool) -> bool {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = format!("{start}{}", entry.file_name().to_string_lossy());
        let path = entry.path();
        let more = if path.is_dir() { walk(&path, &(name + "/"), add) } else { add(name) };
        if !more {
            return false;
        }
    }
    true
}

fn remotes(cwd: &str) -> Vec<Value> {
    let Some(base) = git_folder(cwd) else { return Vec::new() };
    let text = read(&base.join("config"), USUAL);
    let names =
        text.lines().filter_map(|line| line.strip_prefix("[remote \"")?.strip_suffix("\"]"));
    names.map(|name| (name.into(), "Remote".into())).collect()
}

// --- ssh ------------------------------------------------------------------------

/// Host names only. No other setting is kept, and key files are not opened.
fn ssh_hosts(home: &Path) -> Vec<Value> {
    let folder = home.join(".ssh");
    let (mut found, mut seen) = (Vec::new(), HashSet::new());
    let mut add = |name: &str, about: &'static str| {
        if !name.is_empty() && seen.insert(name.to_owned()) {
            found.push((name.to_owned(), Cow::Borrowed(about)));
        }
    };
    let (mut files, mut at) = (vec![folder.join("config")], 0);
    while at < files.len().min(20) {
        let text = read(&files[at], USUAL);
        for line in text.lines() {
            let line = line.replacen('=', " ", 1);
            let mut words = line.split_whitespace();
            match words.next().map(str::to_lowercase).as_deref() {
                Some("host") => words
                    .filter(|name| !name.contains(['*', '?', '!']))
                    .for_each(|name| add(name, "From your SSH settings")),
                Some("include") => {
                    for name in words {
                        let name = name.replacen('~', &home.to_string_lossy(), 1);
                        let pattern = folder.join(name);
                        let more = glob::glob(&pattern.to_string_lossy()).into_iter().flatten();
                        for path in more.flatten() {
                            if !files.contains(&path) {
                                files.push(path);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        at += 1;
    }
    for line in read(&folder.join("known_hosts"), USUAL).lines() {
        let names = line.split_whitespace().next().unwrap_or_default();
        if names.starts_with(['|', '#', '@']) {
            continue; // scrambled, a comment or a marker
        }
        for name in names.split(',') {
            let name = name.trim_start_matches('[');
            add(name.split("]:").next().unwrap_or(name), "Visited before");
        }
    }
    found
}

// --- systemd ----------------------------------------------------------------------

const UNIT_TYPES: [(&str, &str); 6] = [
    (".service", "Service"),
    (".timer", "Timer"),
    (".socket", "Socket"),
    (".target", "Target"),
    (".mount", "Mount"),
    (".path", "Path"),
];

fn units(folders: &[PathBuf]) -> Vec<Value> {
    let mut found = Vec::new();
    for entry in folders.iter().flat_map(fs::read_dir).flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = UNIT_TYPES.iter().find(|(ending, _)| name.ends_with(ending));
        if let Some((_, about)) = kind {
            found.push((name, Cow::Borrowed(*about)));
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

// --- packages ---------------------------------------------------------------------

/// A slow list, built in a thread the first time it is needed. Until it is ready
/// there are simply no suggestions from it.
struct Background {
    files: Vec<PathBuf>,
    state: Arc<Mutex<(Option<Stamp>, Values, bool)>>,
}

impl Background {
    fn new(files: Vec<PathBuf>) -> Background {
        Background { files, state: Arc::default() }
    }

    fn get(&self, about: &'static str, build: fn(&Env) -> Vec<String>, env: &Env) -> Values {
        let stamp = changed(&self.files);
        let mut state = self.state.lock().unwrap();
        let (known, values, running) = &mut *state;
        if known.as_ref() != Some(&stamp) && !*running {
            *running = true;
            let (state, env) = (self.state.clone(), env.clone());
            thread::spawn(move || {
                let mut names = build(&env);
                names.sort_unstable();
                names.dedup();
                let values = names.into_iter().map(|name| (name, about.into())).collect();
                *state.lock().unwrap() = (Some(stamp), Arc::new(values), false);
            });
        }
        values.clone()
    }
}

fn available(env: &Env) -> Vec<String> {
    let mut command = Command::new(env.which("apt-cache").unwrap_or_default());
    let limit = Duration::from_secs(10);
    let done = capture(command.arg("pkgnames"), false, limit, &Stop::default());
    done.map_or(Vec::new(), |done| done.text.split_whitespace().map(Into::into).collect())
}

fn installed(env: &Env) -> Vec<String> {
    let text = read(&env.system.join("var/lib/dpkg/status"), 50_000_000);
    let names = text.split("Package: ").filter_map(|part| {
        let (name, rest) = part.split_once('\n')?;
        let status = rest.lines().next()?.strip_prefix("Status: ")?;
        status.ends_with(" installed").then(|| name.to_owned())
    });
    names.collect()
}

// --- projects -----------------------------------------------------------------------

fn npm_scripts(cwd: &str) -> Vec<Value> {
    let mut files = Path::new(cwd).ancestors().map(|folder| folder.join("package.json"));
    let Some(path) = files.find(|path| path.is_file()) else { return Vec::new() };
    let data: serde_json::Value = serde_json::from_str(&read(&path, USUAL)).unwrap_or_default();
    let scripts = data["scripts"].as_object().into_iter().flatten();
    let shown = |line: &serde_json::Value| line.as_str().unwrap_or_default().to_owned().into();
    scripts.map(|(name, line)| (name.clone(), shown(line))).collect()
}

fn make_targets(cwd: &str) -> Vec<Value> {
    let files = ["GNUmakefile", "makefile", "Makefile"].map(|name| Path::new(cwd).join(name));
    let text = files.iter().map(|path| read(path, USUAL)).find(|text| !text.is_empty());
    let (mut found, mut seen) = (Vec::new(), HashSet::new());
    for line in text.unwrap_or_default().lines() {
        let Some((name, rest)) = line.split_once(':') else { continue };
        let name = name.trim_end();
        let good = |c: char| c.is_ascii_alphanumeric() || "_./-".contains(c);
        // "CC := gcc" is a variable.
        if name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name.chars().all(good)
            && !rest.trim_start_matches(':').starts_with('=')
            && seen.insert(name.to_owned())
        {
            found.push((name.into(), "Target".into()));
        }
    }
    found
}

pub const MODULES: [(&str, &str); 12] = [
    ("venv", "Create a virtual environment"),
    ("pip", "Python packages"),
    ("http.server", "Serve this folder"),
    ("json.tool", "Format JSON"),
    ("pytest", "Run tests"),
    ("unittest", "Run tests"),
    ("pdb", "Debug a program"),
    ("timeit", "Time a piece of code"),
    ("cProfile", "Profile a program"),
    ("compileall", "Compile a folder"),
    ("zipfile", "Work with zip files"),
    ("ensurepip", "Install pip"),
];

fn modules(cwd: &str) -> Vec<Value> {
    let known = MODULES.map(|(name, about)| (name.to_owned(), Cow::Borrowed(about)));
    let entries = fs::read_dir(cwd).into_iter().flatten().flatten();
    let own = entries.filter(|entry| entry.path().join("__main__.py").is_file());
    let own: BTreeSet<_> = own.filter_map(|entry| entry.file_name().into_string().ok()).collect();
    known.into_iter().chain(own.into_iter().map(|name| (name, "In this folder".into()))).collect()
}

fn users(env: &Env) -> Vec<Value> {
    let text = read(&env.system.join("etc/passwd"), USUAL);
    let rows = text.lines().filter_map(|line| {
        let mut parts = line.split(':');
        let (name, number) = (parts.next()?, parts.nth(1)?.parse::<u32>().ok()?);
        let about = if number == user() { "Your user" } else { "User" };
        (number == 0 || (1000..60000).contains(&number)).then(|| (name.into(), about.into()))
    });
    rows.collect()
}

// --- all of them ----------------------------------------------------------------------

pub struct Contextual {
    env: Env,
    hosts: Cached,
    system_units: Cached,
    user_units: Cached,
    available: Background,
    installed: Background,
}

impl Contextual {
    pub fn new(env: &Env) -> Contextual {
        let var = env.system.join("var");
        Contextual {
            env: env.clone(),
            hosts: Cached::default(),
            system_units: Cached::default(),
            user_units: Cached::default(),
            available: Background::new(vec![
                var.join("lib/apt/lists"),
                var.join("cache/apt/pkgcache.bin"),
            ]),
            installed: Background::new(vec![var.join("lib/dpkg/status")]),
        }
    }

    /// Everything of one type, or None if it is not a type from here.
    fn values(&self, wants: &str, ctx: &Context) -> Option<Values> {
        let cwd = ctx.place.cwd.as_str();
        Some(match wants {
            "branch" => Arc::new(branches(cwd)),
            "remote" => Arc::new(remotes(cwd)),
            "host" => self.hosts(ctx),
            "unit" => self.units(ctx),
            "package" => self.available.get("Package", available, &self.env),
            "installed" => self.installed.get("Installed package", installed, &self.env),
            "npm-script" => Arc::new(npm_scripts(cwd)),
            "make-target" => Arc::new(make_targets(cwd)),
            "module" => Arc::new(modules(cwd)),
            "user" => Arc::new(users(&self.env)),
            _ => return None,
        })
    }

    fn hosts(&self, ctx: &Context) -> Values {
        let folder = self.env.home().join(".ssh");
        let files = [folder.join("config"), folder.join("known_hosts")];
        let found = self.hosts.get(&files, || ssh_hosts(self.env.home()));
        let Some((user, _)) = ctx.prefix.split_once('@') else { return found };
        let own = found.iter().map(|(name, about)| (format!("{user}@{name}"), about.clone()));
        Arc::new(own.collect())
    }

    fn units(&self, ctx: &Context) -> Values {
        let system = |path: &str| self.env.system.join(path);
        if ctx.words.iter().any(|word| word == "--user" || word == "--user-unit") {
            let folders = [
                self.env.home().join(".config/systemd/user"),
                self.env.home().join(".local/share/systemd/user"),
                system("etc/systemd/user"),
                system("usr/lib/systemd/user"),
            ];
            return self.user_units.get(&folders, || units(&folders));
        }
        let folders = ["etc", "run", "usr/lib"].map(|base| system(base).join("systemd/system"));
        self.system_units.get(&folders, || units(&folders))
    }

    pub fn candidates(&self, ctx: &Context, position: &Position, out: &mut Vec<Candidate>) {
        let (lead, typed) = split_joined(ctx, position.joined);
        let Some(values) = self.values(position.wants, ctx) else { return };
        let kind = if position.wants == "host" { Kind::Host } else { Kind::Argument };
        let quote = ctx.quote.map_or(String::new(), String::from);
        let fitting = values.iter().enumerate().filter_map(|(index, (value, about))| {
            let good = printable(value) && !ctx.words.contains(value);
            fit(typed, value).filter(|_| good).map(|fits| (index, value, about, fits))
        });
        for (index, value, about, fits) in fitting.take(MOST) {
            // "ssh" names one unit; "ssh.service" is the full name of the same one.
            let short = if position.wants == "unit" { ".service" } else { "" };
            let text = value.strip_suffix(short).unwrap_or(value);
            let escaped = escape(text, ctx.place.shell, ctx.quote);
            let line = replace(ctx, &format!("{lead}{quote}{escaped}{quote}"));
            out.push(Candidate {
                description: if printable(about) { about.to_string() } else { String::new() },
                fits,
                context: 1.0,
                quality: (0.7 - index as f64 / 1000.0).max(0.4),
                ..Candidate::new(text, line, kind, Source::Contextual)
            });
        }
    }
}
