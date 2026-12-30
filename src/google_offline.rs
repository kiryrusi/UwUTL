use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Mutex, OnceLock},
};

use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;

use crate::{offline, word_detection::WordSelection};

pub const CACHE_BACKEND: &str = "google-offline-packs-v1";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WORKER_SCRIPT: &str = r#"
import json
import sys

protocol_stdout = sys.stdout.buffer
sys.stdout = sys.stderr

def send(message):
    payload = json.dumps(message, separators=(",", ":"), ensure_ascii=True)
    protocol_stdout.write(payload.encode("ascii") + b"\n")
    protocol_stdout.flush()

try:
    from offline_translate import TranslateError, Translator
except ModuleNotFoundError:
    send({"event": "error", "error": {"code": "package_not_installed", "message": "offline-translate is not installed"}})
    sys.exit(0)

try:
    translator = Translator(sys.argv[1])
except Exception as exc:
    send({"event": "error", "error": {"message": str(exc)}})
    raise

send({"event": "ready"})

for line in sys.stdin.buffer:
    request_id = None
    try:
        request = json.loads(line.decode("utf-8"))
        request_id = request.get("id")
        method = request.get("method")
        params = request.get("params") or {}

        if method == "ping":
            result = {"pong": True}
        elif method == "update_catalog":
            result = {"version": translator.update_catalog()}
        elif method == "languages":
            result = {
                "languages": [
                    {
                        "code": language.code,
                        "name": language.name,
                        "installed": language.installed,
                        "supported": language.supported,
                    }
                    for language in translator.languages()
                ]
            }
        elif method == "download":
            language = params["lang"]
            translator.download(language)
            result = {"installed": True, "lang": language}
        elif method == "translate":
            translation = translator.translate(
                params["text"],
                target=params["target"],
                source=params.get("source"),
            )
            result = {"text": translation.text}
        elif method == "shutdown":
            send({"id": request_id, "result": {}})
            break
        else:
            send({
                "id": request_id,
                "error": {"code": "unknown_method", "message": "Unknown worker method"},
            })
            continue

        send({"id": request_id, "result": result})
    except TranslateError as exc:
        message = str(exc)
        code = "not_installed" if message.startswith("no model for ") else "translation_error"
        send({"id": request_id, "error": {"code": code, "message": message}})
    except Exception as exc:
        send({"id": request_id, "error": {"code": "worker_error", "message": str(exc)}})
"#;

static WORKER: OnceLock<Mutex<Option<GoogleOfflineWorker>>> = OnceLock::new();

#[derive(Debug, Error)]
pub enum GoogleOfflineError {
    #[error("Python 3 was not found; install Python 3.10 or newer")]
    PythonUnavailable,
    #[error(
        "offline-translate or a compatible Python 3.10+ interpreter is unavailable; install it with `python -m pip install offline-translate`"
    )]
    PackageNotInstalled,
    #[error("The local application data directory is unavailable")]
    ModelDirectoryUnavailable,
    #[error("Could not create the Google offline model directory: {0}")]
    ModelDirectory(#[source] std::io::Error),
    #[error("Could not start the Google offline translation worker: {0}")]
    WorkerStart(#[source] std::io::Error),
    #[error("Google offline translation worker communication failed: {0}")]
    WorkerIo(#[source] std::io::Error),
    #[error("Google offline translation worker returned an invalid response")]
    InvalidResponse,
    #[error("The Google offline model for this language pair is not installed")]
    ModelNotInstalled,
    #[error("The configured language is not available in Google offline translation")]
    UnsupportedLanguage,
    #[error("{0} uses a Google offline model format that is not supported")]
    UnsupportedModelFormat(String),
    #[error("Google offline translation worker failed: {0}")]
    Worker(String),
    #[error("Google offline translation returned an empty result")]
    EmptyTranslation,
    #[error("Google offline translation worker state is unavailable")]
    WorkerState,
}

#[derive(Deserialize)]
struct HelperMessage {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<HelperFailure>,
}

#[derive(Deserialize)]
struct HelperFailure {
    #[serde(default)]
    code: String,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct LanguageCatalog {
    languages: Vec<LanguageInfo>,
}

#[derive(Deserialize)]
struct LanguageInfo {
    code: String,
    name: String,
    #[serde(default)]
    installed: bool,
    #[serde(default = "supported_by_default")]
    supported: bool,
}

fn supported_by_default() -> bool {
    true
}

#[derive(Deserialize)]
struct TranslationResult {
    text: String,
}

struct PythonCommand {
    program: PathBuf,
    prefix: Vec<String>,
}

struct GoogleOfflineWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_request_id: u64,
}

impl GoogleOfflineWorker {
    fn start() -> Result<Self, GoogleOfflineError> {
        let models_dir = model_directory()?;
        std::fs::create_dir_all(&models_dir).map_err(GoogleOfflineError::ModelDirectory)?;

        let mut python_was_found = false;
        for python in python_commands() {
            let mut command = Command::new(&python.program);
            command
                .args(&python.prefix)
                .args(["-u", "-c", WORKER_SCRIPT])
                .arg(&models_dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .creation_flags(CREATE_NO_WINDOW);

            let child = match command.spawn() {
                Ok(child) => {
                    python_was_found = true;
                    child
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(GoogleOfflineError::WorkerStart(error)),
            };
            let mut worker = Self::from_child(child)?;
            let mut ready = String::new();
            worker
                .stdout
                .read_line(&mut ready)
                .map_err(GoogleOfflineError::WorkerIo)?;
            let ready: Value =
                serde_json::from_str(&ready).map_err(|_| GoogleOfflineError::InvalidResponse)?;
            if ready.get("event").and_then(Value::as_str) != Some("ready") {
                if ready
                    .get("error")
                    .and_then(|error| error.get("code"))
                    .and_then(Value::as_str)
                    == Some("package_not_installed")
                {
                    drop(worker);
                    continue;
                }
                if let Some(message) = ready
                    .get("error")
                    .and_then(|error| error.get("message"))
                    .and_then(Value::as_str)
                {
                    return Err(GoogleOfflineError::Worker(message.to_owned()));
                }
                return Err(GoogleOfflineError::InvalidResponse);
            }
            return Ok(worker);
        }

        if python_was_found {
            Err(GoogleOfflineError::PackageNotInstalled)
        } else {
            Err(GoogleOfflineError::PythonUnavailable)
        }
    }

    fn from_child(mut child: Child) -> Result<Self, GoogleOfflineError> {
        let stdin = child
            .stdin
            .take()
            .ok_or(GoogleOfflineError::InvalidResponse)?;
        let stdout = child
            .stdout
            .take()
            .ok_or(GoogleOfflineError::InvalidResponse)?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_request_id: 1,
        })
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, GoogleOfflineError> {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        let request = json!({
            "id": request_id,
            "method": method,
            "params": params,
        });
        serde_json::to_writer(&mut self.stdin, &request)
            .map_err(|_| GoogleOfflineError::InvalidResponse)?;
        self.stdin
            .write_all(b"\n")
            .and_then(|()| self.stdin.flush())
            .map_err(GoogleOfflineError::WorkerIo)?;

        loop {
            let mut line = String::new();
            let bytes = self
                .stdout
                .read_line(&mut line)
                .map_err(GoogleOfflineError::WorkerIo)?;
            if bytes == 0 {
                return Err(GoogleOfflineError::InvalidResponse);
            }

            let response: HelperMessage =
                serde_json::from_str(&line).map_err(|_| GoogleOfflineError::InvalidResponse)?;
            if response.event.is_some() {
                continue;
            }
            if response.id != Some(request_id) {
                return Err(GoogleOfflineError::InvalidResponse);
            }
            if let Some(error) = response.error {
                if error.code == "not_installed" {
                    return Err(GoogleOfflineError::ModelNotInstalled);
                }
                return Err(GoogleOfflineError::Worker(error.message));
            }
            return response.result.ok_or(GoogleOfflineError::InvalidResponse);
        }
    }
}

impl Drop for GoogleOfflineWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn python_commands() -> Vec<PythonCommand> {
    let mut commands = Vec::new();
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let python = PathBuf::from(local_app_data)
            .join("Programs")
            .join("Python")
            .join("Python313")
            .join("python.exe");
        if python.is_file() {
            commands.push(PythonCommand {
                program: python,
                prefix: Vec::new(),
            });
        }
    }
    commands.push(PythonCommand {
        program: PathBuf::from("python"),
        prefix: Vec::new(),
    });
    commands.push(PythonCommand {
        program: PathBuf::from("py"),
        prefix: vec!["-3".to_owned()],
    });
    commands
}

fn model_directory() -> Result<PathBuf, GoogleOfflineError> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("WordBubbleAI").join("google-offline-models"))
        .ok_or(GoogleOfflineError::ModelDirectoryUnavailable)
}

fn with_worker<T>(
    action: impl FnOnce(&mut GoogleOfflineWorker) -> Result<T, GoogleOfflineError>,
) -> Result<T, GoogleOfflineError> {
    let worker = WORKER.get_or_init(|| Mutex::new(None));
    let mut worker = worker.lock().map_err(|_| GoogleOfflineError::WorkerState)?;
    if worker.is_none() {
        *worker = Some(GoogleOfflineWorker::start()?);
    }

    let result = action(worker.as_mut().ok_or(GoogleOfflineError::WorkerState)?);
    if matches!(
        result.as_ref(),
        Err(GoogleOfflineError::WorkerIo(_) | GoogleOfflineError::InvalidResponse)
    ) {
        *worker = None;
    }
    result
}

pub fn prewarm() -> Result<(), GoogleOfflineError> {
    with_worker(|_| Ok(()))
}

pub fn reset_worker() -> Result<(), GoogleOfflineError> {
    let worker = WORKER.get_or_init(|| Mutex::new(None));
    *worker.lock().map_err(|_| GoogleOfflineError::WorkerState)? = None;
    Ok(())
}

pub fn translate(
    selection: &WordSelection,
    source_language: &str,
    target_language: &str,
) -> Result<String, GoogleOfflineError> {
    if offline::is_likely_proper_name(selection) {
        return Ok(selection.word.trim().to_owned());
    }

    let source = source_code(source_language)?;
    let target = google_code(target_language);
    let result = with_worker(|worker| {
        worker.request(
            "translate",
            json!({
                "text": selection.word,
                "source": source,
                "target": target,
            }),
        )
    })?;
    let result: TranslationResult =
        serde_json::from_value(result).map_err(|_| GoogleOfflineError::InvalidResponse)?;
    let translation = result.text.trim();
    if translation.is_empty() {
        return Err(GoogleOfflineError::EmptyTranslation);
    }
    Ok(translation.to_owned())
}

pub fn install_models(
    source_language: &str,
    target_language: &str,
) -> Result<(), GoogleOfflineError> {
    let source = source_code(source_language)?;
    let target = target_language.trim().to_owned();
    with_worker(|worker| {
        worker.request("update_catalog", json!({}))?;
        let catalog: LanguageCatalog =
            serde_json::from_value(worker.request("languages", json!({}))?)
                .map_err(|_| GoogleOfflineError::InvalidResponse)?;
        let source = find_language(&catalog.languages, &source)
            .ok_or(GoogleOfflineError::UnsupportedLanguage)?;
        let target = find_language(&catalog.languages, &target)
            .ok_or(GoogleOfflineError::UnsupportedLanguage)?;

        for language in [source, target] {
            if !language.supported {
                return Err(GoogleOfflineError::UnsupportedModelFormat(
                    language.name.clone(),
                ));
            }
            if language.code != "en" && !language.installed {
                worker.request("download", json!({"lang": language.code}))?;
            }
        }
        Ok(())
    })
}

fn find_language<'a>(languages: &'a [LanguageInfo], requested: &str) -> Option<&'a LanguageInfo> {
    let requested_code = google_code(requested);
    languages.iter().find(|language| {
        language.code.eq_ignore_ascii_case(requested)
            || language.name.eq_ignore_ascii_case(requested)
            || language.code.eq_ignore_ascii_case(&requested_code)
    })
}

fn source_code(language: &str) -> Result<String, GoogleOfflineError> {
    let language = language.trim();
    if language.is_empty() {
        return Err(GoogleOfflineError::UnsupportedLanguage);
    }
    Ok(google_code(language))
}

fn google_code(language: &str) -> String {
    let normalized = language.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "zt" | "zh-tw" | "zh-hant" | "zh-hant-tw" => "zh-Hant".to_owned(),
        "zh-cn" | "zh-hans" | "zh-hans-cn" => "zh".to_owned(),
        "pb" => "pt".to_owned(),
        _ => match normalized.split('-').next().unwrap_or_default() {
            "he" => "iw".to_owned(),
            "jv" => "jw".to_owned(),
            "fil" => "tl".to_owned(),
            "nb" => "no".to_owned(),
            code => code.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_language_tags_to_google_catalog_codes() {
        assert_eq!(source_code("en-US").unwrap(), "en");
        assert_eq!(source_code("zh-TW").unwrap(), "zh-Hant");
        assert_eq!(google_code("zt"), "zh-Hant");
        assert_eq!(google_code("pb"), "pt");
        assert_eq!(source_code("he-IL").unwrap(), "iw");
        assert_eq!(source_code("id-ID").unwrap(), "id");
    }

    #[test]
    fn resolves_language_names_codes_and_aliases() {
        let languages = [
            LanguageInfo {
                code: "en".to_owned(),
                name: "English".to_owned(),
                installed: true,
                supported: true,
            },
            LanguageInfo {
                code: "iw".to_owned(),
                name: "Hebrew".to_owned(),
                installed: false,
                supported: true,
            },
            LanguageInfo {
                code: "zh-Hant".to_owned(),
                name: "Chinese (Traditional)".to_owned(),
                installed: false,
                supported: true,
            },
        ];

        assert_eq!(find_language(&languages, "English").unwrap().code, "en");
        assert_eq!(find_language(&languages, "he").unwrap().code, "iw");
        assert_eq!(find_language(&languages, "zh-TW").unwrap().code, "zh-Hant");
        assert!(find_language(&languages, "Klingon").is_none());
    }
}
