//! The database layout, one step per version. Never change a step that has been
//! released; add another one.

use rusqlite::Connection;

pub const STEPS: [&str; 2] = [
    "
    CREATE TABLE commands (
        id INTEGER PRIMARY KEY,
        text TEXT NOT NULL UNIQUE,
        count INTEGER NOT NULL DEFAULT 0,
        last_used INTEGER NOT NULL DEFAULT 0,
        failures INTEGER NOT NULL DEFAULT 0,
        shell TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE folders (
        command INTEGER NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
        folder TEXT NOT NULL,
        count INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (command, folder)
    ) WITHOUT ROWID;
    CREATE TABLE sequences (
        command INTEGER NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
        next INTEGER NOT NULL REFERENCES commands(id) ON DELETE CASCADE,
        count INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (command, next)
    ) WITHOUT ROWID;
    CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
    ",
    "
    CREATE TABLE feedback (
        key TEXT PRIMARY KEY,
        category TEXT NOT NULL DEFAULT '',
        accepted INTEGER NOT NULL DEFAULT 0,
        dismissed INTEGER NOT NULL DEFAULT 0,
        last INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    ",
];

/// Bring a database up to date. Each step succeeds as a whole or not at all.
pub fn migrate(db: &Connection) -> rusqlite::Result<()> {
    for (step, number) in STEPS.iter().zip(1..).skip(version(db)?) {
        db.execute_batch(&format!("BEGIN; {step} PRAGMA user_version = {number}; COMMIT;"))?;
    }
    Ok(())
}

/// How many of the steps this database has seen.
pub fn version(db: &Connection) -> rusqlite::Result<usize> {
    db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0)).map(|n| n as usize)
}
