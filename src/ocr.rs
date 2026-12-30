use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender, SyncSender},
    },
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use image::RgbImage;
use rapidocr_core::{
    OcrRuntime, RapidOcr,
    config::{InferenceOptions, LimitType, PipelineConfig},
    model::{ModelCache, ModelDownloadMode, model_set_by_name},
    types::OcrOutput,
};
use thiserror::Error;
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::HSTRING,
};

use crate::{
    capture::CapturedRegion,
    mouse::Point,
    settings::OcrEngineMode,
    word_detection::{
        PointF, RecognizedLine, RecognizedWord, RectF, WordSelection, select_word_scaled,
    },
};

const DEFAULT_UPSCALE: u32 = 2;
const DEFAULT_CONTRAST: f32 = 1.5;
const RETRY_UPSCALE: u32 = 1;
const RETRY_CONTRAST: f32 = 1.0;
const FALLBACK_RADIUS_SCREEN_PIXELS: f32 = 4.0;
const RAPID_DET_MIN_SIDE_FOR_STRIP: u32 = 192;

fn rapid_intra_threads() -> usize {
    thread::available_parallelism()
        .map(|count| (count.get() / 2).clamp(2, 6))
        .unwrap_or(2)
}

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("Windows OCR failed: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("The OCR language pack for the configured source language is not installed")]
    MissingLanguagePack,
    #[error("No word was found under the cursor")]
    NoWordFound,
    #[error("The captured image is invalid")]
    InvalidImage,
    #[error("Could not start the Windows OCR worker: {0}")]
    WorkerStart(#[source] io::Error),
    #[error("Could not initialize the Windows OCR worker: {0}")]
    WorkerInitialization(String),
    #[error("The Windows OCR worker stopped unexpectedly")]
    WorkerUnavailable,
    #[error("The Windows OCR worker state is unavailable")]
    WorkerState,
    #[error("RapidOCR failed: {0}")]
    Rapid(#[from] rapidocr_core::OcrError),
    #[error("The PP-OCRv6 small model set is unavailable")]
    RapidModelUnavailable,
    #[error("RapidOCR detection configuration is unavailable")]
    RapidDetectorConfigUnavailable,
    #[error("Could not locate the app executable for ONNX Runtime: {0}")]
    RuntimePath(String),
    #[error("LOCALAPPDATA is unavailable for the RapidOCR model cache")]
    ModelCacheLocation,
    #[error("RapidOCR did not provide token alignment data")]
    MissingTokenAlignment,
    #[error("RapidOCR returned invalid token alignment data")]
    InvalidTokenAlignment,
}

struct WinRtGuard;

struct OcrRequest {
    region: CapturedRegion,
    source_language: String,
    retry_attempt: u8,
    engine: OcrEngineMode,
    reply: SyncSender<Result<OcrRegion, OcrError>>,
}

static OCR_WORKER: OnceLock<Mutex<Option<Sender<OcrRequest>>>> = OnceLock::new();
static SAVE_OCR_DEBUG: AtomicBool = AtomicBool::new(false);
const MAX_DEBUG_DUMPS: usize = 20;

pub fn set_debug_dump_enabled(enabled: bool) {
    SAVE_OCR_DEBUG.store(enabled, Ordering::Relaxed);
}

const PATCH_TRIGGER_DISTANCE: i64 = 110;

#[derive(Clone, Debug, PartialEq)]
pub struct OcrRegion {
    screen_left: i32,
    screen_top: i32,
    width: u32,
    height: u32,
    upscale: u32,
    cursor_origin: Point,
    unoccluded_patched: bool,
    lines: Vec<RecognizedLine>,
}

impl OcrRegion {
    pub fn upscale(&self) -> u32 {
        self.upscale
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|line| line.words.is_empty())
    }

    pub fn mark_patched(&mut self) {
        self.unoccluded_patched = true;
    }

    pub fn needs_unoccluded_patch(&self, cursor: Point) -> bool {
        if self.unoccluded_patched || self.is_empty() {
            return false;
        }
        let dx = i64::from(cursor.x) - i64::from(self.cursor_origin.x);
        let dy = i64::from(cursor.y) - i64::from(self.cursor_origin.y);
        dx * dx + dy * dy >= PATCH_TRIGGER_DISTANCE * PATCH_TRIGGER_DISTANCE
    }

    pub fn merge_unoccluded_from(&mut self, other: &OcrRegion) -> bool {
        self.unoccluded_patched = true;
        let self_box = cursor_occlusion_rect(self.cursor_origin);
        let other_box = cursor_occlusion_rect(other.cursor_origin);
        let self_scale = self.upscale as f32;
        let other_scale = other.upscale as f32;
        let mut changed = false;

        for self_line in &mut self.lines {
            let Some(self_mid_y) = line_center_y(self_line, self.screen_top, self_scale) else {
                continue;
            };
            let Some(other_line) = other.lines.iter().find(|candidate| {
                line_center_y(candidate, other.screen_top, other_scale)
                    .is_some_and(|other_mid_y| (other_mid_y - self_mid_y).abs() <= 14.0)
            }) else {
                continue;
            };

            let shared_outside = self_line
                .words
                .iter()
                .filter(|word| {
                    let sr = to_screen_rect(word.bounds, self.screen_left, self.screen_top, self_scale);
                    !rects_intersect(sr, self_box) && !rects_intersect(sr, other_box)
                })
                .filter(|self_word| {
                    other_line.words.iter().any(|other_word| {
                        let or = to_screen_rect(
                            other_word.bounds,
                            other.screen_left,
                            other.screen_top,
                            other_scale,
                        );
                        !rects_intersect(or, self_box)
                            && !rects_intersect(or, other_box)
                            && other_word.text.eq_ignore_ascii_case(&self_word.text)
                    })
                })
                .count();
            if shared_outside < 2 {
                continue;
            }

            let mut replacement_words = Vec::new();
            let mut replacement_screen_rects = Vec::new();
            for other_word in &other_line.words {
                let sr = to_screen_rect(
                    other_word.bounds,
                    other.screen_left,
                    other.screen_top,
                    other_scale,
                );
                if rects_intersect(sr, self_box) && !rects_intersect(sr, other_box) {
                    replacement_screen_rects.push(sr);
                    replacement_words.push(RecognizedWord {
                        text: other_word.text.clone(),
                        bounds: from_screen_rect(sr, self.screen_left, self.screen_top, self_scale),
                    });
                }
            }
            if replacement_words.is_empty() {
                continue;
            }

            let mut merged_words = self_line
                .words
                .iter()
                .filter(|word| {
                    let sr = to_screen_rect(word.bounds, self.screen_left, self.screen_top, self_scale);
                    !rects_intersect(sr, self_box)
                        && !replacement_screen_rects
                            .iter()
                            .any(|rep| rects_intersect(sr, *rep))
                })
                .cloned()
                .collect::<Vec<_>>();
            merged_words.extend(replacement_words);
            merged_words.sort_by(|left, right| left.bounds.left.total_cmp(&right.bounds.left));
            let merged_text = merged_words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if merged_text != self_line.text {
                self_line.words = merged_words;
                self_line.text = merged_text;
                changed = true;
            }
        }
        changed
    }

    pub fn contains(&self, cursor: Point) -> bool {
        let right = self.screen_left.saturating_add(self.width as i32);
        let bottom = self.screen_top.saturating_add(self.height as i32);
        cursor.x >= self.screen_left
            && cursor.x < right
            && cursor.y >= self.screen_top
            && cursor.y < bottom
    }

    pub fn select_at(&self, cursor: Point) -> Option<WordSelection> {
        self.select_at_with_radius(cursor, FALLBACK_RADIUS_SCREEN_PIXELS)
    }

    fn select_at_with_radius(
        &self,
        cursor: Point,
        fallback_radius_screen_pixels: f32,
    ) -> Option<WordSelection> {
        if !self.contains(cursor) {
            return None;
        }
        let scale = self.upscale as f32;
        let point = PointF {
            x: (cursor.x - self.screen_left) as f32 * scale,
            y: (cursor.y - self.screen_top) as f32 * scale,
        };
        select_word_scaled(
            &self.lines,
            point,
            fallback_radius_screen_pixels * scale,
            scale,
        )
    }
}

impl WinRtGuard {
    fn initialize() -> Result<Self, windows::core::Error> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for WinRtGuard {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub fn recognize_word(
    region: CapturedRegion,
    source_language: &str,
    engine: OcrEngineMode,
) -> Result<WordSelection, OcrError> {
    let cursor = Point {
        x: region.screen_left.saturating_add(region.cursor_x as i32),
        y: region.screen_top.saturating_add(region.cursor_y as i32),
    };
    recognize_region(region, source_language, 0, engine)?
        .select_at(cursor)
        .ok_or(OcrError::NoWordFound)
}

pub fn recognize_region(
    region: CapturedRegion,
    source_language: &str,
    retry_attempt: u8,
    engine: OcrEngineMode,
) -> Result<OcrRegion, OcrError> {
    let sender = worker_sender()?;
    let (reply, result) = mpsc::sync_channel(1);
    if sender
        .send(OcrRequest {
            region,
            source_language: source_language.to_owned(),
            retry_attempt,
            engine,
            reply,
        })
        .is_err()
    {
        reset_worker()?;
        return Err(OcrError::WorkerUnavailable);
    }
    match result.recv() {
        Ok(result) => result,
        Err(_) => {
            reset_worker()?;
            Err(OcrError::WorkerUnavailable)
        }
    }
}

fn worker_sender() -> Result<Sender<OcrRequest>, OcrError> {
    let worker = OCR_WORKER.get_or_init(|| Mutex::new(None));
    let mut worker = worker.lock().map_err(|_| OcrError::WorkerState)?;
    if let Some(sender) = worker.as_ref() {
        return Ok(sender.clone());
    }

    let (sender, receiver) = mpsc::channel::<OcrRequest>();
    let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("wordbubble-ocr-worker".to_owned())
        .spawn(move || {
            if ready_sender.send(()).is_err() {
                return;
            }

            let mut winrt_runtime = None;
            let mut cached_windows_engine: Option<(String, OcrEngine)> = None;
            let mut rapid_runtime: Option<OcrRuntime> = None;
            let mut rapid_engine = None;
            while let Ok(request) = receiver.recv() {
                let result = recognize_request(
                    &request.region,
                    &request.source_language,
                    request.retry_attempt,
                    request.engine,
                    &mut winrt_runtime,
                    &mut cached_windows_engine,
                    &mut rapid_runtime,
                    &mut rapid_engine,
                );
                let _ = request.reply.send(result);
            }
        })
        .map_err(OcrError::WorkerStart)?;

    if ready_receiver.recv().is_err() {
        return Err(OcrError::WorkerUnavailable);
    }

    *worker = Some(sender.clone());
    Ok(sender)
}

fn reset_worker() -> Result<(), OcrError> {
    let worker = OCR_WORKER.get_or_init(|| Mutex::new(None));
    *worker.lock().map_err(|_| OcrError::WorkerState)? = None;
    Ok(())
}

fn recognize_request(
    region: &CapturedRegion,
    source_language: &str,
    retry_attempt: u8,
    engine: OcrEngineMode,
    winrt_runtime: &mut Option<WinRtGuard>,
    cached_windows_engine: &mut Option<(String, OcrEngine)>,
    rapid_runtime: &mut Option<OcrRuntime>,
    rapid_engine: &mut Option<RapidOcr>,
) -> Result<OcrRegion, OcrError> {
    match engine {
        OcrEngineMode::Windows => {
            if winrt_runtime.is_none() {
                *winrt_runtime = Some(
                    WinRtGuard::initialize()
                        .map_err(|error| OcrError::WorkerInitialization(error.to_string()))?,
                );
            }
            recognize_word_with_engine(
                region,
                source_language,
                retry_attempt,
                cached_windows_engine,
            )
        }
        OcrEngineMode::RapidOcr => {
            if rapid_runtime.is_none() {
                *rapid_runtime = Some(load_rapid_runtime()?);
            }
            if rapid_engine.is_none() {
                let Some(runtime) = rapid_runtime.as_ref() else {
                    return Err(OcrError::WorkerUnavailable);
                };
                *rapid_engine = Some(create_rapid_engine(runtime)?);
            }
            let Some(rapid_engine) = rapid_engine.as_mut() else {
                return Err(OcrError::WorkerUnavailable);
            };
            recognize_rapid_pass(region, rapid_engine)
        }
    }
}

fn recognize_word_with_engine(
    region: &CapturedRegion,
    source_language: &str,
    retry_attempt: u8,
    cached_engine: &mut Option<(String, OcrEngine)>,
) -> Result<OcrRegion, OcrError> {
    if cached_engine
        .as_ref()
        .is_none_or(|(cached_language, _)| cached_language != source_language)
    {
        let language = Language::CreateLanguage(&HSTRING::from(source_language))?;
        if !OcrEngine::IsLanguageSupported(&language)? {
            return Err(OcrError::MissingLanguagePack);
        }
        let engine = OcrEngine::TryCreateFromLanguage(&language)?;
        *cached_engine = Some((source_language.to_owned(), engine));
    }
    let Some((_, engine)) = cached_engine.as_ref() else {
        return Err(OcrError::WorkerUnavailable);
    };

    let (upscale, contrast) = if retry_attempt > 0 {
        (RETRY_UPSCALE, RETRY_CONTRAST)
    } else {
        (DEFAULT_UPSCALE, DEFAULT_CONTRAST)
    };
    recognize_pass(region, engine, upscale, contrast)
}

fn load_rapid_runtime() -> Result<OcrRuntime, OcrError> {
    let runtime_path = match env::var_os("ORT_DYLIB_PATH") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => env::current_exe()
            .map_err(|error| OcrError::RuntimePath(error.to_string()))?
            .parent()
            .ok_or_else(|| {
                OcrError::RuntimePath("The app folder could not be located.".to_owned())
            })?
            .join("onnxruntime.dll"),
    };
    Ok(OcrRuntime::load_from(runtime_path)?)
}

fn create_rapid_engine(runtime: &OcrRuntime) -> Result<RapidOcr, OcrError> {
    let model_set = model_set_by_name("ppocrv6-small").ok_or(OcrError::RapidModelUnavailable)?;
    let local_data = env::var_os("LOCALAPPDATA").ok_or(OcrError::ModelCacheLocation)?;
    let model_dir = PathBuf::from(local_data)
        .join("WordBubbleAI")
        .join("models")
        .join("rapidocr");
    let cache = ModelCache::new(model_dir);
    cache.ensure_model_set_for_pipeline(
        model_set,
        PipelineConfig::without_cls(),
        ModelDownloadMode::Missing,
    )?;

    let mut config = cache
        .config_for(model_set)
        .with_pipeline(PipelineConfig::without_cls())
        .with_inference_options(
            InferenceOptions::new()
                .with_intra_threads(rapid_intra_threads())
                .with_inter_threads(1)
                .with_parallel_execution(false),
        );
    let Some(detector) = config.det.as_mut() else {
        return Err(OcrError::RapidDetectorConfigUnavailable);
    };
    detector.limit_side_len = RAPID_DET_MIN_SIDE_FOR_STRIP;
    detector.limit_type = LimitType::Min;
    config.rec = config
        .rec
        .map(|recognizer| recognizer.with_return_tokens(true));
    Ok(RapidOcr::new_with_runtime(config, runtime)?)
}

fn recognize_rapid_pass(
    region: &CapturedRegion,
    engine: &mut RapidOcr,
) -> Result<OcrRegion, OcrError> {
    let image = rgba_to_rgb(region)?;
    let lines = rapid_output_to_lines(engine.run_image(&image)?)?;
    if SAVE_OCR_DEBUG.load(Ordering::Relaxed) {
        let debug_image = preprocess(region, 1, 1.0)?;
        if let Err(error) = write_debug_dump(region, &debug_image, 1, 1.0, &lines) {
            eprintln!("Could not write OCR debug dump: {error}");
        }
    }

    Ok(OcrRegion {
        screen_left: region.screen_left,
        screen_top: region.screen_top,
        width: region.width,
        height: region.height,
        upscale: 1,
        cursor_origin: Point {
            x: region.screen_left.saturating_add(region.cursor_x as i32),
            y: region.screen_top.saturating_add(region.cursor_y as i32),
        },
        unoccluded_patched: false,
        lines,
    })
}

fn rgba_to_rgb(region: &CapturedRegion) -> Result<RgbImage, OcrError> {
    let expected_len = (region.width as usize)
        .checked_mul(region.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(OcrError::InvalidImage)?;
    if region.width == 0 || region.height == 0 || region.rgba.len() != expected_len {
        return Err(OcrError::InvalidImage);
    }

    let mut rgb = Vec::with_capacity(region.rgba.len() / 4 * 3);
    for pixel in region.rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&pixel[..3]);
    }
    RgbImage::from_raw(region.width, region.height, rgb).ok_or(OcrError::InvalidImage)
}

fn rapid_output_to_lines(output: OcrOutput) -> Result<Vec<RecognizedLine>, OcrError> {
    output
        .lines
        .into_iter()
        .map(|line| {
            let alignment = line.text_alignment.ok_or(OcrError::MissingTokenAlignment)?;
            let mut words = Vec::new();
            let mut word_text = String::new();
            let mut word_bounds: Option<RectF> = None;

            for token in alignment.tokens {
                let token_text = line
                    .text
                    .get(token.text_range)
                    .ok_or(OcrError::InvalidTokenAlignment)?;
                if token_text.chars().all(char::is_whitespace) {
                    push_aligned_word(&mut words, &mut word_text, &mut word_bounds);
                    continue;
                }

                word_text.push_str(token_text);
                if let Some(bounds) = quad_bounds(&token.bbox)? {
                    word_bounds = Some(match word_bounds {
                        Some(current) => union_rect(current, bounds),
                        None => bounds,
                    });
                }
            }
            push_aligned_word(&mut words, &mut word_text, &mut word_bounds);
            Ok(RecognizedLine {
                text: line.text,
                words,
            })
        })
        .collect()
}

fn push_aligned_word(
    words: &mut Vec<RecognizedWord>,
    text: &mut String,
    bounds: &mut Option<RectF>,
) {
    if let Some(bounds) = bounds.take()
        && !text.is_empty()
    {
        words.push(RecognizedWord {
            text: std::mem::take(text),
            bounds,
        });
    } else {
        text.clear();
    }
}

fn quad_bounds(quad: &rapidocr_core::types::Quad) -> Result<Option<RectF>, OcrError> {
    let mut bounds = RectF {
        left: f32::INFINITY,
        top: f32::INFINITY,
        right: f32::NEG_INFINITY,
        bottom: f32::NEG_INFINITY,
    };
    for point in &quad.points {
        if !point[0].is_finite() || !point[1].is_finite() {
            return Err(OcrError::InvalidTokenAlignment);
        }
        bounds.left = bounds.left.min(point[0]);
        bounds.top = bounds.top.min(point[1]);
        bounds.right = bounds.right.max(point[0]);
        bounds.bottom = bounds.bottom.max(point[1]);
    }
    if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        return Ok(None);
    }
    Ok(Some(bounds))
}

fn union_rect(a: RectF, b: RectF) -> RectF {
    RectF {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn recognize_pass(
    region: &CapturedRegion,
    engine: &OcrEngine,
    upscale: u32,
    contrast: f32,
) -> Result<OcrRegion, OcrError> {
    let image = preprocess(region, upscale, contrast)?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(&image.pixels)?;
    let buffer = writer.DetachBuffer()?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Gray8,
        image.width as i32,
        image.height as i32,
    )?;

    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    let recognized_lines = result.Lines()?;

    for index in 0..recognized_lines.Size()? {
        let line = recognized_lines.GetAt(index)?;
        let words = line.Words()?;
        let mut recognized_words = Vec::new();
        for word_index in 0..words.Size()? {
            let word = words.GetAt(word_index)?;
            let bounds = word.BoundingRect()?;
            recognized_words.push(RecognizedWord {
                text: word.Text()?.to_string_lossy(),
                bounds: RectF {
                    left: bounds.X,
                    top: bounds.Y,
                    right: bounds.X + bounds.Width,
                    bottom: bounds.Y + bounds.Height,
                },
            });
        }
        lines.push(RecognizedLine {
            text: line.Text()?.to_string_lossy(),
            words: recognized_words,
        });
    }

    if SAVE_OCR_DEBUG.load(Ordering::Relaxed)
        && let Err(error) = write_debug_dump(region, &image, upscale, contrast, &lines)
    {
        eprintln!("Could not write OCR debug dump: {error}");
    }

    Ok(OcrRegion {
        screen_left: region.screen_left,
        screen_top: region.screen_top,
        width: region.width,
        height: region.height,
        upscale,
        cursor_origin: Point {
            x: region.screen_left.saturating_add(region.cursor_x as i32),
            y: region.screen_top.saturating_add(region.cursor_y as i32),
        },
        unoccluded_patched: false,
        lines,
    })
}

fn cursor_occlusion_rect(cursor: Point) -> RectF {
    // Sized to cover typical custom in-game pointers extending down-right from the hotspot.
    RectF {
        left: (cursor.x - 24) as f32,
        top: (cursor.y - 24) as f32,
        right: (cursor.x + 56) as f32,
        bottom: (cursor.y + 64) as f32,
    }
}

fn to_screen_rect(bounds: RectF, screen_left: i32, screen_top: i32, scale: f32) -> RectF {
    RectF {
        left: bounds.left / scale + screen_left as f32,
        top: bounds.top / scale + screen_top as f32,
        right: bounds.right / scale + screen_left as f32,
        bottom: bounds.bottom / scale + screen_top as f32,
    }
}

fn from_screen_rect(rect: RectF, screen_left: i32, screen_top: i32, scale: f32) -> RectF {
    RectF {
        left: (rect.left - screen_left as f32) * scale,
        top: (rect.top - screen_top as f32) * scale,
        right: (rect.right - screen_left as f32) * scale,
        bottom: (rect.bottom - screen_top as f32) * scale,
    }
}

fn rects_intersect(a: RectF, b: RectF) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn line_center_y(line: &RecognizedLine, screen_top: i32, scale: f32) -> Option<f32> {
    if line.words.is_empty() {
        return None;
    }
    let sum: f32 = line
        .words
        .iter()
        .map(|w| (w.bounds.top + w.bounds.bottom) * 0.5 / scale + screen_top as f32)
        .sum();
    Some(sum / line.words.len() as f32)
}

fn write_debug_dump(
    region: &CapturedRegion,
    image: &GrayImage,
    upscale: u32,
    contrast: f32,
    lines: &[RecognizedLine],
) -> io::Result<()> {
    let local_data = env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is unavailable"))?;
    let dir = PathBuf::from(local_data).join("WordBubbleAI").join("debug");
    fs::create_dir_all(&dir)?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    let stem = format!("{timestamp}_{}x{}_{upscale}x", region.width, region.height);

    write_bmp_from_rgba(
        &dir.join(format!("{stem}_raw.bmp")),
        region.width,
        region.height,
        &region.rgba,
        Some((region.cursor_x, region.cursor_y)),
    )?;
    write_bmp_from_gray(
        &dir.join(format!("{stem}_gray.bmp")),
        image.width,
        image.height,
        &image.pixels,
    )?;

    let mut report = String::new();
    report.push_str(&format!(
        "screen_left={} screen_top={} width={} height={} cursor_x={} cursor_y={} upscale={} contrast={contrast}\n",
        region.screen_left,
        region.screen_top,
        region.width,
        region.height,
        region.cursor_x,
        region.cursor_y,
        upscale
    ));
    for (line_idx, line) in lines.iter().enumerate() {
        report.push_str(&format!("line[{line_idx}]: {:?}\n", line.text));
        for word in &line.words {
            report.push_str(&format!(
                "  word={:?} ocr=({:.1},{:.1},{:.1},{:.1}) crop=({:.1},{:.1},{:.1},{:.1})\n",
                word.text,
                word.bounds.left,
                word.bounds.top,
                word.bounds.right,
                word.bounds.bottom,
                word.bounds.left / upscale as f32,
                word.bounds.top / upscale as f32,
                word.bounds.right / upscale as f32,
                word.bounds.bottom / upscale as f32,
            ));
        }
    }
    fs::write(dir.join(format!("{stem}.txt")), report)?;
    prune_old_debug_dumps(&dir)?;
    Ok(())
}

fn prune_old_debug_dumps(dir: &PathBuf) -> io::Result<()> {
    let mut txt_stems = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stem) = name.strip_suffix(".txt") {
            txt_stems.push(stem.to_owned());
        }
    }
    if txt_stems.len() <= MAX_DEBUG_DUMPS {
        return Ok(());
    }
    txt_stems.sort();
    let remove_count = txt_stems.len() - MAX_DEBUG_DUMPS;
    for stem in txt_stems.into_iter().take(remove_count) {
        let _ = fs::remove_file(dir.join(format!("{stem}_raw.bmp")));
        let _ = fs::remove_file(dir.join(format!("{stem}_gray.bmp")));
        let _ = fs::remove_file(dir.join(format!("{stem}.txt")));
    }
    Ok(())
}

fn write_bmp_header(file: &mut fs::File, width: u32, height: u32, row_bytes: usize) -> io::Result<()> {
    let pixel_bytes = row_bytes * height as usize;
    let file_size = (54 + pixel_bytes) as u32;
    let mut header = [0_u8; 54];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&file_size.to_le_bytes());
    header[10..14].copy_from_slice(&54_u32.to_le_bytes());
    header[14..18].copy_from_slice(&40_u32.to_le_bytes());
    header[18..22].copy_from_slice(&(width as i32).to_le_bytes());
    // Negative height stores rows top-down to match captured RGBA memory layout.
    header[22..26].copy_from_slice(&(-(height as i32)).to_le_bytes());
    header[26..28].copy_from_slice(&1_u16.to_le_bytes());
    header[28..30].copy_from_slice(&24_u16.to_le_bytes());
    header[34..38].copy_from_slice(&(pixel_bytes as u32).to_le_bytes());
    file.write_all(&header)
}

fn write_bmp_from_rgba(
    path: &PathBuf,
    width: u32,
    height: u32,
    rgba: &[u8],
    crosshair: Option<(u32, u32)>,
) -> io::Result<()> {
    let stride = (width as usize * 3).div_ceil(4) * 4;
    let mut file = fs::File::create(path)?;
    write_bmp_header(&mut file, width, height, stride)?;
    let mut row = vec![0_u8; stride];
    for y in 0..height {
        row.fill(0);
        let src_row = (y * width * 4) as usize;
        for x in 0..width {
            let src = src_row + x as usize * 4;
            let dst = x as usize * 3;
            let is_marker = crosshair.is_some_and(|(cx, cy)| {
                let dx = x.abs_diff(cx);
                let dy = y.abs_diff(cy);
                (dx == 0 && (1..=4).contains(&dy)) || (dy == 0 && (1..=4).contains(&dx))
            });
            if is_marker {
                row[dst] = 0;
                row[dst + 1] = 255;
                row[dst + 2] = 255;
            } else {
                row[dst] = rgba[src + 2];
                row[dst + 1] = rgba[src + 1];
                row[dst + 2] = rgba[src];
            }
        }
        file.write_all(&row)?;
    }
    Ok(())
}

fn write_bmp_from_gray(path: &PathBuf, width: u32, height: u32, gray: &[u8]) -> io::Result<()> {
    let stride = (width as usize * 3).div_ceil(4) * 4;
    let mut file = fs::File::create(path)?;
    write_bmp_header(&mut file, width, height, stride)?;
    let mut row = vec![0_u8; stride];
    for y in 0..height {
        row.fill(0);
        let src_row = (y * width) as usize;
        for x in 0..width {
            let v = gray[src_row + x as usize];
            let dst = x as usize * 3;
            row[dst] = v;
            row[dst + 1] = v;
            row[dst + 2] = v;
        }
        file.write_all(&row)?;
    }
    Ok(())
}

#[derive(Debug)]
struct GrayImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

fn preprocess(region: &CapturedRegion, upscale: u32, contrast: f32) -> Result<GrayImage, OcrError> {
    let expected_len = (region.width as usize)
        .checked_mul(region.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(OcrError::InvalidImage)?;
    if region.width == 0 || region.height == 0 || upscale == 0 || region.rgba.len() != expected_len
    {
        return Err(OcrError::InvalidImage);
    }

    let src_width = region.width as usize;
    let width = region
        .width
        .checked_mul(upscale)
        .ok_or(OcrError::InvalidImage)?;
    let height = region
        .height
        .checked_mul(upscale)
        .ok_or(OcrError::InvalidImage)?;
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(OcrError::InvalidImage)?;
    let apply_contrast = (contrast - 1.0).abs() > f32::EPSILON;
    let mut pixels = vec![0; pixel_count];
    let scale = upscale as usize;

    for y in 0..height as usize {
        let source_y = y / scale;
        for x in 0..width as usize {
            let source_x = x / scale;
            let source_index = (source_y * src_width + source_x) * 4;
            let red = region.rgba[source_index] as f32;
            let green = region.rgba[source_index + 1] as f32;
            let blue = region.rgba[source_index + 2] as f32;
            let luminance = red.mul_add(0.299, green.mul_add(0.587, blue * 0.114));
            let value = if apply_contrast {
                (luminance - 128.0) * contrast + 128.0
            } else {
                luminance
            };
            pixels[y * width as usize + x] = value.clamp(0.0, 255.0).round() as u8;
        }
    }

    Ok(GrayImage {
        width,
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocess_upscales_nearest_neighbor_to_grayscale_with_contrast() {
        let region = CapturedRegion {
            width: 2,
            height: 1,
            screen_left: 0,
            screen_top: 0,
            cursor_x: 0,
            cursor_y: 0,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
        };
        let image = preprocess(&region, DEFAULT_UPSCALE, DEFAULT_CONTRAST).unwrap();

        assert_eq!((image.width, image.height), (4, 2));
        assert_eq!(image.pixels, vec![0, 0, 255, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn preprocessing_accepts_a_dynamic_upscale() {
        let region = CapturedRegion {
            width: 2,
            height: 1,
            screen_left: 0,
            screen_top: 0,
            cursor_x: 0,
            cursor_y: 0,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
        };

        let image = preprocess(&region, 3, DEFAULT_CONTRAST).unwrap();
        assert_eq!((image.width, image.height), (6, 3));
        assert_eq!(
            image.pixels,
            vec![
                0, 0, 0, 255, 255, 255, 0, 0, 0, 255, 255, 255, 0, 0, 0, 255, 255, 255,
            ]
        );

        let unscaled = preprocess(&region, RETRY_UPSCALE, RETRY_CONTRAST).unwrap();
        assert_eq!((unscaled.width, unscaled.height), (2, 1));
        assert_eq!(unscaled.pixels, vec![0, 255]);
    }

    #[test]
    fn rejects_pixel_buffers_with_inconsistent_dimensions() {
        let error = preprocess(
            &CapturedRegion {
                width: 2,
                height: 1,
                screen_left: 0,
                screen_top: 0,
                cursor_x: 0,
                cursor_y: 0,
                rgba: vec![0; 7],
            },
            DEFAULT_UPSCALE,
            DEFAULT_CONTRAST,
        )
        .unwrap_err();
        assert!(matches!(error, OcrError::InvalidImage));
    }

    #[test]
    fn cached_ocr_region_selects_words_at_new_screen_positions() {
        let region = OcrRegion {
            screen_left: 1000,
            screen_top: 200,
            width: 640,
            height: 192,
            upscale: DEFAULT_UPSCALE,
            cursor_origin: Point { x: 1000, y: 200 },
            unoccluded_patched: false,
            lines: vec![RecognizedLine {
                text: "Open the rusty gate".to_owned(),
                words: vec![
                    RecognizedWord {
                        text: "Open".to_owned(),
                        bounds: RectF {
                            left: 0.0,
                            top: 0.0,
                            right: 40.0,
                            bottom: 20.0,
                        },
                    },
                    RecognizedWord {
                        text: "rusty".to_owned(),
                        bounds: RectF {
                            left: 50.0,
                            top: 0.0,
                            right: 95.0,
                            bottom: 20.0,
                        },
                    },
                ],
            }],
        };

        assert_eq!(
            region.select_at(Point { x: 1035, y: 205 }).unwrap().word,
            "rusty"
        );
        assert_eq!(
            region.select_at(Point { x: 1010, y: 205 }).unwrap().word,
            "Open"
        );
        assert!(!region.contains(Point { x: 1640, y: 205 }));
    }

    #[test]
    fn cached_ocr_region_maps_cursor_coordinates_for_dynamic_scales() {
        let region = OcrRegion {
            screen_left: 100,
            screen_top: 100,
            width: 100,
            height: 40,
            upscale: 3,
            cursor_origin: Point { x: 100, y: 100 },
            unoccluded_patched: false,
            lines: vec![RecognizedLine {
                text: "Small text".to_owned(),
                words: vec![RecognizedWord {
                    text: "text".to_owned(),
                    bounds: RectF {
                        left: 60.0,
                        top: 24.0,
                        right: 90.0,
                        bottom: 42.0,
                    },
                }],
            }],
        };

        assert_eq!(
            region.select_at(Point { x: 125, y: 111 }).unwrap().word,
            "text"
        );
    }

    #[test]
    fn merges_unoccluded_word_from_second_scan_over_first_cursor_spot() {
        let word = |text: &str, left: f32, right: f32| RecognizedWord {
            text: text.to_owned(),
            bounds: RectF {
                left,
                top: 90.0,
                right,
                bottom: 112.0,
            },
        };
        let mut first = OcrRegion {
            screen_left: 0,
            screen_top: 0,
            width: 1280,
            height: 192,
            upscale: 1,
            cursor_origin: Point { x: 250, y: 100 },
            unoccluded_patched: false,
            lines: vec![RecognizedLine {
                text: "recon s uad that we were".to_owned(),
                words: vec![
                    word("recon", 120.0, 190.0),
                    word("s", 210.0, 226.0),
                    word("uad", 242.0, 290.0),
                    word("that", 320.0, 380.0),
                    word("we", 420.0, 460.0),
                    word("were", 500.0, 560.0),
                ],
            }],
        };
        let second = OcrRegion {
            screen_left: 0,
            screen_top: 0,
            width: 1280,
            height: 192,
            upscale: 1,
            cursor_origin: Point { x: 520, y: 100 },
            unoccluded_patched: false,
            lines: vec![RecognizedLine {
                text: "recon squad that we w re".to_owned(),
                words: vec![
                    word("recon", 120.0, 190.0),
                    word("squad", 210.0, 290.0),
                    word("that", 320.0, 380.0),
                    word("we", 420.0, 460.0),
                    word("w", 500.0, 520.0),
                    word("re", 532.0, 560.0),
                ],
            }],
        };

        assert!(first.needs_unoccluded_patch(Point { x: 520, y: 100 }));
        assert!(first.merge_unoccluded_from(&second));
        assert_eq!(first.lines[0].text, "recon squad that we were");
        assert_eq!(
            first.select_at(Point { x: 250, y: 100 }).unwrap().word,
            "squad"
        );
        assert_eq!(
            first.select_at(Point { x: 520, y: 100 }).unwrap().word,
            "were"
        );
        assert!(!first.needs_unoccluded_patch(Point { x: 700, y: 100 }));
    }

    #[test]
    fn does_not_merge_different_dialogue_lines() {
        let word = |text: &str, left: f32, right: f32| RecognizedWord {
            text: text.to_owned(),
            bounds: RectF {
                left,
                top: 90.0,
                right,
                bottom: 112.0,
            },
        };
        let mut first = OcrRegion {
            screen_left: 0,
            screen_top: 0,
            width: 1280,
            height: 192,
            upscale: 1,
            cursor_origin: Point { x: 250, y: 100 },
            unoccluded_patched: false,
            lines: vec![RecognizedLine {
                text: "recon s uad that".to_owned(),
                words: vec![
                    word("recon", 120.0, 190.0),
                    word("s", 210.0, 226.0),
                    word("uad", 242.0, 290.0),
                    word("that", 320.0, 380.0),
                ],
            }],
        };
        let other_line = OcrRegion {
            screen_left: 0,
            screen_top: 0,
            width: 1280,
            height: 192,
            upscale: 1,
            cursor_origin: Point { x: 520, y: 100 },
            unoccluded_patched: false,
            lines: vec![RecognizedLine {
                text: "Completely different subtitle line".to_owned(),
                words: vec![
                    word("Completely", 120.0, 250.0),
                    word("different", 260.0, 360.0),
                    word("subtitle", 370.0, 460.0),
                    word("line", 470.0, 540.0),
                ],
            }],
        };

        assert!(!first.merge_unoccluded_from(&other_line));
        assert_eq!(first.lines[0].text, "recon s uad that");
    }

    #[test]
    fn rapidocr_alignment_builds_selectable_word_boxes() {
        use rapidocr_core::types::{OcrLine, OcrTextAlignment, OcrToken, Quad};

        let token = |start, end, left, right| {
            OcrToken::new(
                start..end,
                1.0,
                0..1,
                0.5,
                [0.0, 1.0],
                Quad::from_xyxy(left, 10.0, right, 30.0),
            )
        };
        let output = OcrOutput::new(vec![
            OcrLine::new(
                Quad::from_xyxy(0.0, 0.0, 160.0, 40.0),
                "Open rusty gate",
                1.0,
            )
            .with_text_alignment(OcrTextAlignment::new(
                16,
                16,
                5,
                vec![
                    token(0, 4, 10.0, 50.0),
                    token(4, 5, 50.0, 55.0),
                    token(5, 10, 60.0, 100.0),
                    token(10, 11, 100.0, 105.0),
                    token(11, 15, 110.0, 150.0),
                ],
            )),
        ]);

        let region = OcrRegion {
            screen_left: 1000,
            screen_top: 200,
            width: 160,
            height: 40,
            upscale: 1,
            cursor_origin: Point { x: 1000, y: 200 },
            unoccluded_patched: false,
            lines: rapid_output_to_lines(output).unwrap(),
        };

        assert_eq!(
            region.select_at(Point { x: 1080, y: 220 }).unwrap().word,
            "rusty"
        );
        assert_eq!(
            region.select_at(Point { x: 1125, y: 220 }).unwrap().word,
            "gate"
        );
    }

    #[test]
    fn rapidocr_rejects_missing_or_invalid_token_alignment() {
        use rapidocr_core::types::{OcrLine, OcrTextAlignment, OcrToken, Quad};

        let without_alignment = OcrOutput::new(vec![OcrLine::new(
            Quad::from_xyxy(0.0, 0.0, 20.0, 10.0),
            "word",
            1.0,
        )]);
        assert!(matches!(
            rapid_output_to_lines(without_alignment),
            Err(OcrError::MissingTokenAlignment)
        ));

        let invalid_range = OcrOutput::new(vec![
            OcrLine::new(Quad::from_xyxy(0.0, 0.0, 20.0, 10.0), "word", 1.0).with_text_alignment(
                OcrTextAlignment::new(
                    8,
                    8,
                    1,
                    vec![OcrToken::new(
                        0..5,
                        1.0,
                        0..1,
                        0.5,
                        [0.0, 1.0],
                        Quad::from_xyxy(0.0, 0.0, 20.0, 10.0),
                    )],
                ),
            ),
        ]);
        assert!(matches!(
            rapid_output_to_lines(invalid_range),
            Err(OcrError::InvalidTokenAlignment)
        ));
    }

}
