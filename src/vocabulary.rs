use rusqlite::{Connection, params};
use thiserror::Error;

use crate::{database, word_detection::WordSelection};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedWord {
    pub word: String,
    pub translation: String,
    pub context: String,
    pub created_at: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveOutcome {
    Added,
    AlreadySaved,
}

#[derive(Debug, Error)]
pub enum VocabularyError {
    #[error(transparent)]
    Database(#[from] database::DatabaseError),
    #[error("Saved words database operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub fn save(selection: &WordSelection, translation: &str) -> Result<SaveOutcome, VocabularyError> {
    let connection = database::open()?;
    save_to(&connection, selection, translation).map_err(Into::into)
}

pub fn list() -> Result<Vec<SavedWord>, VocabularyError> {
    let connection = database::open()?;
    list_from(&connection).map_err(Into::into)
}

fn save_to(
    connection: &Connection,
    selection: &WordSelection,
    translation: &str,
) -> Result<SaveOutcome, rusqlite::Error> {
    let inserted = connection.execute(
        "INSERT INTO saved_words(word, translation, context)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(word COLLATE NOCASE, translation COLLATE NOCASE) DO NOTHING",
        params![selection.word, translation, selection.context],
    )?;
    Ok(if inserted == 0 {
        SaveOutcome::AlreadySaved
    } else {
        SaveOutcome::Added
    })
}

fn list_from(connection: &Connection) -> Result<Vec<SavedWord>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT word, translation, context, created_at
         FROM saved_words
         ORDER BY created_at DESC, id DESC",
    )?;
    statement
        .query_map([], |row| {
            Ok(SavedWord {
                word: row.get(0)?,
                translation: row.get(1)?,
                context: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        database::initialize(&connection).unwrap();
        connection
    }

    fn selection(word: &str, context: &str) -> WordSelection {
        WordSelection {
            word: word.to_owned(),
            context: context.to_owned(),
        }
    }

    #[test]
    fn stores_new_words_and_ignores_duplicate_meanings_case_insensitively() {
        let connection = setup();
        assert_eq!(
            save_to(
                &connection,
                &selection("Charge", "Charge the weapon"),
                "serang"
            )
            .unwrap(),
            SaveOutcome::Added
        );
        assert_eq!(
            save_to(
                &connection,
                &selection("charge", "Charge the gun"),
                "SERANG"
            )
            .unwrap(),
            SaveOutcome::AlreadySaved
        );
        assert_eq!(
            save_to(
                &connection,
                &selection("charge", "Charge the gun"),
                "isi daya"
            )
            .unwrap(),
            SaveOutcome::Added
        );

        let saved = list_from(&connection).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].word, "Charge");
        assert_eq!(saved[1].context, "Charge the weapon");
    }

    #[test]
    fn lists_saved_words_with_context_and_translation() {
        let connection = setup();
        let item = selection("health", "Restore health");
        save_to(&connection, &item, "kesehatan").unwrap();

        let saved = list_from(&connection).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].word, "health");
        assert_eq!(saved[0].translation, "kesehatan");
        assert_eq!(saved[0].context, "Restore health");
    }
}
