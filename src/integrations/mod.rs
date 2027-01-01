//! Turning Xorez Hint on and off in a shell's own settings.
//!
//! Nothing is changed without being asked for, and removing it gives back the file
//! exactly as it was, byte for byte, unless you edited it yourself in between.
//!
//! The shells share nothing but the protocol, because each one offers different ways to
//! show text and read the line being typed. Their side is in the shell folder.

use std::fs::{self, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::core::engine::now;
use crate::core::tokenizer::Shell;
use crate::utils::env::Env;
use crate::utils::paths::Paths;
use crate::utils::platform::{Version, shell_version};
use crate::utils::process::{Stop, capture};

pub const BEGIN: &str = "# >>> xorez-hint >>>";
pub const END: &str = "# <<< xorez-hint <<<";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    On,
    Off,
    /// Half a block.
    Broken,
    /// The lines point somewhere else.
    Outdated,
}

/// Something Xorez Hint can do in a shell. `missing` says why not.
pub struct Feature {
    pub name: &'static str,
    pub missing: Option<&'static str>,
}

pub struct Integration<'a> {
    pub shell: Shell,
    /// Load the ble.sh that comes with Xorez Hint, which bash needs for grey text.
    pub blesh: bool,
    env: &'a Env,
}

pub fn all(env: &Env) -> [Integration<'_>; 3] {
    Shell::ALL.map(|shell| {
        let mut found = Integration { shell, blesh: false, env };
        found.blesh = shell == Shell::Bash
            && read(&found.target()).is_ok_and(|text| within(&text).contains(" blesh; fi"));
        found
    })
}

/// What is between our two marks.
fn within(text: &str) -> &str {
    let (_, rest) = text.split_once(BEGIN).unwrap_or_default();
    rest.split_once(END).unwrap_or_default().0
}

impl Integration<'_> {
    pub fn name(&self) -> &'static str {
        self.shell.name()
    }

    pub fn version(&self) -> Option<Version> {
        shell_version(self.env, self.name())
    }

    /// The file the shell reads.
    pub fn adapter(&self) -> PathBuf {
        self.env.root().join("share/xorez-hint").join(format!("adapter.{}", self.name()))
    }

    /// The file that is changed.
    pub fn target(&self) -> PathBuf {
        match self.shell {
            // fish loads every file in conf.d, so config.fish is left alone.
            Shell::Fish => {
                self.env.folder("XDG_CONFIG_HOME", ".config").join("fish/conf.d/xorez-hint.fish")
            }
            Shell::Zsh => self.env.folder("ZDOTDIR", "").join(".zshrc"),
            Shell::Bash => self.env.home().join(".bashrc"),
        }
    }

    /// What is added. It does nothing if Xorez Hint is no longer installed.
    pub fn block(&self) -> String {
        let path = self.adapter().to_string_lossy().into_owned();
        let quoted = format!("'{}'", path.replace('\'', r"'\''"));
        let lines = match self.shell {
            Shell::Fish => format!(
                "set -l xorez_hint_adapter '{}'\nstatus is-interactive; \
                 and test -r $xorez_hint_adapter; and source $xorez_hint_adapter",
                path.replace('\\', r"\\").replace('\'', r"\'")
            ),
            Shell::Zsh => {
                format!("if [[ -o interactive && -r {quoted} ]]; then source {quoted}; fi")
            }
            Shell::Bash => {
                let blesh = if self.blesh { " blesh" } else { "" };
                format!("if [[ $- == *i* && -r {quoted} ]]; then source {quoted}{blesh}; fi")
            }
        };
        format!("{BEGIN}\n{lines}\n{END}\n")
    }

    pub fn state(&self) -> State {
        let text = read(&self.target()).unwrap_or_default();
        match (text.matches(BEGIN).count(), text.matches(END).count()) {
            (0, 0) => State::Off,
            (1, 1) if text.find(BEGIN) < text.find(END) => {
                if text.contains(&encode(self.block().as_bytes())) {
                    State::On
                } else {
                    State::Outdated
                }
            }
            _ => State::Broken,
        }
    }

    /// Add the block. Returns the path of the backup, or None if there was no file.
    pub fn install(&self) -> io::Result<Option<PathBuf>> {
        self.remove()?;
        let target = self.target();
        let text = read(&target)?;
        let backup = if target.exists() { Some(self.back_up()?) } else { None };
        // A blank line before the block, and a line break if the file lacked one, are
        // part of what remove() takes away again.
        let lead = match text.as_str() {
            "" => "",
            text if text.ends_with('\n') => "\n",
            _ => "\n\n",
        };
        write(&target, &format!("{text}{lead}{}", encode(self.block().as_bytes())))?;
        Ok(backup)
    }

    /// Take the block out. Returns whether there was one.
    pub fn remove(&self) -> io::Result<bool> {
        let target = self.target();
        let text = read(&target)?;
        match self.state() {
            State::Off => return Ok(false),
            State::Broken => {
                return Err(io::Error::other(format!(
                    "the Xorez Hint block in {} is damaged; remove its lines by hand",
                    target.display()
                )));
            }
            State::On | State::Outdated => {}
        }
        let (mut head, rest) = text.split_once(BEGIN).unwrap_or((&text, ""));
        let tail = rest.split_once(END).map_or("", |(_, tail)| tail);
        let tail = tail.strip_prefix('\n').unwrap_or(tail);
        // Undo the separator.
        if head.ends_with("\n\n") {
            head = &head[..head.len() - 1];
        }
        // The file ended without a line break before.
        if let Some(short) = head.strip_suffix('\n')
            && tail.is_empty()
            && self.newest_backup().is_some_and(|backup| backup == short)
        {
            head = short;
        }
        if head.is_empty() && tail.is_empty() {
            fs::remove_file(&target)?; // there was no file before either
        } else {
            write(&target, &format!("{head}{tail}"))?;
        }
        Ok(true)
    }

    fn backups(&self) -> PathBuf {
        Paths::of(self.env).state.join("backups")
    }

    /// The start of the names of the backups.
    fn backup_name(&self) -> String {
        format!("{}.", self.target().file_name().unwrap_or_default().to_string_lossy())
    }

    fn back_up(&self) -> io::Result<PathBuf> {
        let folder = self.backups();
        fs::create_dir_all(&folder)?;
        fs::set_permissions(&folder, Permissions::from_mode(0o700))?;
        let path = folder.join(format!("{}{}", self.backup_name(), now() as u64));
        fs::copy(self.target(), &path)?;
        Ok(path)
    }

    fn newest_backup(&self) -> Option<String> {
        let entries = fs::read_dir(self.backups()).ok()?.flatten().map(|entry| entry.path());
        let name = self.backup_name();
        let mine = entries.filter(|path| path.to_string_lossy().contains(&format!("/{name}")));
        read(&mine.max()?).ok()
    }

    /// What works in the installed version.
    pub fn features(&self) -> [Feature; 3] {
        let version = self.version().unwrap_or_default();
        let unless = |good: bool, why| if good { None } else { Some(why) };
        let (popup, inline, learning) = match self.shell {
            Shell::Fish => {
                let old = "needs fish 4.0; fish's own suggestions stay on";
                (None, unless(version >= (4, 0), old), None)
            }
            Shell::Zsh => {
                let old = unless(version >= (5, 3), "needs zsh 5.3 or newer");
                let socket = || unless(self.has_socket(), "the zsh/net/socket module is missing");
                let both = old.or_else(socket);
                (old, both, both)
            }
            Shell::Bash => {
                let old = unless(version >= (4, 4), "needs bash 4.4 or newer");
                let plain = "bash needs ble.sh, which is included: xorez-hint setup --blesh";
                let has = self.blesh && self.included_blesh().is_file() || self.own_blesh();
                (old, old.or(unless(has, plain)), old)
            }
        };
        [("Tab popup", popup), ("Inline suggestions", inline), ("Learning", learning)]
            .map(|(name, missing)| Feature { name, missing })
    }

    fn has_socket(&self) -> bool {
        let Some(zsh) = self.env.which("zsh") else { return false };
        let mut command = Command::new(zsh);
        command.args(["-fc", "zmodload zsh/net/socket"]);
        capture(&mut command, false, Duration::from_secs(5), &Stop::default())
            .is_ok_and(|done| done.good)
    }

    fn included_blesh(&self) -> PathBuf {
        self.adapter().with_file_name("blesh/ble.sh")
    }

    /// The settings of bash load a ble.sh that you installed.
    fn own_blesh(&self) -> bool {
        let text = read(&self.target()).unwrap_or_default();
        text.lines().any(|line| line.split('#').next().unwrap_or_default().contains("ble.sh"))
    }

    /// Whether the included ble.sh would add something here.
    pub fn could_use_blesh(&self) -> bool {
        self.shell == Shell::Bash
            && !self.blesh
            && !self.own_blesh()
            && self.version() >= Some((4, 4))
            && self.included_blesh().is_file()
    }
}

/// Settings files can hold bytes that are not UTF-8, and have to come back unchanged. So
/// every byte becomes one character here.
fn encode(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn read(path: &Path) -> io::Result<String> {
    match fs::read(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        found => found.map(|bytes| encode(&bytes)),
    }
}

/// Replace a file in one step, keeping its permissions. A link, common when dotfiles
/// are kept in a repository, stays a link.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let path = fs::canonicalize(path).unwrap_or(path.into());
    let folder = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(folder)?;
    let part = folder.join(format!(".xorez-hint-{}", std::process::id()));
    let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
    let mode = fs::metadata(&path).map_or(0o644, |info| info.permissions().mode());
    let done = fs::write(&part, bytes)
        .and_then(|()| fs::set_permissions(&part, Permissions::from_mode(mode)))
        .and_then(|()| fs::rename(&part, &path));
    done.inspect_err(|_| drop(fs::remove_file(&part)))
}
