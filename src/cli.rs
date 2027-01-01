//! The xorez-hint command.

use std::fmt::Arguments;
use std::io::{IsTerminal, Write, stdin, stdout};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio, exit};
use std::thread::sleep;
use std::time::Duration;
use std::{env, fs};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};

use crate::communication::client::{Unavailable, ask};
use crate::communication::server::{Daemon, End, Refusal};
use crate::core::tokenizer::Shell;
use crate::integrations::{self, Integration, State};
use crate::utils::env::Env;
use crate::utils::paths::{Paths, make_private, short};
use crate::utils::platform::has_user_systemd;
use crate::utils::process::alone;
use crate::utils::signals::Signals;
use crate::utils::{config, log};
use crate::{VERSION, doctor, ui};

const UNIT: &str = "xorez-hint.service";
const YES: (&str, &str) = ("--yes", "do not ask");
const JSON: (&str, &str) = ("--json", "for scripts");
const BLESH: (&str, &str) = ("--blesh", "bash: also show grey text, with the included ble.sh");
const SHELL: (&str, &str) = ("--shell <fish|zsh|bash>", "only this shell; can be repeated");

/// Print a line. "xorez-hint doctor | head" closes the output early, which is no reason
/// to complain.
pub fn say(text: Arguments) {
    if writeln!(stdout(), "{text}").is_err() {
        exit(1);
    }
}

#[macro_export]
macro_rules! say {
    ($($part:tt)*) => { $crate::cli::say(format_args!($($part)*)) };
}

type Outcome = Result<i32, Unavailable>;

struct Order {
    name: &'static str,
    about: &'static str,
    /// What comes after the name, for those that need something.
    argument: &'static str,
    options: &'static [(&'static str, &'static str)],
    run: fn(&Given) -> Outcome,
}

const ORDERS: [Order; 15] = [
    Order {
        name: "setup",
        about: "Choose which shells use Xorez Hint",
        argument: "",
        options: &[SHELL, BLESH, ("--remove", "turn it off instead"), YES],
        run: setup,
    },
    Order {
        name: "doctor",
        about: "Find out what is wrong",
        argument: "",
        options: &[JSON],
        run: |given| Ok(doctor::run(given.env, given.has("--json"))),
    },
    Order {
        name: "status",
        about: "Show what the daemon is doing",
        argument: "",
        options: &[JSON],
        run: status,
    },
    Order { name: "start", about: "Start the daemon", argument: "", options: &[], run: start },
    Order { name: "stop", about: "Stop the daemon", argument: "", options: &[], run: stop },
    Order {
        name: "restart",
        about: "Stop and start the daemon",
        argument: "",
        options: &[],
        run: |given| Ok(if stop(given)? == 0 { start(given)? } else { 1 }),
    },
    Order {
        name: "reload",
        about: "Read the settings file again",
        argument: "",
        options: &[],
        run: reload,
    },
    Order {
        name: "refresh",
        about: "Look for new programs and files now",
        argument: "",
        options: &[],
        run: refresh,
    },
    Order {
        name: "privacy",
        about: "Stop or resume learning from what you run",
        argument: "<on|off|status>",
        options: &[],
        run: privacy,
    },
    Order {
        name: "import",
        about: "Add newer commands from the shells' history files",
        argument: "",
        options: &[],
        run: import,
    },
    Order {
        name: "clear",
        about: "Forget everything learned",
        argument: "",
        options: &[YES],
        run: clear,
    },
    Order {
        name: "explain",
        about: "Show how a line would be completed, and why",
        argument: "<line>",
        options: &[("--shell <fish|zsh|bash>", "as this shell would")],
        run: explain,
    },
    Order {
        name: "daemon",
        about: "Run the daemon in this terminal",
        argument: "",
        options: &[
            ("--verbose", "say more; never what you type"),
            ("--idle-exit", "stop after half an hour with no shells"),
        ],
        run: daemon,
    },
    Order {
        name: "uninstall",
        about: "Remove Xorez Hint",
        argument: "",
        options: &[YES, ("--purge", "also delete what was learned and the settings")],
        run: uninstall,
    },
    Order {
        name: "help",
        about: "Show this",
        argument: "",
        options: &[],
        run: |_| {
            say!("{}", usage());
            Ok(0)
        },
    },
];

/// The command line, taken apart.
struct Given<'a> {
    env: &'a Env,
    paths: Paths,
    flags: Vec<String>,
    shells: Vec<Shell>,
    argument: String,
}

impl Given<'_> {
    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|given| given == flag)
    }

    fn ask(&self, message: Value) -> Result<Value, Unavailable> {
        ask(&self.paths.socket(), message, Duration::from_secs(30))
    }

    fn running(&self) -> Option<Value> {
        let message = json!({"type": "status"});
        ask(&self.paths.socket(), message, Duration::from_secs(1)).ok()
    }

    fn short(&self, path: &Path) -> String {
        short(path, self.env)
    }

    /// Wait up to five seconds.
    fn wait(&self, done: impl Fn() -> bool) -> bool {
        (0..250).any(|_| {
            let done = done();
            if !done {
                sleep(Duration::from_millis(20));
            }
            done
        })
    }
}

fn usage() -> String {
    let mut text = String::from(
        "usage: xorez-hint <command> [options]\n\n\
         Command suggestions for the terminal you already use.\n\n",
    );
    for order in &ORDERS {
        text += &format!("    {:11}{}\n", order.name, order.about);
    }
    text + "\nTo see the options of a command: xorez-hint <command> --help\n\nPart of Xorez. Built by Khavish Auckaloo."
}

fn help(order: &Order) {
    let argument = if order.argument.is_empty() { "" } else { " " };
    say!("usage: xorez-hint {}{argument}{} [options]\n", order.name, order.argument);
    say!("{}\n", order.about);
    for (name, about) in order.options.iter().chain(&[("--help", "show this")]) {
        say!("    {name:26}{about}");
    }
}

pub fn main(env: &Env, arguments: &[String]) -> i32 {
    let Some((name, rest)) = arguments.split_first() else {
        say!("{}", usage());
        return 0;
    };
    let name = match name.as_str() {
        "--version" | "-V" => {
            say!("xorez-hint {VERSION}");
            return 0;
        }
        "--help" | "-h" => "help",
        name => name,
    };
    let Some(order) = ORDERS.iter().find(|order| order.name == name) else {
        eprintln!("xorez-hint: there is no command \"{name}\". See: xorez-hint --help");
        return 2;
    };
    if rest.iter().any(|word| word == "--help" || word == "-h") {
        help(order);
        return 0;
    }
    crate::migrate::run(env);
    let done = read(env, order, rest).map(|given| (order.run)(&given));
    match done {
        Ok(Ok(code)) => code,
        Ok(Err(_)) => {
            eprintln!("The daemon is not running. Start it with: xorez-hint start");
            1
        }
        Err(why) => {
            eprintln!("xorez-hint {name}: {why}. See: xorez-hint {name} --help");
            2
        }
    }
}

fn read<'a>(env: &'a Env, order: &Order, words: &[String]) -> Result<Given<'a>, String> {
    let paths = Paths::of(env);
    let mut given =
        Given { env, paths, flags: Vec::new(), shells: Vec::new(), argument: String::new() };
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let option = order.options.iter().find(|(name, _)| name.split(' ').next() == Some(word));
        match option {
            Some((name, _)) if name.contains('<') => {
                let shell = words.next().and_then(|name| Shell::from_name(name));
                given.shells.push(shell.ok_or("--shell takes fish, zsh or bash")?);
            }
            Some(_) => given.flags.push(word.clone()),
            None if !order.argument.is_empty() && given.argument.is_empty() => {
                given.argument.clone_from(word);
            }
            None => return Err(format!("\"{word}\" does not belong here")),
        }
    }
    if given.argument.is_empty() && !order.argument.is_empty() {
        return Err(format!("needs {}", order.argument));
    }
    Ok(given)
}

/// Ask a question. Nobody there, or no answer, means no.
fn confirm(question: &str, default: bool) -> bool {
    if !stdin().is_terminal() {
        return false;
    }
    let choices = if default { "Y/n" } else { "y/N" };
    let _ = write!(stdout(), "{question} [{choices}] ").and_then(|()| stdout().flush());
    let mut answer = String::new();
    match stdin().read_line(&mut answer) {
        Ok(0) | Err(_) => false,
        Ok(_) => match answer.trim().to_lowercase().as_str() {
            "" => default,
            answer => matches!(answer, "y" | "yes"),
        },
    }
}

// --- shells -------------------------------------------------------------------------

fn setup(given: &Given) -> Outcome {
    let (removing, yes) = (given.has("--remove"), given.has("--yes"));
    let interactive = stdin().is_terminal() && !yes;
    let mut wanted = given.shells.clone();
    if given.has("--blesh") && !wanted.contains(&Shell::Bash) {
        wanted.push(Shell::Bash);
    }
    if wanted.is_empty() && !interactive && !yes {
        eprintln!("Say which shell, for example: xorez-hint setup --shell fish");
        return Ok(2);
    }
    let mut good = true;
    for shell in integrations::all(given.env) {
        let named = wanted.contains(&shell.shell);
        if !named && !wanted.is_empty() {
            continue;
        }
        if removing {
            good &= remove(given, &shell);
        } else if shell.version().is_some() {
            good &= add(given, shell, interactive);
        } else if named {
            say!("{} is not installed.", shell.name());
            good = false;
        }
    }
    if good && !removing {
        if given.running().is_none() {
            start(given)?;
        }
        say!("Open a new terminal to use it. If something is off, run: xorez-hint doctor");
    }
    Ok(i32::from(!good))
}

fn add(given: &Given, mut shell: Integration, interactive: bool) -> bool {
    let (name, target) = (shell.name(), given.short(&shell.target()));
    let state = shell.state();
    match state {
        State::On => {
            if !shell.could_use_blesh() || !wants_blesh(given, interactive) {
                say!("{name}: already on");
                return true;
            }
            shell.blesh = true;
        }
        State::Broken => {
            say!("{name}: the Xorez Hint lines in {target} are damaged.");
            say!("  Delete everything from \"{}\"", integrations::BEGIN);
            say!("  to \"{}\", then run setup again.", integrations::END);
            return false;
        }
        State::Off | State::Outdated => {}
    }
    if interactive && state != State::On {
        let (major, minor) = shell.version().unwrap_or_default();
        say!("\n{name} {major}.{minor}");
        for feature in shell.features() {
            match feature.missing {
                None => say!("  yes {}", feature.name),
                Some(why) => say!("  no  {} ({why})", feature.name),
            }
        }
        shell.blesh |= shell.could_use_blesh() && wants_blesh(given, interactive);
        say!("  These lines go into {target}:");
        shell.block().lines().for_each(|line| say!("    {line}"));
        if !confirm(&format!("Turn on Xorez Hint in {name}?"), shell.shell == Shell::Fish) {
            say!("  Skipped.");
            return true;
        }
    }
    // Already asked, unless nobody is there to ask.
    shell.blesh |= given.has("--blesh") && shell.could_use_blesh();
    match shell.install() {
        Ok(Some(backup)) => say!("{name}: on (backup in {})", given.short(&backup)),
        Ok(None) => say!("{name}: on"),
        Err(error) => {
            say!("{name}: could not write {target}: {error}");
            return false;
        }
    }
    true
}

fn wants_blesh(given: &Given, interactive: bool) -> bool {
    if given.has("--blesh") || !interactive {
        return given.has("--blesh");
    }
    say!("  Bash cannot show grey text by itself. ble.sh can: it takes over the line you type");
    say!("  on, and comes with Xorez Hint. New terminals take about half a second longer to open.");
    confirm("Use ble.sh for grey text in bash?", true)
}

fn remove(given: &Given, shell: &Integration) -> bool {
    let name = shell.name();
    match shell.remove() {
        Ok(true) => say!("{name}: off, {} is as it was", given.short(&shell.target())),
        Ok(false) => say!("{name}: was not on"),
        Err(error) => {
            say!("{name}: {error}");
            return false;
        }
    }
    true
}

// --- the daemon ---------------------------------------------------------------------

fn systemctl(env: &Env, arguments: &[&str]) -> bool {
    let mut command = Command::new(env.which("systemctl").unwrap_or_default());
    command.arg("--user").args(arguments);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command.status().is_ok_and(|status| status.success())
}

fn has_unit(env: &Env) -> bool {
    has_user_systemd(env) && systemctl(env, &["cat", UNIT])
}

fn start(given: &Given) -> Outcome {
    if given.running().is_none() {
        if has_unit(given.env) {
            // Also from the next login on. Stop that with: systemctl --user disable
            for order in ["enable", "reset-failed", "restart"] {
                systemctl(given.env, &[order, UNIT]);
            }
        } else {
            let mut command = Command::new(&given.env.exe);
            command.args(["daemon", "--idle-exit"]).current_dir("/");
            command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            // If this fails, the wait below notices.
            let _ = alone(&mut command).spawn();
        }
        if !given.wait(|| given.running().is_some()) {
            eprintln!("The daemon did not start. Run \"xorez-hint daemon\" to see why.");
            return Ok(1);
        }
    }
    say!("The daemon is running.");
    Ok(0)
}

fn stop(given: &Given) -> Outcome {
    ui::window::stop(given.env);
    let Some(current) = given.running() else {
        say!("The daemon is not running.");
        return Ok(0);
    };
    let stopped = has_unit(given.env) && systemctl(given.env, &["stop", UNIT]);
    if !stopped || given.running().is_some() {
        let pid = current["pid"].as_i64().and_then(|pid| i32::try_from(pid).ok());
        if let Some(pid) = pid.filter(|pid| *pid > 1) {
            let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
        }
    }
    if !given.wait(|| given.running().is_none()) {
        eprintln!("The daemon did not stop.");
        return Ok(1);
    }
    say!("Stopped. Your shells work as they did before.");
    Ok(0)
}

fn daemon(given: &Given) -> Outcome {
    log::setup(given.has("--verbose"));
    let numbers = [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP, Signal::SIGUSR1];
    let opened = Signals::catch(&numbers).map_err(Refusal::from).and_then(|signals| {
        let mut daemon = Daemon::open(given.env, given.has("--idle-exit"))?;
        daemon.signals = Some(signals);
        Ok(daemon)
    });
    let end = match opened {
        Ok(mut daemon) => daemon.run(),
        Err(Refusal::Running) => {
            eprintln!("The daemon is already running.");
            return Ok(1);
        }
        Err(Refusal::Broken(why)) => {
            eprintln!("The daemon cannot start: {why}");
            return Ok(1);
        }
    };
    if end.is_ok_and(|end| end == End::Again) {
        // After an update the package sends SIGUSR1: carry on as the new version. The
        // process stays the same, so systemd does not notice a thing.
        #[cfg(coverage)]
        crate::keep_coverage();
        let error = Command::new(&given.env.exe).args(env::args_os().skip(1)).exec();
        eprintln!("The new version does not start: {error}");
        return Ok(1);
    }
    Ok(0)
}

fn reload(given: &Given) -> Outcome {
    given.ask(json!({"type": "reload"}))?;
    say!("Settings read.");
    for problem in config::load(&given.paths.config_file).1 {
        say!("  {problem}");
    }
    Ok(0)
}

fn refresh(given: &Given) -> Outcome {
    given.ask(json!({"type": "refresh"}))?;
    say!("Done.");
    Ok(0)
}

fn status(given: &Given) -> Outcome {
    let answer = given.ask(json!({"type": "status"}))?;
    if given.has("--json") {
        say!("{answer:#}");
        return Ok(0);
    }
    let minutes = answer["uptime"].as_u64().unwrap_or(0) / 60;
    let version = answer["version"].as_str().unwrap_or("?");
    say!("Xorez Hint {version}, running for {} h {} min", minutes / 60, minutes % 60);
    say!("  Open shells     {}", answer["sessions"]);
    say!("  Known commands  {}", answer["commands"]);
    say!("  Learning        {}", if answer["learning"] == true { "yes" } else { "no" });
    if !answer["typical_ms"].is_null() {
        let (answered, typical) = (&answer["answered"], &answer["typical_ms"]);
        say!("  Answers         {answered}, typically in {typical} ms");
    }
    Ok(0)
}

// --- your data ------------------------------------------------------------------------

fn privacy(given: &Given) -> Outcome {
    let marker = given.paths.private_marker();
    let done = match given.argument.as_str() {
        "on" => make_private(&given.paths.state).and_then(|()| fs::write(&marker, "")),
        "off" if marker.exists() => fs::remove_file(&marker),
        "off" | "status" => Ok(()),
        other => {
            eprintln!("xorez-hint privacy: \"{other}\" is not one of: on, off, status");
            return Ok(2);
        }
    };
    if let Err(error) = done {
        eprintln!("Nothing was changed: {error}");
        return Ok(1);
    }
    if marker.exists() {
        say!("Private: nothing you run is recorded.");
        say!("What was learned before is still used. To delete it: xorez-hint clear");
    } else if !config::load(&given.paths.config_file).0.learn {
        say!("Private: learning is turned off in config.toml.");
    } else {
        say!("Xorez Hint learns from the commands you run. Everything stays on this computer.");
    }
    Ok(0)
}

fn import(given: &Given) -> Outcome {
    say!("Added {} commands.", given.ask(json!({"type": "import"}))?["count"]);
    Ok(0)
}

fn clear(given: &Given) -> Outcome {
    let question = "Forget every command and choice Xorez Hint has learned? This cannot be undone.";
    if !given.has("--yes") && !confirm(question, false) {
        say!("Nothing was changed.");
        return Ok(1);
    }
    if given.running().is_some() {
        given.ask(json!({"type": "clear"}))?;
    } else {
        for tail in ["", "-wal", "-shm"] {
            delete(&given.paths.state.join(format!("xorez-hint.db{tail}")));
        }
    }
    say!("Forgotten. Your shells' own history files were not touched.");
    Ok(0)
}

fn explain(given: &Given) -> Outcome {
    let line = given.argument.as_str();
    let ask = |kind: &str| {
        given.ask(json!({
            "type": kind, "request_id": "explain", "buffer": line, "cursor": line.chars().count(),
            "cwd": cwd(), "shell": given.shells.first().copied().unwrap_or_default().name(),
            "path": given.env.get("PATH"), "native": true, "fixes": true, "limit": 15,
        }))
    };
    let (list, inline) = (ask("complete")?, ask("suggest")?);
    let text = |row: &Value, name: &str| row[name].as_str().unwrap_or_default().to_owned();
    let (fix, suffix) = (text(&inline, "fix"), text(&inline, "suffix"));
    if !fix.is_empty() {
        say!("Inline: {line} → {fix}");
    } else if !suffix.is_empty() {
        say!("Inline: {line}[{suffix}]  confidence {}", inline["confidence"]);
    } else {
        say!("Inline: nothing, no match is certain enough");
    }
    let rows: Vec<&Value> = list["suggestions"].as_array().into_iter().flatten().collect();
    if rows.is_empty() {
        say!("Popup:  nothing");
        return Ok(0);
    }
    let longest = rows.iter().map(|row| text(row, "text").chars().count()).max();
    let wide = longest.unwrap_or(0).min(36);
    say!("Popup:");
    for row in rows {
        let (name, kind, about) = (text(row, "text"), text(row, "kind"), text(row, "description"));
        let score = row["score"].as_f64().unwrap_or(0.0);
        say!("  {score:.2}  {name:wide$}  {kind:11} {about}");
    }
    Ok(0)
}

/// The folder we are in, or / when it was deleted.
pub fn cwd() -> String {
    let cwd = env::current_dir().ok().and_then(|path| path.into_os_string().into_string().ok());
    cwd.unwrap_or("/".into())
}

fn delete(path: &Path) {
    let done = match fs::symlink_metadata(path) {
        Ok(info) if info.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => return,
    };
    done.unwrap_or_else(|error| eprintln!("Could not delete {}: {error}", path.display()));
}

/// Turn everything off, then delete a copy that lives in the home folder. A package is
/// left to apt.
fn uninstall(given: &Given) -> Outcome {
    let yes = given.has("--yes");
    if !yes && !confirm("Remove Xorez Hint from your shells and stop it?", false) {
        say!("Nothing was changed.");
        return Ok(1);
    }
    let (env, paths) = (given.env, &given.paths);
    let mut good = true;
    for shell in integrations::all(env) {
        if shell.state() != State::Off {
            good &= remove(given, &shell);
        }
    }
    let systemd = has_user_systemd(env);
    if systemd {
        systemctl(env, &["disable", UNIT]);
    }
    stop(given)?;
    if env.exe.starts_with(&paths.data) {
        let unit = env.folder("XDG_CONFIG_HOME", ".config").join("systemd/user").join(UNIT);
        let link: PathBuf = env.home().join(".local/bin/xorez-hint");
        for path in [&unit, &link, &paths.data] {
            delete(path);
        }
        if systemd {
            systemctl(env, &["daemon-reload"]);
        }
        say!("Xorez Hint is removed.");
    } else {
        say!("To remove the package as well: sudo apt remove xorez-hint");
    }
    delete(&paths.runtime);
    if given.has("--purge") {
        delete(&paths.state);
        paths.config_file.parent().into_iter().for_each(delete);
        say!("What it learned and its settings are deleted.");
    } else if paths.state.exists() {
        say!(
            "What it learned is kept in {}. Delete that folder if you do not want it.",
            given.short(&paths.state)
        );
    }
    Ok(i32::from(!good))
}
