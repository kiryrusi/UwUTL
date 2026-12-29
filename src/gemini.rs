use std::time::Duration;

use reqwest::{Client, StatusCode, header::HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;

use crate::{credentials::SecretString, word_detection::WordSelection};

pub const DEFAULT_MODEL: &str = "gemini-3.5-flash-lite";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone)]
pub struct GeminiClient {
    http: Client,
    model: String,
}

#[derive(Debug, Error)]
pub enum GeminiError {
    #[error("The configured Gemini model name is invalid")]
    InvalidModel,
    #[error("Could not initialize the Gemini HTTP client")]
    HttpClient(#[source] reqwest::Error),
    #[error("The Gemini API key is invalid")]
    InvalidApiKey,
    #[error("No internet connection")]
    NoInternet,
    #[error("Gemini connection failed")]
    Transport(#[source] reqwest::Error),
    #[error("The Gemini request timed out")]
    Timeout,
    #[error("Gemini rate limit reached")]
    RateLimited,
    #[error("Gemini service is unavailable")]
    ServiceUnavailable,
    #[error("Gemini returned an invalid response")]
    InvalidResponse,
}

impl GeminiClient {
    pub fn new() -> Result<Self, GeminiError> {
        let http = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(Duration::from_secs(3))
            .build()
            .map_err(GeminiError::HttpClient)?;
        Ok(Self {
            http,
            model: DEFAULT_MODEL.to_owned(),
        })
    }

    pub fn with_model(&self, model: &str) -> Result<Self, GeminiError> {
        if !valid_model_name(model) {
            return Err(GeminiError::InvalidModel);
        }
        Ok(Self {
            http: self.http.clone(),
            model: model.to_owned(),
        })
    }

    pub async fn translate(
        &self,
        api_key: &SecretString,
        selection: &WordSelection,
        source_language: &str,
        target_language: &str,
    ) -> Result<String, GeminiError> {
        let mut key_header = HeaderValue::from_str(api_key.expose_secret())
            .map_err(|_| GeminiError::InvalidApiKey)?;
        key_header.set_sensitive(true);

        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            self.model
        );
        let body = request_body(selection, source_language, target_language);
        let response = self
            .http
            .post(url)
            .header("x-goog-api-key", key_header)
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    GeminiError::Timeout
                } else if error.is_connect() {
                    GeminiError::NoInternet
                } else {
                    GeminiError::Transport(error)
                }
            })?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.bytes().await.map_err(GeminiError::Transport)?;
            return Err(classify_http_error(status, &body));
        }
        let response = response
            .json::<GenerateContentResponse>()
            .await
            .map_err(|_| GeminiError::InvalidResponse)?;
        parse_translation(&response)
    }
}

pub(crate) fn valid_model_name(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 100
        && model
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn request_body(selection: &WordSelection, source_language: &str, target_language: &str) -> Value {
    let text = format!("Word: {}\nLine: {}", selection.word, selection.context);
    let system_instruction = format!(
        "Translate only the word from {source_language} to {target_language}. Use its line only for meaning, including game terms. Return JSON: {{\"translation\":\"...\"}}. Use one word if possible, max three words."
    );
    json!({
        "systemInstruction": {
            "parts": [{ "text": system_instruction }]
        },
        "contents": [{
            "role": "user",
            "parts": [{ "text": text }]
        }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseJsonSchema": {
                "type": "object",
                "properties": {
                    "translation": { "type": "string" }
                },
                "required": ["translation"]
            },
            "temperature": 0.1,
            "maxOutputTokens": 48
        }
    })
}

fn classify_http_error(status: StatusCode, body: &[u8]) -> GeminiError {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => GeminiError::InvalidApiKey,
        StatusCode::TOO_MANY_REQUESTS => GeminiError::RateLimited,
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => GeminiError::Timeout,
        status if status.is_server_error() => GeminiError::ServiceUnavailable,
        StatusCode::BAD_REQUEST if body_mentions_invalid_key(body) => GeminiError::InvalidApiKey,
        _ => GeminiError::ServiceUnavailable,
    }
}

fn body_mentions_invalid_key(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let Some(message) = value
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
    else {
        return false;
    };
    let message = message.to_ascii_lowercase();
    message.contains("api key not valid") || message.contains("invalid api key")
}

#[derive(Deserialize)]
struct GenerateContentResponse {
    candidates: Vec<Candidate>,
}

#[derive(Deserialize)]
struct Candidate {
    content: Option<Content>,
}

#[derive(Deserialize)]
struct Content {
    parts: Vec<Part>,
}

#[derive(Deserialize)]
struct Part {
    text: Option<String>,
    #[serde(default)]
    thought: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TranslationResponse {
    translation: String,
}

fn parse_translation(response: &GenerateContentResponse) -> Result<String, GeminiError> {
    let text = response
        .candidates
        .first()
        .and_then(|candidate| candidate.content.as_ref())
        .map(|content| {
            content
                .parts
                .iter()
                .filter(|part| !part.thought)
                .filter_map(|part| part.text.as_deref())
                .collect::<String>()
        })
        .ok_or(GeminiError::InvalidResponse)?;
    parse_translation_json(&text)
}

fn parse_translation_json(text: &str) -> Result<String, GeminiError> {
    let parsed: TranslationResponse =
        serde_json::from_str(text).map_err(|_| GeminiError::InvalidResponse)?;
    let translation = parsed.translation.trim();
    let word_count = translation.split_whitespace().count();
    if translation.is_empty() || word_count > 3 {
        return Err(GeminiError::InvalidResponse);
    }
    Ok(translation.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_the_structured_translation() {
        let response: GenerateContentResponse = serde_json::from_str(
            r#"{"candidates":[{"content":{"parts":[{"text":"{\"translation\":\"kunci\"}"}]}}]}"#,
        )
        .unwrap();

        assert_eq!(parse_translation(&response).unwrap(), "kunci");
    }

    #[test]
    fn ignores_model_thought_parts_and_returns_only_the_final_json() {
        let response: GenerateContentResponse = serde_json::from_str(
            r#"{"candidates":[{"content":{"parts":[{"text":"internal thought","thought":true},{"text":"{\"translation\":\"gerbang\"}"}]}}]}"#,
        )
        .unwrap();

        assert_eq!(parse_translation(&response).unwrap(), "gerbang");
    }

    #[test]
    fn rejects_missing_extra_or_overlong_translation_fields() {
        assert!(parse_translation_json(r#"{"translation":""}"#).is_err());
        assert!(parse_translation_json(r#"{"translation":"one two three four"}"#).is_err());
        assert!(
            parse_translation_json(r#"{"translation":"kunci","explanation":"extra"}"#).is_err()
        );
    }

    #[test]
    fn validates_configured_model_as_a_single_path_segment() {
        assert!(valid_model_name("gemini-3.5-flash-lite"));
        assert!(!valid_model_name("../other"));
        assert!(!valid_model_name(""));
    }

    #[test]
    fn maps_api_and_network_statuses_to_short_error_categories() {
        assert!(matches!(
            classify_http_error(StatusCode::TOO_MANY_REQUESTS, b""),
            GeminiError::RateLimited
        ));
        assert!(matches!(
            classify_http_error(StatusCode::UNAUTHORIZED, b""),
            GeminiError::InvalidApiKey
        ));
        assert!(matches!(
            classify_http_error(StatusCode::SERVICE_UNAVAILABLE, b""),
            GeminiError::ServiceUnavailable
        ));
    }

    #[test]
    fn request_contains_only_the_selected_word_and_ocr_line() {
        let body = request_body(
            &WordSelection {
                word: "rusty".to_owned(),
                context: "Open the rusty gate".to_owned(),
            },
            "en-US",
            "Indonesian",
        );
        let request = body["contents"][0]["parts"][0]["text"].as_str().unwrap();
        assert_eq!(request, "Word: rusty\nLine: Open the rusty gate");
        assert!(
            body["systemInstruction"]["parts"][0]["text"]
                .as_str()
                .unwrap()
                .contains("from en-US to Indonesian")
        );
        assert!(body.get("inlineData").is_none());
        assert_eq!(
            body["generationConfig"]["responseMimeType"],
            "application/json"
        );
        assert_eq!(
            body["generationConfig"]["responseJsonSchema"]["required"][0],
            "translation"
        );
    }
}
