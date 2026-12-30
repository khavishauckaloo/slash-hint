//! Only the same user may talk to the daemon.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;

use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};

use crate::utils::paths::user;

/// The user on the other end of a socket, as the kernel reports it, is `user`.
pub fn is_from(stream: &UnixStream, user: u32) -> bool {
    getsockopt(stream, PeerCredentials).is_ok_and(|peer| peer.uid() == user)
}

/// True if this process is running and belongs to this user.
pub fn owns_process(pid: i32) -> bool {
    fs::metadata(format!("/proc/{pid}")).is_ok_and(|info| info.uid() == user())
}

/// True while a process waits for something, such as the next key.
pub fn is_waiting(pid: i32) -> bool {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    // The name before it is in brackets and can hold anything.
    text.rsplit(')').next().is_some_and(|rest| rest.starts_with(" S"))
}

pub fn process_name(pid: i32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().into()
}
