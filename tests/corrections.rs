use std::fs;
use std::path::Path;
use std::sync::Arc;

use xorez_hint::core::context::{Context, Place, analyse};
use xorez_hint::core::corrections::{closest, distance};
use xorez_hint::core::engine::Engine;
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::sources::history::Run;
use xorez_hint::utils::config::Settings;
use xorez_hint::utils::env::Env;

use crate::support::make_program;

#[test]
fn letters_between_two_words() {
    for (one, two, away) in [
        ("gti", "git", 1),
        ("stauts", "status", 1),
        ("comit", "commit", 1),
        ("same", "same", 0),
        ("isntall", "install", 1),
        ("abc", "xyz", 3),
        ("a", "abcdef", 3),
    ] {
        assert_eq!(distance(one, two, 2), away, "{one} {two}");
    }
}

#[test]
fn two_equally_likely_names_are_no_answer() {
    let names = || ["car", "cap", "car"].into_iter();
    assert_eq!(closest("cat", names(), |_| 1.0), None);
    let weight = |name: &str| if name == "car" { 5.0 } else { 1.0 };
    assert_eq!(closest("cat", names(), weight), Some("car"));
    assert_eq!(closest("cat", names(), |_| 0.0), None);
}

struct Made {
    folder: tempfile::TempDir,
    engine: Engine,
}

fn made() -> Made {
    made_with(Settings::default())
}

fn made_with(settings: Settings) -> Made {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().to_str().unwrap();
    fs::create_dir(folder.path().join("bin")).unwrap();
    for name in "git docker apt python3 ls rm sudo systemctl npm gtf git-extra htop".split(' ') {
        make_program(&folder.path().join("bin").join(name), "");
    }
    for name in ["Documents", "Downloads", "src"] {
        fs::create_dir(folder.path().join(name)).unwrap();
    }
    let engine = Engine::new(settings, &Env::new([("HOME", home)], Path::new("/x/bin/y")));
    Made { folder, engine }
}

impl Made {
    fn ctx(&self, text: &str, names: &[&str]) -> Context {
        let home = self.folder.path().to_str().unwrap();
        let names = Arc::new(names.iter().map(|name| (*name).to_owned()).collect());
        analyse(
            text,
            text.len(),
            Place {
                shell: Shell::Fish,
                cwd: home.into(),
                path: format!("{home}/bin"),
                names,
                previous: String::new(),
            },
        )
    }

    fn fix(&self, text: &str) -> Option<String> {
        self.engine.fix(&self.ctx(text, &[])).map(|found| found.buffer)
    }
}

#[test]
fn typos() {
    let made = made();
    for (typed, meant) in [
        ("gti status", "git status"),
        ("gti", "git"),
        ("git stauts", "git status"),
        ("gti stauts", "git status"),
        ("git comit -m x", "git commit -m x"),
        ("sudo atp install x", "sudo apt install x"),
        ("sudo apt isntall vlc", "sudo apt install vlc"),
        ("dokcer ps", "docker ps"),
        ("docker contianer ls", "docker container ls"),
        ("sl -la", "ls -la"),
        ("ls && gti pull", "ls && git pull"),
        ("ptyhon3 a.py", "python3 a.py"),
        ("systemctl restrat nginx", "systemctl restart nginx"),
        ("cd Documnets", "cd Documents/"),
        ("cd ~/Donwloads", "cd ~/Downloads/"),
        ("cd documnets", "cd Documents/"),
    ] {
        assert_eq!(made.fix(typed).as_deref(), Some(meant), "{typed}");
    }
}

#[test]
fn what_is_left_alone() {
    let made = made();
    for typed in [
        "git status",
        "git sta",
        "git",
        "gi",
        "doc",
        "git extra",
        "git -C stauts",
        "git log mian",
        "npm lss",
        "xyzzy foo",
        "./gti",
        "cd Doc",
        "cd Documents",
        "cd nowhere",
        "echo gti",
        "'gti' status",
        "mr file",
        "rn file",
        "git co",
        "htop",
        "htpo",
        "git commit -m stauts",
        "gtf x",
        "cd $GONE/x",
        "cd ..",
    ] {
        assert_eq!(made.fix(typed), None, "{typed}");
    }
    // Two folders that differ only in their case.
    fs::create_dir(made.folder.path().join("documents")).unwrap();
    assert_eq!(made.fix("cd documnets"), None);
}

#[test]
fn your_own_names_are_not_typos() {
    let made = made();
    assert!(made.engine.fix(&made.ctx("gti status", &["gti"])).is_none());
    assert!(made.engine.fix(&made.ctx("gti", &["gtix"])).is_none()); // still being typed
    let alias = "[alias]\n\tstatsu = status\n";
    fs::write(made.folder.path().join(".gitconfig"), alias).unwrap();
    assert_eq!(made.fix("git statsu"), None);
    for _ in 0..3 {
        made.engine.index.record(&Run { text: "dokcer ps".into(), when: 1, ..Run::default() });
    }
    assert_eq!(made.fix("dokcer ps"), None);
}

#[test]
fn a_git_alias_in_the_repository() {
    let made = made();
    fs::create_dir(made.folder.path().join(".git")).unwrap();
    fs::write(made.folder.path().join(".git/config"), "[alias]\n\tstatsu = status\n").unwrap();
    assert_eq!(made.fix("git statsu"), None);
}

#[test]
fn old_typos_are_not_suggested() {
    let made = made();
    made.engine.index.record(&Run { text: "git stauts".into(), when: 1, ..Run::default() });
    let found = made.engine.suggest(&made.ctx("git stau", &[]), &[]);
    assert!(found.is_none_or(|found| !found.buffer.contains("stauts")));
}

#[test]
fn it_can_be_turned_off() {
    let made = made_with(Settings { corrections: false, ..Settings::default() });
    assert!(made.engine.suggest(&made.ctx("gti status", &[]), &[]).is_none());
}

#[test]
fn a_correction_that_was_turned_down_stays_away() {
    let made = made();
    let ctx = made.ctx("gti status", &[]);
    assert_eq!(made.engine.suggest(&ctx, &[]).unwrap().buffer, "git status");
    assert!(made.engine.suggest(&ctx, &["git status".into()]).is_none());
}
