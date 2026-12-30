//! The environment, read once at the start and passed along. Tests hand in one of
//! their own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Env {
    vars: HashMap<String, String>,
    /// This program. Read at the start, because after an update the system only
    /// knows it as "deleted".
    pub exe: PathBuf,
    /// The folder that has etc, usr and var in it. Always / outside the tests.
    pub system: PathBuf,
}

impl Env {
    pub fn current() -> Env {
        let mut vars: HashMap<_, _> = std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        let home = std::env::home_dir().unwrap_or_default();
        vars.insert("HOME".into(), home.to_string_lossy().into_owned());
        Env { vars, exe: std::env::current_exe().unwrap_or_default(), system: "/".into() }
    }

    pub fn new<'a>(vars: impl IntoIterator<Item = (&'a str, &'a str)>, exe: &Path) -> Env {
        let vars = vars.into_iter().map(|(name, value)| (name.into(), value.into())).collect();
        Env { vars, exe: exe.into(), system: "/".into() }
    }

    /// An empty variable counts as one that is not set.
    pub fn get(&self, name: &str) -> &str {
        self.vars.get(name).map_or("", String::as_str)
    }

    pub fn set(&mut self, name: &str, value: &str) {
        self.vars.insert(name.into(), value.into());
    }

    pub fn home(&self) -> &Path {
        Path::new(self.get("HOME"))
    }

    /// A folder from a variable, or one inside the home folder.
    pub fn folder(&self, name: &str, default: &str) -> PathBuf {
        let given = Path::new(self.get(name));
        if given.is_absolute() { given.into() } else { self.home().join(default) }
    }

    /// The folder that holds bin, lib and share: /usr for the package.
    pub fn root(&self) -> &Path {
        self.exe.parent().and_then(Path::parent).unwrap_or(Path::new("/"))
    }

    /// Where a program is, looking through PATH.
    pub fn which(&self, name: &str) -> Option<PathBuf> {
        self.get("PATH").split(':').filter(|folder| folder.starts_with('/')).find_map(|folder| {
            let path = Path::new(folder).join(name);
            super::platform::is_program(&path).then_some(path)
        })
    }
}
