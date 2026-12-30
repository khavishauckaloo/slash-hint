//! Files and folders, from the one folder the current word points at.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::unistd::{AccessFlags, access};

use super::commands::Position;
use crate::core::candidate::{Candidate, Entry, Kind, Source, fit, replace, replace_open};
use crate::core::context::Context;
use crate::core::quoting::{escape, printable};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub dir: bool,
    pub link: bool,
}

struct Known {
    /// Device, number and time of change of the folder.
    stamp: (u64, u64, i128),
    items: Arc<Vec<Item>>,
    /// When it was read, or 0 if that was cut short.
    read: i128,
    used: u64,
}

#[derive(Default)]
struct Cache {
    folders: HashMap<PathBuf, Known>,
    clock: u64,
}

/// The entries of recently used folders. A folder's own time of change moves when a
/// file in it is added, removed or renamed, so that is what tells an old listing from
/// a current one.
pub struct Listing {
    cache: Mutex<Cache>,
    /// Folders kept.
    pub keep: usize,
    /// Entries read from one folder.
    pub most: usize,
    /// Time spent reading one folder.
    pub budget: Duration,
}

impl Default for Listing {
    fn default() -> Listing {
        let budget = Duration::from_millis(50);
        Listing { cache: Mutex::default(), keep: 64, most: 20_000, budget }
    }
}

const TICK: i128 = 50_000_000;

impl Listing {
    /// What is in a folder; nothing if it cannot be read.
    pub fn read(&self, folder: &Path) -> Arc<Vec<Item>> {
        let Ok(info) = fs::metadata(folder) else { return Arc::default() };
        let changed = i128::from(info.mtime()) * 1_000_000_000 + i128::from(info.mtime_nsec());
        let stamp = (info.dev(), info.ino(), changed);
        {
            let mut cache = self.cache.lock().unwrap();
            cache.clock += 1;
            let clock = cache.clock;
            // A change within the same clock tick would not move the time stamp.
            if let Some(known) = cache.folders.get_mut(folder)
                && known.stamp == stamp
                && known.read > changed + TICK
            {
                known.used = clock;
                return known.items.clone();
            }
        }
        let started = Instant::now();
        let Ok(entries) = fs::read_dir(folder) else { return Arc::default() };
        let (mut items, mut complete) = (Vec::new(), true);
        for entry in entries.flatten() {
            // A name that is not text cannot be put on a command line safely.
            if let Ok(name) = entry.file_name().into_string() {
                let kind = entry.file_type().ok();
                let link = kind.is_some_and(|kind| kind.is_symlink());
                let dir =
                    if link { entry.path().is_dir() } else { kind.is_some_and(|k| k.is_dir()) };
                items.push(Item { name, dir, link });
            }
            let slow = items.len() % 500 == 0 && started.elapsed() > self.budget;
            if items.len() >= self.most || slow {
                complete = false;
                break;
            }
        }
        let read = if complete { nanoseconds() } else { 0 };
        let items = Arc::new(items);
        let mut cache = self.cache.lock().unwrap();
        let used = cache.clock;
        cache.folders.insert(folder.into(), Known { stamp, items: items.clone(), read, used });
        if cache.folders.len() > self.keep {
            let oldest = cache.folders.iter().min_by_key(|(_, known)| known.used);
            let oldest = oldest.map(|(path, _)| path.clone()).unwrap_or_default();
            cache.folders.remove(&oldest);
        }
        items
    }

    pub fn clear(&self) {
        self.cache.lock().unwrap().folders.clear();
    }

    pub fn len(&self) -> usize {
        self.cache.lock().unwrap().folders.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn nanoseconds() -> i128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos() as i128)
}

/// The real path of what was typed, or None if only the shell can know it.
pub fn expand(value: &str, cwd: &str, home: &Path) -> Option<PathBuf> {
    if value == "~" {
        return Some(home.into());
    }
    if let Some(rest) = value.strip_prefix("~/").or(value.strip_prefix("$HOME/")) {
        return Some(home.join(rest.trim_start_matches('/')));
    }
    if value.starts_with('~') || value.contains('$') {
        return None;
    }
    Some(Path::new(cwd).join(value))
}

/// What the end of a line asks for, once the type is one for files.
struct Wanted<'a> {
    /// Only folders are offered.
    folders: bool,
    /// Any path at all, so folders are as good as files.
    any: bool,
    /// The endings asked for, or none for every file.
    endings: Vec<&'a str>,
    /// Files are only one of the possibilities here.
    weak: bool,
}

fn wanted<'a>(position: &Position<'a>, slash: bool) -> Option<Wanted<'a>> {
    let (kind, detail) = position.wants.split_once(':').unwrap_or((position.wants, ""));
    let endings: Vec<&str> = detail.split(',').filter(|ending| !ending.is_empty()).collect();
    let takes_paths = |args: &[String]| args.iter().any(|arg| arg == "path*");
    let (folders, any, weak) = match kind {
        "dir" => (true, false, false),
        "file" => (false, false, false),
        "path" => (false, true, false),
        "executable" if slash => (false, true, false), // ./scr
        "unknown" => (false, true, true),
        "branch" if position.node.is_some_and(|node| takes_paths(&node.args)) => {
            (false, true, true) // git checkout
        }
        _ => return None,
    };
    Some(Wanted { folders, any, endings, weak })
}

pub fn candidates(
    listing: &Listing,
    home: &Path,
    ctx: &Context,
    position: &Position,
    out: &mut Vec<Candidate>,
) {
    // In --file=par only "par" is the path.
    let after = |text: &'_ str| text.find('=').filter(|_| position.joined).map_or(0, |at| at + 1);
    let value = &ctx.prefix[after(&ctx.prefix)..];
    let (lead, raw) = ctx.raw.split_at(after(&ctx.raw));
    let Some(wanted) = wanted(position, value.contains('/')) else { return };
    if ctx.quote.is_some_and(|quote| !raw.starts_with(quote)) {
        return;
    }
    let (folder, typed) = value.split_at(value.rfind('/').map_or(0, |at| at + 1));
    let Some(real) = expand(folder, &ctx.place.cwd, home) else { return };
    // Keep what was typed up to the last slash, "~/" and quotes included.
    let quote = ctx.quote.map_or(String::new(), String::from);
    let head = raw.rfind('/').map_or(quote.as_str(), |at| &raw[..=at]);
    for item in listing.read(&real).iter() {
        let name = &item.name;
        if name.starts_with('.') && !typed.starts_with('.') || wanted.folders && !item.dir {
            continue;
        }
        let Some(fits) = fit(typed, name).filter(|_| printable(name)) else { continue };
        let ending = |ending: &&str| name.strip_suffix(ending).is_some_and(|n| n.ends_with('.'));
        let right = wanted.endings.is_empty() || wanted.endings.iter().any(ending);
        if !right && !item.dir {
            continue;
        }
        let mut context = if right { 0.95 } else { 0.6 };
        if wanted.weak {
            context -= 0.25;
        }
        if wanted.any && item.dir {
            context += 0.03;
        }
        let mut text = escape(name, ctx.place.shell, ctx.quote);
        if head.is_empty() && name.starts_with('-') {
            text.insert_str(0, "./"); // or the command would take it for an option
        }
        let (shown, line, kind) = if item.dir {
            let line = replace_open(ctx, &format!("{lead}{head}{text}/"));
            (format!("{name}/"), line, Kind::Directory)
        } else {
            (name.clone(), replace(ctx, &format!("{lead}{head}{text}{quote}")), Kind::File)
        };
        out.push(Candidate {
            description: if item.link { "Link".into() } else { String::new() },
            fits,
            context,
            quality: 0.6 - (name.len() as f64 / 100.0).min(0.3),
            entry: Some(Entry { path: real.join(name), dir: item.dir, link: item.link }),
            ..Candidate::new(&shown, line, kind, Source::Filesystem)
        });
    }
}

/// Fill in what needs another look at the disk. Only done for the few candidates
/// that are going to be shown.
pub fn inspect(candidate: &mut Candidate) {
    let Some(Entry { path, dir, link }) = &candidate.entry else { return };
    let mut bad = "";
    if *link && let Ok(target) = fs::read_link(path) {
        let target = target.to_string_lossy();
        let shown = if printable(&target) { &target } else { "" };
        candidate.description = format!("Link to {shown}").trim_end_matches(" to ").into();
        if !path.exists() {
            bad = "Broken link";
        }
    }
    let rights = if *dir { AccessFlags::R_OK | AccessFlags::X_OK } else { AccessFlags::R_OK };
    if bad.is_empty() && access(path, rights) == Err(nix::errno::Errno::EACCES) {
        bad = "No permission to open";
    }
    if !bad.is_empty() {
        candidate.description = bad.into();
        candidate.valid = false;
    } else if candidate.description.is_empty() {
        candidate.description = if *dir { "Folder".into() } else { size(path) };
    }
}

fn size(path: &Path) -> String {
    let Ok(info) = fs::metadata(path) else { return String::new() };
    if !info.is_file() {
        return "Special file".into();
    }
    let mut size = info.len() as f64;
    if size < 1000.0 {
        return format!("{size} bytes");
    }
    let mut unit = "";
    for next in ["KB", "MB", "GB"] {
        if !unit.is_empty() && size < 1000.0 {
            break;
        }
        size /= 1000.0;
        unit = next;
    }
    if size >= 10.0 { format!("{size:.0} {unit}") } else { format!("{size:.1} {unit}") }
}
