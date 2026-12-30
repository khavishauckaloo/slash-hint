//! Where suggestions come from: projects, the system, the shells and what is known.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use slash_hint::core::candidate::{Candidate, Kind};
use slash_hint::core::context::{Context, Place, analyse};
use slash_hint::core::engine::Engine;
use slash_hint::sources::contextual::{branches, git_folder};
use slash_hint::sources::history::Run;
use slash_hint::sources::native::{Native, candidates};
use slash_hint::utils::config::Settings;
use slash_hint::utils::env::Env;
use slash_hint::utils::platform::{distribution, shell_version};
use slash_hint::utils::process::Stop;

use crate::support::{Sandbox, make_program, wait_until};

/// A machine of its own: a home, and a system that is empty at first.
struct Machine {
    sandbox: Sandbox,
    env: Env,
}

fn machine() -> Machine {
    let sandbox = Sandbox::new();
    fs::create_dir(sandbox.base().join("system")).unwrap();
    let mut env = sandbox.env();
    env.system = sandbox.base().join("system");
    Machine { sandbox, env }
}

impl Machine {
    fn engine(&self) -> Engine {
        Engine::new(Settings::default(), &self.env)
    }

    fn system(&self, name: &str, text: &str) {
        let path = self.env.system.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn at(line: &str, cwd: &Path) -> Context {
    let place = Place {
        cwd: cwd.to_str().unwrap().into(),
        path: "/usr/bin:/bin".into(),
        ..Place::default()
    };
    analyse(line, line.len(), place)
}

fn rows(engine: &Engine, line: &str, cwd: &Path) -> BTreeMap<String, Candidate> {
    let found = engine.complete(&at(line, cwd), Vec::new(), 200);
    found.into_iter().map(|row| (row.text.clone(), row)).collect()
}

const ROOT: &str = "/";

// --- the command files ---------------------------------------------------------------------

#[test]
fn choices() {
    let engine = machine().engine();
    let found = rows(&engine, "journalctl -p e", Path::new(ROOT));
    assert_eq!(found.keys().collect::<Vec<_>>(), ["emerg", "err"]);
    assert!(rows(&engine, "chmod --reference=no-such", Path::new(ROOT)).is_empty());
    assert!(rows(&engine, "chmod -ref", Path::new(ROOT)).is_empty()); // not a word of ours
    let found = rows(&engine, "podman run --restart=al", Path::new(ROOT));
    assert_eq!(found["always"].buffer, "podman run --restart=always ");
}

#[test]
fn a_used_option_is_not_offered_again() {
    let found = rows(&machine().engine(), "docker ps -a -", Path::new(ROOT));
    assert!(!found.contains_key("-a, --all") && found.contains_key("-q, --quiet"));
}

// --- projects --------------------------------------------------------------------------------

#[test]
fn branches_are_read_without_running_git() {
    let machine = machine();
    let write = |name: &str, text: &str| machine.sandbox.write(&format!("work/.git/{name}"), text);
    write("refs/heads/main", "1");
    write("refs/heads/feature/login", "1");
    write("refs/remotes/origin/HEAD", "1");
    write("packed-refs", "# x\nabc123 refs/heads/packed\nabc refs/tags/v1\nabc refs/x/y\n");
    write("HEAD", "ref: refs/heads/main\n");
    let work = machine.sandbox.path("work");
    fs::create_dir(work.join("sub")).unwrap();
    let engine = machine.engine();
    let found = rows(&engine, "git checkout ", &work.join("sub"));
    for name in ["main", "feature/login", "packed", "v1"] {
        assert!(found.contains_key(name), "{name}");
    }
    assert_eq!(found["main"].description, "Current branch");
    assert!(!found.contains_key("origin/HEAD"));
    fs::write(work.join("file.txt"), "x").unwrap();
    assert!(!rows(&engine, "git switch ", &work).contains_key("file.txt"));
    assert!(rows(&engine, "git checkout ", &work).contains_key("file.txt"));
}

#[test]
fn git_remotes_and_worktrees() {
    let machine = machine();
    let write = |name: &str, text: &str| machine.sandbox.write(name, text);
    write("main/.git/refs/heads/topic", "1");
    write("main/.git/config", "[remote \"origin\"]\n\turl = x\n[remote \"backup\"]\n");
    let engine = machine.engine();
    let found = rows(&engine, "git push ", &machine.sandbox.path("main"));
    assert!(found.contains_key("origin") && found.contains_key("backup"));
    let base = machine.sandbox.path("main/.git/worktrees/w");
    write("main/.git/worktrees/w/commondir", "../..\n");
    write("tree/.git", &format!("gitdir: {}\n", base.display()));
    let tree = machine.sandbox.path("tree");
    assert!(rows(&engine, "git switch ", &tree).contains_key("topic"));
    fs::remove_file(base.join("commondir")).unwrap();
    assert_eq!(git_folder(tree.to_str().unwrap()), Some(base));
    write("tree/.git", "nonsense");
    assert_eq!(git_folder(tree.to_str().unwrap()), None);
    // Outside a repository there is nothing to offer.
    assert!(branches(ROOT).is_empty());
    assert!(!rows(&engine, "git push ", Path::new(ROOT)).contains_key("origin"));
}

#[test]
fn a_repository_with_very_many_branches() {
    let folder = tempfile::tempdir().unwrap();
    let heads = folder.path().join(".git/refs/heads/a");
    fs::create_dir_all(&heads).unwrap();
    for number in 0..2100 {
        fs::write(heads.join(number.to_string()), "").unwrap();
    }
    let found = branches(folder.path().to_str().unwrap());
    assert!((2000..2010).contains(&found.len()), "{}", found.len());
}

#[test]
fn npm_make_and_python() {
    let machine = machine();
    let engine = machine.engine();
    let work = machine.sandbox.path("work");
    let write = |name: &str, text: &str| machine.sandbox.write(name, text);
    write("package.json", "{\"scripts\": {\"dev\": \"vite\", \"build\": \"tsc\"}}");
    assert_eq!(rows(&engine, "npm run ", &work)["dev"].description, "vite");
    write("package.json", "[1]");
    assert!(!rows(&engine, "npm run ", &work).contains_key("dev"));
    assert!(!rows(&engine, "npm run ", Path::new(ROOT)).contains_key("dev"));
    assert!(!rows(&engine, "make ", &work).contains_key("all"));
    write("work/Makefile", "CC := gcc\nall: x\n\tcc\ntest-all:\n.PHONY: all\nall: y\nA ::= 1\n");
    let found = rows(&engine, "make ", &work);
    assert!(found.contains_key("all") && found.contains_key("test-all"));
    assert!(!found.contains_key("CC") && !found.contains_key("A"));
    write("work/tool/__main__.py", "");
    let found = rows(&engine, "python -m ", &work);
    assert_eq!(found["tool"].description, "In this folder");
    assert!(found.contains_key("venv"));
    assert!(rows(&engine, "python -m ve", Path::new("/no/such")).contains_key("venv"));
}

// --- the system --------------------------------------------------------------------------------

#[test]
fn services_and_users() {
    let machine = machine();
    machine.sandbox.write(".config/systemd/user/sync.service", "");
    machine.sandbox.write(".config/systemd/user/notes.txt", "");
    machine.system("etc/systemd/system/nginx.service", "");
    machine.system("usr/lib/systemd/system/nightly.timer", "");
    machine
        .system("etc/passwd", "root:x:0:0::/:/bin/sh\nbin:x:2:2::/:/x\nbad\nme:x:1000:1::/:/x\n");
    let engine = machine.engine();
    let root = Path::new(ROOT);
    let found = rows(&engine, "systemctl --user start ", root);
    assert!(found.contains_key("sync") && !found.contains_key("notes.txt"));
    assert_eq!(found["sync"].buffer, "systemctl --user start sync ");
    let found = rows(&engine, "systemctl status ", root);
    assert!(found.contains_key("nginx") && found.contains_key("nightly.timer"));
    let found = rows(&engine, "chown ", root);
    assert!(found.contains_key("root") && found.contains_key("me") && !found.contains_key("bin"));
}

#[test]
fn packages() {
    let machine = machine();
    machine.sandbox.fake("apt-cache", "echo vlc; echo firefox; echo vlc-data");
    machine.system(
        "var/lib/dpkg/status",
        "Package: vlc\nStatus: install ok installed\n\n\
         Package: old\nStatus: deinstall ok config-files\n\nPackage: broken\n",
    );
    let engine = machine.engine();
    let has = |line: &str, name: &str| rows(&engine, line, Path::new(ROOT)).contains_key(name);
    wait_until("the packages", || has("apt install vl", "vlc-data"));
    wait_until("what is installed", || has("apt remove v", "vlc"));
    assert!(!has("apt remove o", "old"));
}

#[test]
fn without_apt_there_are_no_packages() {
    let mut machine = machine();
    machine.env.set("PATH", "/nonexistent");
    let engine = machine.engine();
    for _ in 0..5 {
        assert!(rows(&engine, "apt install xyz", Path::new(ROOT)).is_empty());
        sleep(Duration::from_millis(10));
    }
}

#[test]
fn ssh_hosts_without_any_other_setting() {
    let machine = machine();
    let write = |name: &str, text: &str| machine.sandbox.write(name, text);
    write(
        ".ssh/config",
        "Host\nHost web *.internal 10.0.0.9\n  HostName 10.0.0.1\n\
         \tIdentityFile ~/.ssh/very_private\nInclude extra/* ~/.ssh/config\nMatch host x\n",
    );
    write(".ssh/extra/a", "Host=backup\n");
    write(
        ".ssh/known_hosts",
        "github.com,1.2.3.4 ssh-ed25519 AAAA\n|1|abc=|def= ssh-rsa AAAA\n[box]:2222 ssh-rsa A\n\n",
    );
    let engine = machine.engine();
    for text in ["ssh me@old.example.org", "ssh me@backup2", "ssh 12345", "ssh 12345"] {
        engine.index.record(&Run { text: text.into(), when: 1, ..Run::default() });
    }
    let root = Path::new(ROOT);
    let found = rows(&engine, "ssh ", root);
    for name in ["web", "backup", "github.com", "box", "me@old.example.org"] {
        assert!(found.contains_key(name), "{name}");
    }
    let strange = |name: &String| {
        name.contains("private") || name == "10.0.0.1" || name.contains('*') || name == "12345"
    };
    assert!(!found.keys().any(strange));
    assert!(rows(&engine, "ssh me@w", root).contains_key("me@web"));
    assert!(rows(&engine, "ssh -J we", root).contains_key("web"));
    assert!(!rows(&engine, "ssh \"me", root).contains_key("me@backup2"));
}

#[test]
fn the_distribution_and_the_shells() {
    let machine = machine();
    assert_eq!(distribution(&machine.env), "Linux");
    machine.system("etc/os-release", "ID=x\nPRETTY_NAME=\"Some Linux 1\"\n");
    assert_eq!(distribution(&machine.env), "Some Linux 1");
    machine.sandbox.fake("zsh", "echo zsh 5.9 '(x86)'");
    machine.sandbox.fake("fish", "echo no number here");
    assert_eq!(shell_version(&machine.env, "zsh"), Some((5, 9)));
    assert_eq!(shell_version(&machine.env, "fish"), None);
    assert_eq!(shell_version(&machine.env, "no-such-shell"), None);
}

// --- what was used before ------------------------------------------------------------------------

#[test]
fn words_given_before_to_an_unknown_command() {
    let machine = machine();
    let engine = machine.engine();
    for text in
        ["frob deploy", "frob deploy", "frob once", "frob a.txt", "frob a.txt", "frob --fast"]
    {
        engine.index.record(&Run { text: text.into(), when: 1, ..Run::default() });
    }
    let found = rows(&engine, "frob ", Path::new(ROOT));
    assert!(found.contains_key("deploy") && !found.contains_key("once"));
    assert!(!found.contains_key("a.txt"));
    assert!(rows(&engine, "frob --", Path::new(ROOT)).contains_key("--fast"));
    assert!(!rows(&engine, "frob deploy de", Path::new(ROOT)).contains_key("deploy"));
}

#[test]
fn lines_without_a_command() {
    let machine = machine();
    machine.sandbox.write("work/file", "");
    let (engine, work) = (machine.engine(), machine.sandbox.path("work"));
    assert!(rows(&engine, "> fi", &work).contains_key("file"));
    for (line, typed) in [("ls # my note", "ls "), ("./run-me --now", "./run-")] {
        for _ in 0..5 {
            engine.index.record(&Run { text: line.into(), when: 1, ..Run::default() });
        }
        assert_eq!(engine.suggest(&at(typed, &work), &[]).unwrap().buffer, line);
    }
    assert!(engine.complete(&at("ls # note", &work), Vec::new(), 9).is_empty());
    assert!(rows(&engine, "git commit -m ", &work).is_empty());
}

#[test]
fn programs_builtins_and_aliases() {
    let machine = machine();
    let bin = machine.sandbox.base().join("bin");
    for name in ["exq", "exq-with-a-long-name", "exit"] {
        make_program(&bin.join(name), "");
    }
    let engine = machine.engine();
    let mut place = at("", Path::new(ROOT)).place;
    place.path = bin.to_str().unwrap().into();
    place.names = std::sync::Arc::new(["exmine".to_owned()].into());
    let found = |line: &str| -> BTreeMap<String, Candidate> {
        let rows = engine.complete(&analyse(line, line.len(), place.clone()), Vec::new(), 99);
        rows.into_iter().map(|row| (row.text.clone(), row)).collect()
    };
    let rows = found("ex");
    assert_eq!(rows["exq"].description, "Program");
    assert_eq!(rows["exit"].description, "Built into bash");
    assert_eq!(rows["exmine"].description, "Alias or function");
    assert!(rows["exq"].score > rows["exq-with-a-long-name"].score);
    // A complete name on its own is followed by what it takes.
    make_program(&bin.join("chmod"), "");
    engine.programs.refresh();
    assert!(found("chmod").contains_key("-R, --recursive"));
    assert!(found("docker ps x").is_empty());
    assert!(found("EXQ").contains_key("exq") && found("\"ex").is_empty());
}

// --- the shells' own completions --------------------------------------------------------------------

fn native(machine: &Machine, milliseconds: u64) -> Native {
    Native::new(&machine.env, Duration::from_millis(milliseconds))
}

fn fetch(native: &Native, line: &str) -> Vec<(String, String)> {
    native.fetch(&at(line, Path::new(ROOT)), &Stop::default()).to_vec()
}

#[test]
fn only_plain_words_are_handed_to_the_shells() {
    let mut machine = machine();
    machine.sandbox.only(&["touch"]);
    machine.env.set("PATH", &machine.sandbox.vars["PATH"].clone());
    machine.sandbox.fake("fish", "touch \"$HOME/started\"; echo x");
    let native = native(&machine, 5000);
    for line in ["frob '$(touch x)' a", "frob `x`", "frob 'a b' c", "frob", "frob 'op"] {
        assert!(fetch(&native, line).is_empty(), "{line}");
    }
    assert!(!machine.sandbox.path("started").exists());
    assert_eq!(fetch(&native, "frob a").len(), 1);
}

#[test]
fn shells_that_fail_or_take_too_long() {
    let mut machine = machine();
    machine.env.set("PATH", "/nonexistent");
    assert!(fetch(&native(&machine, 100), "frob a").is_empty());
    let bin = machine.sandbox.base().join("bin");
    machine.env.set("PATH", bin.to_str().unwrap());
    let script = |text: &str| machine.sandbox.fake("fish", text);
    script("/bin/sleep 20");
    let began = Instant::now();
    assert!(fetch(&native(&machine, 100), "frob a").is_empty());
    // Says everything, but does not end.
    script("echo late; exec >&-; /bin/sleep 20");
    assert_eq!(fetch(&native(&machine, 3000), "frob a")[0].0, "late");
    assert!(began.elapsed() < Duration::from_secs(12));
}

#[test]
fn a_question_nobody_waits_for_any_more_is_stopped() {
    let machine = machine();
    machine.sandbox.fake("fish", "/bin/sleep 20");
    let (native, stop) = (native(&machine, 20_000), Stop::default());
    let began = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            sleep(Duration::from_millis(100));
            stop.now();
        });
        assert!(native.fetch(&at("frob a", Path::new(ROOT)), &stop).is_empty());
    });
    assert!(began.elapsed() < Duration::from_secs(5) && stop.stopped());
    // And nothing is started for it either.
    assert!(native.fetch(&at("frob b", Path::new(ROOT)), &stop).is_empty());
}

#[test]
fn what_the_shells_say() {
    let machine = machine();
    machine.sandbox.fake(
        "fish",
        "echo >> \"$HOME/asked\"\n\
         printf 'alpha\\tFirst\\n--all\\tEvery\\nzeta\\nal/\\nalso=\\nalpha\\n\\nal\\033x\\n'",
    );
    let native = native(&machine, 5000);
    let given = fetch(&native, "frob al");
    assert_eq!(given[0], ("alpha".into(), "First".into()));
    assert_eq!(given.len(), 5);
    assert_eq!(fetch(&native, "frob al"), given);
    assert_eq!(machine.sandbox.read("asked").lines().count(), 1); // remembered
    let shown = |line: &str| {
        let mut out = Vec::new();
        candidates(&at(line, Path::new(ROOT)), &given, &mut out);
        out.into_iter().map(|row| (row.text, row.kind, row.buffer)).collect::<Vec<_>>()
    };
    assert_eq!(
        shown("frob al"),
        [
            ("alpha".into(), Kind::Subcommand, "frob alpha ".into()),
            ("al/".into(), Kind::Directory, "frob al/".into()),
            ("also=".into(), Kind::Argument, "frob also=".into()),
        ]
    );
    assert_eq!(shown("frob -")[0].1, Kind::Option);
    for number in 0..101 {
        fetch(&native, &format!("frob {number}"));
    }
    fetch(&native, "frob al");
    assert_eq!(machine.sandbox.read("asked").lines().count(), 103); // forgotten again
}

#[test]
fn bash_is_asked_when_there_is_no_fish() {
    let mut machine = machine();
    machine.sandbox.only(&["bash"]);
    machine.env.set("PATH", &machine.sandbox.vars["PATH"].clone());
    // Without its completions there is nothing to ask for.
    assert!(fetch(&native(&machine, 5000), "gzip --").is_empty());
    machine.env.system = ROOT.into();
    let found = fetch(&native(&machine, 5000), "gzip --");
    let installed = Path::new("/usr/share/bash-completion").is_dir();
    assert_eq!(found.iter().any(|(name, _)| name == "--best"), installed);
}
