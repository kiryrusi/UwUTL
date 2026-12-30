use std::{
    env, fs,
    fs::OpenOptions,
    io::{self, Write},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const APP_DIRECTORY: &str = "WordBubbleAI";
const LOG_FILE: &str = "performance.log";
const MAX_LOG_BYTES: u64 = 1_048_576;

static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Default)]
pub struct LookupTimings {
    pub capture: Duration,
    pub ocr: Duration,
    pub database: Duration,
    pub cache: Duration,
    pub translation: Duration,
    pub cache_write: Duration,
    pub total: Duration,
    pub cache_hit: bool,
    pub region_width: u32,
    pub region_height: u32,
    pub ocr_upscale: u32,
}

pub fn record_lookup(mode: &str, outcome: &str, timings: &LookupTimings) -> io::Result<()> {
    append_log_entry(&format!(
        "mode={mode} outcome={outcome} cache_hit={} capture_ms={:.3} ocr_ms={:.3} db_ms={:.3} cache_ms={:.3} translate_ms={:.3} cache_write_ms={:.3} total_ms={:.3} crop={}x{} upscale={}",
        timings.cache_hit,
        milliseconds(timings.capture),
        milliseconds(timings.ocr),
        milliseconds(timings.database),
        milliseconds(timings.cache),
        milliseconds(timings.translation),
        milliseconds(timings.cache_write),
        milliseconds(timings.total),
        timings.region_width,
        timings.region_height,
        timings.ocr_upscale,
    ))
}

pub fn record_hotkey_event(event: &'static str) -> io::Result<()> {
    append_log_entry(&format!("event={event}"))
}

fn append_log_entry(entry: &str) -> io::Result<()> {
    let _guard = LOG_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| io::Error::other("Performance log lock is poisoned"))?;
    let local_data = env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is unavailable"))?;
    let directory = PathBuf::from(local_data).join(APP_DIRECTORY);
    fs::create_dir_all(&directory)?;
    let path = directory.join(LOG_FILE);

    match fs::metadata(&path) {
        Ok(metadata) if metadata.len() >= MAX_LOG_BYTES => {
            OpenOptions::new().write(true).truncate(true).open(&path)?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "time_ms={timestamp} {entry}")
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}
