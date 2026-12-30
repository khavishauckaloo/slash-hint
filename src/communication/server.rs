//! The daemon: answers the shells and remembers what was run.
//!
//! One loop waits for everything at once and does the bookkeeping. The searching is
//! done in threads, because a network folder that stopped answering would otherwise
//! stop everything. A stuck thread is left behind; the shell just gets nothing.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use nix::fcntl::{Flock, FlockArg};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::eventfd::{EfdFlags, EventFd};
use nix::sys::signal::Signal;
use serde_json::{Value, json};

use super::client::reach;
use super::mailbox::{Kind, Mailbox};
use super::protocol::{self, Ask, Body, Request, to_characters};
use super::security;
use crate::core::candidate::{Candidate, Source};
use crate::core::context::{Place, analyse};
use crate::core::engine::{Engine, now};
use crate::core::filters::{Filter, normalise};
use crate::core::quoting::printable;
use crate::core::tokenizer::Shell;
use crate::sources::history::{self, Run};
use crate::sources::native::{self, Native};
use crate::storage::database::{Database, Item, Trouble, Verdict};
use crate::utils::config::{self, Settings};
use crate::utils::env::Env;
use crate::utils::paths::{Paths, make_private, user};
use crate::utils::process::Stop;
use crate::utils::signals::Signals;
use crate::{VERSION, debug, info, warning};

/// A slower prediction is of no use any more.
const ANSWER_WITHIN: Duration = Duration::from_millis(250);
/// Threads that work or hang at the same time.
const THREADS: usize = 32;
/// Dismissed lines remembered per shell.
const DISMISSED: usize = 200;
/// What a client may leave unread before it is dropped.
const UNREAD: usize = 4 << 20;

/// Why the daemon did not start.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    Running,
    Broken(String),
}

impl<E: std::error::Error> From<E> for Refusal {
    fn from(error: E) -> Refusal {
        Refusal::Broken(error.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    Stopped,
    /// Start again with new code.
    Again,
}

/// One shell.
#[derive(Default)]
pub struct Session {
    pub shell: Shell,
    pub path: String,
    pub names: Arc<HashSet<String>>,
    /// The command that ran last.
    pub previous: String,
    /// Not shown again in this shell.
    pub dismissed: Vec<String>,
}

struct Connection {
    stream: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    /// Closed as soon as everything is written.
    last: bool,
}

/// Who waits for an answer.
#[derive(Clone, Copy, PartialEq)]
enum To {
    Connection(u64),
    Mail(i32, Shell),
}

struct Job {
    to: To,
    id: String,
    plain: bool,
    /// The line when it was asked, for a suggestion; nothing for the popup.
    line: Option<(String, bool)>,
    began: Instant,
    end: Instant,
    stop: Stop,
}

type Found = Vec<Candidate>;
/// The number of a job and what came out of it, if anything did.
type Answer = (u64, Option<Found>);

pub struct Daemon {
    env: Env,
    pub paths: Paths,
    settings: Settings,
    problems: Vec<String>,
    filter: Filter,
    native: Arc<Native>,
    pub engine: Arc<Engine>,
    pub sessions: HashMap<i32, Session>,
    pub database: Database,
    mailbox: Mailbox,
    listener: UnixListener,
    connections: BTreeMap<u64, Connection>,
    jobs: BTreeMap<u64, Job>,
    /// Threads that have not come back yet.
    working: usize,
    number: u64,
    results: (Sender<Answer>, Receiver<Answer>),
    wake: Arc<EventFd>,
    pub signals: Option<Signals>,
    /// Without systemd, stop after a while with no shells.
    idle_exit: bool,
    started: Instant,
    answered: u64,
    times: VecDeque<Duration>,
    save_at: Option<Instant>,
    clean_at: Instant,
    busy_at: Instant,
    /// How long what was learned may wait to be saved.
    pub save_after: Duration,
    /// How often closed shells are looked for.
    pub clean_every: Duration,
    /// How long it stays without any shell.
    pub idle: Duration,
    /// Locked while the daemon runs, so that there is only one.
    _lock: Flock<File>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.jobs.values().for_each(|job| job.stop.now());
        self.save();
        let _ = fs::remove_file(self.paths.socket());
    }
}

impl Daemon {
    pub fn open(env: &Env, idle_exit: bool) -> Result<Daemon, Refusal> {
        let paths = Paths::of(env);
        for folder in [&paths.runtime, &paths.sessions(), &paths.state] {
            make_private(folder)?;
        }
        let lock = lock(&paths)?;
        let (settings, problems) = config::load(&paths.config_file);
        let database = open_database(&paths)?;
        let mailbox = Mailbox::open(&paths.sessions())?;
        // The lock is ours, so a socket that is still there belongs to nobody.
        let _ = fs::remove_file(paths.socket());
        let listener = UnixListener::bind(paths.socket())?;
        fs::set_permissions(paths.socket(), Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let clean_every = Duration::from_secs(60);
        let mut daemon = Daemon {
            env: env.clone(),
            filter: Filter::new(&settings.exclude),
            native: Arc::new(Native::new(env, Duration::from_millis(settings.timeout_ms))),
            engine: Arc::new(Engine::new(settings.clone(), env)),
            paths,
            settings,
            problems,
            sessions: HashMap::new(),
            database,
            mailbox,
            listener,
            connections: BTreeMap::new(),
            jobs: BTreeMap::new(),
            working: 0,
            number: 0,
            results: channel(),
            wake: Arc::new(EventFd::from_flags(EfdFlags::EFD_NONBLOCK | EfdFlags::EFD_CLOEXEC)?),
            signals: None,
            idle_exit,
            started: Instant::now(),
            answered: 0,
            times: VecDeque::new(),
            save_at: None,
            clean_at: Instant::now() + clean_every,
            busy_at: Instant::now(),
            save_after: Duration::from_secs(5),
            clean_every,
            idle: Duration::from_secs(1800),
            _lock: lock,
        };
        daemon.load();
        if daemon.settings.import && daemon.learning() {
            daemon.import_history(false);
        }
        daemon.welcome_back();
        info!("Slash Hint {VERSION} is ready, {} commands known", daemon.engine.index.len());
        Ok(daemon)
    }

    fn learning(&self) -> bool {
        self.settings.learn && !self.paths.private_marker().exists()
    }

    fn load(&mut self) {
        self.engine.index.clear();
        match self.database.load() {
            Ok((rows, feedback)) => {
                self.engine.index.load(rows);
                *self.engine.feedback.lock().unwrap() = feedback.into_iter().collect();
            }
            Err(error) => warning!("could not read what was learned: {}", kind(&error)),
        }
    }

    /// Read each shell's own history once. What is run later comes from the shells
    /// themselves, so reading it twice would count things double.
    fn import_history(&mut self, again: bool) -> usize {
        let mut total = 0;
        for shell in Shell::ALL {
            let Some(path) = history::file(shell, &self.env) else { continue };
            let key = format!("imported.{}", shell.name());
            let newest = self.database.get(&key).unwrap_or_default().unwrap_or(0);
            if newest > 0 && !again {
                continue;
            }
            let rows = match history::read(shell, &path, 20_000_000) {
                Ok(rows) => rows,
                Err(error) => {
                    warning!("cannot read the {} history: {}", shell.name(), error.kind());
                    continue;
                }
            };
            let mut merged: BTreeMap<String, (i64, i64)> = BTreeMap::new();
            for (command, when) in rows {
                let when = when.unwrap_or(0);
                // A second import takes only what is newer than the first one.
                if (newest == 0 || when > newest) && self.filter.allows(&command) {
                    let used = merged.entry(normalise(&command)).or_default();
                    *used = (used.0 + 1, used.1.max(when));
                }
            }
            total += merged.len();
            let rows: Vec<_> =
                merged.into_iter().map(|(text, used)| (text, used.0, used.1)).collect();
            let saved = self.database.add_history(shell, &rows);
            self.report(saved.and_then(|()| self.database.set(&key, now() as i64)));
        }
        if total > 0 {
            self.report(self.database.trim(self.settings.max_entries));
            self.load();
            info!("imported {total} commands from shell history");
        }
        total
    }

    fn reload(&mut self) {
        self.save();
        (self.settings, self.problems) = config::load(&self.paths.config_file);
        self.filter = Filter::new(&self.settings.exclude);
        let timeout = Duration::from_millis(self.settings.timeout_ms);
        self.native = Arc::new(Native::new(&self.env, timeout));
        self.engine = Arc::new(Engine::new(self.settings.clone(), &self.env));
        self.load();
    }

    /// Pick up the shells that were open before the daemon started.
    fn welcome_back(&mut self) {
        for pid in self.mailbox.sessions() {
            if security::owns_process(pid) {
                self.read_mail(pid, Kind::Hello);
                self.read_mail(pid, Kind::Log);
            } else {
                self.mailbox.forget(pid);
            }
        }
    }

    fn report(&self, done: rusqlite::Result<()>) {
        if let Err(error) = done {
            warning!("could not save: {}", kind(&error));
        }
    }

    fn save(&mut self) {
        self.save_at = None;
        let done = self.database.flush();
        self.report(done);
    }

    fn remember(&mut self, item: Item) {
        self.database.add(item);
        self.save_at.get_or_insert(Instant::now() + self.save_after);
    }

    // --- the loop ---

    /// Work until a signal says to stop.
    pub fn run(&mut self) -> io::Result<End> {
        loop {
            if let Some(end) = self.step()? {
                info!("stopped");
                return Ok(end);
            }
        }
    }

    /// Wait for something to happen and deal with it.
    pub fn step(&mut self) -> io::Result<Option<End>> {
        let (ready, talking) = self.wait()?;
        while let Some(signal) = self.signals.as_ref().and_then(Signals::next) {
            match signal {
                Signal::SIGHUP => self.reload(),
                Signal::SIGUSR1 => return Ok(Some(End::Again)),
                _ => return Ok(Some(End::Stopped)),
            }
        }
        if ready {
            self.collect();
            self.welcome();
            for (pid, kind) in self.mailbox.arrived() {
                self.read_mail(pid, kind);
            }
        }
        for number in talking {
            self.talk(number);
        }
        self.give_up();
        let now = Instant::now();
        if self.save_at.is_some_and(|at| at <= now) {
            self.save();
        }
        if self.clean_at <= now {
            return Ok(self.clean(now));
        }
        Ok(None)
    }

    /// Returns whether anything of our own is ready, and which connections are.
    fn wait(&self) -> io::Result<(bool, Vec<u64>)> {
        let next = self.jobs.values().map(|job| job.end).chain(self.save_at).chain([self.clean_at]);
        let left = next.min().map(|end| end.saturating_duration_since(Instant::now()));
        // Rounded up, or the last millisecond would be spent spinning.
        let left = left.unwrap_or_default() + Duration::from_millis(1);
        let read = PollFlags::POLLIN;
        let mut files = vec![
            PollFd::new(self.wake.as_fd(), read),
            PollFd::new(self.listener.as_fd(), read),
            PollFd::new(self.mailbox.as_fd(), read),
        ];
        files.extend(self.signals.iter().map(|signals| PollFd::new(signals.as_fd(), read)));
        let own = files.len();
        files.extend(self.connections.values().map(|connection| {
            let write =
                if connection.output.is_empty() { PollFlags::empty() } else { PollFlags::POLLOUT };
            PollFd::new(connection.stream.as_fd(), read | write)
        }));
        match poll(&mut files, PollTimeout::try_from(left).unwrap_or(PollTimeout::MAX)) {
            Err(nix::errno::Errno::EINTR) => return Ok((true, Vec::new())),
            done => done?,
        };
        let ready = |file: &PollFd| file.any().unwrap_or(true);
        let talking = self.connections.keys().zip(&files[own..]).filter(|(_, file)| ready(file));
        Ok((files[..own].iter().any(ready), talking.map(|(number, _)| *number).collect()))
    }

    /// Look for closed shells the next time something happens.
    pub fn look_soon(&mut self) {
        self.clean_at = Instant::now();
    }

    /// Look for closed shells, and stop when there have been none for long.
    fn clean(&mut self, now: Instant) -> Option<End> {
        self.clean_at = now + self.clean_every;
        let known: Vec<i32> =
            self.mailbox.sessions().into_iter().chain(self.sessions.keys().copied()).collect();
        for pid in known {
            if !security::owns_process(pid) {
                self.sessions.remove(&pid);
                self.mailbox.forget(pid);
            }
        }
        if !self.sessions.is_empty() {
            self.busy_at = now;
        }
        (self.idle_exit && now - self.busy_at > self.idle).then_some(End::Stopped)
    }

    // --- the two ways in ---

    fn welcome(&mut self) {
        while let Ok((stream, _)) = self.listener.accept() {
            if !security::is_from(&stream, user()) || stream.set_nonblocking(true).is_err() {
                warning!("refused a connection from another user");
                continue;
            }
            self.number += 1;
            let connection =
                Connection { stream, input: Vec::new(), output: Vec::new(), last: false };
            self.connections.insert(self.number, connection);
            self.talk(self.number);
        }
    }

    fn talk(&mut self, number: u64) {
        let Some(connection) = self.connections.get_mut(&number) else { return };
        let mut part = [0; 16384];
        let mut open = !connection.last;
        while open {
            match connection.stream.read(&mut part) {
                Ok(0) => open = false,
                Ok(size) => connection.input.extend_from_slice(&part[..size]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => open = false,
            }
            if connection.input.len() > protocol::MOST {
                break; // enough for now
            }
        }
        while let Some(line) = self.next_line(number) {
            match protocol::request(&line) {
                Ok(request) => self.handle(request, To::Connection(number)),
                Err(code) => self.write(number, &protocol::encode(&protocol::error(&code))),
            }
        }
        if !open && !self.connections.get(&number).is_some_and(|connection| connection.last) {
            self.hang_up(number);
        } else {
            self.write(number, b"");
        }
    }

    fn next_line(&mut self, number: u64) -> Option<Vec<u8>> {
        let connection = self.connections.get_mut(&number)?;
        let input = &mut connection.input;
        let end = input.iter().position(|byte| *byte == b'\n');
        if end.unwrap_or(input.len()) > protocol::MOST {
            // Nothing after this can be trusted to start at the start of a line.
            input.clear();
            connection.last = true;
            self.write(number, &protocol::encode(&protocol::error("too-long")));
            return None;
        }
        Some(input.drain(..=end?).take(end?).collect())
    }

    fn hang_up(&mut self, number: u64) {
        self.connections.remove(&number);
        self.cancel(To::Connection(number));
    }

    /// Send as much as the other side takes, and keep the rest.
    fn write(&mut self, number: u64, data: &[u8]) {
        let Some(connection) = self.connections.get_mut(&number) else { return };
        connection.output.extend_from_slice(data);
        while !connection.output.is_empty() {
            match connection.stream.write(&connection.output) {
                Ok(size) => drop(connection.output.drain(..size)),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return self.hang_up(number),
            }
        }
        let (left, last) = (connection.output.len(), connection.last);
        if left > UNREAD || (left == 0 && last) {
            self.hang_up(number);
        }
    }

    fn read_mail(&mut self, pid: i32, kind: Kind) {
        let data = self.mailbox.take(pid, kind);
        for line in data.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
            match protocol::request(line) {
                Ok(mut request) => {
                    request.session = pid;
                    let shell = request.shell.unwrap_or_default();
                    self.handle(request, To::Mail(pid, shell));
                }
                Err(code) => debug!("ignored a message from a shell: {code}"),
            }
        }
    }

    // --- answers ---

    fn session(&mut self, request: &Request, path: &str) -> &mut Session {
        let standard = || match self.env.get("PATH") {
            "" => "/usr/local/bin:/usr/bin:/bin".to_owned(),
            path => path.to_owned(),
        };
        let session = self.sessions.entry(request.session).or_default();
        if session.path.is_empty() {
            session.path = standard();
        }
        session.shell = request.shell.unwrap_or(session.shell);
        if !path.is_empty() {
            session.path = path.into();
        }
        session
    }

    fn handle(&mut self, request: Request, to: To) {
        let answer = self.respond(&request, to);
        if request.session == 0 {
            self.sessions.remove(&0); // the command line, not a shell
        }
        if let (Some(answer), To::Connection(number)) = (answer, to) {
            self.write(number, &protocol::encode(&answer));
        }
    }

    /// The answer, or nothing if it comes later.
    fn respond(&mut self, request: &Request, to: To) -> Option<Value> {
        let mut answer = json!({"type": "ok"});
        match &request.body {
            Body::Suggest { ask, fixes } => {
                self.suggest(request, ask, *fixes, to);
                return None;
            }
            Body::Complete { ask, limit, native } => {
                self.complete(request, ask, *limit, *native, to);
                return None;
            }
            Body::Hello { path, names } => {
                let names = names.split_whitespace().take(5000).map(Into::into).collect();
                self.session(request, path).names = Arc::new(names);
            }
            Body::Bye => {
                self.sessions.remove(&request.session);
                self.mailbox.forget(request.session);
            }
            Body::Ran { command, cwd, failed, skip } => {
                self.ran(request, command, cwd, *failed, *skip);
            }
            Body::Feedback { text, accepted, category } => {
                self.feedback(request, text.trim_end(), *accepted, category);
            }
            Body::Status => answer = self.status(),
            Body::Reload => self.reload(),
            Body::Refresh => {
                self.engine.programs.refresh();
                self.engine.listing.clear();
            }
            Body::Clear => self.clear(),
            Body::Import => answer["count"] = self.import_history(true).into(),
        }
        Some(answer)
    }

    fn place(&mut self, request: &Request, ask: &Ask) -> Place {
        let session = self.session(request, &ask.path);
        Place {
            shell: session.shell,
            cwd: ask.cwd.clone(),
            path: session.path.clone(),
            names: session.names.clone(),
            previous: session.previous.clone(),
        }
    }

    fn suggest(&mut self, request: &Request, ask: &Ask, fixes: bool, to: To) {
        let place = self.place(request, ask);
        let dismissed = self.session(request, "").dismissed.clone();
        let ctx = analyse(&ask.buffer, ask.cursor, place);
        let job = Job {
            to,
            id: ask.id.clone(),
            plain: request.plain || matches!(to, To::Mail(..)),
            line: Some((ask.buffer.clone(), fixes)),
            began: Instant::now(),
            end: Instant::now() + ANSWER_WITHIN,
            stop: Stop::default(),
        };
        let (engine, ghost) = (self.engine.clone(), self.settings.ghost);
        self.start(job, move |_| {
            let found = if ghost { engine.suggest(&ctx, &dismissed) } else { None };
            found.into_iter().collect()
        });
    }

    fn complete(&mut self, request: &Request, ask: &Ask, limit: usize, native: bool, to: To) {
        let ctx = analyse(&ask.buffer, ask.cursor, self.place(request, ask));
        let native = (native && self.settings.native).then(|| self.native.clone());
        // Two shells can be asked, one after the other.
        let more = Duration::from_millis(2 * self.settings.timeout_ms);
        let job = Job {
            to,
            id: ask.id.clone(),
            plain: false,
            line: None,
            began: Instant::now(),
            end: Instant::now()
                + ANSWER_WITHIN
                + if native.is_some() { more } else { Duration::ZERO },
            stop: Stop::default(),
        };
        let engine = self.engine.clone();
        self.start(job, move |stop| {
            let mut extra = Vec::new();
            if let Some(native) = native {
                native::candidates(&ctx, &native.fetch(&ctx, stop), &mut extra);
            }
            engine.complete(&ctx, extra, limit)
        });
    }

    /// Work on this in a thread. Only the newest text matters, so whatever the same
    /// shell asked before is dropped.
    fn start(&mut self, job: Job, work: impl FnOnce(&Stop) -> Found + Send + 'static) {
        self.cancel(job.to);
        self.number += 1;
        let (number, stop) = (self.number, job.stop.clone());
        self.jobs.insert(number, job);
        if self.working >= THREADS {
            return self.finish(number, Vec::new());
        }
        self.working += 1;
        let done =
            Report { to: self.results.0.clone(), wake: self.wake.clone(), number, found: None };
        thread::spawn(move || {
            let mut done = done;
            done.found = Some(work(&stop));
        });
    }

    fn cancel(&mut self, to: To) {
        self.jobs.retain(|_, job| {
            if job.to == to {
                job.stop.now();
            }
            job.to != to
        });
    }

    /// Take the results of the threads.
    fn collect(&mut self) {
        let _ = self.wake.read();
        while let Ok((number, found)) = self.results.1.try_recv() {
            self.working -= 1;
            // One bad request must not end the daemon. Rust says itself what went wrong.
            self.finish(number, found.unwrap_or_default());
        }
    }

    /// Answer with nothing what has taken too long.
    fn give_up(&mut self) {
        let now = Instant::now();
        let late = self.jobs.iter().filter(|(_, job)| job.end <= now).map(|(number, _)| *number);
        for number in late.collect::<Vec<_>>() {
            debug!("a suggestion took too long");
            self.finish(number, Vec::new());
        }
    }

    fn finish(&mut self, number: u64, found: Found) {
        let Some(job) = self.jobs.remove(&number) else { return };
        job.stop.now();
        self.answered += 1;
        self.times.push_back(job.began.elapsed());
        if self.times.len() > 200 {
            self.times.pop_front();
        }
        let answer = match &job.line {
            Some((line, fixes)) => {
                let mut best = found.into_iter().next();
                let fixed = best.as_ref().is_some_and(|best| best.source == Source::Fix);
                if fixed && !fixes {
                    best = None; // a shell that can only add to the line
                }
                let text = best.as_ref().map_or("", |best| best.buffer.as_str());
                let (suffix, fix) =
                    if fixed { ("", text) } else { (text.get(line.len()..).unwrap_or(""), "") };
                if job.plain {
                    let mut plain = format!("{}\t{suffix}", job.id);
                    if !fix.is_empty() {
                        plain = format!("{plain}\t{fix}");
                    }
                    return self.deliver(job.to, &plain);
                }
                let mut answer = json!({"type": "suggestion", "request_id": job.id, "suffix": suffix, "fix": fix});
                if let Some(best) = best {
                    answer["kind"] = best.kind.name().into();
                    answer["confidence"] = best.confidence.into();
                    answer["description"] = best.description.into();
                }
                answer
            }
            None => {
                json!({"type": "suggestions", "request_id": job.id, "suggestions": found.iter().map(row).collect::<Vec<_>>()})
            }
        };
        self.deliver(job.to, &answer.to_string());
    }

    fn deliver(&mut self, to: To, text: &str) {
        match to {
            To::Connection(number) => self.write(number, format!("{text}\n").as_bytes()),
            To::Mail(pid, shell) => self.mailbox.answer(pid, text, shell),
        }
    }

    // --- learning ---

    fn ran(&mut self, request: &Request, command: &str, cwd: &str, failed: bool, skip: bool) {
        let ask = Ask { cwd: cwd.into(), ..Ask::default() };
        let place = self.place(request, &ask);
        let allowed = !skip && self.learning() && self.filter.allows(command);
        let ctx = analyse(command, command.len(), place);
        // A typo is not worth remembering.
        if !allowed || failed && self.engine.fix(&ctx).is_some() {
            self.session(request, "").previous.clear();
            return;
        }
        let run = Run {
            text: normalise(command),
            when: now() as i64,
            folder: cwd.into(),
            shell: ctx.place.shell,
            failed,
            previous: ctx.place.previous.clone(),
        };
        let session = self.session(request, "");
        session.previous.clone_from(&run.text);
        // It ran, so the shell knows this name.
        if let Some(name) = ctx.words.first().filter(|_| !failed)
            && !session.names.contains(name)
        {
            Arc::make_mut(&mut session.names).insert(name.clone());
        }
        self.engine.index.record(&run);
        self.remember(Item::Run(run));
    }

    fn feedback(&mut self, request: &Request, key: &str, accepted: bool, category: &str) {
        let dismissed = &mut self.session(request, "").dismissed;
        dismissed.retain(|known| known != key);
        if !accepted {
            dismissed.push(key.into());
            let extra = dismissed.len().saturating_sub(DISMISSED);
            dismissed.drain(..extra);
        }
        if self.learning() && self.filter.allows(key) {
            self.engine.judge(key, accepted);
            let (key, category) = (key.into(), category.into());
            self.remember(Item::Verdict(Verdict { key, category, accepted, when: now() as i64 }));
        }
    }

    fn clear(&mut self) {
        let mut done = self.database.clear();
        // Without this the next start would import the shell history again.
        for shell in Shell::ALL {
            let key = format!("imported.{}", shell.name());
            done = done.and_then(|()| self.database.set(&key, now() as i64));
        }
        self.report(done);
        self.engine.index.clear();
        self.engine.feedback.lock().unwrap().clear();
        self.sessions.values_mut().for_each(|session| session.previous.clear());
    }

    fn status(&self) -> Value {
        let mut times: Vec<f64> =
            self.times.iter().map(|time| time.as_secs_f64() * 1000.0).collect();
        times.sort_by(f64::total_cmp);
        let shown = |time: Option<&f64>| time.map(|time| (time * 100.0).round() / 100.0);
        json!({
            "type": "status", "version": VERSION, "protocol": protocol::VERSION,
            "pid": process::id(), "uptime": self.started.elapsed().as_secs(),
            "commands": self.engine.index.len(),
            "sessions": self.sessions.keys().filter(|pid| **pid != 0).count(),
            "learning": self.learning(), "answered": self.answered,
            "typical_ms": shown(times.get(times.len() / 2)), "slowest_ms": shown(times.last()),
            "problems": self.problems,
        })
    }
}

/// Only one daemon can have this lock.
fn lock(paths: &Paths) -> Result<Flock<File>, Refusal> {
    let mut file = File::create(paths.runtime.join("daemon.lock"))?;
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        file = match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => return Ok(lock),
            Err((file, _)) => file,
        };
        // One that is just stopping has no socket any more, but still has the lock.
        if reach(&paths.socket()).is_ok() || Instant::now() > end {
            return Err(Refusal::Running);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// The result of a thread. It is sent when the thread ends, however it ends.
struct Report {
    to: Sender<Answer>,
    wake: Arc<EventFd>,
    number: u64,
    found: Option<Found>,
}

impl Drop for Report {
    fn drop(&mut self) {
        // Nobody is left to tell when the daemon is stopping.
        let _ = self.to.send((self.number, self.found.take()));
        let _ = self.wake.write(1);
    }
}

fn row(candidate: &Candidate) -> Value {
    let about = &candidate.description;
    json!({
        "text": candidate.text, "buffer": candidate.buffer,
        "cursor": to_characters(&candidate.buffer, candidate.cursor),
        "kind": candidate.kind.name(),
        "description": if printable(about) { about } else { "" },
        "score": crate::core::confidence::rounded(candidate.score),
        "confidence": candidate.confidence,
    })
}

/// The kind of a database error. Its text could hold a command.
fn kind(error: &rusqlite::Error) -> String {
    error.sqlite_error_code().map_or("unexpected".into(), |code| format!("{code:?}"))
}

fn open_database(paths: &Paths) -> Result<Database, Refusal> {
    let path = paths.database();
    let error = match Database::open(&path) {
        Ok(database) => match database.load() {
            Ok(_) => return Ok(database),
            Err(error) => error,
        },
        Err(Trouble::Newer) => {
            let text = "the database was made by a newer version of Slash Hint";
            return Err(Refusal::Broken(text.into()));
        }
        Err(Trouble::Broken(error)) => error,
    };
    // Suggestions matter more than an unreadable file. Keep it for a look.
    warning!(
        "the database cannot be used ({}); starting a new one, the old one is kept",
        kind(&error)
    );
    fs::rename(&path, paths.state.join(format!("slash-hint.db.damaged-{}", now() as i64)))?;
    for tail in ["-wal", "-shm"] {
        let _ = fs::remove_file(paths.state.join(format!("slash-hint.db{tail}")));
    }
    Database::open(&path).map_err(|error| Refusal::Broken(format!("{error:?}")))
}
