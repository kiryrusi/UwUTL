use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{database, gemini, hotkey};

const SETTINGS_NAME: &str = "current";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationMode {
    Gemini,
    Argos,
    GoogleOffline,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrEngineMode {
    Windows,
    RapidOcr,
}

impl Default for OcrEngineMode {
    fn default() -> Self {
        Self::Windows
    }
}

impl Default for TranslationMode {
    fn default() -> Self {
        Self::Argos
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceTheme {
    Light,
    Dark,
}

impl Default for AppearanceTheme {
    fn default() -> Self {
        Self::Light
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppSettings {
    pub translation_mode: TranslationMode,
    pub ocr_engine: OcrEngineMode,
    pub appearance_theme: AppearanceTheme,
    pub source_language: String,
    pub target_language: String,
    pub model: String,
    pub lookup_hotkey: String,
    pub save_hotkey: String,
    pub hover_hotkey: String,
    pub hide_after_seconds: u32,
    pub font_size: u32,
    pub opacity: u32,
    pub startup_on_login: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            translation_mode: TranslationMode::Argos,
            ocr_engine: OcrEngineMode::Windows,
            appearance_theme: AppearanceTheme::Light,
            source_language: "en-US".to_owned(),
            target_language: "Indonesian".to_owned(),
            model: gemini::DEFAULT_MODEL.to_owned(),
            lookup_hotkey: "Alt+Q".to_owned(),
            save_hotkey: "Alt+S".to_owned(),
            hover_hotkey: "Alt+W".to_owned(),
            hide_after_seconds: 4,
            font_size: 22,
            opacity: 96,
            startup_on_login: false,
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        if !valid_language_tag(&self.source_language) {
            return Err(SettingsError::InvalidValue("source language"));
        }
        if !valid_language_name(&self.target_language) {
            return Err(SettingsError::InvalidValue("target language"));
        }
        if !gemini::valid_model_name(&self.model) {
            return Err(SettingsError::InvalidValue("Gemini model"));
        }
        let lookup = hotkey::parse_binding(&self.lookup_hotkey)
            .map_err(|_| SettingsError::InvalidValue("lookup hotkey"))?;
        let save = hotkey::parse_binding(&self.save_hotkey)
            .map_err(|_| SettingsError::InvalidValue("save hotkey"))?;
        let hover = hotkey::parse_binding(&self.hover_hotkey)
            .map_err(|_| SettingsError::InvalidValue("hover hotkey"))?;
        if lookup == save || lookup == hover || save == hover {
            return Err(SettingsError::InvalidValue("duplicate hotkeys"));
        }
        if !(1..=15).contains(&self.hide_after_seconds) {
            return Err(SettingsError::InvalidValue("bubble hide delay"));
        }
        if !(14..=36).contains(&self.font_size) {
            return Err(SettingsError::InvalidValue("bubble text size"));
        }
        if !(50..=100).contains(&self.opacity) {
            return Err(SettingsError::InvalidValue("bubble opacity"));
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error(transparent)]
    Database(#[from] database::DatabaseError),
    #[error("Could not decode saved settings: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Saved settings contain an invalid {0}")]
    InvalidValue(&'static str),
    #[error("Could not store settings: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub fn load() -> Result<AppSettings, SettingsError> {
    let connection = database::open()?;
    load_from(&connection)
}

fn load_from(connection: &rusqlite::Connection) -> Result<AppSettings, SettingsError> {
    let saved = connection
        .query_row(
            "SELECT value FROM app_settings WHERE name = ?1",
            [SETTINGS_NAME],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let settings = match saved {
        Some(value) => serde_json::from_str::<AppSettings>(&value)?,
        None => AppSettings::default(),
    };
    settings.validate()?;
    Ok(settings)
}

pub fn save(settings: &AppSettings) -> Result<(), SettingsError> {
    settings.validate()?;
    let connection = database::open()?;
    save_to(&connection, settings)
}

fn save_to(connection: &rusqlite::Connection, settings: &AppSettings) -> Result<(), SettingsError> {
    settings.validate()?;
    let value = serde_json::to_string(settings)?;
    connection.execute(
        "INSERT INTO app_settings(name, value) VALUES (?1, ?2)
         ON CONFLICT(name) DO UPDATE SET value = excluded.value",
        params![SETTINGS_NAME, value],
    )?;
    Ok(())
}

fn valid_language_tag(language: &str) -> bool {
    let mut subtags = language.split('-');
    let Some(primary) = subtags.next() else {
        return false;
    };
    (2..=8).contains(&primary.len())
        && primary.bytes().all(|byte| byte.is_ascii_alphabetic())
        && subtags.all(|subtag| {
            (2..=8).contains(&subtag.len())
                && subtag.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

fn valid_language_name(language: &str) -> bool {
    let trimmed = language.trim();
    !trimmed.is_empty() && trimmed.len() <= 40 && !trimmed.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argos_is_the_default_translation_mode() {
        let settings = AppSettings::default();
        assert_eq!(settings.translation_mode, TranslationMode::Argos);
        assert_eq!(settings.ocr_engine, OcrEngineMode::Windows);
        assert_eq!(settings.appearance_theme, AppearanceTheme::Light);
        assert_eq!(settings.source_language, "en-US");
        assert_eq!(settings.target_language, "Indonesian");
        assert_eq!(settings.lookup_hotkey, "Alt+Q");
        assert_eq!(settings.save_hotkey, "Alt+S");
        assert_eq!(settings.hover_hotkey, "Alt+W");
        assert_eq!(settings.hide_after_seconds, 4);
        assert!(!settings.startup_on_login);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn rejects_invalid_model_hotkey_and_display_ranges() {
        let mut settings = AppSettings {
            model: "../model".to_owned(),
            ..AppSettings::default()
        };
        assert!(settings.validate().is_err());
        settings = AppSettings {
            lookup_hotkey: "Esc".to_owned(),
            ..AppSettings::default()
        };
        assert!(settings.validate().is_err());
        settings = AppSettings {
            opacity: 49,
            ..AppSettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn rejects_duplicate_hotkey_combinations() {
        let settings = AppSettings {
            save_hotkey: "Ctrl+Alt+Q".to_owned(),
            lookup_hotkey: "Alt+Ctrl+Q".to_owned(),
            ..AppSettings::default()
        };
        assert!(settings.validate().is_err());
        let settings = AppSettings {
            hover_hotkey: "Alt+Q".to_owned(),
            ..AppSettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn source_language_uses_a_windows_ocr_language_tag() {
        let settings = AppSettings {
            source_language: "en_US".to_owned(),
            ..AppSettings::default()
        };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn settings_round_trip_through_sqlite() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        database::initialize(&connection).unwrap();
        let settings = AppSettings {
            translation_mode: TranslationMode::Argos,
            ocr_engine: OcrEngineMode::RapidOcr,
            appearance_theme: AppearanceTheme::Dark,
            target_language: "Japanese".to_owned(),
            lookup_hotkey: "Ctrl+Shift+F8".to_owned(),
            save_hotkey: "Ctrl+Shift+F9".to_owned(),
            hover_hotkey: "Ctrl+Shift+F10".to_owned(),
            ..AppSettings::default()
        };

        assert_eq!(load_from(&connection).unwrap(), AppSettings::default());
        save_to(&connection, &settings).unwrap();
        assert_eq!(load_from(&connection).unwrap(), settings);
    }

    #[test]
    fn legacy_settings_default_to_argos_and_explicit_gemini_is_preserved() {
        let mut older_settings = serde_json::json!({
            "source_language": "en-US",
            "target_language": "Indonesian",
            "model": gemini::DEFAULT_MODEL,
            "lookup_hotkey": "Alt+Q",
            "hide_after_seconds": 4,
            "font_size": 22,
            "opacity": 96
        });
        let settings: AppSettings = serde_json::from_value(older_settings.clone()).unwrap();
        assert_eq!(settings.translation_mode, TranslationMode::Argos);
        assert_eq!(settings.ocr_engine, OcrEngineMode::Windows);
        assert_eq!(settings.appearance_theme, AppearanceTheme::Light);
        assert_eq!(settings.save_hotkey, "Alt+S");
        assert_eq!(settings.hover_hotkey, "Alt+W");
        assert!(settings.validate().is_ok());

        older_settings["translation_mode"] = serde_json::json!("gemini");
        let settings: AppSettings = serde_json::from_value(older_settings).unwrap();
        assert_eq!(settings.translation_mode, TranslationMode::Gemini);
    }

    #[test]
    fn google_offline_translation_mode_round_trips() {
        let settings = AppSettings {
            translation_mode: TranslationMode::GoogleOffline,
            ..AppSettings::default()
        };
        let serialized = serde_json::to_string(&settings).unwrap();
        let loaded: AppSettings = serde_json::from_str(&serialized).unwrap();

        assert_eq!(loaded.translation_mode, TranslationMode::GoogleOffline);
    }
}
