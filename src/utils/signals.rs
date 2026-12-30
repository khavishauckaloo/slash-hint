//! Signals as bytes in a pipe, so that a loop can wait for them together with
//! everything else.

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering};

use nix::errno::Errno;
use nix::fcntl::OFlag;
use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};
use nix::unistd::{pipe2, read};

static WRITER: AtomicI32 = AtomicI32::new(-1);

extern "C" fn arrived(number: i32) {
    let before = Errno::last_raw();
    // SAFETY: write is allowed in a signal handler, and one byte is all it reads.
    unsafe { nix::libc::write(WRITER.load(Ordering::Relaxed), [number as u8].as_ptr().cast(), 1) };
    Errno::set_raw(before);
}

pub struct Signals {
    reader: OwnedFd,
    _writer: OwnedFd,
}

impl Signals {
    pub fn catch(numbers: &[Signal]) -> io::Result<Signals> {
        let (reader, writer) = pipe2(OFlag::O_CLOEXEC | OFlag::O_NONBLOCK)?;
        WRITER.store(writer.as_raw_fd(), Ordering::Relaxed);
        let action =
            SigAction::new(SigHandler::Handler(arrived), SaFlags::SA_RESTART, SigSet::empty());
        for number in numbers {
            // SAFETY: the handler above only writes one byte to a pipe.
            unsafe { sigaction(*number, &action)? };
        }
        Ok(Signals { reader, _writer: writer })
    }

    pub fn next(&self) -> Option<Signal> {
        let mut byte = [0];
        read(&self.reader, &mut byte).ok().filter(|size| *size == 1)?;
        Signal::try_from(i32::from(byte[0])).ok()
    }
}

impl AsFd for Signals {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.reader.as_fd()
    }
}
