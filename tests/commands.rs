//! The slash-hint command and its checks, with the parts of the system that a test machine
//! does not have replaced.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};
use slash_hint::VERSION;
use slash_hint::doctor::{examine, verdict};
use slash_hint::integrations::{self, BEGIN, END, Integration, State};
use slash_hint::utils::env::Env;

use crate::support::{ENTER, Reply, Sandbox, Terminal, install, make_program, pretend, wait_until};

/// A machine with these shells only. They answer with a version and nothing else.
fn with_shells(shells: &[(&str, &str)]) -> Sandbox {
    let mut sandbox = Sandbox::new();
    sandbox.only(&["sh", "sleep"]);
    for (name, version) in shells {
        sandbox.fake(name, &format!("echo {name} {version}"));
    }
    sandbox
}

/// A systemctl that writes down what it is asked and starts the daemon when told to.
fn systemd(sandbox: &Sandbox, more: &str) {
    fs::create_dir(sandbox.base().join("run/systemd")).unwrap();
    let start = format!("{} daemon >/dev/null 2>&1 &", sandbox.program.display());
    let script =
        format!("echo \"$@\" >>\"$HOME/asked\"\ncase $2 in\nrestart) {start} ;;\n{more}\nesac");
    sandbox.fake("systemctl", &script);
}

/// Run a command in a terminal and answer its questions.
fn answer(sandbox: &Sandbox, words: &[&str], answers: &[(&str, &str)]) -> (Option<i32>, String) {
    let mut t = Terminal::open(sandbox.command(words), 60, 100);
    for (question, answer) in answers {
        t.see_text(question);
        t.send(answer);
        t.settle();
    }
    let code = t.wait();
    t.settle();
    (code, t.text())
}

// --- the command line ----------------------------------------------------------------------

#[test]
fn help_and_mistakes() {
    let sandbox = Sandbox::new();
    for words in [&[][..], &["--help"], &["-h"], &["help"]] {
        sandbox.run(words).says(0, &["usage: slash-hint", "    setup      Choose which"]);
    }
    sandbox.run(&["--version"]).says(0, &[&format!("slash-hint {VERSION}\n")]);
    sandbox.run(&["setup", "--help"]).says(0, &["--shell <fish|zsh|bash>", "--remove", "--help"]);
    sandbox.run(&["explain", "-h"]).says(0, &["usage: slash-hint explain <line> [options]"]);
    sandbox.run(&["fly"]).says(2, &["there is no command \"fly\""]);
    sandbox.run(&["status", "--fast"]).says(2, &["\"--fast\" does not belong here"]);
    sandbox.run(&["setup", "--shell", "tcsh"]).says(2, &["--shell takes fish, zsh or bash"]);
    sandbox.run(&["setup", "--shell"]).says(2, &["--shell takes fish, zsh or bash"]);
    sandbox.run(&["explain"]).says(2, &["needs <line>"]);
    sandbox.run(&["privacy", "maybe"]).says(2, &["is not one of"]);
    for command in ["status", "reload", "refresh", "import"] {
        sandbox.run(&[command]).says(1, &["slash-hint start"]);
    }
}

#[test]
fn closing_its_output_and_interrupting_it() {
    let sandbox = Sandbox::new();
    let mut command = sandbox.command(&["help"]);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let done = command.stdout(writer).output().unwrap();
    assert_eq!((done.status.code(), done.stderr.len()), (Some(1), 0));
    let mut t = Terminal::open(sandbox.command(&["clear"]), 24, 100);
    t.see_text("[y/N]");
    kill(Pid::from_raw(t.child.id() as i32), Signal::SIGINT).unwrap();
    assert_eq!(t.wait(), None); // ended by the signal
}

// --- setup ------------------------------------------------------------------------------------

#[test]
fn setup_asks_for_each_shell() {
    let sandbox = with_shells(&[("fish", "3.7"), ("zsh", "5.9")]);
    let questions = [("in fish? [Y/n]", ENTER), ("in zsh? [y/N]", "what\r")];
    let (code, text) = answer(&sandbox, &["setup"], &questions);
    assert_eq!(code, Some(0), "{text}");
    for part in
        ["fish: on", "Skipped.", "needs fish 4.0", BEGIN, "yes Tab popup", "Open a new terminal"]
    {
        assert!(text.contains(part), "{part} in {text}");
    }
    let env = sandbox.env();
    let states = integrations::all(&env).map(|shell| shell.state());
    assert_eq!(states, [State::On, State::Off, State::Off]);
}

#[test]
fn no_answer_means_no() {
    let sandbox = with_shells(&[("fish", "4.2")]);
    let (code, text) = answer(&sandbox, &["setup"], &[("[Y/n]", "\x04")]);
    assert!(code == Some(0) && text.contains("Skipped."), "{text}");
}

#[test]
fn setup_says_what_is_in_the_way() {
    let mut sandbox = with_shells(&[("bash", "5.2")]);
    sandbox.run(&["setup"]).says(2, &["Say which shell"]);
    sandbox.run(&["setup", "--shell", "zsh"]).says(1, &["zsh is not installed"]);
    sandbox.write(".bashrc", &format!("{BEGIN}\n"));
    sandbox.run(&["setup", "--shell", "bash"]).says(1, &["are damaged", END]);
    let remove = ["setup", "--remove", "--shell", "bash"];
    sandbox.run(&remove).says(1, &["remove its lines by hand"]);
    fs::remove_file(sandbox.path(".bashrc")).unwrap();
    fs::create_dir(sandbox.path(".bashrc")).unwrap();
    sandbox.run(&["setup", "--yes"]).says(1, &["could not write ~/.bashrc"]);
    // A folder that cannot be made.
    let file = sandbox.write("file", "");
    sandbox.vars.insert("XDG_CONFIG_HOME".into(), file.to_str().unwrap().into());
    sandbox.fake("fish", "echo fish 4.2");
    let shown = format!("could not write {}", "~/file/fish/conf.d/slash-hint.fish");
    sandbox.run(&["setup", "--shell", "fish"]).says(1, &[&shown]);
}

#[test]
fn setup_twice_and_back() {
    let sandbox = with_shells(&[("bash", "5.2")]);
    sandbox.write(".bashrc", "mine\n");
    let on = ["setup", "--shell", "bash"];
    sandbox.run(&on).says(0, &["bash: on (backup in ~/.local/state", "The daemon is running."]);
    sandbox.run(&on).says(0, &["bash: already on"]);
    let off = ["setup", "--remove", "--shell", "bash"];
    sandbox.run(&off).says(0, &["bash: off, ~/.bashrc is as it was"]);
    sandbox.run(&off).says(0, &["bash: was not on"]);
    assert_eq!(sandbox.read(".bashrc"), "mine\n");
}

const PLAIN: &str = "/adapter.bash'; fi";
const WITH_BLESH: &str = "/adapter.bash' blesh; fi";
const ASKED: &str = "Use ble.sh for grey text in bash? [Y/n]";

#[test]
fn setup_offers_ble_sh_for_bash() {
    let sandbox = with_shells(&[("bash", "5.2")]);
    sandbox.write(".bashrc", "mine\n");
    let turn_on = ("in bash? [y/N]", "y\r");
    // Bash without it.
    let (code, text) = answer(&sandbox, &["setup"], &[(ASKED, "n\r"), turn_on]);
    assert!(code == Some(0) && text.contains("bash: on"), "{text}");
    assert!(sandbox.read(".bashrc").contains(PLAIN));
    // Setup again: still no, then yes. The rest is on already and not asked again.
    let (_, text) = answer(&sandbox, &["setup"], &[(ASKED, "n\r")]);
    assert!(text.contains("bash: already on"), "{text}");
    let (code, text) = answer(&sandbox, &["setup"], &[(ASKED, ENTER)]);
    assert!(code == Some(0) && text.contains("bash: on (backup"), "{text}");
    assert!(sandbox.read(".bashrc").contains(WITH_BLESH));
    let (_, text) = answer(&sandbox, &["setup"], &[]);
    assert!(text.contains("bash: already on"), "{text}");
    sandbox.run(&["setup", "--remove", "--shell", "bash"]).says(0, &["as it was"]);
    assert_eq!(sandbox.read(".bashrc"), "mine\n");
    // All at once from the start.
    let (_, text) = answer(&sandbox, &["setup"], &[(ASKED, ENTER), turn_on]);
    // Long lines are broken where the screen ends, wherever that is.
    let shown = text.replace(['\r', '\n'], "");
    assert!(shown.contains(WITH_BLESH), "{text}");
    assert!(sandbox.read(".bashrc").contains(WITH_BLESH));
}

#[test]
fn ble_sh_without_questions() {
    let sandbox = with_shells(&[("bash", "5.2"), ("zsh", "5.9")]);
    sandbox.run(&["setup", "--yes", "--shell", "bash"]).says(0, &["bash: on"]);
    assert!(sandbox.read(".bashrc").contains(PLAIN));
    // It means bash, so the other shells are left alone.
    sandbox.run(&["setup", "--blesh"]).says(0, &["bash: on"]);
    assert!(sandbox.read(".bashrc").contains(WITH_BLESH) && !sandbox.path(".zshrc").exists());
    sandbox.run(&["setup", "--blesh"]).says(0, &["bash: already on"]);
    // An older copy that moved keeps the choice.
    let moved = sandbox.read(".bashrc").replace("/adapter.", "/old/adapter.");
    sandbox.write(".bashrc", &moved);
    sandbox.run(&["setup", "--shell", "bash"]).says(0, &["bash: on"]);
    assert!(sandbox.read(".bashrc").contains(WITH_BLESH));
    sandbox.run(&["setup", "--remove", "--shell", "bash"]).says(0, &["bash: off"]);
    sandbox.run(&["setup", "--shell", "bash", "--blesh"]).says(0, &["bash: on"]);
    assert!(sandbox.read(".bashrc").contains(WITH_BLESH));
}

#[test]
fn removing_gives_back_the_same_file() {
    let befores: [Option<&[u8]>; 7] = [
        None,
        Some(b""),
        Some(b"x=1"),
        Some(b"x=1\n"),
        Some(b"x=1\n\n\n"),
        Some(b"# \xc3\xa9\r\nx=1\n"),
        Some(b"old='\xe9'\n"), // not UTF-8
    ];
    for before in befores {
        let sandbox = Sandbox::new();
        let env = sandbox.env();
        for shell in integrations::all(&env) {
            let path = shell.target();
            if let Some(before) = before {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, before).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
            }
            for _ in 0..2 {
                shell.install().unwrap(); // setting up twice adds it once
                let text = fs::read(&path).unwrap();
                assert!(text.starts_with(before.unwrap_or_default()));
                assert_eq!(String::from_utf8_lossy(&text).matches(BEGIN).count(), 1);
                assert_eq!(shell.state(), State::On);
            }
            assert!(shell.remove().unwrap() && !shell.remove().unwrap());
            match before {
                None | Some(b"") => assert!(!path.exists()),
                Some(before) => {
                    assert_eq!(fs::read(&path).unwrap(), before);
                    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
                }
            }
        }
    }
}

#[test]
fn a_link_stays_a_link_and_a_quote_is_no_problem() {
    let mut sandbox = Sandbox::new();
    let moved = sandbox.base().join("it's here");
    install(&moved);
    sandbox.program = moved.join("bin/slash-hint");
    let real = sandbox.write("dotfiles/bashrc", "mine\n");
    symlink(&real, sandbox.path(".bashrc")).unwrap();
    sandbox.run(&["setup", "--shell", "bash"]).says(0, &["bash: on"]);
    assert!(sandbox.path(".bashrc").is_symlink());
    assert!(sandbox.read("dotfiles/bashrc").contains(r"it'\''s here"));
    let env = sandbox.env();
    assert!(integrations::all(&env)[0].block().contains(r"it\'s here"));
}

fn missing(shell: &Integration) -> [bool; 3] {
    shell.features().map(|feature| feature.missing.is_some())
}

#[test]
fn what_each_shell_can_do() {
    let old = with_shells(&[("fish", "3.7"), ("zsh", "5.2"), ("bash", "4.2")]).env();
    let [fish, zsh, bash] = integrations::all(&old);
    assert_eq!(missing(&fish), [false, true, false]);
    assert_eq!((missing(&zsh), missing(&bash)), ([true; 3], [true; 3]));
    let sandbox = with_shells(&[("fish", "4.2"), ("zsh", "5.9"), ("bash", "5.2")]);
    let new = sandbox.env();
    let [fish, zsh, bash] = integrations::all(&new);
    assert_eq!((missing(&fish), missing(&zsh)), ([false; 3], [false; 3]));
    assert_eq!(missing(&bash), [false, true, false]);
    // One that is mentioned but not loaded is no help.
    sandbox.write(".bashrc", "# source ble.sh\n");
    assert_eq!(missing(&bash), [false, true, false]);
    sandbox.write(".bashrc", "source ~/blesh/ble.sh\n");
    assert_eq!((missing(&bash), bash.could_use_blesh()), ([false; 3], false));
    // One without its modules.
    sandbox.fake("zsh", "[ \"$1\" = --version ] && echo zsh 5.9");
    assert_eq!(missing(&zsh), [false, true, true]);
}

// --- the daemon -------------------------------------------------------------------------------

#[test]
fn start_stop_and_restart() {
    let sandbox = Sandbox::new();
    sandbox.run(&["stop"]).says(0, &["is not running"]);
    sandbox.run(&["start"]).says(0, &["The daemon is running."]);
    sandbox.run(&["start"]).says(0, &["The daemon is running."]);
    let pid = sandbox.ask(Value::Null).unwrap()["pid"].clone();
    sandbox.run(&["restart"]).says(0, &["Stopped", "The daemon is running."]);
    assert_ne!(sandbox.ask(Value::Null).unwrap()["pid"], pid);
    sandbox.run(&["stop"]).says(0, &["Your shells work as they did before"]);
}

#[test]
fn start_uses_systemd() {
    let sandbox = Sandbox::new();
    systemd(&sandbox, "");
    sandbox.run(&["start"]).says(0, &["The daemon is running."]);
    let asked = sandbox.read("asked").replace("--user ", "").replace(" slash-hint.service", "");
    assert_eq!(asked, "cat\nenable\nreset-failed\nrestart\n");
    // It is stopped even if systemd says so without doing it.
    sandbox.run(&["stop"]).says(0, &["Stopped."]);
    sandbox.run(&["start"]).says(0, &["The daemon is running."]);
    let pid = sandbox.ask(Value::Null).unwrap()["pid"].to_string();
    sandbox.fake("systemctl", &format!("[ $2 = stop ] && kill {pid} && sleep 1; exit 0"));
    sandbox.run(&["stop"]).says(0, &["Stopped."]);
}

#[test]
fn a_daemon_that_does_not_start_or_stop() {
    let mut sandbox = Sandbox::new();
    let state = sandbox.write("state", "");
    sandbox.vars.insert("XDG_STATE_HOME".into(), state.to_str().unwrap().into());
    sandbox.run(&["start"]).says(1, &["did not start"]);
    sandbox.run(&["daemon"]).says(1, &["cannot start"]);
    let status = || Reply::Say(json!({"type": "status", "pid": 0}));
    let _told = pretend(&sandbox.paths().socket(), vec![status()]);
    sandbox.run(&["stop"]).says(1, &["did not stop"]);
    sandbox.run(&["restart"]).says(1, &["did not stop"]);
}

#[test]
fn a_new_version_that_does_not_start() {
    let mut sandbox = Sandbox::new();
    let moved = sandbox.base().join("moved");
    install(&moved);
    sandbox.program = moved.join("bin/slash-hint");
    sandbox.start();
    fs::remove_file(&sandbox.program).unwrap();
    sandbox.signal(Signal::SIGUSR1);
    let code = sandbox.daemon.take().unwrap().wait().unwrap().code();
    assert_eq!(code, Some(1));
    assert!(sandbox.log().contains("The new version does not start"));
}

// --- asking the daemon ------------------------------------------------------------------------

#[test]
fn status_reload_refresh_and_import() {
    let sandbox = Sandbox::started();
    let done = sandbox.run(&["status"]);
    done.says(0, &["running for 0 h 0 min", "Known commands  5", "Learning        yes"]);
    assert!(!done.out.contains("typically"));
    sandbox.run(&["explain", "git"]).says(0, &["Popup:"]);
    sandbox.run(&["status"]).says(0, &["typically in"]);
    let data: Value = serde_json::from_str(&sandbox.run(&["status", "--json"]).out).unwrap();
    assert_eq!((&data["version"], &data["sessions"]), (&json!(VERSION), &json!(0)));
    sandbox.write(".config/slash-hint/config.toml", "[ranking]\ntypo = 1\n");
    sandbox.run(&["reload"]).says(0, &["Settings read.", "ranking.typo is not a setting"]);
    sandbox.run(&["refresh"]).says(0, &["Done."]);
    sandbox.run(&["import"]).says(0, &["Added 0 commands."]);
}

#[test]
fn privacy() {
    let sandbox = Sandbox::new();
    for (mode, expected) in [
        ("status", "learns from the commands"),
        ("on", "Private: nothing"),
        ("status", "Private: nothing"),
        ("off", "learns from the commands"),
    ] {
        sandbox.run(&["privacy", mode]).says(0, &[expected]);
    }
    sandbox.write(".config/slash-hint/config.toml", "[privacy]\nlearn = false\n");
    sandbox.run(&["privacy", "status"]).says(0, &["turned off in config.toml"]);
    fs::create_dir_all(sandbox.path(".local/state/slash-hint/private")).unwrap();
    sandbox.run(&["privacy", "on"]).says(1, &["Nothing was changed"]);
}

#[test]
fn clear() {
    let mut sandbox = Sandbox::started();
    sandbox.run(&["clear"]).says(1, &["Nothing was changed"]); // nobody is there to ask
    let (code, _) = answer(&sandbox, &["clear"], &[("[y/N]", "n\r")]);
    assert_eq!(code, Some(1));
    assert!(sandbox.ask(Value::Null).unwrap()["commands"].as_i64().unwrap() > 0);
    let (code, text) = answer(&sandbox, &["clear"], &[("[y/N]", "YES\r")]);
    assert!(code == Some(0) && text.contains("Forgotten."), "{text}");
    assert_eq!(sandbox.ask(Value::Null).unwrap()["commands"], 0);
    sandbox.stop(Signal::SIGTERM);
    sandbox.run(&["clear", "--yes"]).says(0, &["Forgotten."]);
    assert!(!sandbox.paths().database().exists());
}

#[test]
fn explain() {
    let sandbox = Sandbox::started();
    let done = sandbox.run(&["explain", "git sta"]);
    done.says(0, &["Inline: git sta[tus ]  confidence", "status", "Show what has changed"]);
    let done = sandbox.run(&["explain", "gti status", "--shell", "fish"]);
    done.says(0, &["Inline: gti status → git status"]);
    sandbox
        .run(&["explain", "xyzzy é"])
        .says(0, &["no match is certain enough", "Popup:  nothing"]);
}

// --- uninstall --------------------------------------------------------------------------------

#[test]
fn uninstall_from_the_home_folder() {
    let mut sandbox = Sandbox::new();
    let app = sandbox.path(".local/share/slash-hint/app");
    install(&app);
    sandbox.program = app.join("bin/slash-hint");
    systemd(&sandbox, "");
    sandbox.write(".config/systemd/user/slash-hint.service", "x");
    fs::create_dir_all(sandbox.path(".local/bin")).unwrap();
    symlink(&sandbox.program, sandbox.path(".local/bin/slash-hint")).unwrap();
    sandbox.write(".bashrc", "mine\n");
    sandbox.run(&["setup", "--shell", "bash"]).says(0, &["bash: on"]);
    let (code, _) = answer(&sandbox, &["uninstall"], &[("[y/N]", "n\r")]);
    assert_eq!(code, Some(1));
    let done = sandbox.run(&["uninstall", "--yes"]);
    done.says(0, &["Slash Hint is removed.", "is kept in ~/.local/state/slash-hint"]);
    assert_eq!(sandbox.read(".bashrc"), "mine\n");
    for path in [
        ".local/share/slash-hint",
        ".config/systemd/user/slash-hint.service",
        ".local/bin/slash-hint",
    ] {
        assert!(fs::symlink_metadata(sandbox.path(path)).is_err(), "{path}");
    }
    assert!(sandbox.read("asked").contains("daemon-reload"));
    // Without systemd, and before it was ever used.
    let mut sandbox = Sandbox::new();
    let app = sandbox.path(".local/share/slash-hint/app");
    install(&app);
    sandbox.program = app.join("bin/slash-hint");
    let done = sandbox.run(&["uninstall", "--yes"]);
    done.says(0, &["Slash Hint is removed."]);
    assert!(!done.out.contains("is kept"));
}

#[test]
fn uninstall_a_package_with_everything() {
    let sandbox = Sandbox::new();
    sandbox.run(&["privacy", "on"]);
    sandbox.write(".config/slash-hint/config.toml", "");
    sandbox.write(".zshrc", BEGIN); // damaged, so it is left to you
    let done = sandbox.run(&["uninstall", "--yes", "--purge"]);
    done.says(1, &["sudo apt remove slash-hint", "are deleted", "by hand"]);
    assert!(!sandbox.path(".local/state/slash-hint").exists());
    assert!(!sandbox.path(".config/slash-hint").exists());
}

// --- doctor -----------------------------------------------------------------------------------

/// The whole report. It ends with 1 as soon as there is one problem.
#[track_caller]
fn report(sandbox: &Sandbox, texts: &[&str]) -> String {
    let done = sandbox.run(&["doctor"]);
    for text in texts {
        assert!(done.out.contains(text), "no {text:?} in {}{}", done.out, done.err);
    }
    done.out
}

#[test]
fn a_good_report() {
    let sandbox = Sandbox::started();
    sandbox.run(&["setup", "--shell", "bash"]).says(0, &["bash: on"]);
    let done = sandbox.run(&["doctor"]);
    done.says(
        0,
        &[
            "✓ Running, version",
            "0 open shells",
            ": on",
            "✓ xterm-256color, full colour",
            "✓ The popup is drawn in the terminal",
            "✓ No settings file; defaults are used",
            "commands known",
            "Everything works.",
        ],
    );
    let (code, text) = answer(&sandbox, &["doctor"], &[]);
    assert!(code == Some(0) && text.contains('✓'));
    let data: Value = serde_json::from_str(&sandbox.run(&["doctor", "--json"]).out).unwrap();
    assert_eq!(data["problems"], 0);
    assert_eq!(data["sections"]["Settings"][0]["level"], "ok");
}

#[test]
fn the_last_line_of_the_report() {
    for (problems, notes, text) in [
        (0, 0, "Everything works."),
        (0, 2, "Everything works. The dots are for your information."),
        (1, 2, "1 problem to fix."),
        (3, 0, "3 problems to fix."),
    ] {
        assert_eq!(verdict(problems, notes), text);
    }
}

#[test]
fn nothing_is_installed() {
    let mut sandbox = with_shells(&[]);
    sandbox.vars.remove("XDG_RUNTIME_DIR");
    let moved = sandbox.base().join("moved");
    install(&moved);
    let window = moved.join("lib/slash-hint/slash-hint-window");
    let _ = fs::remove_file(&window);
    sandbox.program = moved.join("bin/slash-hint");
    let text = report(
        &sandbox,
        &[
            "✗ No supported shell was found",
            "· Built without the window",
            "· XDG_RUNTIME_DIR is not set",
            "· Nothing learned yet",
            "problems to fix.",
            "· No systemd for your user here",
            "✗ Slash Hint is not on in any shell",
        ],
    );
    assert!(!text.contains("come from fish"));
    let mut env = sandbox.env();
    env.system = sandbox.base().into();
    let completions = || examine(&env).sections[0].1.last().unwrap().text.clone();
    assert!(completions().starts_with("Only the commands Slash Hint knows"));
    fs::create_dir_all(sandbox.base().join("usr/share/bash-completion")).unwrap();
    assert!(completions().ends_with("come from bash-completion"));
    let data: Value = serde_json::from_str(&sandbox.run(&["doctor", "--json"]).out).unwrap();
    assert_eq!(data["sections"]["Shells"][0]["level"], "problem");
    sandbox.write(".config/slash-hint/config.toml", "[popup]\nrenderer = \"gtk\"\n");
    report(&sandbox, &["✗ Built without the window"]);
    make_program(&window, "#!/bin/sh\nexit 127\n"); // its libraries are not there
    report(&sandbox, &["✗ GTK 4 or libadwaita is missing"]);
    // A folder of that name where we happen to be is not systemd.
    sandbox.fake("systemctl", "echo enabled");
    fs::create_dir(sandbox.path("work/systemd")).unwrap();
    report(&sandbox, &["· No systemd for your user here"]);
}

#[test]
fn what_can_be_wrong_with_the_daemon() {
    let mut sandbox = Sandbox::new();
    fs::create_dir(sandbox.runtime("")).unwrap();
    fs::set_permissions(sandbox.runtime(""), fs::Permissions::from_mode(0o755)).unwrap();
    report(
        &sandbox,
        &["✗ The daemon is not running", "slash-hint start", "can be opened by others"],
    );
    let address = sandbox.paths().socket();
    let status = json!({"type": "status", "version": "0.0.1", "sessions": 1, "typical_ms": 90});
    for (reply, expected) in [
        (Reply::Leave, "Cannot connect to the daemon: connection closed"),
        (Reply::Say(json!({"type": "error"})), "speaks another version of the protocol"),
        (Reply::Say(status), "still version 0.0.1"),
    ] {
        let _told = pretend(&address, vec![reply]);
        fs::set_permissions(&address, fs::Permissions::from_mode(0o666)).unwrap();
        let text = report(&sandbox, &[expected]);
        if expected.contains("0.0.1") {
            assert!(text.contains("1 open shell\n") && text.contains("Other users can reach"));
            assert!(text.contains("· Answers typically take 90"));
        }
    }
    fs::remove_file(&address).unwrap(); // or the last one would go on answering
    sandbox.start();
    sandbox.run(&["explain", "git"]).says(0, &["Popup:"]);
    report(&sandbox, &["✓ Answers typically take"]);
    sandbox.signal(Signal::SIGSTOP);
    report(&sandbox, &["✗ The daemon is running but does not answer"]);
    sandbox.stop(Signal::SIGKILL);
    report(&sandbox, &["✗ The daemon has stopped and left its socket behind"]);
}

#[test]
fn what_systemd_says() {
    let sandbox = Sandbox::new();
    systemd(&sandbox, "is-enabled) echo enabled ;;\nis-failed) echo failed ;;");
    report(&sandbox, &["✓ Starts when you log in", "✗ systemd gave up restarting the daemon"]);
    sandbox.fake("systemctl", "echo no");
    let text = report(&sandbox, &["· Does not start when you log in"]);
    assert!(!text.contains("gave up"));
}

#[test]
fn what_can_be_wrong_with_a_shell() {
    let mut sandbox = with_shells(&[("fish", "4.2"), ("zsh", "5.9"), ("bash", "5.2")]);
    let moved = sandbox.base().join("moved");
    install(&moved);
    sandbox.program = moved.join("bin/slash-hint");
    let env = sandbox.env();
    integrations::all(&env).iter().for_each(|shell| drop(shell.install().unwrap()));
    fs::remove_file(sandbox.base().join("bin/fish")).unwrap();
    let add = |name: &str, line: &str| {
        let text = sandbox.read(name) + line;
        sandbox.write(name, &text);
    };
    add(".zshrc", "source zsh-autosuggestions.zsh\n");
    add(".bashrc", "# bind '\"\\t\": x'\nPS1='\\t'\n");
    let text = report(
        &sandbox,
        &[
            "· fish is not installed but Slash Hint is on for it",
            "✓ zsh 5.9: on",
            "· zsh 5.9: zsh-autosuggestions is also loaded",
            "· bash 5.2: no inline suggestions",
            "Bash needs ble.sh, which is included: slash-hint setup --blesh",
        ],
    );
    assert!(!text.contains("changes Tab")); // a comment and a clock
    for line in ["bind '\"\\t\": x'\n", "source ble.sh\n", "source ~/.fzf.bash\n"] {
        let before = sandbox.read(".bashrc");
        add(".bashrc", line);
        report(&sandbox, &["✗ bash 5.2: something loaded after Slash Hint changes Tab"]);
        sandbox.write(".bashrc", &before);
    }

    let version = "[ \"$1\" = --version ] && echo 5.2 && exit";
    sandbox.fake("bash", &format!("{version}\necho line 3: oops >&2; echo more >&2; exit 2"));
    report(&sandbox, &["✗ bash 5.2: the adapter does not load: line 3: oops\n"]);
    sandbox.fake("bash", &format!("{version}\nexit 2"));
    report(&sandbox, &["the adapter does not load: ?"]);
    sandbox.fake("bash", &format!("{version}\nexec sleep 30"));
    report(&sandbox, &["the adapter does not load: no answer"]);
    fs::remove_file(moved.join("share/slash-hint/adapter.bash")).unwrap();
    report(&sandbox, &["share/slash-hint/adapter.bash is missing"]);
    let settings = sandbox.read(".bashrc");
    sandbox.write(".bashrc", &settings.replace("/adapter.", "/other."));
    report(&sandbox, &["points to another copy of Slash Hint"]);
    sandbox.write(".bashrc", &settings.replace(END, ""));
    report(&sandbox, &[".bashrc are damaged"]);
    fs::remove_file(sandbox.path(".bashrc")).unwrap();
    report(&sandbox, &["· bash 5.2: Slash Hint is off"]);
}

#[test]
fn what_it_says_about_the_terminal() {
    let mut sandbox = Sandbox::new();
    let mut set = |changes: &[(&str, &str)], expected: &str| {
        for (name, value) in changes {
            sandbox.vars.insert((*name).into(), (*value).into());
        }
        sandbox.write(".config/slash-hint/config.toml", "[popup]\nrenderer = \"gtk\"\n");
        report(&sandbox, &[expected]);
    };
    let nothing = [("WINDOWID", ""), ("DISPLAY", ""), ("WAYLAND_DISPLAY", ""), ("TERM", "linux")];
    set(&nothing, "TERM is \"linux\", which shows fewer colours");
    set(&[("TERM", "xterm"), ("COLORTERM", "")], "✓ xterm, 256 colours");
    set(&[], "This terminal does not say which window it is");
    set(&[("WAYLAND_DISPLAY", "wayland-0")], "Wayland does not let a program place a window");
    set(&[("DISPLAY", ":0"), ("WINDOWID", "77")], "The popup is a window next to the cursor");
}

#[test]
fn what_it_says_about_settings_and_data() {
    let sandbox = Sandbox::new();
    let config = sandbox.write(".config/slash-hint/config.toml", "[popup]\nrows = 'many'\n");
    let edit = format!("Edit {}", config.display());
    report(&sandbox, &["✗ popup.rows should be a whole number", &edit]);
    sandbox.write(".config/slash-hint/config.toml", "");
    report(&sandbox, &[&format!("✓ {}", config.display())]);
    let path = sandbox.write(".local/state/slash-hint/slash-hint.db", &"not a database".repeat(99));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    sandbox.write(".local/state/slash-hint/private", "");
    report(
        &sandbox,
        &[
            "✗ The database is damaged",
            "✗ Other users can read the database",
            "· Private: nothing new is learned",
        ],
    );
}

// --- small parts ---------------------------------------------------------------------------------

#[test]
fn the_environment() {
    let env = Env::current();
    assert!(env.home().is_absolute() && env.exe.is_absolute());
    let env = Env::new([("HOME", "/home/me"), ("XDG_DATA_HOME", "relative")], Path::new("x"));
    assert_eq!(env.folder("XDG_DATA_HOME", ".local"), Path::new("/home/me/.local"));
    assert_eq!(env.root(), Path::new("/"));
    let short = |path| slash_hint::utils::paths::short(Path::new(path), &env);
    assert_eq!((short("/home/me/x").as_str(), short("/etc/x").as_str()), ("~/x", "/etc/x"));
}

/// The daemon that a command started is a program of its own and ends with the test.
#[test]
fn an_idle_daemon_started_by_hand() {
    let sandbox = Sandbox::new();
    sandbox.run(&["start"]).says(0, &[]);
    let pid = sandbox.ask(Value::Null).unwrap()["pid"].as_i64().unwrap();
    kill(Pid::from_raw(pid as i32), Signal::SIGTERM).unwrap();
    wait_until("it to stop", || sandbox.ask(Value::Null).is_err());
}
