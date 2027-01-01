//! A private home, a private daemon and a real terminal for the tests.
//!
//! Nothing here touches the settings, history or daemon of whoever runs the tests.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color, Processor, Rgb};
use nix::fcntl::{FcntlArg, FdFlag, fcntl};
use nix::poll::{PollFd, PollFlags, poll};
use nix::pty::{Winsize, openpty};
use nix::sys::signal::{Signal, kill};
use nix::unistd::{Pid, setsid};
use serde_json::Value;
use xorez_hint::communication::client::{Client, Unavailable};
use xorez_hint::core::tokenizer::Shell;
use xorez_hint::utils::env::Env;
use xorez_hint::utils::paths::Paths;

pub const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// The programs, laid out as they are installed. The adapters look for them there.
fn stage() -> &'static Path {
    static STAGE: OnceLock<PathBuf> = OnceLock::new();
    STAGE.get_or_init(|| {
        let stage = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stage");
        let _ = fs::remove_dir_all(&stage);
        install(&stage);
        stage
    })
}

/// Lay out a copy below a folder.
pub fn install(to: &Path) {
    let program = Path::new(env!("CARGO_BIN_EXE_xorez-hint"));
    let window = program.with_file_name("xorez-hint-window");
    let shells = ["bash", "fish", "zsh"].map(|name| {
        let name = format!("adapter.{name}");
        (Path::new(ROOT).join("shell").join(&name), format!("share/xorez-hint/{name}"))
    });
    let files = [
        (program.to_owned(), "bin/xorez-hint".to_owned()),
        (window, "lib/xorez-hint/xorez-hint-window".to_owned()),
    ];
    let shared = to.join("share/xorez-hint");
    fs::create_dir_all(&shared).unwrap();
    let archive = Path::new(ROOT).join("vendor/blesh.tar.gz");
    let mut unpack = Command::new("tar");
    unpack.arg("xzf").arg(archive).arg("--no-same-owner").arg("-C").arg(shared);
    assert!(unpack.status().unwrap().success());
    for (from, name) in files.into_iter().chain(shells) {
        let to = to.join(name);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        if from.exists() {
            fs::copy(from, to).unwrap();
        }
    }
}

pub fn program() -> PathBuf {
    stage().join("bin/xorez-hint")
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap();
    path.split(':').map(|folder| Path::new(folder).join(name)).find(|path| path.is_file())
}

/// Try until it works.
pub fn wait<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < end, "waited too long: {what}");
        sleep(Duration::from_millis(10));
    }
}

pub fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
    wait(what, || check().then_some(()));
}

/// Six times "git status" and so on.
pub fn usual_history() -> String {
    let lines = [("git status", 6), ("git add .", 3), ("git push", 3)];
    let more = "sudo apt install firefox\necho hello world\necho hello world\n";
    lines.iter().map(|(line, times)| format!("{line}\n").repeat(*times)).collect::<String>() + more
}

pub struct Sandbox {
    folder: tempfile::TempDir,
    pub vars: BTreeMap<String, String>,
    pub program: PathBuf,
    pub daemon: Option<Child>,
}

impl Sandbox {
    /// Empty, but for a bash history.
    pub fn new() -> Sandbox {
        let folder = tempfile::Builder::new().prefix("xorez-hint-test-").tempdir().unwrap();
        for name in ["home", "home/work", "run", "bin"] {
            fs::DirBuilder::new().mode(0o700).create(folder.path().join(name)).unwrap();
        }
        let path = std::env::var("PATH").unwrap();
        let text = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
        let mut vars = BTreeMap::from([
            ("HOME", text("home")),
            ("XDG_RUNTIME_DIR", text("run")),
            ("PATH", format!("{}:{path}", text("bin"))),
            ("TERM", "xterm-256color".into()),
            ("COLORTERM", "truecolor".into()),
            ("LC_ALL", "C.UTF-8".into()),
        ]);
        for name in ["DISPLAY", "XAUTHORITY", "LLVM_PROFILE_FILE"] {
            if let Ok(value) = std::env::var(name) {
                vars.insert(name, value);
            }
        }
        let vars = vars.into_iter().map(|(name, value)| (name.to_owned(), value)).collect();
        let sandbox = Sandbox { folder, vars, program: program(), daemon: None };
        sandbox.write(".bash_history", &usual_history());
        sandbox
    }

    pub fn started() -> Sandbox {
        let mut sandbox = Sandbox::new();
        sandbox.start();
        sandbox
    }

    pub fn base(&self) -> &Path {
        self.folder.path()
    }

    /// A place in the home folder.
    pub fn path(&self, name: &str) -> PathBuf {
        self.base().join("home").join(name)
    }

    pub fn runtime(&self, name: &str) -> PathBuf {
        self.base().join("run/xorez-hint").join(name)
    }

    pub fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    /// A program that is found before the real one of the same name.
    pub fn fake(&self, name: &str, script: &str) {
        let path = self.base().join("bin").join(name);
        make_program(&path, &format!("#!/bin/sh\n{script}\n"));
    }

    /// Only these programs can be found.
    pub fn only(&mut self, names: &[&str]) {
        let bin = self.base().join("bin");
        for name in names {
            let _ = symlink(which(name).unwrap(), bin.join(name));
        }
        self.vars.insert("PATH".into(), bin.to_str().unwrap().into());
    }

    /// The same environment, for code that runs inside the test itself.
    pub fn env(&self) -> Env {
        let vars = self.vars.iter().map(|(name, value)| (name.as_str(), value.as_str()));
        Env::new(vars, &self.program)
    }

    pub fn paths(&self) -> Paths {
        Paths::of(&self.env())
    }

    pub fn command(&self, words: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command.args(words).env_clear().envs(&self.vars).current_dir(self.path("work"));
        command.stdin(Stdio::null());
        command
    }

    pub fn run(&self, words: &[&str]) -> Done {
        Done::from(self.command(words).output().unwrap())
    }

    pub fn start(&mut self) {
        let log = File::options().create(true).append(true).open(self.base().join("log")).unwrap();
        let mut command = self.command(&["daemon", "--verbose"]);
        self.daemon = Some(command.stderr(log).stdout(Stdio::null()).spawn().unwrap());
        wait_until("the daemon to start", || self.ask(Value::Null).is_ok());
    }

    /// Ask the daemon. Null asks for its status.
    pub fn ask(&self, message: Value) -> Result<Value, Unavailable> {
        let message =
            if message.is_null() { serde_json::json!({"type": "status"}) } else { message };
        let mut client = self.client()?;
        client.send(message)?;
        client.receive()
    }

    pub fn client(&self) -> Result<Client, Unavailable> {
        Client::connect(&self.paths().socket(), Duration::from_secs(10))
    }

    pub fn signal(&self, signal: Signal) {
        let pid = self.daemon.as_ref().unwrap().id();
        kill(Pid::from_raw(pid as i32), signal).unwrap();
    }

    pub fn stop(&mut self, signal: Signal) {
        if self.daemon.is_some() {
            self.signal(Signal::SIGCONT);
            self.signal(signal);
            self.daemon.take().unwrap().wait().unwrap();
        }
    }

    pub fn log(&self) -> String {
        fs::read_to_string(self.base().join("log")).unwrap_or_default()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        self.stop(Signal::SIGTERM);
        // One that a command started.
        if let Ok(pid) =
            fs::read_to_string(self.runtime("daemon.lock")).map(|_| self.ask(Value::Null))
        {
            let pid = pid.ok().and_then(|answer| answer["pid"].as_i64()).unwrap_or(0) as i32;
            if pid > 1 && pid != std::process::id() as i32 {
                let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
                wait_until("the daemon to stop", || self.ask(Value::Null).is_err());
            }
        }
    }
}

/// Do something with the rights of an ordinary user. root may do everything, and tests
/// often run as root.
pub fn as_nobody(work: impl FnOnce() + Send) {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            // SAFETY: called like this it changes the user of this one thread, which ends
            // right after.
            unsafe { nix::libc::syscall(nix::libc::SYS_setresuid, 65534, 65534, 65534) };
            work();
        });
    });
}

pub fn make_program(path: &Path, text: &str) {
    // Written elsewhere and moved here, or a thread that starts something at the same
    // moment could keep it "busy".
    let part = path.with_extension("part");
    fs::write(&part, text).unwrap();
    fs::set_permissions(&part, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(part, path).unwrap();
}

/// What a command printed.
#[derive(Debug)]
pub struct Done {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

impl From<Output> for Done {
    fn from(output: Output) -> Done {
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        Done { code: output.status.code(), out: text(output.stdout), err: text(output.stderr) }
    }
}

impl Done {
    /// The code, and what the output has to contain.
    #[track_caller]
    pub fn says(&self, code: i32, texts: &[&str]) {
        assert_eq!(self.code, Some(code), "{self:#?}");
        for text in texts {
            assert!(self.out.contains(text) || self.err.contains(text), "no {text:?} in {self:#?}");
        }
    }
}

// --- the terminal ---------------------------------------------------------------------

pub const RIGHT: &str = "\x1b[C";
pub const LEFT: &str = "\x1b[D";
pub const UP: &str = "\x1b[A";
pub const DOWN: &str = "\x1b[B";
pub const WORD_RIGHT: &str = "\x1b[1;5C";
pub const ESCAPE: &str = "\x1b";
pub const ENTER: &str = "\r";
pub const TAB: &str = "\t";
pub const CLEAR: &str = "\x15";

struct Answers(Sender<String>);

impl EventListener for Answers {
    fn send_event(&self, event: Event) {
        // The terminal answers questions, such as where the cursor is.
        if let Event::PtyWrite(text) = event {
            let _ = self.0.send(text);
        }
    }
}

struct Size(usize, usize);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.0
    }
    fn screen_lines(&self) -> usize {
        self.0
    }
    fn columns(&self) -> usize {
        self.1
    }
}

/// A program in a terminal. The screen is what somebody would see.
pub struct Terminal {
    term: Term<Answers>,
    parser: Processor,
    answers: Receiver<String>,
    /// Whether questions of the program are answered.
    pub talks: bool,
    pub tty: Option<File>,
    pub child: Child,
    pub raw: String,
}

const PROMPT: &str = "P> ";

impl Terminal {
    /// Start a program in a terminal of its own.
    pub fn open(command: Command, lines: u16, columns: u16) -> Terminal {
        Terminal::open_sized(command, true, (lines, columns), (0, 0))
    }

    /// `shown`: standard output goes to the terminal too. `pixels`: the size of the
    /// window, which not every terminal knows.
    pub fn open_sized(
        mut command: Command,
        shown: bool,
        (lines, columns): (u16, u16),
        pixels: (u16, u16),
    ) -> Terminal {
        let size =
            Winsize { ws_row: lines, ws_col: columns, ws_xpixel: pixels.0, ws_ypixel: pixels.1 };
        let ends = openpty(&size, None).unwrap();
        // Or a program that another test starts now would keep this terminal open.
        fcntl(&ends.master, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).unwrap();
        let end = || Stdio::from(ends.slave.try_clone().unwrap());
        command.stdin(end()).stderr(end());
        command.stdout(if shown { end() } else { Stdio::piped() });
        // SAFETY: both calls may be used between fork and exec.
        unsafe {
            command.pre_exec(|| {
                setsid()?;
                nix::libc::ioctl(0, nix::libc::TIOCSCTTY, 0);
                Ok(())
            });
        }
        let child = command.spawn().unwrap();
        // It holds copies of the other end, which would keep the terminal open.
        drop(command);
        let (sender, answers) = channel();
        let size = Size(lines.into(), columns.into());
        Terminal {
            term: Term::new(Config::default(), &size, Answers(sender)),
            parser: Processor::new(),
            answers,
            talks: true,
            tty: Some(File::from(ends.master)),
            child,
            raw: String::new(),
        }
    }

    /// A shell with whatever its settings say.
    pub fn shell(sandbox: &Sandbox, shell: Shell, lines: u16, columns: u16) -> Terminal {
        let mut command = Command::new(sandbox.env().which(shell.name()).unwrap());
        command.arg("-i").env_clear().envs(&sandbox.vars).current_dir(sandbox.path("work"));
        let mut terminal = Terminal::open(command, lines, columns);
        terminal.see("the prompt", |t| t.text().contains(PROMPT.trim()));
        terminal.settle();
        terminal
    }

    pub fn send(&mut self, text: &str) {
        self.tty.as_mut().unwrap().write_all(text.as_bytes()).unwrap();
    }

    /// Put something on the screen that the program did not write.
    pub fn show(&mut self, text: &str) {
        self.parser.advance(&mut self.term, text.as_bytes());
    }

    /// Show what arrives within this time. Returns whether anything did.
    pub fn pump(&mut self, limit: Duration) -> bool {
        let Some(tty) = self.tty.as_mut() else { return false };
        let files = &mut [PollFd::new(tty.as_fd(), PollFlags::POLLIN)];
        if poll(files, limit.as_millis() as u16) != Ok(1) {
            return false;
        }
        let mut part = [0; 1 << 16];
        let Ok(size) = tty.read(&mut part) else { return false };
        self.raw += &String::from_utf8_lossy(&part[..size]);
        self.parser.advance(&mut self.term, &part[..size]);
        while let Ok(answer) = self.answers.try_recv() {
            if self.talks {
                let _ = self.tty.as_mut().unwrap().write_all(answer.as_bytes());
            }
        }
        size > 0
    }

    /// Wait until nothing new has arrived for a moment.
    pub fn settle(&mut self) {
        self.settle_for(150);
    }

    pub fn settle_for(&mut self, milliseconds: u64) {
        let end = Instant::now() + Duration::from_secs(10);
        while self.pump(Duration::from_millis(milliseconds)) && Instant::now() < end {}
    }

    /// Wait until the screen is as it should be.
    #[track_caller]
    pub fn see(&mut self, what: &str, check: impl Fn(&Terminal) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !check(self) {
            assert!(Instant::now() < end, "never saw {what} in:\n{}\n", self.text());
            self.pump(Duration::from_millis(20));
        }
    }

    #[track_caller]
    pub fn see_text(&mut self, text: &str) {
        self.see(&format!("{text:?}"), |t| t.text().contains(text));
    }

    /// The line with the cursor, and the grey text after it.
    #[track_caller]
    pub fn see_line(&mut self, typed: &str, ghost: &str) {
        self.see(&format!("{typed:?} with {ghost:?}"), |t| {
            t.typed() == typed && t.ghost().trim_end() == ghost
        });
    }

    /// Press keys one by one, as people do.
    pub fn press(&mut self, text: &str) {
        for c in text.chars() {
            self.send(&c.to_string());
            self.pump(Duration::from_millis(3));
        }
    }

    pub fn key(&mut self, key: &str) {
        self.send(key);
        self.settle();
    }

    pub fn cell(&self, y: usize, x: usize) -> &Cell {
        &self.term.grid()[Line(y as i32)][Column(x)]
    }

    fn cursor(&self) -> (usize, usize) {
        let point = self.term.grid().cursor.point;
        (point.line.0 as usize, point.column.0)
    }

    fn part(&self, y: usize, from: usize, to: usize) -> String {
        let cells = (from..to).map(|x| self.cell(y, x));
        let shown = cells.filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER));
        shown.map(|cell| cell.c).collect()
    }

    /// Every row of the screen.
    pub fn rows(&self) -> Vec<String> {
        (0..self.term.screen_lines()).map(|y| self.part(y, 0, self.term.columns())).collect()
    }

    pub fn text(&self) -> String {
        let rows: Vec<String> = self.rows().iter().map(|row| row.trim_end().to_owned()).collect();
        rows.join("\n").trim_end().to_owned()
    }

    /// The rows that are not empty.
    pub fn lines(&self) -> Vec<String> {
        self.text().lines().filter(|line| !line.is_empty()).map(str::to_owned).collect()
    }

    /// The line with the cursor, without the prompt, grey text included.
    pub fn line(&self) -> String {
        let row = self.part(self.cursor().0, 0, self.term.columns());
        row.strip_prefix(PROMPT).unwrap_or(&row).trim_end().to_owned()
    }

    /// The same, up to the cursor.
    pub fn typed(&self) -> String {
        let (y, x) = self.cursor();
        let row = self.part(y, 0, x);
        row.strip_prefix(PROMPT).unwrap_or(&row).to_owned()
    }

    pub fn ghost(&self) -> String {
        let (y, x) = self.cursor();
        let grey = Color::Spec(Rgb { r: 128, g: 128, b: 128 });
        let cells = (x..self.term.columns()).map(|x| self.cell(y, x));
        cells.take_while(|cell| cell.fg == grey).map(|cell| cell.c).collect()
    }

    /// The rows of the popup.
    pub fn popup(&self) -> Vec<String> {
        let rows = self.rows();
        let inside = rows.iter().filter(|row| row.matches('│').count() == 2);
        inside.map(|row| row.split('│').nth(1).unwrap().trim().to_owned()).collect()
    }

    /// The names in the popup.
    pub fn names(&self) -> Vec<String> {
        let first = |row: &String| row.split(' ').next().unwrap_or_default().to_owned();
        self.popup().iter().map(first).collect()
    }

    /// The name of the selected row.
    pub fn selected(&self) -> String {
        let chosen = Color::Spec(Rgb { r: 0x2e, g: 0x1f, b: 0x3d });
        for (y, row) in self.rows().iter().enumerate() {
            let edge = row.chars().position(|c| c == '│');
            if let Some(x) = edge.filter(|x| self.cell(y, x + 1).bg == chosen) {
                let text = self.part(y, x + 1, self.term.columns());
                return text.trim().split(' ').next().unwrap().to_owned();
            }
        }
        String::new()
    }

    /// Close the window of the terminal.
    pub fn hang_up(&mut self) {
        self.tty = None;
    }

    pub fn wait(&mut self) -> Option<i32> {
        let code = wait("the program to end", || {
            self.pump(Duration::from_millis(5));
            self.child.try_wait().unwrap().map(|status| status.code())
        });
        while self.pump(Duration::from_millis(10)) {} // its last words
        code
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.tty = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// --- a daemon that says what it is told ------------------------------------------------

/// What it answers, in this order.
pub enum Reply {
    /// Suggestions for the question that was just asked.
    Rows(Vec<Value>),
    /// Anything else.
    Say(Value),
    /// Nothing at all, and goes on.
    Silence,
    /// Nothing, and closes the connection.
    Leave,
}

/// Listens where the daemon would. Every connection gets the same answers. What it was
/// told comes out of the receiver.
pub fn pretend(address: &Path, replies: Vec<Reply>) -> Receiver<Value> {
    fs::create_dir_all(address.parent().unwrap()).unwrap();
    let _ = fs::remove_file(address);
    let listener = UnixListener::bind(address).unwrap();
    let (tell, told) = channel();
    std::thread::spawn(move || {
        while let Ok((stream, _)) = listener.accept() {
            let _ = serve(&stream, &replies, &tell);
        }
    });
    told
}

fn serve(mut stream: &UnixStream, replies: &[Reply], tell: &Sender<Value>) -> std::io::Result<()> {
    let mut replies = replies.iter();
    for line in BufReader::new(stream).lines() {
        let message: Value = serde_json::from_str(&line?)?;
        let _ = tell.send(message.clone());
        if message["type"] == "feedback" {
            continue;
        }
        let answer = match replies.next() {
            Some(Reply::Rows(rows)) => {
                let id = &message["request_id"];
                serde_json::json!({"type": "suggestions", "request_id": id, "suggestions": rows})
            }
            Some(Reply::Say(answer)) => answer.clone(),
            Some(Reply::Silence) => continue,
            Some(Reply::Leave) | None => return Ok(()),
        };
        stream.write_all(format!("{answer}\n").as_bytes())?;
    }
    Ok(())
}
