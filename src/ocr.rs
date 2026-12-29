use std::{
    io,
    sync::{
        Mutex, OnceLock,
        mpsc::{self, Sender, SyncSender},
    },
    thread,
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
    word_detection::{PointF, RecognizedLine, RecognizedWord, RectF, WordSelection, select_word},
};

const UPSCALE: u32 = 2;
const FALLBACK_RADIUS: f32 = 8.0;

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
}

struct WinRtGuard;

struct OcrRequest {
    region: CapturedRegion,
    source_language: String,
    reply: SyncSender<Result<OcrRegion, OcrError>>,
}

static OCR_WORKER: OnceLock<Mutex<Option<Sender<OcrRequest>>>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq)]
pub struct OcrRegion {
    screen_left: i32,
    screen_top: i32,
    width: u32,
    height: u32,
    lines: Vec<RecognizedLine>,
}

impl OcrRegion {
    pub fn contains(&self, cursor: Point) -> bool {
        let right = self.screen_left.saturating_add(self.width as i32);
        let bottom = self.screen_top.saturating_add(self.height as i32);
        cursor.x >= self.screen_left
            && cursor.x < right
            && cursor.y >= self.screen_top
            && cursor.y < bottom
    }

    pub fn select_at(&self, cursor: Point) -> Option<WordSelection> {
        if !self.contains(cursor) {
            return None;
        }
        let point = PointF {
            x: (cursor.x - self.screen_left) as f32 * UPSCALE as f32,
            y: (cursor.y - self.screen_top) as f32 * UPSCALE as f32,
        };
        select_word(&self.lines, point, FALLBACK_RADIUS)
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
) -> Result<WordSelection, OcrError> {
    let cursor = Point {
        x: region.screen_left.saturating_add(region.cursor_x as i32),
        y: region.screen_top.saturating_add(region.cursor_y as i32),
    };
    recognize_region(region, source_language)?
        .select_at(cursor)
        .ok_or(OcrError::NoWordFound)
}

pub fn recognize_region(
    region: CapturedRegion,
    source_language: &str,
) -> Result<OcrRegion, OcrError> {
    let sender = worker_sender()?;
    let (reply, result) = mpsc::sync_channel(1);
    if sender
        .send(OcrRequest {
            region,
            source_language: source_language.to_owned(),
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
            let runtime = match WinRtGuard::initialize() {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready_sender.send(Err(error.to_string()));
                    return;
                }
            };
            if ready_sender.send(Ok(())).is_err() {
                return;
            }

            let mut cached_engine: Option<(String, OcrEngine)> = None;
            while let Ok(request) = receiver.recv() {
                let result = recognize_word_with_engine(
                    &request.region,
                    &request.source_language,
                    &mut cached_engine,
                );
                let _ = request.reply.send(result);
            }
            drop(runtime);
        })
        .map_err(OcrError::WorkerStart)?;

    match ready_receiver.recv() {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(OcrError::WorkerInitialization(error)),
        Err(_) => return Err(OcrError::WorkerUnavailable),
    }

    *worker = Some(sender.clone());
    Ok(sender)
}

fn reset_worker() -> Result<(), OcrError> {
    let worker = OCR_WORKER.get_or_init(|| Mutex::new(None));
    *worker.lock().map_err(|_| OcrError::WorkerState)? = None;
    Ok(())
}

fn recognize_word_with_engine(
    region: &CapturedRegion,
    source_language: &str,
    cached_engine: &mut Option<(String, OcrEngine)>,
) -> Result<OcrRegion, OcrError> {
    let image = preprocess(region)?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(&image.pixels)?;
    let buffer = writer.DetachBuffer()?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Gray8,
        image.width as i32,
        image.height as i32,
    )?;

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

    Ok(OcrRegion {
        screen_left: region.screen_left,
        screen_top: region.screen_top,
        width: region.width,
        height: region.height,
        lines,
    })
}

#[derive(Debug)]
struct GrayImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

fn preprocess(region: &CapturedRegion) -> Result<GrayImage, OcrError> {
    let expected_len = (region.width as usize)
        .checked_mul(region.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(OcrError::InvalidImage)?;
    if region.width == 0 || region.height == 0 || region.rgba.len() != expected_len {
        return Err(OcrError::InvalidImage);
    }

    let width = region
        .width
        .checked_mul(UPSCALE)
        .ok_or(OcrError::InvalidImage)?;
    let height = region
        .height
        .checked_mul(UPSCALE)
        .ok_or(OcrError::InvalidImage)?;
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(OcrError::InvalidImage)?;
    let mut pixels = vec![0; pixel_count];

    for y in 0..height {
        let source_y = y / UPSCALE;
        for x in 0..width {
            let source_x = x / UPSCALE;
            let source_index = ((source_y * region.width + source_x) * 4) as usize;
            let red = region.rgba[source_index] as f32;
            let green = region.rgba[source_index + 1] as f32;
            let blue = region.rgba[source_index + 2] as f32;
            let luminance = red.mul_add(0.299, green.mul_add(0.587, blue * 0.114));
            let contrast = ((luminance - 128.0) * 1.5 + 128.0).clamp(0.0, 255.0);
            pixels[(y * width + x) as usize] = contrast.round() as u8;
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
    fn preprocess_upscales_to_grayscale_with_contrast() {
        let image = preprocess(&CapturedRegion {
            width: 2,
            height: 1,
            screen_left: 0,
            screen_top: 0,
            cursor_x: 0,
            cursor_y: 0,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
        })
        .unwrap();

        assert_eq!((image.width, image.height), (4, 2));
        assert_eq!(image.pixels, vec![0, 0, 255, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn rejects_pixel_buffers_with_inconsistent_dimensions() {
        let error = preprocess(&CapturedRegion {
            width: 2,
            height: 1,
            screen_left: 0,
            screen_top: 0,
            cursor_x: 0,
            cursor_y: 0,
            rgba: vec![0; 7],
        })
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
}
