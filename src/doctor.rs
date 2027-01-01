//! xorez-hint doctor: check everything and say what to do about each problem.
//!
//! A problem stops something from working. A note is worth knowing, but may be fine.

use std::fs;
use std::io::{IsTerminal, stdout};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value, json};

use crate::communication::client::{Unavailable, ask};
use crate::communication::protocol;
use crate::core::tokenizer::Shell;
use crate::integrations::{self, END, Integration, State};
use crate::ui::window;
use crate::utils::config::{self, Renderer, Settings};
use crate::utils::env::Env;
use crate::utils::paths::{Paths, is_private};
use crate::utils::platform::{distribution, has_user_systemd, truecolor, window_id};
use crate::utils::process::{Stop, capture};
use crate::{VERSION, say};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Good,
    Note,
    Problem,
}

pub struct Row {
    pub level: Level,
    pub text: String,
    pub fix: String,
}

pub struct Report<'a> {
    env: &'a Env,
    paths: Paths,
    settings: Settings,
    problems: Vec<String>,
    pub sections: Vec<(&'static str, Vec<Row>)>,
}

/// Run a program for what it prints, or for its errors.
fn output(command: &mut Command, errors: bool) -> Option<(bool, String)> {
    let done = capture(command, errors, Duration::from_secs(10), &Stop::default()).ok()?;
    Some((done.good, done.text.trim().to_owned()))
}

impl Report<'_> {
    fn section(&mut self, title: &'static str) {
        self.sections.push((title, Vec::new()));
    }

    fn add(&mut self, level: Level, text: impl Into<String>, fix: impl Into<String>) {
        let (_, rows) = self.sections.last_mut().expect("a section comes first");
        rows.push(Row { level, text: text.into(), fix: fix.into() });
    }

    fn good(&mut self, text: impl Into<String>) {
        self.add(Level::Good, text, "");
    }

    fn note(&mut self, text: impl Into<String>, fix: impl Into<String>) {
        self.add(Level::Note, text, fix);
    }

    fn problem(&mut self, text: impl Into<String>, fix: impl Into<String>) {
        self.add(Level::Problem, text, fix);
    }

    fn count(&self, level: Level) -> usize {
        self.sections.iter().flat_map(|(_, rows)| rows).filter(|row| row.level == level).count()
    }

    fn dependencies(&mut self) {
        self.section("Dependencies");
        let program = window::program(self.env);
        let check = output(Command::new(&program).arg("--check"), false);
        if let Some((true, versions)) = check {
            self.good(format!("{versions} for the window popup"));
        } else {
            let (text, fix) = if program.exists() {
                let fix = "sudo apt install libgtk-4-1 libadwaita-1-0 librsvg2-common";
                (
                    "GTK 4 or libadwaita is missing, so the popup can only be drawn in the terminal",
                    fix,
                )
            } else {
                let fix = "sudo apt install libgtk-4-dev libadwaita-1-dev, then install it again";
                ("Built without the window, so the popup can only be drawn in the terminal", fix)
            };
            let needed = self.settings.renderer != Renderer::Terminal;
            self.add(if needed { Level::Problem } else { Level::Note }, text, fix);
        }
        if integrations::all(self.env).iter().all(|shell| shell.version().is_none()) {
            self.problem("No supported shell was found", "Install fish, zsh or bash");
        }
        if self.env.which("fish").is_some() {
            self.good("Completions of other commands come from fish");
        } else if self.env.system.join("usr/share/bash-completion").is_dir() {
            self.good("Completions of other commands come from bash-completion");
        } else {
            let text = "Only the commands Xorez Hint knows itself are completed";
            self.note(text, "sudo apt install bash-completion");
        }
    }

    fn daemon(&mut self) {
        self.section("Daemon");
        let folder = self.paths.runtime.clone();
        if folder.symlink_metadata().is_ok() && !is_private(&folder) {
            let folder = folder.display();
            let text = format!("{folder} can be opened by others, or belongs to somebody else");
            self.problem(text, format!("rm -r {folder}, then: xorez-hint restart"));
        }
        if self.env.get("XDG_RUNTIME_DIR").is_empty() {
            let fix = "Usual inside containers and after \"su\"; log in normally to set it";
            self.note("XDG_RUNTIME_DIR is not set, so /tmp is used instead", fix);
        }
        self.answers();
        self.unit();
    }

    fn answers(&mut self) {
        let address = self.paths.socket();
        let Ok(info) = fs::metadata(&address) else {
            return self.problem("The daemon is not running", "xorez-hint start");
        };
        let answer = match ask(&address, json!({"type": "status"}), Duration::from_secs(2)) {
            Ok(answer) => answer,
            Err(Unavailable::Refused) => {
                let text = "The daemon has stopped and left its socket behind";
                return self.problem(text, "xorez-hint start");
            }
            Err(Unavailable::Silent) => {
                let text = "The daemon is running but does not answer";
                return self.problem(text, "xorez-hint restart");
            }
            Err(Unavailable::Other(why)) => {
                let text = format!("Cannot connect to the daemon: {why}");
                return self.problem(text, "xorez-hint restart");
            }
        };
        let Some(version) = answer["version"].as_str() else {
            let text = "The daemon speaks another version of the protocol";
            return self.problem(text, "xorez-hint restart");
        };
        let shells = answer["sessions"].as_u64().unwrap_or(0);
        let many = if shells == 1 { "" } else { "s" };
        self.good(format!("Running, version {version}, {shells} open shell{many}"));
        if version != VERSION {
            let text = format!("The daemon is still version {version}, but {VERSION} is installed");
            self.problem(text, "xorez-hint restart");
        }
        if info.mode() & 0o077 != 0 {
            self.problem("Other users can reach the socket", "xorez-hint restart");
        }
        if let Some(typical) = answer["typical_ms"].as_f64() {
            let text = format!("Answers typically take {typical} ms");
            if typical > 50.0 {
                self.note(text, "Often a slow network folder in PATH");
            } else {
                self.good(text);
            }
        }
    }

    fn unit(&mut self) {
        if !has_user_systemd(self.env) {
            let text = "No systemd for your user here, so the daemon does not start at login";
            return self.note(text, "Shells still work; start it with: xorez-hint start");
        }
        let program = self.env.which("systemctl").unwrap_or_default();
        let is = |state: &str, wanted: &str| {
            let mut command = Command::new(&program);
            command.args(["--user", state, "xorez-hint.service"]);
            output(&mut command, false).is_some_and(|(_, text)| text == wanted)
        };
        let (enabled, failed) = (is("is-enabled", "enabled"), is("is-failed", "failed"));
        if enabled {
            self.good("Starts when you log in");
        } else {
            self.note("Does not start when you log in", "xorez-hint start");
        }
        if failed {
            let fix = "journalctl --user -u xorez-hint -n 20";
            self.problem("systemd gave up restarting the daemon", fix);
        }
    }

    fn shells(&mut self) {
        self.section("Shells");
        let env = self.env;
        let mut on = false;
        for shell in integrations::all(env) {
            on |= self.shell(&shell);
        }
        if !on {
            self.problem("Xorez Hint is not on in any shell", "xorez-hint setup");
        }
    }

    /// Returns whether it works there.
    fn shell(&mut self, shell: &Integration) -> bool {
        let (name, state) = (shell.name(), shell.state());
        let setup = format!("xorez-hint setup --shell {name}");
        let Some((major, minor)) = shell.version() else {
            if state != State::Off {
                let text = format!("{name} is not installed but Xorez Hint is on for it");
                self.note(text, format!("xorez-hint setup --remove --shell {name}"));
            }
            return false;
        };
        let name = format!("{name} {major}.{minor}");
        let (target, adapter) = (shell.target(), shell.adapter());
        let shown = target.display();
        match state {
            State::Off => self.note(format!("{name}: Xorez Hint is off"), setup),
            State::Broken => {
                let text = format!("{name}: the Xorez Hint lines in {shown} are damaged");
                self.problem(text, format!("Delete them by hand, then: {setup}"));
            }
            State::Outdated => {
                self.problem(
                    format!("{name}: {shown} points to another copy of Xorez Hint"),
                    setup,
                );
            }
            State::On if !adapter.is_file() => {
                let text = format!("{name}: {} is missing", adapter.display());
                self.problem(text, "Install Xorez Hint again");
            }
            State::On => match self.syntax(shell, &adapter) {
                Some(error) => {
                    let text = format!("{name}: the adapter does not load: {error}");
                    self.problem(text, "Install Xorez Hint again");
                }
                None => {
                    self.good(format!("{name}: on"));
                    for feature in shell.features() {
                        if let Some(why) = feature.missing {
                            let what = feature.name.to_lowercase();
                            self.note(format!("{name}: no {what}"), capital(why));
                        }
                    }
                    self.conflicts(shell.shell, &name, &target);
                    return true;
                }
            },
        }
        false
    }

    /// Let the shell read the adapter without running it, and see if it complains.
    fn syntax(&self, shell: &Integration, adapter: &Path) -> Option<String> {
        let mut command = Command::new(self.env.which(shell.name())?);
        match output(command.arg("-n").arg(adapter), true) {
            Some((true, _)) => None,
            Some((false, text)) => Some(text.lines().next().unwrap_or("?").to_owned()),
            None => Some("no answer".into()),
        }
    }

    /// Other lines in the same file that take the same keys.
    fn conflicts(&mut self, shell: Shell, name: &str, target: &Path) {
        let text = String::from_utf8_lossy(&fs::read(target).unwrap_or_default()).into_owned();
        let active = |text: &str, wanted: fn(&str) -> bool| {
            text.lines().any(|line| wanted(line.split('#').next().unwrap_or_default()))
        };
        if shell == Shell::Zsh && active(&text, |line| line.contains("zsh-autosuggestions")) {
            let fix = "It is paused while Xorez Hint runs, and comes back when Xorez Hint stops";
            self.note(format!("{name}: zsh-autosuggestions is also loaded"), fix);
        }
        let after = text.split(END).last().unwrap_or_default();
        let takes_tab = |line: &str| {
            line.contains("bind") && line.contains("\\t")
                || line.contains("ble.sh")
                || line.contains("fzf")
        };
        if shell == Shell::Bash && active(after, takes_tab) {
            let fix = "Move the Xorez Hint lines to the end of ~/.bashrc";
            self.problem(format!("{name}: something loaded after Xorez Hint changes Tab"), fix);
        }
    }

    fn terminal(&mut self) {
        self.section("This terminal");
        let kind = self.env.get("TERM").to_owned();
        if matches!(kind.as_str(), "" | "dumb" | "linux") {
            let fix = "Fine on a text console; use a terminal window for the full look";
            self.note(format!("TERM is \"{kind}\", which shows fewer colours"), fix);
        } else {
            let colour = if truecolor(self.env) { "full colour" } else { "256 colours" };
            self.good(format!("{kind}, {colour}"));
        }
        if self.settings.renderer == Renderer::Terminal {
            self.good("The popup is drawn in the terminal");
        } else if window_id(self.env).is_some() {
            self.good("The popup is a window next to the cursor");
        } else {
            let why = if self.env.get("WAYLAND_DISPLAY").is_empty() {
                "This terminal does not say which window it is"
            } else {
                "Wayland does not let a program place a window next to the cursor"
            };
            self.note("The popup is drawn in the terminal, not as a window", why);
        }
    }

    fn preferences(&mut self) {
        self.section("Settings");
        let path = self.paths.config_file.display().to_string();
        for problem in std::mem::take(&mut self.problems) {
            self.problem(problem, format!("Edit {path}"));
        }
        if self.count_here() == 0 {
            let exists = self.paths.config_file.exists();
            self.good(if exists { path } else { "No settings file; defaults are used".into() });
        }
    }

    fn count_here(&self) -> usize {
        self.sections.last().map_or(0, |(_, rows)| rows.len())
    }

    fn data(&mut self) {
        self.section("Your data");
        let path = self.paths.database();
        if let Ok(info) = fs::metadata(&path) {
            match count(&path) {
                Some(count) => {
                    self.good(format!("{count} commands known, {} KB", info.len() / 1024));
                }
                None => {
                    let fix = "xorez-hint restart puts it aside and starts a new one";
                    self.problem("The database is damaged", fix);
                }
            }
            if info.mode() & 0o077 != 0 {
                let fix = format!("chmod 600 {}", path.display());
                self.problem("Other users can read the database", fix);
            }
        } else {
            self.note("Nothing learned yet", "");
        }
        if self.paths.private_marker().exists() {
            self.note("Private: nothing new is learned", "xorez-hint privacy off");
        }
    }

    fn print_json(&self) {
        let level = |level| match level {
            Level::Good => "ok",
            Level::Note => "note",
            Level::Problem => "problem",
        };
        let mut sections = Map::new();
        for (title, rows) in &self.sections {
            let rows = rows
                .iter()
                .map(|row| json!({"level": level(row.level), "text": row.text, "fix": row.fix}));
            sections.insert((*title).into(), Value::Array(rows.collect()));
        }
        let (problems, notes) = (self.count(Level::Problem), self.count(Level::Note));
        let all = json!({
            "version": VERSION, "protocol": protocol::VERSION, "problems": problems,
            "notes": notes, "sections": sections,
        });
        say!("{all:#}");
    }

    fn print(&self) {
        let colour = stdout().is_terminal() && self.env.get("NO_COLOR").is_empty();
        say!("Xorez Hint {VERSION} on {}", distribution(self.env));
        for (title, rows) in &self.sections {
            say!("\n{title}");
            for row in rows {
                let (mark, code) = match row.level {
                    Level::Good => ('✓', 32),
                    Level::Note => ('·', 33),
                    Level::Problem => ('✗', 31),
                };
                if colour {
                    say!("  \x1b[{code}m{mark}\x1b[0m {}", row.text);
                } else {
                    say!("  {mark} {}", row.text);
                }
                if !row.fix.is_empty() {
                    say!("      {}", row.fix);
                }
            }
        }
        say!("\n{}", verdict(self.count(Level::Problem), self.count(Level::Note)));
    }
}

pub fn verdict(problems: usize, notes: usize) -> String {
    match (problems, notes) {
        (0, 0) => "Everything works.".into(),
        (0, _) => "Everything works. The dots are for your information.".into(),
        (1, _) => "1 problem to fix.".into(),
        (many, _) => format!("{many} problems to fix."),
    }
}

/// How many commands a database holds, or None if it is damaged.
fn count(path: &Path) -> Option<i64> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    db.busy_timeout(Duration::from_secs(2)).ok()?;
    let check: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0)).ok()?;
    let count = db.query_row("SELECT count(*) FROM commands", [], |row| row.get(0)).ok()?;
    (check == "ok").then_some(count)
}

fn capital(text: &str) -> String {
    let (first, rest) = text.split_at(text.len().min(1));
    first.to_uppercase() + rest
}

pub fn examine(env: &Env) -> Report<'_> {
    let paths = Paths::of(env);
    let (settings, problems) = config::load(&paths.config_file);
    let mut report = Report { env, paths, settings, problems, sections: Vec::new() };
    report.dependencies();
    report.daemon();
    report.shells();
    report.terminal();
    report.preferences();
    report.data();
    report
}

pub fn run(env: &Env, as_json: bool) -> i32 {
    let report = examine(env);
    if as_json {
        report.print_json()
    } else {
        report.print()
    }
    i32::from(report.count(Level::Problem) > 0)
}
