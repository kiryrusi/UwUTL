use std::{env, fs, path::PathBuf, time::Duration};

use rusqlite::Connection;
use thiserror::Error;

const APP_DIRECTORY: &str = "WordBubbleAI";
const DATABASE_FILE: &str = "wordbubble.sqlite3";

#[derive(Debug, Error)]
pub enum DatabaseError {
    #[error("The Windows local application data folder is unavailable")]
    MissingLocalData,
    #[error("Could not prepare the local application data folder: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub fn open() -> Result<Connection, DatabaseError> {
    let local_data = env::var_os("LOCALAPPDATA").ok_or(DatabaseError::MissingLocalData)?;
    let folder = PathBuf::from(local_data).join(APP_DIRECTORY);
    fs::create_dir_all(&folder)?;
    let connection = Connection::open(folder.join(DATABASE_FILE))?;
    connection.busy_timeout(Duration::from_secs(2))?;
    initialize(&connection)?;
    Ok(connection)
}

pub fn initialize(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS translation_cache (
            word TEXT NOT NULL,
            context TEXT NOT NULL,
            source_language TEXT NOT NULL,
            target_language TEXT NOT NULL,
            model TEXT NOT NULL,
            translation TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (word, context, source_language, target_language, model)
        );
        CREATE TABLE IF NOT EXISTS app_settings (
            name TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS saved_words (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            word TEXT NOT NULL,
            translation TEXT NOT NULL,
            context TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(word COLLATE NOCASE, translation COLLATE NOCASE)
        );",
    )
}
