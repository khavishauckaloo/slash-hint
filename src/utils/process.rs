//! Run another program for its output, with a time limit.

use std::io::{self, Read};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::{Pid, setsid};

pub struct Done {
    pub good: bool,
    pub text: String,
}

/// Stops a program from another thread. After that no new one starts either.
#[derive(Clone, Default)]
pub struct Stop(Arc<Mutex<(bool, Option<Pid>)>>);

impl Stop {
    pub fn now(&self) {
        let mut state = self.0.lock().unwrap();
        state.0 = true;
        if let Some(group) = state.1 {
            let _ = killpg(group, Signal::SIGKILL);
        }
    }

    pub fn stopped(&self) -> bool {
        self.0.lock().unwrap().0
    }
}

/// In a session of its own, so that it has no terminal and can be stopped together
/// with everything it started.
pub fn alone(command: &mut Command) -> &mut Command {
    // SAFETY: setsid may be called between fork and exec, and touches no memory.
    unsafe { command.pre_exec(|| setsid().map(drop).map_err(io::Error::from)) }
}

/// What the program prints, or what it complains about with `errors`.
pub fn capture(
    command: &mut Command,
    errors: bool,
    limit: Duration,
    stop: &Stop,
) -> io::Result<Done> {
    let end = Instant::now() + limit;
    let (out, err) =
        if errors { (Stdio::null(), Stdio::piped()) } else { (Stdio::piped(), Stdio::null()) };
    let mut child = {
        let mut state = stop.0.lock().unwrap();
        if state.0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let child = alone(command).stdin(Stdio::null()).stdout(out).stderr(err).spawn()?;
        state.1 = Some(Pid::from_raw(child.id() as i32));
        child
    };
    let result = follow(&mut child, end);
    while child.try_wait()?.is_none() && result.is_ok() && Instant::now() < end {
        sleep(Duration::from_micros(200));
    }
    // Under the lock, so that Stop never hits a number that was given out again.
    let mut state = stop.0.lock().unwrap();
    if let (None, Some(group)) = (child.try_wait()?, state.1) {
        let _ = killpg(group, Signal::SIGKILL);
    }
    state.1 = None;
    let good = child.wait()?.success();
    result.map(|data| Done { good, text: String::from_utf8_lossy(&data).into_owned() })
}

fn follow(child: &mut Child, end: Instant) -> io::Result<Vec<u8>> {
    let mut pipe: Box<dyn Pipe> = match child.stdout.take() {
        Some(out) => Box::new(out),
        None => Box::new(child.stderr.take().unwrap()),
    };
    let (mut data, mut part) = (Vec::new(), [0; 16384]);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let wait = PollTimeout::try_from(left).unwrap_or(PollTimeout::MAX);
        if poll(&mut [PollFd::new(pipe.as_fd(), PollFlags::POLLIN)], wait)? == 0 {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match pipe.read(&mut part)? {
            0 => return Ok(data),
            size => data.extend_from_slice(&part[..size]),
        }
    }
}

trait Pipe: Read + AsFd {}
impl<T: Read + AsFd> Pipe for T {}
