//! Carries settings, what was learned and the shell lines over from the old name.

use std::fs;
use std::path::Path;

use crate::integrations::{self, State};
use crate::utils::env::Env;
use crate::utils::paths::Paths;

const OLD: &str = "slash-hint";
const BEGIN: &str = "# >>> slash-hint >>>";
const END: &str = "# <<< slash-hint <<<";

pub fn run(env: &Env) {
    let paths = Paths::of(env);
    let config = env.folder("XDG_CONFIG_HOME", ".config");
    let data = env.folder("XDG_DATA_HOME", ".local/share");
    let state = env.folder("XDG_STATE_HOME", ".local/state");

    for file in ["", "-wal", "-shm"] {
        let from = state.join(OLD).join(format!("{OLD}.db{file}"));
        let to = state.join(OLD).join(format!("xorez-hint.db{file}"));
        let _ = fs::rename(from, to);
    }
    let folder = paths.config_file.parent().unwrap_or(&config);
    adopt(&config.join(OLD), folder);
    adopt(&state.join(OLD), &paths.state);
    // A source install kept the program here. The new one has its own folder.
    let _ = fs::remove_dir_all(data.join(OLD).join("app"));
    adopt(&data.join(OLD), &paths.data);

    // The service and the command of the old version.
    let units = config.join("systemd/user");
    for file in [
        units.join("slash-hint.service"),
        units.join("default.target.wants/slash-hint.service"),
        env.home().join(".local/bin/slash-hint"),
    ] {
        let _ = fs::remove_file(file);
    }

    // The lines in each shell's file are replaced by new ones.
    for mut shell in integrations::all(env) {
        let target = shell.target();
        let fish = target.with_file_name("slash-hint.fish");
        if fs::remove_file(fish).is_ok() {
            let _ = shell.install();
            continue;
        }
        let Some(blesh) = take_out(&target) else {
            continue;
        };
        shell.blesh = blesh;
        if shell.state() == State::Off {
            let _ = shell.install();
        }
    }
}

/// Remove the old lines. Says whether they loaded ble.sh, or None if there were none.
fn take_out(file: &Path) -> Option<bool> {
    let text = fs::read_to_string(file).ok()?;
    let (head, rest) = text.split_once(BEGIN)?;
    let (block, tail) = rest.split_once(END)?;
    let tail = tail.strip_prefix('\n').unwrap_or(tail);
    fs::write(file, format!("{head}{tail}")).ok()?;
    Some(block.contains(" blesh; fi"))
}

/// Move what is in `old` to `new`. Nothing that already exists is overwritten.
fn adopt(old: &Path, new: &Path) {
    let Ok(entries) = fs::read_dir(old) else {
        return;
    };
    let _ = fs::create_dir_all(new);
    for entry in entries.flatten() {
        let to = new.join(entry.file_name());
        if !to.exists() {
            let _ = fs::rename(entry.path(), to);
        }
    }
    let _ = fs::remove_dir(old);
}
