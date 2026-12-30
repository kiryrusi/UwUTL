use thiserror::Error;
use tokio::runtime::Builder;

use crate::{
    credentials::{self, CredentialError},
    gemini::{GeminiClient, GeminiError},
    google_offline::GoogleOfflineError,
    offline::OfflineError,
    word_detection::WordSelection,
};

#[derive(Debug, Error)]
pub enum TranslationError {
    #[error("No Gemini API key is configured")]
    MissingApiKey,
    #[error("Could not access the Windows credential store")]
    Credential(#[from] CredentialError),
    #[error(transparent)]
    Gemini(#[from] GeminiError),
    #[error(transparent)]
    Offline(#[from] OfflineError),
    #[error(transparent)]
    GoogleOffline(#[from] GoogleOfflineError),
    #[error("Could not initialize the translation runtime")]
    Runtime,
}

pub fn translate_selection(
    client: &GeminiClient,
    selection: &WordSelection,
    source_language: &str,
    target_language: &str,
) -> Result<String, TranslationError> {
    let api_key = credentials::read_api_key()?.ok_or(TranslationError::MissingApiKey)?;
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| TranslationError::Runtime)?;
    Ok(
        runtime.block_on(client.translate(
            &api_key,
            selection,
            source_language,
            target_language,
        ))?,
    )
}
