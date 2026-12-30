//! The window, on a real X11 display. Without one, or without the tools to press keys,
//! this is not tested.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use std::{fs, thread};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::{Value, json};

use crate::support::{Done, Sandbox, wait, wait_until, which};

/// Everything here shares one mouse, so only one test at a time.
static MOUSE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn has_screen() -> bool {
    let tools = ["xterm", "xdotool", "openbox"].iter().all(|tool| which(tool).is_some());
    let good = std::env::var("DISPLAY").is_ok() && tools;
    if !good {
        eprintln!("no display, xterm, xdotool or openbox, so the window is not tested");
    }
    good
}

fn window(sandbox: &Sandbox) -> PathBuf {
    sandbox.env().root().join("lib/slash-hint/slash-hint-window")
}

fn command(sandbox: &Sandbox) -> Command {
    let mut command = Command::new(window(sandbox));
    command.env_clear().envs(&sandbox.vars).stderr(Stdio::null());
    command
}

fn xdotool(sandbox: &Sandbox, words: &[&str]) -> String {
    let done = Command::new("xdotool").args(words).env_clear().envs(&sandbox.vars).output();
    String::from_utf8(done.unwrap().stdout).unwrap().trim().to_owned()
}

/// The window, if it is on the screen. It belongs to this process.
fn visible(sandbox: &Sandbox) -> Option<String> {
    let found = xdotool(sandbox, &["search", "--onlyvisible", "--name", "^Slash Hint$"]);
    found.lines().next().map(str::to_owned)
}

/// x, y, width and height.
fn place(sandbox: &Sandbox, window: &str) -> [i32; 4] {
    let text = xdotool(sandbox, &["getwindowgeometry", "--shell", window]);
    ["X=", "Y=", "WIDTH=", "HEIGHT="].map(|name| {
        let line = text.lines().find_map(|line| line.strip_prefix(name));
        line.unwrap().parse().unwrap()
    })
}

struct Running<'a> {
    sandbox: &'a Sandbox,
    child: Child,
}

impl<'a> Running<'a> {
    fn start(sandbox: &'a Sandbox) -> Running<'a> {
        let child = command(sandbox).spawn().unwrap();
        let running = Running { sandbox, child };
        wait_until("the window program", || running.connect().is_ok());
        running
    }

    fn connect(&self) -> std::io::Result<UnixStream> {
        UnixStream::connect(self.sandbox.paths().window_socket())
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn show(terminal: u32, row: i32, count: usize, selected: usize) -> Value {
    let rows: Vec<Value> = (0..count)
        .map(|n| {
            let about = if n % 2 == 0 { "" } else { "About it" };
            let kinds = ["FILE", "DIRECTORY", "COMMAND", "OPTION", "HISTORY", "HOST", "ARGUMENT"];
            json!({"text": format!("name{n}"), "description": about, "kind": kinds[n % 7]})
        })
        .collect();
    json!({"type": "show", "window": terminal, "row": row, "column": 3, "cell": [9.0, 18.0],
           "selected": selected, "rows": rows})
}

fn send(mut stream: &UnixStream, message: &Value) {
    stream.write_all(format!("{message}\n").as_bytes()).unwrap();
}

/// What the window says next.
fn next(mut stream: &UnixStream) -> Value {
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut line = Vec::new();
    let mut byte = [0];
    while byte[0] != b'\n' {
        stream.read_exact(&mut byte).unwrap();
        line.push(byte[0]);
    }
    serde_json::from_slice(&line).unwrap()
}

fn root(sandbox: &Sandbox) -> u32 {
    // The window of the whole screen will do as "the terminal".
    let text = xdotool(sandbox, &["search", "--maxdepth", "0", "--name", ".*"]);
    text.lines().next().and_then(|line| line.parse().ok()).unwrap_or(0)
}

#[test]
fn the_window_program_without_a_display() {
    let mut sandbox = Sandbox::new();
    if !window(&sandbox).exists() {
        return;
    }
    sandbox.vars.remove("DISPLAY");
    sandbox.run(&["ui"]).says(1, &["needs an X11 display"]);
    let done = Done::from(command(&sandbox).arg("--check").output().unwrap());
    done.says(0, &["GTK 4.", "libadwaita"]);
    assert!(sandbox.run(&["doctor"]).out.contains("and libadwaita for the window popup"));
}

#[test]
fn a_window_program_that_is_missing() {
    let mut sandbox = Sandbox::new();
    let moved = sandbox.base().join("moved");
    crate::support::install(&moved);
    let _ = fs::remove_file(moved.join("lib/slash-hint/slash-hint-window"));
    sandbox.program = moved.join("bin/slash-hint");
    sandbox.run(&["ui"]).says(1, &["the window does not start"]);
}

#[test]
fn only_one_window_program_runs() {
    if !has_screen() {
        return;
    }
    let _mouse = MOUSE.lock().unwrap_or_else(|error| error.into_inner());
    let sandbox = Sandbox::new();
    {
        let _first = Running::start(&sandbox);
        assert_eq!(command(&sandbox).status().unwrap().code(), Some(0));
    }
    // That one was killed and left its socket behind.
    let mut second = Running::start(&sandbox);
    let stream = second.connect().unwrap();
    send(&stream, &show(1, 1, 2, 0));
    assert_eq!(next(&stream)["type"], "failed"); // no such window
    send(&stream, &json!("nonsense"));
    assert_eq!(next(&stream)["type"], "failed");
    // A second popup takes the place of the first.
    let other = second.connect().unwrap();
    send(&other, &show(1, 1, 2, 0));
    assert_eq!(next(&other)["type"], "failed");
    drop(stream);
    slash_hint::ui::window::stop(&sandbox.env());
    let code = wait("it to end", || second.child.try_wait().unwrap()).code();
    assert_eq!(code, Some(0));
    assert!(!sandbox.paths().window_socket().exists());
    slash_hint::ui::window::stop(&sandbox.env()); // nothing runs: no harm
}

#[test]
fn where_it_opens_and_what_the_mouse_does() {
    if !has_screen() {
        return;
    }
    let _mouse = MOUSE.lock().unwrap_or_else(|error| error.into_inner());
    let sandbox = Sandbox::new();
    let running = Running::start(&sandbox);
    xdotool(&sandbox, &["mousemove", "1200", "10"]);
    let screen = root(&sandbox);
    let stream = running.connect().unwrap();
    send(&stream, &show(screen, 2, 30, 0));
    let id = wait("the window", || visible(&sandbox));
    wait_until("its place", || place(&sandbox, &id)[..2] == [18, 40]);
    let [x, y, _, high] = place(&sandbox, &id);
    // Point at the first row but one, then click it.
    let at = |y: i32| [(x + 60).to_string(), y.to_string()];
    let point = |y: i32| {
        let [x, y] = at(y);
        xdotool(&sandbox, &["mousemove", &x, &y]);
        xdotool(&sandbox, &["mousemove_relative", "3", "0"]);
    };
    point(y + 60);
    let hover = next(&stream);
    assert_eq!((&hover["type"], hover["index"].as_i64().unwrap() > 0), (&json!("hover"), true));
    xdotool(&sandbox, &["click", "1"]);
    assert_eq!(next(&stream), json!({"type": "click", "index": hover["index"]}));
    // Scrolling follows the selection, down and up again.
    xdotool(&sandbox, &["mousemove", "1200", "10"]);
    send(&stream, &show(screen, 2, 30, 25));
    thread::sleep(Duration::from_millis(500));
    point(y + 60);
    let later = next(&stream)["index"].as_i64().unwrap();
    assert!(later > 10, "{later}");
    xdotool(&sandbox, &["mousemove", "1200", "10"]);
    send(&stream, &show(screen, 2, 30, 0));
    thread::sleep(Duration::from_millis(500));
    send(&stream, &show(screen, 2, 30, 99)); // there is no such row
    thread::sleep(Duration::from_millis(300));
    point(y + 100);
    assert!(next(&stream)["index"].as_i64().unwrap() < 5);
    // Near the bottom it opens above the line. Far outside of every screen it still opens.
    xdotool(&sandbox, &["mousemove", "1200", "10"]);
    send(&stream, &show(screen, 40, 30, 0));
    wait_until("the other side", || {
        let [_, y, _, _] = place(&sandbox, &id);
        y < 40 * 18 - high + 1 && y > 300
    });
    send(&stream, &show(screen, 900, 5, 0));
    wait_until("the far side", || place(&sandbox, &id)[1] > 10_000);
    drop(stream);
    wait_until("it to hide", || visible(&sandbox).is_none());
}

/// xterm, bash, the daemon and the window together, with real keys and a real mouse.
#[test]
fn from_the_keyboard_to_the_window() {
    if !has_screen() {
        return;
    }
    let _mouse = MOUSE.lock().unwrap_or_else(|error| error.into_inner());
    let mut sandbox = Sandbox::new();
    sandbox.write(".config/slash-hint/config.toml", "[popup]\nrenderer = \"gtk\"\n");
    for name in ["script.py", "scraper.py", "scales.py"] {
        sandbox.write(&format!("work/{name}"), &format!("{name}\n"));
    }
    sandbox.start();
    sandbox.write(".bashrc", "PS1='P> '\n");
    sandbox.run(&["setup", "--shell", "bash"]).says(0, &["bash: on"]);
    let run = |words: &[&str]| {
        let mut command = Command::new(words[0]);
        command.args(&words[1..]).env_clear().envs(&sandbox.vars).current_dir(sandbox.path("work"));
        command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    };
    let mut manager = run(&["openbox"]);
    thread::sleep(Duration::from_millis(500));
    let mut xterm = run(&["xterm", "-geometry", "90x20+50+50", "-e", "bash", "-i"]);
    let keys = |words: &[&str]| xdotool(&sandbox, words);
    let terminal = wait("xterm", || {
        let found = keys(&["search", "--onlyvisible", "--class", "xterm"]);
        found.lines().next().map(str::to_owned)
    });
    wait_until("the shell", || fs::read_dir(sandbox.runtime("sessions")).unwrap().count() > 0);
    thread::sleep(Duration::from_millis(500));
    keys(&["windowfocus", "--sync", &terminal]);
    keys(&["type", "--delay", "40", "cat sc"]);
    keys(&["key", "Tab"]); // drawn in the terminal; it starts the window
    wait_until("the window program", || sandbox.paths().window_socket().exists());
    assert_eq!(visible(&sandbox), None);
    keys(&["key", "Escape"]);
    thread::sleep(Duration::from_millis(1000));
    keys(&["key", "Tab"]);
    let popup = wait("the window", || visible(&sandbox));
    assert_eq!(keys(&["getwindowfocus"]), terminal); // the keyboard stays where it was
    wait_until("its place", || {
        let [x, y, _, _] = place(&sandbox, &popup);
        (51..300).contains(&x) && (51..200).contains(&y)
    });
    let [x, y, _, _] = place(&sandbox, &popup);
    keys(&["key", "Down"]);
    let (x, y) = ((x + 60).to_string(), (y + 25).to_string());
    keys(&["mousemove", &x, &y, "click", "1"]);
    wait_until("it to hide", || visible(&sandbox).is_none());
    keys(&["type", "--delay", "40", " > chosen"]);
    keys(&["key", "Return"]);
    let chosen = wait("the result", || {
        let text = fs::read_to_string(sandbox.path("work/chosen")).ok();
        text.filter(|text| !text.is_empty())
    });
    assert!(["scales.py\n", "script.py\n", "scraper.py\n"].contains(&chosen.as_str()));
    sandbox.run(&["stop"]).says(0, &["Stopped."]); // the window program goes with it
    wait_until("the window program to end", || !sandbox.paths().window_socket().exists());
    for child in [&mut xterm, &mut manager] {
        let _ = kill(Pid::from_raw(child.id() as i32), Signal::SIGTERM);
        let _ = child.wait();
    }
}
