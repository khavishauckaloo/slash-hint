//! Facts about the machine: the distribution, the shells and the display.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use super::env::Env;
use super::process::{Stop, capture};

pub type Version = (u32, u32);

pub fn distribution(env: &Env) -> String {
    let text = fs::read_to_string(env.system.join("etc/os-release")).unwrap_or_default();
    let name = text.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="));
    name.unwrap_or("Linux").trim_matches('"').into()
}

pub fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
}

/// The version of an installed shell, or None.
pub fn shell_version(env: &Env, shell: &str) -> Option<Version> {
    let mut command = Command::new(env.which(shell)?);
    let done = capture(command.arg("--version"), false, Duration::from_secs(5), &Stop::default());
    first_version(&done.ok()?.text)
}

/// The first "5.2" in a text.
fn first_version(text: &str) -> Option<Version> {
    let mut words = text.split(|c: char| !c.is_ascii_digit() && c != '.');
    words.find_map(|word| {
        let mut parts = word.split('.');
        Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    })
}

pub fn has_user_systemd(env: &Env) -> bool {
    let folder = Path::new(env.get("XDG_RUNTIME_DIR"));
    env.which("systemctl").is_some() && folder.is_absolute() && folder.join("systemd").is_dir()
}

pub fn truecolor(env: &Env) -> bool {
    matches!(env.get("COLORTERM"), "truecolor" | "24bit")
}

/// The number of the window we are in. A window can be put next to the cursor only
/// on X11, in a terminal that says which window it is. Wayland does not tell a
/// program where windows are.
pub fn window_id(env: &Env) -> Option<u32> {
    if env.get("DISPLAY").is_empty() { None } else { env.get("WINDOWID").parse().ok() }
}
