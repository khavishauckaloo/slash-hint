use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use xorez_hint::core::candidate::{Candidate, Kind, Source, fit};
use xorez_hint::core::confidence::confidence;
use xorez_hint::core::context::{Context, Place, analyse};
use xorez_hint::core::engine::{Engine, HISTORY_ROWS, now};
use xorez_hint::core::ranking::{DAY, Ranker, recency};
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::sources::history::Run;
use xorez_hint::utils::config::{self, Settings, Weights};
use xorez_hint::utils::env::Env;

fn one(text: &str) -> Candidate {
    let line = (text.to_owned(), text.len());
    Candidate { fits: 1.0, ..Candidate::new(text, line, Kind::History, Source::History) }
}

fn ranker() -> Ranker {
    Ranker::new(Weights::default())
}

fn score(mut candidate: Candidate) -> f64 {
    ranker().score(&mut candidate, (0.0, 0.0))
}

/// An engine that knows these lines: text, uses, age in seconds, folder.
pub fn engine(home: &Path, history: &[(&str, i32, i64, &str)]) -> Engine {
    let env = Env::new([("HOME", home.to_str().unwrap())], Path::new("/x/bin/y"));
    let engine = Engine::new(Settings::default(), &env);
    for (text, uses, age, folder) in history {
        for _ in 0..*uses {
            let when = now() as i64 - age;
            let (text, folder) = ((*text).into(), (*folder).into());
            engine.index.record(&Run { text, when, folder, ..Run::default() });
        }
    }
    engine
}

fn plain(history: &[(&str, i32, i64, &str)]) -> Engine {
    engine(Path::new("/nonexistent"), history)
}

fn at(text: &str, cwd: &str, previous: &str) -> Context {
    analyse(
        text,
        text.len(),
        Place {
            shell: Shell::Fish,
            cwd: cwd.into(),
            path: "/usr/bin:/bin".into(),
            previous: previous.into(),
            ..Place::default()
        },
    )
}

fn inline_at(engine: &Engine, text: &str, cwd: &str, previous: &str) -> Option<String> {
    engine.suggest(&at(text, cwd, previous), &[]).map(|found| found.buffer)
}

fn inline(engine: &Engine, text: &str) -> Option<String> {
    inline_at(engine, text, "/", "")
}

fn popup_at(engine: &Engine, text: &str, cwd: &str) -> Vec<String> {
    let rows = engine.complete(&at(text, cwd, ""), Vec::new(), 100);
    rows.into_iter().map(|row| row.text).collect()
}

fn popup(engine: &Engine, text: &str) -> Vec<String> {
    popup_at(engine, text, "/")
}

#[test]
fn often_beats_seldom_and_new_beats_old() {
    let used = |count, age| score(Candidate { count, age: Some(age), ..one("x") });
    assert!(used(9.0, 60.0) > used(1.0, 60.0));
    assert!(used(3.0, 60.0) > used(3.0, 90.0 * DAY));
    assert!(recency(None) == 0.0 && recency(Some(365.0 * DAY)) < recency(Some(DAY)));
}

#[test]
fn scores_stay_between_0_and_1() {
    let best = Candidate { count: 1e9, age: Some(0.0), here: 1.0, context: 1.0, ..one("x") };
    let best = ranker().score(&mut Candidate { quality: 1.0, ..best }, (1000.0, 0.0));
    assert!(best > 0.9 && best <= 1.0);
    assert_eq!(score(Candidate { fits: 0.0, context: 0.0, quality: 0.0, ..one("x") }), 0.0);
}

#[test]
fn weights_can_be_tuned() {
    let first = |weights| {
        let old = Candidate { count: 50.0, age: Some(300.0 * DAY), ..one("old") };
        let new = Candidate { count: 1.0, age: Some(1.0), ..one("new") };
        Ranker::new(weights).rank(vec![old, new], |_| (0.0, 0.0)).remove(0).text
    };
    assert_eq!(first(Weights { recency: 0.0, ..Weights::default() }), "old");
    assert_eq!(first(Weights { frequency: 0.0, ..Weights::default() }), "new");
}

#[test]
fn feedback() {
    let with = |verdicts| ranker().score(&mut one("x"), verdicts);
    assert!(with((0.0, 3.0)) < with((0.0, 0.0)) && with((0.0, 0.0)) < with((5.0, 0.0)));
}

#[test]
fn invalid_commands_sink() {
    assert!(score(Candidate { valid: false, ..one("x") }) < score(one("x")) / 2.0);
}

#[test]
fn duplicates_are_merged() {
    let history = Candidate { count: 9.0, age: Some(5.0), ..one("git status") };
    let line = || ("git status ".to_owned(), 11);
    let known = Candidate {
        description: "Show changes".into(),
        ..Candidate::new("status", line(), Kind::Subcommand, Source::Metadata)
    };
    let shell = Candidate {
        quality: 1.0,
        context: 1.0,
        ..Candidate::new("status", line(), Kind::Argument, Source::Shell)
    };
    let rows = ranker().rank(vec![history, known.clone()], |_| (0.0, 0.0));
    assert_eq!((rows.len(), rows[0].text.as_str(), rows[0].count), (1, "status", 9.0));
    assert!(rows[0].ran && rows[0].description == "Show changes");
    // Xorez Hint knows more about it than the shell.
    let rows = ranker().rank(vec![known, shell], |_| (0.0, 0.0));
    assert_eq!((rows.len(), rows[0].source), (1, Source::Metadata));
}

#[test]
fn one_shared_letter_is_not_a_match() {
    for (typed, name, good) in [
        ("st", "status", true),
        ("ST", "status", true),
        ("rem", "autoremove", true),
        ("read", "my-readme", true),
        ("É", "état", false),
        ("ÉTA", "état", true),
        ("s", "test", false),
        ("es", "test", false),
        ("xyz", "status", false),
    ] {
        assert_eq!(fit(typed, name).is_some(), good, "{typed} {name}");
    }
}

#[test]
fn confidence_falls_with_rivals_and_short_input() {
    let known = Candidate { source: Source::Metadata, ..one("x") };
    assert!(confidence(&known, 1, 3) > 0.8);
    assert!(confidence(&known, 20, 3) < 0.5);
    assert!(confidence(&known, 1, 1) < 0.5);
    assert!(confidence(&known, 1, 2) < confidence(&known, 1, 3));
    let gone = Candidate { count: 5.0, age: Some(1.0), valid: false, ..one("x") };
    assert!(confidence(&gone, 1, 3) < 0.5);
}

#[test]
fn every_kind_has_a_name() {
    use Kind::*;
    let kinds = [Command, Subcommand, Option, File, Directory, History, Executable, Host, Argument];
    let names: std::collections::HashSet<_> = kinds.iter().map(|kind| kind.name()).collect();
    assert_eq!(names.len(), kinds.len());
}

// --- everyday examples ------------------------------------------------------------------

#[test]
fn git() {
    let made =
        plain(&[("git status", 9, 60, ""), ("git add .", 5, 60, ""), ("git push", 4, 60, "")]);
    assert_eq!(inline(&made, "git st").as_deref(), Some("git status "));
    assert_eq!(popup(&made, "git st"), ["status", "stash"]);
    assert_eq!(popup(&made, "git ch"), ["checkout", "cherry-pick", "check-ignore"]);
}

#[test]
fn apt() {
    let made = plain(&[("sudo apt install firefox", 1, 60, "")]);
    assert_eq!(inline(&made, "sudo apt ins").as_deref(), Some("sudo apt install firefox"));
    assert_eq!(popup(&made, "sudo apt ins")[0], "install");
    assert_eq!(popup(&made, "sudo apt rem"), ["remove", "autoremove"]);
}

#[test]
fn systemctl_docker_and_python() {
    let made = plain(&[]);
    assert_eq!(popup(&made, "systemctl sta")[..2], ["status", "start"]);
    assert_eq!(popup(&made, "docker con"), ["container", "context"]);
    let has = |line: &str, option: &str| popup(&made, line).iter().any(|row| row == option);
    assert!(has("docker ps", "-a, --all") && has("python -", "-m"));
    assert!(has("git --no", "--no-pager") && !has("git log --no", "--no-pager"));
    assert!(has("apt install -", "-y, --yes"));
}

#[test]
fn files_are_described() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("notes.txt"), "x".repeat(2500)).unwrap();
    symlink("gone", folder.path().join("nowhere")).unwrap();
    fs::create_dir(folder.path().join("nested")).unwrap();
    let ctx = at("ls n", folder.path().to_str().unwrap(), "");
    let rows = plain(&[]).complete(&ctx, Vec::new(), 100);
    let mut rows: Vec<_> =
        rows.iter().map(|row| (row.text.as_str(), row.description.as_str())).collect();
    rows.sort_unstable();
    assert_eq!(rows, [("nested/", "Folder"), ("notes.txt", "2.5 KB"), ("nowhere", "Broken link")]);
}

// --- judgement ----------------------------------------------------------------------------

#[test]
fn low_confidence_shows_nothing() {
    let made = plain(&[]);
    for text in ["g", "git c", "xyzzy", "xyzzy foo", "", "git ", "echo \x1b[8m"] {
        assert_eq!(inline(&made, text), None, "{text}");
    }
}

#[test]
fn a_folder_that_does_not_exist_is_not_suggested() {
    let folder = tempfile::tempdir().unwrap();
    let cwd = folder.path().to_str().unwrap();
    let made = plain(&[
        ("cd nowhere", 9, 5, ""),
        ("nosuchprogram --run", 9, 5, ""),
        ("cd -", 9, 5, ""),
        ("cd ~", 9, 5, ""),
    ]);
    assert_eq!(inline_at(&made, "cd no", cwd, ""), None);
    assert_eq!(inline_at(&made, "nosuch", cwd, ""), None);
    assert!(popup_at(&made, "cd ", cwd).contains(&"cd -".into()));
    fs::create_dir(folder.path().join("nowhere")).unwrap();
    assert!(inline_at(&made, "cd no", cwd, "").unwrap().starts_with("cd nowhere"));
}

#[test]
fn the_folder_and_the_previous_command_matter() {
    let folder = tempfile::tempdir().unwrap();
    let here = folder.path().to_str().unwrap();
    let made = plain(&[("echo alpha", 2, 60, "/other"), ("echo beta", 2, 60, here)]);
    assert_eq!(inline_at(&made, "echo ", here, "").unwrap().trim_end(), "echo beta");
    let made = plain(&[("git add .", 2, 60, ""), ("git annotate x", 1, 60, "")]);
    let (text, previous) = ("git annotate x".into(), "git fetch".into());
    made.index.record(&Run { text, previous, when: now() as i64 - 60, ..Run::default() });
    assert_eq!(inline_at(&made, "git a", "/", "git fetch").as_deref(), Some("git annotate x"));
}

#[test]
fn a_line_run_before_is_shown_for_commands_it_has_no_file_for() {
    let made = plain(&[("echo hello", 5, 5, "")]);
    assert_eq!(inline(&made, "echo ").unwrap().trim_end(), "echo hello");
    let made = plain(&[("echo hello", 5, 5, ""), ("echo other", 5, 5, "")]);
    assert_eq!(inline(&made, "echo h").unwrap().trim_end(), "echo hello");
}

#[test]
fn dismissed_suggestions_stay_away() {
    let made = plain(&[("echo one", 5, 5, "")]);
    assert_eq!(inline(&made, "echo o").unwrap().trim_end(), "echo one");
    assert!(made.suggest(&at("echo o", "/", ""), &["echo one".into()]).is_none());
}

#[test]
fn text_that_could_disguise_itself_is_never_suggested() {
    let made = plain(&[("echo safe\x1b[8m; rm -rf ~", 1, 5, "")]);
    assert_eq!(inline(&made, "echo sa"), None);
    assert!(popup(&made, "echo sa").is_empty());
}

#[test]
fn the_popup_is_not_flooded_with_history() {
    let made = plain(&[]);
    for number in 0..100 {
        let text = format!("docker run image{number}");
        made.index.record(&Run { text, when: 5, ..Run::default() });
    }
    let rows = popup(&made, "docker r");
    assert_eq!(rows.iter().filter(|row| row.starts_with("docker run")).count(), HISTORY_ROWS);
}

#[test]
fn inline_text_only_ever_adds_to_the_line() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("Readme.md"), "x").unwrap();
    let cwd = folder.path().to_str().unwrap();
    let made = plain(&[]);
    assert_eq!(inline_at(&made, "cat readm", cwd, ""), None);
    assert_eq!(popup_at(&made, "cat readm", cwd), ["Readme.md"]);
    assert!(made.suggest(&analyse("git status", 5, Place::default()), &[]).is_none());
}

// --- settings --------------------------------------------------------------------------------

#[test]
fn bad_settings_are_reported_and_defaults_used() {
    let text = "colours = {accent = 'red'}\nstray = 1\n\
        [suggestions]\nmin_chars = 'two'\ntypo = 1\nghost = 1\nmin_confidence = 2\n\
        [popup]\nrenderer = 'holo'\nrows = 99\n[completion]\ntimeout_ms = -1\n\
        [privacy]\nexclude = ['(', '^ok', 3]\n[ranking]\nprefix = true\ncontext = 1\n";
    let (settings, problems) = config::check(&text.parse().unwrap());
    assert_eq!(problems.len(), 12, "{problems:#?}");
    for problem in [
        "[colours] is not a section Xorez Hint knows",
        "suggestions.min_chars should be a whole number",
        "suggestions.typo is not a setting Xorez Hint knows",
        "suggestions.ghost should be a true or false",
        "suggestions.min_confidence should be between 0 and 1",
        "popup.renderer should be one of: terminal, gtk, auto",
        "popup.rows should be between 3 and 20",
        "privacy.exclude: 3 is not a valid pattern",
        "ranking.prefix should be a number",
    ] {
        assert!(problems.contains(&problem.into()), "{problem}: {problems:#?}");
    }
    assert_eq!((settings.min_chars, settings.rows, settings.timeout_ms), (2, 8, 600));
    assert_eq!(settings.exclude.len(), 1);
    assert_eq!(settings.ranking, Weights { context: 1.0, ..Weights::default() });
}

#[test]
fn settings_that_cannot_work() {
    let zero = "prefix = 0\ncontext = 0\nfrequency = 0\nrecency = 0\ndirectory = 0\n\
                completion = 0\nacceptance = 0\n";
    let (settings, problems) = config::check(&format!("[ranking]\n{zero}").parse().unwrap());
    assert_eq!((settings.ranking, problems.len()), (Weights::default(), 1));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("config.toml");
    fs::write(&path, "[popup\n").unwrap();
    assert!(config::load(&path).1[0].contains("could not be read"));
    assert!(config::load(folder.path()).1[0].contains("could not be read"));
    assert!(config::load(&folder.path().join("none")).1.is_empty());
}
