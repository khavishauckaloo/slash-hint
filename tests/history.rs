use std::fs;
use std::os::unix::fs::PermissionsExt;

use regex::Regex;
use rusqlite::Connection;
use slash_hint::core::candidate::Candidate;
use slash_hint::core::context::{Place, analyse};
use slash_hint::core::filters::{Filter, has_secret, normalise};
use slash_hint::core::tokenizer::Shell;
use slash_hint::sources::history::{
    HistoryIndex, Rows, Run, file, lines, parse_bash, parse_fish, parse_zsh, read, unmetafy,
};
use slash_hint::storage::database::{Database, Item, Trouble, Verdict};
use slash_hint::storage::migrations::{STEPS, version};

use crate::support::Sandbox;

type Lines<'a> = &'a [(&'a str, Option<i64>)];

#[track_caller]
fn same(found: Vec<(String, Option<i64>)>, expected: Lines) {
    let found: Vec<_> = found.iter().map(|(text, when)| (text.as_str(), *when)).collect();
    assert_eq!(found, expected);
}

#[test]
fn fish_history() {
    let text = "- cmd: git status\n  when: 1700000000\n  paths:\n    - x\n\
                - cmd: echo a\\nb\n  when: 1700000001\n- cmd: echo \\\\n\\x\n  when: 1700000002\n\
                - cmd: last\n";
    same(
        parse_fish(text),
        &[
            ("git status", Some(1_700_000_000)),
            ("echo a\nb", Some(1_700_000_001)),
            ("echo \\n\\x", Some(1_700_000_002)),
            ("last", None),
        ],
    );
}

#[test]
fn zsh_history() {
    let text = ": 1700000000:0;git status\nplain line\n\n: 1700000001:3;echo a\\\nb\n: x;y\n";
    same(
        parse_zsh(text),
        &[
            ("git status", Some(1_700_000_000)),
            ("plain line", None),
            ("echo a\nb", Some(1_700_000_001)),
            (": x;y", None),
        ],
    );
    assert_eq!(unmetafy(b"caf\xc3\x83\x89"), "café".as_bytes());
    assert_eq!(unmetafy(b"plain"), b"plain");
}

#[test]
fn bash_history() {
    let text = "ls\n#1700000000\ngit status\n#not a time\n";
    let expected: Lines =
        &[("ls", None), ("git status", Some(1_700_000_000)), ("#not a time", None)];
    same(parse_bash(text), expected);
}

#[test]
fn history_files() {
    let sandbox = Sandbox::new();
    let env = sandbox.env();
    assert_eq!(file(Shell::Fish, &env), None);
    sandbox.write(".local/share/fish/fish_history", "- cmd: one\n");
    sandbox.write(".histfile", "two\n");
    for (shell, command) in [(Shell::Fish, "one"), (Shell::Zsh, "two"), (Shell::Bash, "git status")]
    {
        let rows = read(shell, &file(shell, &env).unwrap(), 1000).unwrap();
        assert_eq!(rows[0].0, command);
    }
    // Only the newest part of a huge file is read.
    let path = sandbox.write("long", "first command\nsecond command\nthird\n");
    same(read(Shell::Bash, &path, 15).unwrap(), &[("third", None)]);
}

#[test]
fn secrets_are_recognised() {
    for command in [
        "mysql -u root -phunter2",
        "mysqldump --password=hunter2 db",
        "export GITHUB_TOKEN=abc",
        "AWS_SECRET_ACCESS_KEY=x aws s3 ls",
        "set -x API_KEY abc",
        "sshpass -p x ssh host",
        "curl -H \"Authorization: Bearer abc\" https://x.org",
        "curl -u me:pw https://x.org",
        "git clone https://me:pw@github.com/a/b",
        "echo ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "aws configure set key AKIAIOSFODNN7EXAMPLE",
        "echo pw | sudo -S ls",
        "tool --api-key abc",
        "tool --client-secret=abc",
        "wget 'https://x.org/a?token=abc'",
        "x eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0",
        "gpg --passphrase abc -d f",
        "login Zx81kQpT7vB2nM4cR9sW3yL6",
        "tool --auth abc",
        "http x.org Authorization:abc",
    ] {
        assert!(has_secret(command), "{command}");
        assert!(!Filter::new(&[]).allows(command));
    }
}

#[test]
fn ordinary_commands_are_kept() {
    for command in [
        "git status",
        "ls ~/tokens",
        "vim secrets.py",
        "man passwd",
        "cat /etc/passwd",
        "ssh-keygen -t ed25519",
        "git log --author me",
        "git checkout 3f2a9bc81d",
        "docker run -p 80:80 nginx",
        "docker exec 3f2a9bc81d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a sh",
        "cd /home/me/Projects/2024/ClientWork/Website",
        "grep -r password src",
        "scp a.txt host:b",
        "git log --author=Me",
    ] {
        assert!(Filter::new(&[]).allows(command), "{command}");
    }
}

#[test]
fn other_things_that_are_not_stored() {
    let filter = Filter::new(&[Regex::new(r"^gpg\b").unwrap()]);
    // One is typed after a space on purpose, one is excluded in the settings.
    let long = "x ".repeat(1000);
    for command in [" ls", "gpg -d file", "echo a\necho b", "echo \x1b[31m", &long, ""] {
        assert!(!filter.allows(command), "{command}");
    }
}

#[test]
fn messages_are_cut_before_storing() {
    for (command, stored) in [
        ("git commit -m \"private words\"", "git commit -m \""),
        ("git commit -am 'private'", "git commit -am '"),
        ("git commit --message=private", "git commit --message=\""),
        ("git commit --amend", "git commit --amend"),
        ("  git   status ", "git   status"),
        ("make", "make"),
    ] {
        assert_eq!(normalise(command), stored);
    }
}

fn run(text: &str, when: i64, folder: &str, previous: &str) -> Run {
    let (text, folder, previous) = (text.into(), folder.into(), previous.into());
    Run { text, when, folder, previous, ..Run::default() }
}

fn found(index: &HistoryIndex, text: &str, previous: &str) -> Vec<Candidate> {
    let place = Place { cwd: "/w".into(), previous: previous.into(), ..Place::default() };
    let mut out = Vec::new();
    lines(index, &analyse(text, text.len(), place), 160.0, &mut out);
    out
}

#[test]
fn only_the_last_command_of_a_line_is_completed() {
    let index = HistoryIndex::new(100);
    assert!(index.is_empty());
    index.record(&run("git push", 1, "", ""));
    let found = found(&index, "make && git pu", "");
    assert_eq!(found[0].buffer, "make && git push");
}

#[test]
fn counts_folders_and_sequences() {
    let index = HistoryIndex::new(100);
    for _ in 0..3 {
        index.record(&run("make test", 100, "/w", "make"));
    }
    index.record(&run("make test", 100, "/other", ""));
    let row = found(&index, "make t", "make").remove(0);
    assert_eq!((row.count, row.age, row.here), (4.0, Some(60.0), 0.75));
    assert!(row.context > found(&index, "make t", "")[0].context);
    assert_eq!(index.after("make", "make test"), 1.0);
}

#[test]
fn the_most_used_and_the_newest_are_both_offered() {
    let index = HistoryIndex::new(1000);
    let rows = (0..100).map(|n| (format!("echo {n}"), f64::from(100 - n), f64::from(n), 0.0));
    index.load(Rows { commands: rows.collect(), ..Rows::default() });
    let texts: Vec<_> = found(&index, "echo ", "").into_iter().map(|row| row.text).collect();
    assert_eq!(texts.len(), 60);
    assert!(texts.contains(&"echo 0".into()) && texts.contains(&"echo 99".into()));
}

#[test]
fn the_index_keeps_its_size() {
    let index = HistoryIndex::new(100);
    index.record(&run("echo often", 1, "", ""));
    index.record(&run("echo often", 1, "", ""));
    for number in 0..500 {
        index.record(&run(&format!("echo {number}"), number, "/w", ""));
    }
    assert!(index.len() <= 111);
    assert!(index.get("echo 499").is_some() && index.get("echo often").unwrap().count == 2.0);
    assert_eq!(index.used(&["echo", "0"]), (0.0, 0.0));
}

fn opened(folder: &tempfile::TempDir) -> Database {
    Database::open(&folder.path().join("db")).unwrap()
}

#[test]
fn the_database_gives_back_what_it_was_given() {
    let folder = tempfile::tempdir().unwrap();
    let mut database = opened(&folder);
    database.add(Item::Run(run("git add .", 10, "/w", "")));
    database.add(Item::Run(run("git commit", 20, "/w", "git add .")));
    database.add(Item::Run(Run { failed: true, ..run("git add .", 30, "/w", "") }));
    let (key, category) = ("git add .".into(), "HISTORY".into());
    database.add(Item::Verdict(Verdict { key, category, accepted: true, when: 40 }));
    database.add(Item::Run(run("nowhere", 50, "", "")));
    assert!(database.has_waiting());
    database.flush().unwrap();
    database.set("number", 7).unwrap();
    drop(database);
    let database = opened(&folder);
    let (rows, feedback) = database.load().unwrap();
    assert!(rows.commands.contains(&("git add .".into(), 2.0, 30.0, 1.0)));
    assert!(rows.folders.contains(&("git add .".into(), "/w".into(), 2.0)));
    assert_eq!(rows.follows, [("git add .".into(), "git commit".into(), 1.0)]);
    assert_eq!(feedback, [("git add .".into(), (1.0, 0.0))]);
    assert_eq!((database.get("number").unwrap(), database.get("none").unwrap()), (Some(7), None));
    let mode = fs::metadata(folder.path().join("db")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let index = HistoryIndex::new(100);
    let gone = ("gone".into(), "/w".into(), 1.0);
    index.load(Rows { folders: [rows.folders, vec![gone]].concat(), ..rows });
    assert_eq!(index.after("git add .", "git commit"), 1.0);
    assert_eq!(index.get("git add .").unwrap().folders["/w"], 2.0);
}

#[test]
fn an_older_database_is_brought_up_to_date() {
    let folder = tempfile::tempdir().unwrap();
    let old = Connection::open(folder.path().join("db")).unwrap();
    let rows = "PRAGMA user_version = 1; INSERT INTO commands (text, count) VALUES ('ls', 3);";
    old.execute_batch(&format!("{}{rows}", STEPS[0])).unwrap();
    drop(old);
    let database = opened(&folder);
    assert_eq!(version(&database.db).unwrap(), STEPS.len());
    assert_eq!(database.load().unwrap().0.commands, [("ls".into(), 3.0, 0.0, 0.0)]);
    database.db.execute_batch("PRAGMA user_version = 99").unwrap();
    drop(database);
    let newer = Database::open(&folder.path().join("db"));
    assert!(matches!(newer, Err(Trouble::Newer)));
}

#[test]
fn clearing_leaves_nothing_in_the_file() {
    let folder = tempfile::tempdir().unwrap();
    let mut database = opened(&folder);
    database.add(Item::Run(run("very-recognisable-command", 1, "/w", "")));
    database.flush().unwrap();
    database.clear().unwrap();
    drop(database);
    let data = fs::read(folder.path().join("db")).unwrap();
    assert!(!String::from_utf8_lossy(&data).contains("very-recognisable"));
}

#[test]
fn nothing_is_half_saved() {
    let folder = tempfile::tempdir().unwrap();
    let mut database = opened(&folder);
    database.db.execute_batch("DROP TABLE feedback").unwrap();
    database.add(Item::Run(run("ls", 1, "/w", "")));
    let (key, category) = ("ls".into(), String::new());
    database.add(Item::Verdict(Verdict { key, category, accepted: false, when: 1 }));
    assert!(database.flush().is_err());
    let count = database.db.query_row("SELECT count(*) FROM commands", [], |row| row.get(0));
    assert_eq!(count, Ok(0));
}
