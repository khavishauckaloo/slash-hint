//! The SQLite file with what Slash Hint has learned.
//!
//! Writes are collected and saved together, because a disk write for every command
//! would be wasteful. The file is readable by you only.

use std::fs::{OpenOptions, Permissions, set_permissions};
use std::mem::take;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::migrations::{STEPS, migrate, version};
use crate::core::engine::now;
use crate::core::ranking::Verdicts;
use crate::core::tokenizer::Shell;
use crate::sources::history::{Rows, Run};

/// Folders remembered per command.
const FOLDERS: i64 = 20;

/// One suggestion that was accepted or dismissed.
pub struct Verdict {
    pub key: String,
    pub category: String,
    pub accepted: bool,
    pub when: i64,
}

pub enum Item {
    Run(Run),
    Verdict(Verdict),
}

#[derive(Debug)]
pub enum Trouble {
    /// Made by a newer version, so it is left alone.
    Newer,
    Broken(rusqlite::Error),
}

impl From<rusqlite::Error> for Trouble {
    fn from(error: rusqlite::Error) -> Trouble {
        Trouble::Broken(error)
    }
}

pub struct Database {
    pub db: Connection,
    waiting: Vec<Item>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Database, Trouble> {
        let made = OpenOptions::new().create(true).append(true).mode(0o600).open(path);
        // If this fails, SQLite says why in a moment.
        let _ = made.and_then(|_| set_permissions(path, Permissions::from_mode(0o600)));
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        if version(&db)? > STEPS.len() {
            return Err(Trouble::Newer);
        }
        // With secure_delete, cleared history is overwritten.
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;",
        )?;
        migrate(&db)?;
        Ok(Database { db, waiting: Vec::new() })
    }

    // --- reading ---

    pub fn load(&self) -> rusqlite::Result<(Rows, Vec<(String, Verdicts)>)> {
        let mut rows = Rows::default();
        let mut query = self.db.prepare("SELECT text, count, last_used, failures FROM commands")?;
        let found = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.commands = found.collect::<Result<_, _>>()?;
        let mut query = self.db.prepare(
            "SELECT c.text, f.folder, f.count FROM folders f JOIN commands c ON c.id = f.command",
        )?;
        let found = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.folders = found.collect::<Result<_, _>>()?;
        let mut query = self.db.prepare(
            "SELECT a.text, b.text, s.count FROM sequences s
             JOIN commands a ON a.id = s.command JOIN commands b ON b.id = s.next",
        )?;
        let found = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.follows = found.collect::<Result<_, _>>()?;
        let mut query = self.db.prepare("SELECT key, accepted, dismissed FROM feedback")?;
        let found = query.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
        Ok((rows, found.collect::<Result<_, _>>()?))
    }

    /// A number kept under a name, such as when the history was imported.
    pub fn get(&self, key: &str) -> rusqlite::Result<Option<i64>> {
        let query = "SELECT CAST(value AS INTEGER) FROM metadata WHERE key = ?";
        self.db.query_row(query, [key], |row| row.get(0)).optional()
    }

    pub fn set(&self, key: &str, value: i64) -> rusqlite::Result<()> {
        let query = "INSERT INTO metadata VALUES (?, ?)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value";
        self.db.execute(query, params![key, value.to_string()]).map(drop)
    }

    // --- writing ---

    pub fn add(&mut self, item: Item) {
        self.waiting.push(item);
    }

    pub fn has_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Save everything that waits, or nothing of it.
    pub fn flush(&mut self) -> rusqlite::Result<()> {
        let items = take(&mut self.waiting);
        if items.is_empty() {
            return Ok(());
        }
        let work = self.db.transaction()?;
        for item in &items {
            match item {
                Item::Run(run) => save_run(&work, run)?,
                Item::Verdict(verdict) => save_verdict(&work, verdict)?,
            }
        }
        work.commit()
    }

    /// Imported commands, already filtered: text, count and last use.
    pub fn add_history(
        &mut self,
        shell: Shell,
        rows: &[(String, i64, i64)],
    ) -> rusqlite::Result<()> {
        let work = self.db.transaction()?;
        for (text, count, last) in rows {
            save_command(&work, text, *count, *last, false, shell)?;
        }
        work.commit()
    }

    pub fn trim(&self, most: usize) -> rusqlite::Result<()> {
        let query = "DELETE FROM commands WHERE id NOT IN (SELECT id FROM commands
                     ORDER BY count > 1 DESC, last_used DESC LIMIT ?)";
        self.db.execute(query, [most as i64])?;
        let old = now() as i64 - 180 * 86400;
        self.db.execute("DELETE FROM feedback WHERE last < ?", [old]).map(drop)
    }

    /// Forget everything learned. The layout and the version stay.
    pub fn clear(&mut self) -> rusqlite::Result<()> {
        self.waiting.clear();
        self.db.execute_batch(
            "DELETE FROM sequences; DELETE FROM folders; DELETE FROM feedback;
             DELETE FROM commands; DELETE FROM metadata; VACUUM;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
    }
}

fn save_command(
    work: &Transaction,
    text: &str,
    count: i64,
    when: i64,
    failed: bool,
    shell: Shell,
) -> rusqlite::Result<i64> {
    let mut query = work.prepare_cached(
        "INSERT INTO commands (text, count, last_used, failures, shell) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(text) DO UPDATE SET count = count + excluded.count,
         last_used = max(last_used, excluded.last_used),
         failures = failures + excluded.failures, shell = excluded.shell RETURNING id",
    )?;
    query.query_row(params![text, count, when, failed, shell.name()], |row| row.get(0))
}

fn save_run(work: &Transaction, run: &Run) -> rusqlite::Result<()> {
    let number = save_command(work, &run.text, 1, run.when, run.failed, run.shell)?;
    if !run.folder.is_empty() {
        work.execute(
            "INSERT INTO folders VALUES (?, ?, 1)
             ON CONFLICT(command, folder) DO UPDATE SET count = count + 1",
            params![number, run.folder],
        )?;
        work.execute(
            "DELETE FROM folders WHERE command = ?1 AND folder NOT IN
             (SELECT folder FROM folders WHERE command = ?1 ORDER BY count DESC LIMIT ?2)",
            [number, FOLDERS],
        )?;
    }
    if !run.previous.is_empty() && run.previous != run.text {
        work.execute(
            "INSERT INTO sequences SELECT id, ?, 1 FROM commands WHERE text = ?
             ON CONFLICT(command, next) DO UPDATE SET count = count + 1",
            params![number, run.previous],
        )?;
    }
    Ok(())
}

fn save_verdict(work: &Transaction, verdict: &Verdict) -> rusqlite::Result<()> {
    let Verdict { key, category, accepted, when } = verdict;
    let query = "INSERT INTO feedback VALUES (?, ?, ?, ?, ?) ON CONFLICT(key) DO UPDATE SET
                 accepted = accepted + excluded.accepted,
                 dismissed = dismissed + excluded.dismissed, last = excluded.last";
    work.execute(query, params![key, category, accepted, !accepted, when]).map(drop)
}
