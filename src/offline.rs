use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Mutex, OnceLock},
};

use serde::Deserialize;
use thiserror::Error;

use crate::word_detection::WordSelection;

pub const CACHE_BACKEND: &str = "argos-multilingual-word-v8";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const WORKER_SCRIPT: &str = r#"
import json
import sys
from collections import deque

try:
    from argostranslate import settings, translate
except ModuleNotFoundError:
    print(json.dumps({"error": "argos_not_installed"}), flush=True)
    sys.exit(0)

settings.chunk_type = settings.ChunkType.MINISBD
languages = translate.get_installed_languages()
translations = {}
print(json.dumps({"ready": True}), flush=True)

def find_translation_route(source, target):
    if source.code == target.code:
        return translate.IdentityTranslation(source)

    pending = deque([(source, [])])
    visited = {source.code}
    while pending:
        language, route = pending.popleft()
        if language.code == target.code:
            translation = route[0]
            for step in route[1:]:
                translation = translate.CompositeTranslation(translation, step)
            return translation

        for step in language.translations_from:
            next_language = step.to_lang
            if next_language.code not in visited:
                visited.add(next_language.code)
                pending.append((next_language, route + [step]))
    return None

for line in sys.stdin:
    request = json.loads(line)
    source = next(
        (language for language in languages
         if language.code == request["from"] or language.name.casefold() == request["from"].casefold()),
        None,
    )
    target = next(
        (language for language in languages
         if language.code == request["to"] or language.name.casefold() == request["to"].casefold()),
        None,
    )
    if source is None or target is None:
        print(json.dumps({"error": "language_not_installed"}), flush=True)
        continue

    pair = (source.code, target.code)
    translation = translations.get(pair)
    if translation is None:
        translation = find_translation_route(source, target)
    if translation is None:
        print(json.dumps({"error": "model_not_installed"}), flush=True)
        continue
    translations[pair] = translation

    result = translation.translate(request["text"])
    print(json.dumps({"translation": result}, ensure_ascii=True), flush=True)
"#;

const INSTALL_RESULT_PREFIX: &str = "WORDBUBBLE_INSTALL_RESULT:";

const INSTALL_SCRIPT: &str = r#"
import json
import sys
from collections import deque

def report(ok, error=None):
    print("WORDBUBBLE_INSTALL_RESULT:" + json.dumps({"ok": ok, "error": error}), flush=True)

try:
    from argostranslate import package
except ModuleNotFoundError:
    report(False, "argos_not_installed")
    sys.exit(1)

source, target = sys.argv[1:3]
package.update_package_index()
installed_pairs = {
    (item.from_code, item.to_code)
    for item in package.get_installed_packages()
    if item.type == "translate" and item.from_code and item.to_code
}
available_by_pair = {}
for item in package.get_available_packages():
    if item.type == "translate" and item.from_code and item.to_code:
        available_by_pair.setdefault((item.from_code, item.to_code), item)

edges = installed_pairs | set(available_by_pair)
pending = deque([(source, [])])
visited = {source}
route = None
while pending:
    language, path = pending.popleft()
    if language == target:
        route = path
        break
    neighbors = sorted(
        (to_code for from_code, to_code in edges if from_code == language),
        key=lambda to_code: ((language, to_code) not in installed_pairs, to_code),
    )
    for next_language in neighbors:
        if next_language not in visited:
            visited.add(next_language)
            pending.append((next_language, path + [(language, next_language)]))

if route is None:
    report(False, "no_model_route")
    sys.exit(1)

for pair in route:
    if pair not in installed_pairs:
        available_by_pair[pair].install()
report(True)
"#;

static WORKER: OnceLock<Mutex<Option<ArgosWorker>>> = OnceLock::new();

#[derive(Debug, Error)]
pub enum OfflineError {
    #[error("Python was not found; install Python 3 to use Argos offline translation")]
    PythonUnavailable,
    #[error("Argos Translate is not installed in the selected Python environment")]
    ArgosNotInstalled,
    #[error("The Argos model for this language pair is not installed")]
    ModelNotInstalled,
    #[error("No Argos model route exists for this language pair")]
    ModelRouteUnavailable,
    #[error("Argos model installation failed: {0}")]
    InstallFailed(String),
    #[error("The configured language is not supported by this Argos integration")]
    UnsupportedLanguage,
    #[error("Could not start the Argos worker: {0}")]
    WorkerStart(#[source] std::io::Error),
    #[error("Argos worker communication failed: {0}")]
    WorkerIo(#[source] std::io::Error),
    #[error("Argos worker returned an invalid response")]
    InvalidResponse,
    #[error("Argos worker state is unavailable")]
    WorkerState,
    #[error("Argos returned an empty translation")]
    EmptyTranslation,
}

#[derive(Deserialize)]
struct WorkerResponse {
    #[serde(default)]
    ready: bool,
    translation: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct InstallResponse {
    ok: bool,
    error: Option<String>,
}

struct ArgosWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for ArgosWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl ArgosWorker {
    fn start() -> Result<Self, OfflineError> {
        let mut attempts = Vec::new();
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            let python = std::path::PathBuf::from(local_app_data)
                .join("Programs")
                .join("Python")
                .join("Python313")
                .join("python.exe");
            if python.is_file() {
                attempts.push((python, vec!["-u", "-c", WORKER_SCRIPT]));
            }
        }
        attempts.push(("python".into(), vec!["-u", "-c", WORKER_SCRIPT]));
        attempts.push(("py".into(), vec!["-3", "-u", "-c", WORKER_SCRIPT]));
        let mut python_was_found = false;

        for (program, arguments) in attempts {
            let mut command = Command::new(&program);
            command
                .args(arguments)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit());
            command.creation_flags(CREATE_NO_WINDOW);

            let child = match command.spawn() {
                Ok(child) => {
                    python_was_found = true;
                    child
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(OfflineError::WorkerStart(error)),
            };

            let mut worker = Self::from_child(child)?;
            let response = worker.read_response()?;
            if let Some(error) = response.error.as_deref() {
                if error == "argos_not_installed" {
                    drop(worker);
                    continue;
                }
                return Err(OfflineError::InvalidResponse);
            }
            if !response.ready {
                return Err(OfflineError::InvalidResponse);
            }
            return Ok(worker);
        }

        if python_was_found {
            Err(OfflineError::ArgosNotInstalled)
        } else {
            Err(OfflineError::PythonUnavailable)
        }
    }

    fn from_child(mut child: Child) -> Result<Self, OfflineError> {
        let stdin = child.stdin.take().ok_or(OfflineError::InvalidResponse)?;
        let stdout = child.stdout.take().ok_or(OfflineError::InvalidResponse)?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    fn translate(&mut self, text: &str, from: &str, to: &str) -> Result<String, OfflineError> {
        let request = serde_json::json!({
            "text": text,
            "from": from,
            "to": to,
        });
        serde_json::to_writer(&mut self.stdin, &request)
            .map_err(|_| OfflineError::InvalidResponse)?;
        self.stdin
            .write_all(b"\n")
            .and_then(|()| self.stdin.flush())
            .map_err(OfflineError::WorkerIo)?;

        let response = self.read_response()?;
        if let Some(error) = response.error.as_deref() {
            return Err(match error {
                "model_not_installed" | "language_not_installed" => OfflineError::ModelNotInstalled,
                _ => OfflineError::InvalidResponse,
            });
        }
        let translation = response
            .translation
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or(OfflineError::EmptyTranslation)?;
        Ok(translation)
    }

    fn read_response(&mut self) -> Result<WorkerResponse, OfflineError> {
        let mut line = String::new();
        self.stdout
            .read_line(&mut line)
            .map_err(OfflineError::WorkerIo)?;
        if line.is_empty() {
            return Err(OfflineError::InvalidResponse);
        }
        serde_json::from_str(&line).map_err(|_| OfflineError::InvalidResponse)
    }
}

pub fn translate(
    selection: &WordSelection,
    source_language: &str,
    target_language: &str,
) -> Result<String, OfflineError> {
    let from = source_code(source_language)?;
    let to = target_code(target_language)?;
    if is_likely_proper_name(selection) {
        return Ok(selection.word.trim().to_owned());
    }

    let worker = WORKER.get_or_init(|| Mutex::new(None));
    let mut worker = worker.lock().map_err(|_| OfflineError::WorkerState)?;
    if worker.is_none() {
        *worker = Some(ArgosWorker::start()?);
    }
    let result = worker
        .as_mut()
        .ok_or(OfflineError::WorkerState)
        .and_then(|worker| worker.translate(&selection.word, &from, &to));
    if result.is_err() {
        *worker = None;
    }
    result
}

pub fn is_likely_proper_name(selection: &WordSelection) -> bool {
    let word = selection.word.trim();
    let Some((_, first_letter)) = word
        .char_indices()
        .find(|(_, character)| character.is_alphabetic())
    else {
        return false;
    };
    if !first_letter.is_uppercase() {
        return false;
    }

    selection
        .context
        .find(word)
        .is_some_and(|start| has_words_since_sentence_boundary(&selection.context, start))
}

fn has_words_since_sentence_boundary(context: &str, position: usize) -> bool {
    let prefix = &context[..position];
    let sentence_start = prefix
        .rfind(['.', '!', '?', '\n'])
        .map_or(0, |index| index + 1);
    prefix[sentence_start..].chars().any(char::is_alphanumeric)
}

pub fn prewarm() -> Result<(), OfflineError> {
    let worker = WORKER.get_or_init(|| Mutex::new(None));
    let mut worker = worker.lock().map_err(|_| OfflineError::WorkerState)?;
    if worker.is_none() {
        *worker = Some(ArgosWorker::start()?);
    }
    Ok(())
}

pub fn reset_worker() -> Result<(), OfflineError> {
    let worker = WORKER.get_or_init(|| Mutex::new(None));
    *worker.lock().map_err(|_| OfflineError::WorkerState)? = None;
    Ok(())
}

pub fn install_models(source_language: &str, target_language: &str) -> Result<(), OfflineError> {
    let from = source_code(source_language)?;
    let to = target_code(target_language)?;
    let mut attempts = Vec::new();
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let python = std::path::PathBuf::from(local_app_data)
            .join("Programs")
            .join("Python")
            .join("Python313")
            .join("python.exe");
        if python.is_file() {
            attempts.push((python, Vec::new()));
        }
    }
    attempts.push((std::path::PathBuf::from("python"), Vec::new()));
    attempts.push((std::path::PathBuf::from("py"), vec!["-3"]));

    let mut python_was_found = false;
    for (program, prefix) in attempts {
        let mut command = Command::new(&program);
        command
            .args(prefix)
            .args(["-u", "-c", INSTALL_SCRIPT])
            .arg(&from)
            .arg(&to)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.creation_flags(CREATE_NO_WINDOW);

        let output = match command.output() {
            Ok(output) => {
                python_was_found = true;
                output
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(OfflineError::WorkerStart(error)),
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let response = stdout.lines().rev().find_map(|line| {
            line.strip_prefix(INSTALL_RESULT_PREFIX)
                .and_then(|json| serde_json::from_str::<InstallResponse>(json).ok())
        });

        match response {
            Some(InstallResponse { ok: true, error: _ }) if output.status.success() => {
                return Ok(());
            }
            Some(InstallResponse {
                ok: false,
                error: Some(error),
            }) if error == "argos_not_installed" => continue,
            Some(InstallResponse {
                ok: false,
                error: Some(error),
            }) if error == "no_model_route" => return Err(OfflineError::ModelRouteUnavailable),
            Some(InstallResponse {
                ok: false,
                error: Some(error),
            }) => return Err(OfflineError::InstallFailed(error)),
            _ => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let details = if stderr.trim().is_empty() {
                    format!("installer exited with status {}", output.status)
                } else {
                    stderr.trim().to_owned()
                };
                return Err(OfflineError::InstallFailed(details));
            }
        }
    }

    if python_was_found {
        Err(OfflineError::ArgosNotInstalled)
    } else {
        Err(OfflineError::PythonUnavailable)
    }
}

fn source_code(language: &str) -> Result<String, OfflineError> {
    let normalized = language.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "pt-br" => Ok("pb".to_owned()),
        "zh-tw" => Ok("zt".to_owned()),
        _ => normalized
            .split('-')
            .next()
            .filter(|code| valid_language_code(code))
            .map(str::to_owned)
            .ok_or(OfflineError::UnsupportedLanguage),
    }
}

fn target_code(language: &str) -> Result<String, OfflineError> {
    match language.trim().to_ascii_lowercase().as_str() {
        "indonesian" | "id" => Ok("id".to_owned()),
        code if valid_language_code(code) => Ok(code.to_owned()),
        _ => Err(OfflineError::UnsupportedLanguage),
    }
}

fn valid_language_code(code: &str) -> bool {
    (2..=3).contains(&code.len()) && code.bytes().all(|byte| byte.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_likely_proper_names_unchanged() {
        let proper_name = WordSelection {
            word: "Reunion".to_owned(),
            context: "This place... is filled with fallen Reunion.".to_owned(),
        };
        assert!(is_likely_proper_name(&proper_name));
        let common_word = WordSelection {
            word: "fallen".to_owned(),
            context: proper_name.context.clone(),
        };
        assert!(!is_likely_proper_name(&common_word));

        let sentence_start = WordSelection {
            word: "The".to_owned(),
            context: "The blood from his wounds".to_owned(),
        };
        assert!(!is_likely_proper_name(&sentence_start));
    }

    #[test]
    fn maps_configured_language_names_and_tags_to_argos_codes() {
        assert_eq!(source_code("en-US").unwrap(), "en");
        assert_eq!(source_code("zh-CN").unwrap(), "zh");
        assert_eq!(source_code("pt-BR").unwrap(), "pb");
        assert_eq!(source_code("zh-TW").unwrap(), "zt");
        assert_eq!(target_code("Indonesian").unwrap(), "id");
        assert_eq!(target_code("id").unwrap(), "id");
    }

    #[test]
    fn rejects_language_codes_with_invalid_format() {
        assert!(valid_language_code("en"));
        assert!(valid_language_code("eng"));
        assert!(source_code("en_US").is_err());
        assert!(target_code("English").is_err());
    }
}
