//! Ask the daemon something. Used by the popup and the command line.

use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use nix::sys::socket::{AddressFamily, SockFlag, SockType, UnixAddr, connect, socket};
use serde_json::Value;

use super::protocol;

/// Why there is no answer from the daemon.
#[derive(Debug, PartialEq)]
pub enum Unavailable {
    /// Nobody listens at the socket.
    Refused,
    /// It did not answer in time.
    Silent,
    Other(String),
}

impl From<io::Error> for Unavailable {
    fn from(error: io::Error) -> Unavailable {
        match error.kind() {
            ErrorKind::ConnectionRefused => Unavailable::Refused,
            ErrorKind::WouldBlock | ErrorKind::TimedOut => Unavailable::Silent,
            _ => Unavailable::Other(error.to_string()),
        }
    }
}

impl fmt::Display for Unavailable {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Unavailable::Refused => out.write_str("connection refused"),
            Unavailable::Silent => out.write_str("no answer in time"),
            Unavailable::Other(why) => out.write_str(why),
        }
    }
}

pub struct Client {
    stream: UnixStream,
    left: Vec<u8>,
}

/// Connect without waiting. A daemon that hangs cannot take connections for ever.
pub fn reach(path: &Path) -> io::Result<UnixStream> {
    let flags = SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK;
    let end = socket(AddressFamily::Unix, SockType::Stream, flags, None)?;
    connect(end.as_raw_fd(), &UnixAddr::new(path)?)?;
    let stream = UnixStream::from(end);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

impl Client {
    pub fn connect(path: &Path, timeout: Duration) -> Result<Client, Unavailable> {
        let mut client = Client { stream: reach(path)?, left: Vec::new() };
        client.set_timeout(timeout)?;
        Ok(client)
    }

    pub fn set_timeout(&mut self, timeout: Duration) -> Result<(), Unavailable> {
        self.stream.set_read_timeout(Some(timeout))?;
        Ok(self.stream.set_write_timeout(Some(timeout))?)
    }

    pub fn send(&mut self, mut message: Value) -> Result<(), Unavailable> {
        message["v"] = protocol::VERSION.into();
        Ok(self.stream.write_all(&protocol::encode(&message))?)
    }

    /// True if an answer was read already.
    pub fn has_answer(&self) -> bool {
        self.left.contains(&b'\n')
    }

    pub fn receive(&mut self) -> Result<Value, Unavailable> {
        let mut part = [0; 16384];
        loop {
            if let Some(end) = self.left.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.left.drain(..=end).collect();
                let answer = serde_json::from_slice(&line);
                return answer.map_err(|error| Unavailable::Other(error.to_string()));
            }
            match self.stream.read(&mut part)? {
                0 => return Err(Unavailable::Other("connection closed".into())),
                size => self.left.extend_from_slice(&part[..size]),
            }
        }
    }
}

impl AsFd for Client {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

/// One question and its answer.
pub fn ask(path: &Path, message: Value, timeout: Duration) -> Result<Value, Unavailable> {
    let mut client = Client::connect(path, timeout)?;
    client.send(message)?;
    client.receive()
}
