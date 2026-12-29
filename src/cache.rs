use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

use crate::word_detection::WordSelection;

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("Translation cache operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub fn get(
    connection: &Connection,
    selection: &WordSelection,
    source_language: &str,
    target_language: &str,
    model: &str,
) -> Result<Option<String>, CacheError> {
    Ok(connection
        .query_row(
            "SELECT translation FROM translation_cache
             WHERE word = ?1 AND context = ?2 AND source_language = ?3
               AND target_language = ?4 AND model = ?5",
            params![
                selection.word,
                selection.context,
                source_language,
                target_language,
                model
            ],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn put(
    connection: &Connection,
    selection: &WordSelection,
    source_language: &str,
    target_language: &str,
    model: &str,
    translation: &str,
) -> Result<(), CacheError> {
    connection.execute(
        "INSERT INTO translation_cache
            (word, context, source_language, target_language, model, translation)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(word, context, source_language, target_language, model)
         DO UPDATE SET translation = excluded.translation, created_at = CURRENT_TIMESTAMP",
        params![
            selection.word,
            selection.context,
            source_language,
            target_language,
            model,
            translation
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    fn setup() -> (Connection, WordSelection) {
        let connection = Connection::open_in_memory().unwrap();
        crate::database::initialize(&connection).unwrap();
        let selection = WordSelection {
            word: "rusty".to_owned(),
            context: "Open the rusty gate".to_owned(),
        };
        (connection, selection)
    }

    #[test]
    fn caches_by_word_context_languages_and_model() {
        let (connection, selection) = setup();
        put(
            &connection,
            &selection,
            "English",
            "Indonesian",
            "gemini-3.5-flash-lite",
            "berkarat",
        )
        .unwrap();

        assert_eq!(
            get(
                &connection,
                &selection,
                "English",
                "Indonesian",
                "gemini-3.5-flash-lite"
            )
            .unwrap()
            .as_deref(),
            Some("berkarat")
        );
        assert!(
            get(
                &connection,
                &selection,
                "English",
                "Japanese",
                "gemini-3.5-flash-lite"
            )
            .unwrap()
            .is_none()
        );
        assert!(
            get(
                &connection,
                &selection,
                "English",
                "Indonesian",
                "another-model"
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn updates_the_same_cache_key_without_duplicate_rows() {
        let (connection, selection) = setup();
        for translation in ["berkarat", "usang"] {
            put(
                &connection,
                &selection,
                "English",
                "Indonesian",
                "gemini-3.5-flash-lite",
                translation,
            )
            .unwrap();
        }

        assert_eq!(
            get(
                &connection,
                &selection,
                "English",
                "Indonesian",
                "gemini-3.5-flash-lite"
            )
            .unwrap()
            .as_deref(),
            Some("usang")
        );
        let rows: i64 = connection
            .query_row("SELECT COUNT(*) FROM translation_cache", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 1);
    }
}
