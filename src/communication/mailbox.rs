//! How fish and bash reach the daemon.
//!
//! Neither can open a Unix socket, and starting a helper program for every key would be
//! slow. They can write a file, which never blocks even if the daemon is gone. So each
//! shell writes to its own files in a private folder in memory, and the daemon is told
//! about them by inotify:
//!
//!     <pid>.hello   who the shell is; also read when the daemon starts
//!     <pid>.req     the newest request; writing a new one replaces the old one
//!     <pid>.log     commands that ran and feedback, one message per line
//!     <pid>.reply   the answer. fish is woken with SIGURG, which does nothing in a
//!                   program that is not waiting for it.
//!     <pid>.fifo    where ble.sh in bash waits for its answer instead

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use nix::libc::{O_NOFOLLOW, O_NONBLOCK};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

use super::security;
use crate::core::tokenizer::Shell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hello,
    Request,
    Log,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Hello => "hello",
            Kind::Request => "req",
            Kind::Log => "log",
        }
    }
}

pub struct Mailbox {
    folder: PathBuf,
    watch: Inotify,
}

/// More than any shell writes between two looks.
const MOST: u64 = 1_000_000;

impl Mailbox {
    pub fn open(folder: &Path) -> io::Result<Mailbox> {
        let watch = Inotify::init(InitFlags::IN_NONBLOCK | InitFlags::IN_CLOEXEC)?;
        watch.add_watch(folder, AddWatchFlags::IN_CLOSE_WRITE)?;
        Ok(Mailbox { folder: folder.into(), watch })
    }

    /// The files that were just written. Each comes once: only the newest content
    /// matters.
    pub fn arrived(&self) -> Vec<(i32, Kind)> {
        let mut found = Vec::new();
        for event in self.watch.read_events().unwrap_or_default() {
            let mail = event.name.as_ref().and_then(|name| split(name.to_str()?));
            if let Some(mail) = mail.filter(|mail| !found.contains(mail)) {
                found.push(mail);
            }
        }
        found
    }

    fn path(&self, pid: i32, kind: &str) -> PathBuf {
        self.folder.join(format!("{pid}.{kind}"))
    }

    pub fn take(&self, pid: i32, kind: Kind) -> Vec<u8> {
        let mut path = self.path(pid, kind.name());
        let once = kind == Kind::Log;
        if once {
            // Move it away first, so that nothing is read twice.
            let taken = self.path(pid, "log.taken");
            if fs::rename(&path, &taken).is_err() {
                return Vec::new();
            }
            path = taken;
        }
        let mut data = Vec::new();
        let file = OpenOptions::new().read(true).custom_flags(O_NOFOLLOW).open(&path);
        // A file that is gone already has nothing to say.
        let _ = file.and_then(|file| file.take(MOST).read_to_end(&mut data));
        if once {
            let _ = fs::remove_file(&path);
        }
        data
    }

    /// Leave an answer and tell the shell. The text has no control characters.
    pub fn answer(&self, pid: i32, text: &str, shell: Shell) {
        let data = format!("{text}\n");
        if shell == Shell::Bash {
            let flags = O_NONBLOCK | O_NOFOLLOW;
            let pipe =
                OpenOptions::new().write(true).custom_flags(flags).open(self.path(pid, "fifo"));
            // A shell that stopped listening misses nothing.
            let _ = pipe.and_then(|mut pipe| pipe.write(data.as_bytes()));
            return;
        }
        let part = self.path(pid, "reply.part");
        let left = private_file(&part)
            .and_then(|mut file| file.write_all(data.as_bytes()))
            .and_then(|()| fs::rename(&part, self.path(pid, "reply")));
        if left.is_ok()
            && security::owns_process(pid)
            && security::process_name(pid).contains("fish")
        {
            // fish complains on the screen when a signal interrupts it while it draws, so
            // let it finish. It takes far less than this, unless the machine is very busy.
            for _ in 0..40 {
                if security::is_waiting(pid) {
                    break;
                }
                sleep(Duration::from_micros(250));
            }
            let _ = kill(Pid::from_raw(pid), Signal::SIGURG);
        }
    }

    fn files(&self) -> impl Iterator<Item = (i32, PathBuf)> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        entries.filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some((name.split('.').next()?.parse().ok()?, entry.path()))
        })
    }

    /// Every shell that has a file here.
    pub fn sessions(&self) -> BTreeSet<i32> {
        self.files().map(|(pid, _)| pid).collect()
    }

    pub fn forget(&self, pid: i32) {
        for (_, path) in self.files().filter(|(owner, _)| *owner == pid) {
            let _ = fs::remove_file(path);
        }
    }
}

impl AsFd for Mailbox {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.watch.as_fd()
    }
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600).custom_flags(O_NOFOLLOW);
    options.open(path)
}

/// "123.req" as its number and kind, or None for anything else.
pub fn split(name: &str) -> Option<(i32, Kind)> {
    let (pid, ending) = name.split_once('.')?;
    let kinds = [Kind::Hello, Kind::Request, Kind::Log];
    let kind = kinds.into_iter().find(|kind| kind.name() == ending)?;
    Some((pid.parse().ok()?, kind))
}
