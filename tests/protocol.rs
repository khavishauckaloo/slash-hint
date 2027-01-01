use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::thread;

use nix::sys::signal::Signal;
use serde_json::{Value, json};
use xorez_hint::communication::protocol::{Body, request, to_bytes, to_characters};
use xorez_hint::utils::paths::{is_private, make_private, user};

use crate::support::{Done, Sandbox, wait_until};

/// A question about "git st", with some fields changed.
fn suggest(change: Value) -> Value {
    let mut message = json!({
        "v": 1, "type": "suggest", "request_id": "1", "buffer": "git st", "cursor": 6, "cwd": "/",
    });
    for (name, value) in change.as_object().unwrap() {
        message[name] = value.clone();
    }
    message
}

#[test]
fn bad_messages_are_refused() {
    let line = |message: Value| message.to_string().into_bytes();
    for (data, code) in [
        (b"nonsense".to_vec(), "not-json"),
        (b"[1]".to_vec(), "not-an-object"),
        (b"{\"type\":\"status\"}".to_vec(), "wrong-version"),
        (b"{\"v\":1}".to_vec(), "missing-type"),
        (line(json!({"v": 1, "type": "execute"})), "unknown-type"),
        (line(json!({"v": 1, "type": "suggest"})), "missing-buffer"),
        (line(json!({"v": 1, "type": "ran", "command": "x", "cwd": "/"})), "missing-status"),
        (line(suggest(json!({"cursor": 99}))), "bad-cursor"),
        (line(suggest(json!({"cursor": -1}))), "bad-cursor"),
        (line(suggest(json!({"cursor": true}))), "bad-cursor"),
        (line(suggest(json!({"cwd": "relative"}))), "bad-cwd"),
        (line(suggest(json!({"shell": "tcsh"}))), "bad-shell"),
        (line(suggest(json!({"session": 1_u64 << 40}))), "bad-session"),
        (line(suggest(json!({"request_id": "x".repeat(99)}))), "bad-request_id"),
        (line(suggest(json!({"buffer": "x".repeat(70_000)}))), "too-long"),
        (vec![b'['; 60_000], "not-json"),
    ] {
        assert_eq!(request(&data).unwrap_err(), code);
    }
}

#[test]
fn percent_encoding_and_unknown_fields() {
    let message = suggest(json!({
        "buffer": "caf%C3%A9%20%22%zz%", "cursor": 5, "encoding": "percent", "later": 1,
        "path": null,
    }));
    let Body::Suggest { ask, .. } = request(message.to_string().as_bytes()).unwrap().body else {
        panic!("not a suggestion");
    };
    assert_eq!((ask.buffer.as_str(), ask.cursor), ("café \"%zz%", 6)); // é is two bytes
}

#[test]
fn cursors_count_characters_outside() {
    assert_eq!(
        (to_bytes("é x", 1), to_bytes("é x", 3), to_bytes("é x", 4)),
        (Some(2), Some(4), None)
    );
    assert_eq!(to_characters("é x", 4), 3);
}

#[test]
fn only_this_user_can_reach_anything() {
    let sandbox = Sandbox::started();
    for name in ["", "sessions", "daemon.sock"] {
        let mode = fs::metadata(sandbox.runtime(name)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{name}");
    }
    // No network port, of any kind.
    let process = format!("/proc/{}", sandbox.daemon.as_ref().unwrap().id());
    let files = fs::read_dir(format!("{process}/fd")).unwrap().flatten();
    let open: Vec<_> = files.filter_map(|file| fs::read_link(file.path()).ok()).collect();
    assert!(open.iter().any(|file| file.to_string_lossy().starts_with("socket:")));
    for table in ["tcp", "tcp6", "udp", "udp6"] {
        let text = fs::read_to_string(format!("{process}/net/{table}")).unwrap_or_default();
        for row in text.lines().skip(1) {
            let socket = format!("socket:[{}]", row.split_whitespace().nth(9).unwrap());
            assert!(!open.iter().any(|file| file.to_string_lossy() == socket));
        }
    }
}

/// Needs root to become another user.
#[test]
fn another_user_is_refused() {
    if user() != 0 {
        return;
    }
    let sandbox = Sandbox::started();
    // Open the folders up, so that only the check of the daemon itself is left.
    let open = |path: &std::path::Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    for path in [sandbox.base(), &sandbox.base().join("run"), &sandbox.runtime("")] {
        open(path, 0o755);
    }
    open(&sandbox.runtime("daemon.sock"), 0o666);
    let copy = sandbox.base().join("copy");
    fs::copy(&sandbox.program, &copy).unwrap();
    let run = |id: u32| {
        let mut command = std::process::Command::new(&copy);
        command.arg("status").env_clear().envs(&sandbox.vars).uid(id).gid(id).current_dir("/");
        Done::from(command.env("LLVM_PROFILE_FILE", "/dev/null").output().unwrap())
    };
    run(0).says(0, &["Known commands"]);
    run(65534).says(1, &["not running"]);
    wait_until("the log", || sandbox.log().contains("refused a connection from another user"));
}

#[test]
fn an_unsafe_folder_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let (real, link) = (folder.path().join("real"), folder.path().join("link"));
    fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(make_private(&link).unwrap_err().to_string().contains("somebody else"));
    assert!(!is_private(&real) && !is_private(&folder.path().join("none")));
    make_private(&real).unwrap();
    assert!(is_private(&real));
}

#[test]
fn the_daemon_survives_bad_input() {
    let sandbox = Sandbox::started();
    let mut one = sandbox.client().unwrap();
    one.send(json!({"type": "execute", "command": "touch /tmp/x"})).unwrap();
    assert_eq!(one.receive().unwrap()["code"], "unknown-type");
    one.send(json!({"type": "status", "filler": "x".repeat(200_000)})).unwrap();
    assert_eq!(one.receive().unwrap()["code"], "too-long");
    assert!(one.receive().is_err()); // and it hangs up
    assert_eq!(sandbox.ask(Value::Null).unwrap()["type"], "status");
}

#[test]
fn answers_carry_the_id_and_old_requests_are_dropped() {
    let sandbox = Sandbox::started();
    let mut one = sandbox.client().unwrap();
    for number in 0..30 {
        let text = &"git status"[..4 + number % 6];
        let change =
            json!({"request_id": number.to_string(), "buffer": text, "cursor": text.len()});
        one.send(suggest(change)).unwrap();
    }
    let mut numbers: Vec<u32> = Vec::new();
    while numbers.last() != Some(&29) {
        let id = one.receive().unwrap()["request_id"].as_str().unwrap().parse().unwrap();
        numbers.push(id);
    }
    assert!(numbers.is_sorted() && numbers.len() < 30, "{numbers:?}");
}

#[test]
fn a_plain_answer() {
    let sandbox = Sandbox::started();
    let mut one = sandbox.client().unwrap();
    one.send(suggest(json!({"reply": "plain"}))).unwrap();
    // It is not JSON, which is the point.
    assert!(one.receive().is_err());
}

#[test]
fn many_shells_at_once() {
    let sandbox = Sandbox::started();
    thread::scope(|scope| {
        for number in 0..20 {
            let mut one = sandbox.client().unwrap();
            scope.spawn(move || {
                for step in 0..20 {
                    let id = format!("{number}-{step}");
                    one.send(suggest(json!({"request_id": id}))).unwrap();
                    let answer = one.receive().unwrap();
                    assert_eq!(answer["request_id"], id);
                    assert_eq!(answer["suffix"].as_str().unwrap().trim(), "atus");
                }
            });
        }
    });
}

#[test]
fn a_second_daemon_does_not_start() {
    Sandbox::started().run(&["daemon"]).says(1, &["already running"]);
}

#[test]
fn it_starts_again_after_a_crash() {
    let mut sandbox = Sandbox::started();
    sandbox.stop(Signal::SIGKILL);
    assert!(sandbox.runtime("daemon.sock").exists());
    sandbox.start();
    assert!(sandbox.ask(Value::Null).unwrap()["commands"].as_i64().unwrap() > 0);
}

#[test]
fn a_damaged_database_is_put_aside() {
    let mut sandbox = Sandbox::new();
    let state = ".local/state/xorez-hint";
    sandbox.write(&format!("{state}/xorez-hint.db"), &"this is not a database ".repeat(500));
    sandbox.write(&format!("{state}/xorez-hint.db-wal"), "x");
    sandbox.start();
    assert!(sandbox.ask(Value::Null).unwrap()["commands"].as_i64().unwrap() > 0);
    let names = fs::read_dir(sandbox.path(state)).unwrap().flatten().map(|entry| entry.file_name());
    assert!(names.into_iter().any(|name| name.to_str().unwrap().contains("damaged")));
}

#[test]
fn learning_privacy_and_clearing() {
    let mut sandbox = Sandbox::new();
    sandbox.write(".bash_history", "git status\n");
    sandbox.start();
    fn ran(sandbox: &Sandbox, command: &str, status: i32) {
        let message = json!({"type": "ran", "command": command, "cwd": "/", "status": status});
        assert_eq!(sandbox.ask(message).unwrap()["type"], "ok");
    }
    fn known(sandbox: &Sandbox) -> i64 {
        sandbox.ask(Value::Null).unwrap()["commands"].as_i64().unwrap()
    }
    fn ghost(sandbox: &Sandbox, text: &str) -> String {
        let answer = sandbox.ask(suggest(json!({"buffer": text, "cursor": text.len()}))).unwrap();
        answer["suffix"].as_str().unwrap().to_owned()
    }
    ran(&sandbox, "echo recognisable-one", 0);
    assert_eq!((ghost(&sandbox, "echo reco").as_str(), known(&sandbox)), ("gnisable-one", 2));
    ran(&sandbox, "tool --password hunter2secret", 0);
    ran(&sandbox, "nosuch thing", 127);
    ran(&sandbox, " echo after a space", 0);
    assert_eq!(known(&sandbox), 2);
    sandbox.run(&["privacy", "on"]).says(0, &["Private"]);
    ran(&sandbox, "echo recognisable-two", 0);
    assert_eq!(known(&sandbox), 2);
    sandbox.run(&["privacy", "off"]).says(0, &["learns"]);
    ran(&sandbox, "echo recognisable-three", 0);
    assert_eq!(known(&sandbox), 3);

    sandbox.stop(Signal::SIGTERM); // and it is still there after a restart
    sandbox.start();
    assert_eq!(known(&sandbox), 3);
    sandbox.run(&["clear", "--yes"]).says(0, &["Forgotten"]);
    assert_eq!((known(&sandbox), ghost(&sandbox, "echo reco").as_str()), (0, ""));
    sandbox.stop(Signal::SIGTERM);
    sandbox.start();
    assert_eq!(known(&sandbox), 0); // the shell history is not imported again
    sandbox.stop(Signal::SIGTERM);
    let files = fs::read_dir(sandbox.path(".local/state/xorez-hint")).unwrap().flatten();
    let mut all = sandbox.log();
    for file in files {
        all += &String::from_utf8_lossy(&fs::read(file.path()).unwrap());
    }
    assert!(!all.contains("hunter2") && !all.contains("recognisable"));
}
