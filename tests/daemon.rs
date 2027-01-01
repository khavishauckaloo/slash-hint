//! The daemon when things go wrong. Most of these run it inside the test, one step at a
//! time.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

use nix::sys::signal::Signal;
use serde_json::{Value, json};
use xorez_hint::communication::client::{Client, Unavailable, ask, reach};
use xorez_hint::communication::mailbox::{Kind, Mailbox, split};
use xorez_hint::communication::security::{is_from, is_waiting, process_name};
use xorez_hint::communication::server::{Daemon, End, Refusal};
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::utils::paths::user;

use crate::support::{Reply, Sandbox, pretend, wait, wait_until};

/// A daemon in this process, with an empty history.
fn inside(sandbox: &Sandbox) -> Daemon {
    let _ = fs::remove_file(sandbox.path(".bash_history"));
    Daemon::open(&sandbox.env(), true).unwrap()
}

/// Send messages, and let the daemon work until each has its answer.
fn tell(daemon: &mut Daemon, sandbox: &Sandbox, message: Value) -> Value {
    let mut client = sandbox.client().unwrap();
    client.send(message).unwrap();
    client.set_timeout(Duration::from_millis(1)).unwrap();
    wait("an answer", || {
        daemon.step().unwrap();
        match client.receive() {
            Ok(answer) => Some(answer),
            Err(Unavailable::Silent) => None,
            Err(other) => panic!("{other:?}"),
        }
    })
}

fn own_pid() -> i32 {
    std::process::id() as i32
}

fn suggest(text: &str) -> Value {
    json!({"type": "suggest", "request_id": "1", "buffer": text, "cursor": text.len(),
           "cwd": "/", "path": "/usr/bin:/bin"})
}

#[test]
fn reloading_refreshing_and_forgetting() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    let ran = json!({"type": "ran", "command": "echo one", "cwd": "/", "status": 0, "session": 7});
    tell(&mut daemon, &sandbox, ran);
    assert_eq!(daemon.sessions[&7].previous, "echo one");
    sandbox.write(".config/xorez-hint/config.toml", "[suggestions]\nghost = false\n");
    for kind in ["reload", "refresh"] {
        assert_eq!(tell(&mut daemon, &sandbox, json!({"type": kind}))["type"], "ok");
    }
    assert!(daemon.engine.index.get("echo one").is_some());
    assert_eq!(tell(&mut daemon, &sandbox, suggest("echo o"))["suffix"], "");
    tell(&mut daemon, &sandbox, json!({"type": "clear"}));
    assert!(daemon.engine.index.is_empty() && daemon.sessions[&7].previous.is_empty());
    tell(&mut daemon, &sandbox, json!({"type": "bye", "session": 7}));
    assert!(daemon.sessions.is_empty());
}

#[test]
fn a_signal_reads_the_settings_again() {
    let mut sandbox = Sandbox::started();
    sandbox.write(".config/xorez-hint/config.toml", "[popup]\nrows = 1\n");
    sandbox.signal(Signal::SIGHUP);
    wait_until("the settings", || {
        sandbox.ask(Value::Null).unwrap()["problems"].as_array().unwrap().len() == 1
    });
    sandbox.stop(Signal::SIGINT);
    assert!(sandbox.log().contains("stopped"));
}

#[test]
fn a_typo_only_goes_to_shells_that_can_replace_the_line() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    let mut line = suggest("git stauts");
    assert_eq!(tell(&mut daemon, &sandbox, line.clone())["fix"], "");
    line["fixes"] = true.into();
    assert_eq!(tell(&mut daemon, &sandbox, line)["fix"], "git status");
}

#[test]
fn a_failed_typo_is_not_learned() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    for command in ["git stauts", "false"] {
        let ran = json!({"type": "ran", "command": command, "cwd": "/", "status": 1, "session": 7});
        tell(&mut daemon, &sandbox, ran);
    }
    assert_eq!(daemon.engine.index.len(), 1);
    assert!(daemon.engine.index.get("false").is_some());
}

/// A folder of a network disk that does not answer looks like this.
#[test]
fn a_slow_answer_is_not_waited_for() {
    let mut sandbox = Sandbox::new();
    sandbox.only(&["bash", "sleep"]);
    sandbox.fake("fish", "sleep 20");
    let settings = "[completion]\ntimeout_ms = 5000\n";
    sandbox.write(".config/xorez-hint/config.toml", settings);
    let mut daemon = inside(&sandbox);
    let slow = json!({"type": "complete", "request_id": "slow", "buffer": "frob a", "cursor": 6,
                      "cwd": "/", "native": true});
    let mut client = sandbox.client().unwrap();
    client.send(slow).unwrap();
    daemon.step().unwrap();
    // Meanwhile others are answered, and a newer question stops the old one.
    let began = Instant::now();
    assert_eq!(tell(&mut daemon, &sandbox, json!({"type": "status"}))["type"], "status");
    client.send(suggest("git st")).unwrap();
    wait_until("the newer answer", || {
        daemon.step().unwrap();
        client.set_timeout(Duration::from_millis(1)).unwrap();
        client.receive().is_ok_and(|answer| answer["request_id"] == "1")
    });
    assert!(began.elapsed() < Duration::from_secs(4));
}

#[test]
fn a_question_that_takes_too_long_gets_an_empty_answer() {
    let mut sandbox = Sandbox::new();
    sandbox.only(&["bash", "sleep"]);
    // It ignores the time limit by starting something that holds on to its output.
    sandbox.fake("fish", "sleep 0.4; echo late");
    sandbox.write(".config/xorez-hint/config.toml", "[completion]\ntimeout_ms = 50\n");
    let mut daemon = inside(&sandbox);
    let slow = json!({"type": "complete", "request_id": "slow", "buffer": "frob a", "cursor": 6,
                      "cwd": "/", "native": true});
    let answer = tell(&mut daemon, &sandbox, slow);
    assert_eq!(
        (answer["request_id"].as_str(), answer["suggestions"].as_array().unwrap().len()),
        (Some("slow"), 0)
    );
}

#[test]
fn closed_shells_are_noticed_and_an_idle_daemon_leaves() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    daemon.clean_every = Duration::ZERO;
    daemon.idle = Duration::from_millis(50);
    for session in [own_pid(), 999_999_999] {
        let hello = json!({"type": "hello", "session": session, "shell": "zsh", "names": "a b"});
        tell(&mut daemon, &sandbox, hello);
    }
    // The first look comes after a minute, so ask for one now.
    let folder = sandbox.runtime("sessions");
    fs::write(folder.join("999999998.hello"), "").unwrap();
    daemon.look_soon();
    wait_until("the closed shells to go", || {
        assert_eq!(daemon.step().unwrap(), None);
        !daemon.sessions.contains_key(&999_999_999) && !folder.join("999999998.hello").exists()
    });
    assert!(daemon.sessions.contains_key(&own_pid()));
    tell(&mut daemon, &sandbox, json!({"type": "bye", "session": own_pid()}));
    assert_eq!(daemon.run().unwrap(), End::Stopped);
}

#[test]
fn files_of_closed_shells_are_cleaned_up_at_the_start() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.runtime("sessions")).unwrap();
    for name in ["999999999.hello", "999999999.req"] {
        fs::write(sandbox.runtime("sessions").join(name), "").unwrap();
    }
    let hello = json!({"v": 1, "type": "hello", "shell": "fish", "names": "mine"});
    fs::write(sandbox.runtime(&format!("sessions/{}.hello", own_pid())), format!("{hello}\n"))
        .unwrap();
    let daemon = inside(&sandbox);
    assert_eq!(fs::read_dir(sandbox.runtime("sessions")).unwrap().count(), 1);
    assert!(daemon.sessions[&own_pid()].names.contains("mine"));
}

#[test]
fn a_disk_that_is_full() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    daemon.save_after = Duration::ZERO;
    daemon.database.db.execute_batch("DROP TABLE sequences; PRAGMA query_only = ON").unwrap();
    let ran = json!({"type": "ran", "command": "echo one", "cwd": "/", "status": 0, "session": 7});
    tell(&mut daemon, &sandbox, ran);
    wait_until("it to try", || {
        daemon.step().unwrap();
        !daemon.database.has_waiting()
    });
    // It goes on from memory.
    assert_eq!(tell(&mut daemon, &sandbox, suggest("echo o"))["suffix"], "ne");
    tell(&mut daemon, &sandbox, json!({"type": "reload"}));
}

/// Reading from a pipe nobody writes to is as slow as a disk can be.
#[test]
fn a_disk_that_hangs() {
    let mut sandbox = Sandbox::new();
    sandbox.vars.remove("PATH");
    let mut daemon = inside(&sandbox);
    fs::create_dir(sandbox.path("work/.git")).unwrap();
    let head = sandbox.path("work/.git/HEAD");
    nix::unistd::mkfifo(&head, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let work = sandbox.path("work");
    let question = json!({"type": "complete", "request_id": "1", "buffer": "git switch ",
                          "cursor": 11, "cwd": work});
    // The first questions leave threads behind. After too many there are no new ones.
    for _ in 0..34 {
        let answer = tell(&mut daemon, &sandbox, question.clone());
        assert!(answer["suggestions"].as_array().unwrap().is_empty());
    }
    let began = Instant::now();
    tell(&mut daemon, &sandbox, question);
    assert!(began.elapsed() < Duration::from_millis(200));
    // The disk is back.
    let mut end = OpenOptions::new().read(true).write(true).open(head).unwrap();
    end.write_all(b"ref: refs/heads/main\n").unwrap();
    drop(end);
}

#[test]
fn history_that_is_not_imported() {
    let sandbox = Sandbox::new();
    sandbox.write(".config/xorez-hint/config.toml", "[history]\nimport = false\n");
    assert!(Daemon::open(&sandbox.env(), false).unwrap().engine.index.is_empty());
}

#[test]
fn choices_are_not_kept_in_private() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    fs::write(sandbox.paths().private_marker(), "").unwrap();
    let yes = json!({"type": "feedback", "text": "echo x", "accepted": true, "session": 7});
    tell(&mut daemon, &sandbox, yes);
    assert!(daemon.engine.feedback.lock().unwrap().is_empty());
}

#[test]
fn history_that_cannot_be_read() {
    let mut sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.path(".local/share/fish")).unwrap();
    // A file that is there, but gives an error to everybody who reads it.
    let file = sandbox.path(".local/share/fish/fish_history");
    std::os::unix::fs::symlink("/proc/self/mem", file).unwrap();
    sandbox.start();
    assert!(sandbox.log().contains("cannot read the fish history"), "{}", sandbox.log());
    assert!(sandbox.ask(Value::Null).unwrap()["commands"].as_i64().unwrap() > 0);
}

#[test]
fn import_takes_only_what_is_new() {
    let mut sandbox = Sandbox::new();
    let now = xorez_hint::core::engine::now() as i64;
    sandbox.write(".bash_history", &format!("#{}\ngit status\n", now - 50));
    sandbox.start();
    sandbox.run(&["import"]).says(0, &["Added 0 commands."]);
    let more = format!("#{}\ngit status\n#{}\nmake all\n", now - 50, now + 50);
    sandbox.write(".bash_history", &more);
    sandbox.run(&["import"]).says(0, &["Added 1 commands."]);
}

#[test]
fn many_dismissals_do_not_pile_up() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    let mut client = sandbox.client().unwrap();
    for number in 0..205 {
        let text = format!("echo {number}");
        client
            .send(json!({"type": "feedback", "text": text, "accepted": false, "session": 7}))
            .unwrap();
        daemon.step().unwrap();
    }
    wait_until("all of them", || {
        daemon.step().unwrap();
        daemon.sessions[&7].dismissed.last().is_some_and(|last| last == "echo 204")
    });
    assert_eq!(daemon.sessions[&7].dismissed.len(), 200);
    let yes = json!({"type": "feedback", "text": "echo 204", "accepted": true, "session": 7});
    tell(&mut daemon, &sandbox, yes);
    assert_eq!(daemon.sessions[&7].dismissed.len(), 199);
    tell(&mut daemon, &sandbox, json!({"type": "reload"})); // they come back from the database
    let feedback = daemon.engine.feedback.lock().unwrap().clone();
    assert_eq!((feedback["echo 3"], feedback["echo 204"]), ((0.0, 1.0), (1.0, 1.0)));
}

#[test]
fn a_shell_that_does_not_read_its_answers_is_dropped() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    let mut stream = UnixStream::connect(sandbox.paths().socket()).unwrap();
    stream.set_nonblocking(true).unwrap();
    let questions = "{\"v\":1,\"type\":\"status\"}\n".repeat(1000);
    while match stream.write(questions.as_bytes()) {
        Ok(_) => true,
        Err(error) => error.kind() == std::io::ErrorKind::WouldBlock,
    } {
        daemon.step().unwrap();
    }
    assert_eq!(tell(&mut daemon, &sandbox, json!({"type": "status"}))["type"], "status");
}

/// As with "xorez-hint restart": the old one is still saving when the new one starts.
#[test]
fn a_daemon_waits_for_one_that_is_stopping() {
    let sandbox = Sandbox::new();
    let old = inside(&sandbox);
    fs::remove_file(sandbox.paths().socket()).unwrap();
    std::thread::scope(|scope| {
        let new = scope.spawn(|| Daemon::open(&sandbox.env(), false).map(drop));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!new.is_finished());
        drop(old);
        assert_eq!(new.join().unwrap(), Ok(()));
    });
}

#[test]
fn a_database_of_a_newer_version_is_left_alone() {
    let sandbox = Sandbox::new();
    drop(inside(&sandbox));
    let path = sandbox.paths().database();
    let newer = rusqlite::Connection::open(&path).unwrap();
    newer.execute_batch("PRAGMA user_version = 99").unwrap();
    drop(newer);
    sandbox.run(&["daemon"]).says(1, &["cannot start", "newer version"]);
    assert!(path.exists());
    let refused = Daemon::open(&sandbox.env(), false).err().unwrap();
    assert!(matches!(refused, Refusal::Broken(_)));
}

#[test]
fn a_database_without_its_tables() {
    let sandbox = Sandbox::new();
    drop(inside(&sandbox));
    let path = sandbox.paths().database();
    rusqlite::Connection::open(&path).unwrap().execute_batch("DROP TABLE commands").unwrap();
    let daemon = inside(&sandbox); // a new one takes its place
    assert!(daemon.database.load().is_ok());
}

#[test]
fn nonsense_in_the_mailfolderis_skipped() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    let good = json!({"v": 1, "type": "ran", "command": "ls", "cwd": "/", "status": 0});
    let path = sandbox.runtime(&format!("sessions/{}.log", own_pid()));
    fs::write(path, format!("nonsense\n\n{good}\n")).unwrap();
    fs::write(sandbox.runtime("sessions/notes.txt"), "x").unwrap();
    wait_until("the message", || {
        daemon.step().unwrap();
        daemon.engine.index.get("ls").is_some()
    });
}

#[test]
fn an_answer_by_mail() {
    let sandbox = Sandbox::new();
    let mut daemon = inside(&sandbox);
    let mut question = suggest("git stauts");
    (question["v"], question["fixes"], question["shell"]) = (1.into(), true.into(), "fish".into());
    let file = |ending: &str| sandbox.runtime(&format!("sessions/{}.{ending}", own_pid()));
    fs::write(file("req"), format!("{question}\n")).unwrap();
    wait_until("the reply", || {
        daemon.step().unwrap();
        file("reply").exists()
    });
    assert_eq!(fs::read_to_string(file("reply")).unwrap(), "1\t\tgit status\n");
}

// --- the mailbox ---------------------------------------------------------------------------

#[test]
fn a_folder_that_cannot_be_watched() {
    assert!(Mailbox::open("/no/such/folder".as_ref()).is_err());
}

#[test]
fn names_of_mail() {
    assert_eq!(split("123.req"), Some((123, Kind::Request)));
    for name in ["x.req", "123.reply", "123"] {
        assert_eq!(split(name), None);
    }
}

#[test]
fn answering_bash() {
    let folder = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(folder.path()).unwrap();
    assert!(mailbox.arrived().is_empty());
    assert!(mailbox.take(5, Kind::Request).is_empty()); // gone before it was read
    mailbox.answer(5, "1\tone", Shell::Bash); // no pipe: nobody is waiting
    let path = folder.path().join("5.fifo");
    nix::unistd::mkfifo(&path, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let mut end = OpenOptions::new();
    let mut end =
        end.read(true).write(true).custom_flags(nix::libc::O_NONBLOCK).open(path).unwrap();
    mailbox.answer(5, "1\tone", Shell::Bash);
    let mut data = [0; 99];
    let size = end.read(&mut data).unwrap();
    assert_eq!(&data[..size], b"1\tone\n");
    while end.write(&[b'x'; 4096]).is_ok() {} // a pipe nobody empties
    mailbox.answer(5, "2\ttwo", Shell::Bash);
}

#[test]
fn waking_a_program_that_is_not_fish() {
    let folder = tempfile::tempdir().unwrap();
    let mailbox = Mailbox::open(folder.path()).unwrap();
    mailbox.answer(own_pid(), "1\tone", Shell::Fish);
    let reply = folder.path().join(format!("{}.reply", own_pid()));
    assert_eq!(fs::read_to_string(reply).unwrap(), "1\tone\n");
    // A folder in the way cannot be removed: no harm.
    fs::create_dir(folder.path().join("5.log")).unwrap();
    mailbox.forget(5);
    assert!(mailbox.sessions().contains(&5));
}

// --- small parts ------------------------------------------------------------------------------

#[test]
fn who_is_on_the_other_side() {
    let (one, _two) = UnixStream::pair().unwrap();
    assert!(is_from(&one, user()) && !is_from(&one, user() + 1));
    assert_eq!(process_name(999_999_999), "");
    assert!(!is_waiting(999_999_999));
}

#[test]
fn why_there_is_no_answer() {
    let folder = tempfile::tempdir().unwrap();
    let limit = Duration::from_millis(100);
    let address = folder.path().join("socket");
    let why = |address| ask(address, json!({}), limit).unwrap_err();
    assert!(matches!(why(&address), Unavailable::Other(_)));
    drop(UnixListener::bind(&address).unwrap());
    assert_eq!(why(&address), Unavailable::Refused);
    let _told = pretend(&address, vec![Reply::Silence]);
    assert_eq!(why(&address), Unavailable::Silent);
    let _told = pretend(&address, vec![Reply::Leave]);
    assert_eq!(why(&address).to_string(), "connection closed");
    for (error, text) in
        [(Unavailable::Refused, "connection refused"), (Unavailable::Silent, "no answer in time")]
    {
        assert_eq!(error.to_string(), text);
    }
}

/// A daemon that hangs has a queue of connections that is never emptied.
#[test]
fn connecting_never_waits() {
    let folder = tempfile::tempdir().unwrap();
    let address = folder.path().join("socket");
    let _listener = UnixListener::bind(&address).unwrap();
    let began = Instant::now();
    let mut open = Vec::new();
    let full = loop {
        match reach(&address) {
            Ok(stream) => open.push(stream),
            Err(error) => break error,
        }
        assert!(open.len() < 10_000);
    };
    assert_eq!(Unavailable::from(full), Unavailable::Silent);
    assert!(began.elapsed() < Duration::from_secs(5));
    assert!(Client::connect(&address, Duration::from_secs(1)).is_err());
}

#[test]
fn a_folder_somebody_else_made() {
    let sandbox = Sandbox::new();
    File::create(sandbox.base().join("run/xorez-hint")).unwrap();
    sandbox.run(&["daemon"]).says(1, &["cannot start", "belongs to somebody else"]);
}
