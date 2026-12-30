use std::{
    mem::size_of,
    process::{Child, Command},
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use windows::Foundation::Numerics::Vector2;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
                },
                D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
                D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
                D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWriteCreateFactory,
                IDWriteFactory, IDWriteTextFormat,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                HBITMAP, HDC, HGDIOBJ, SelectObject,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            AppendMenuW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreatePopupMenu, CreateWindowExW,
            DefWindowProcW, DestroyMenu, DispatchMessageW, GWLP_USERDATA, GetMessageW,
            GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MF_GRAYED,
            MF_SEPARATOR, MF_STRING, MSG,
            PostMessageW, PostQuitMessage, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE,
            SWP_NOACTIVATE, SetForegroundWindow, SetTimer, SetWindowDisplayAffinity,
            SetWindowLongPtrW, SetWindowPos, ShowWindow, TPM_RETURNCMD, TrackPopupMenu,
            TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_APP,
            WM_CLOSE, WM_DESTROY, WM_HOTKEY, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
    core::{Interface, w},
};

use crate::{
    cache, capture, database,
    error::AppError,
    gemini::{GeminiClient, GeminiError},
    google_offline, hotkey, hover, mouse, ocr, offline,
    performance::{self, LookupTimings},
    settings,
    settings::{AppSettings, OcrEngineMode, SettingsError, TranslationMode},
    translation::{self, TranslationError},
    tray::Tray,
    vocabulary::{self, SaveOutcome, VocabularyError},
};

const WIDTH: i32 = 320;
const HEIGHT: i32 = 112;
const HIDE_TIMER: usize = 2;
const HOVER_TIMER: usize = 4;
const HOVER_POLL_INTERVAL_MS: u32 = 80;
const MAX_HOVER_RETRY_ATTEMPTS: u8 = 1;
const BUBBLE_EDGE_GAP: i32 = 24;
const BUBBLE_CURSOR_GAP: i32 = 32;
const MENU_SETTINGS: usize = 10;
const LOOKUP_RESULT_MESSAGE: u32 = WM_APP + 2;
pub const SETTINGS_DIALOG_CLOSED_MESSAGE: u32 = WM_APP + 3;
pub const SETTINGS_UPDATED_MESSAGE: u32 = WM_APP + 4;

pub struct Overlay {
    hwnd: HWND,
    _tray: Tray,
    renderer: D2dRenderer,
    gemini: GeminiClient,
    lookup_sender: Sender<WorkerEvent>,
    lookup_receiver: Receiver<WorkerEvent>,
    lookup_id: u64,
    settings: AppSettings,
    settings_load_pending: bool,
    settings_dialog_process: Option<Child>,
    hotkey_registered: [bool; 3],
    startup_hotkey_conflict: bool,
    hover_enabled: bool,
    hover_epoch: Arc<AtomicU64>,
    hover_lookup_in_flight: bool,
    hover_capture_in_flight: bool,
    hover_region: Option<ocr::OcrRegion>,
    hover_scan_cursor: Option<mouse::Point>,
    hover_scan_had_match: bool,
    hover_retry_attempts: u8,
    hover_refresh_after: Option<Instant>,
    hover_scan_pending: bool,
    hover_refresh_attempts: u8,
    hover_refresh_stable_scans: u8,
    hover_candidate_selection: Option<crate::word_detection::WordSelection>,
    hover_active_selection: Option<crate::word_detection::WordSelection>,
    hover_retry_after: Option<Instant>,
    hover_miss_since: Option<Instant>,
    last_hover_selection: Option<crate::word_detection::WordSelection>,
    last_hover_translation: Option<String>,
    current_selection: Option<crate::word_detection::WordSelection>,
    current_translation: Option<String>,
    save_status: SaveStatus,
    save_worker_pending: bool,
    cursor: mouse::Point,
    tail_on_top: bool,
}

enum WorkerEvent {
    WordRecognized(u64, String),
    Lookup(u64, bool, Result<LookupResult, LookupError>),
    HoverRegionReady(u64, bool, Result<ocr::OcrRegion, LookupError>),
    SettingsLoaded(Result<AppSettings, SettingsError>),
    SettingsReloaded(Result<AppSettings, SettingsError>),
    VocabularySaveFinished {
        lookup_id: u64,
        selection: crate::word_detection::WordSelection,
        translation: String,
        result: Result<SaveOutcome, VocabularyError>,
    },
}

struct LookupResult {
    selection: crate::word_detection::WordSelection,
    translation: String,
}

fn record_lookup_timing(mode: TranslationMode, outcome: &str, timings: &LookupTimings) {
    let mode = match mode {
        TranslationMode::Gemini => "gemini",
        TranslationMode::Argos => "argos",
        TranslationMode::GoogleOffline => "google_offline",
    };
    if let Err(error) = performance::record_lookup(mode, outcome, timings) {
        eprintln!("Could not write lookup performance log: {error}");
    }
}

fn record_hotkey_diagnostic(event: &'static str) {
    if let Err(error) = performance::record_hotkey_event(event) {
        eprintln!("Could not write hotkey diagnostic: {error}");
    }
}

#[derive(Clone, Copy)]
enum SaveStatus {
    NotAvailable,
    NotSaved,
    Saving,
    Saved,
    AlreadySaved,
    Failed,
}

fn clamp_bubble_position(x: i32, y: i32, bounds: windows::Win32::Foundation::RECT) -> (i32, i32) {
    let max_x = bounds.right.saturating_sub(WIDTH).max(bounds.left);
    let max_y = bounds.bottom.saturating_sub(HEIGHT).max(bounds.top);
    (x.clamp(bounds.left, max_x), y.clamp(bounds.top, max_y))
}

fn format_status_summary(
    hover_enabled: bool,
    translation_mode: TranslationMode,
    ocr_engine: OcrEngineMode,
) -> String {
    let hover = if hover_enabled { "ON" } else { "OFF" };
    let translator = match translation_mode {
        TranslationMode::Argos => "Argos",
        TranslationMode::GoogleOffline => "Google",
        TranslationMode::Gemini => "Gemini",
    };
    let ocr = match ocr_engine {
        OcrEngineMode::Windows => "WinOCR",
        OcrEngineMode::RapidOcr => "RapidOCR",
    };
    format!("Hover {hover} | {translator} | {ocr}")
}

impl SaveStatus {
    fn label(self) -> &'static str {
        match self {
            Self::NotAvailable => "",
            Self::NotSaved => "Not saved",
            Self::Saving => "Saving...",
            Self::Saved => "Saved in app",
            Self::AlreadySaved => "Already saved",
            Self::Failed => "Save failed",
        }
    }
}

#[derive(Debug)]
enum LookupError {
    Capture(capture::CaptureError),
    Ocr(ocr::OcrError),
    Database(database::DatabaseError),
    Cache(cache::CacheError),
    Translation(TranslationError),
}

fn resolve_translation(
    selection: &crate::word_detection::WordSelection,
    settings: &AppSettings,
    gemini: &GeminiClient,
    timings: &mut LookupTimings,
) -> Result<String, LookupError> {
    let database_started = Instant::now();
    let connection = database::open();
    timings.database = database_started.elapsed();
    let connection = connection.map_err(LookupError::Database)?;
    let cache_model = match settings.translation_mode {
        TranslationMode::Gemini => settings.model.as_str(),
        TranslationMode::Argos => offline::CACHE_BACKEND,
        TranslationMode::GoogleOffline => google_offline::CACHE_BACKEND,
    };
    let cache_selection = match settings.translation_mode {
        TranslationMode::Gemini => selection.clone(),
        TranslationMode::Argos | TranslationMode::GoogleOffline => {
            crate::word_detection::WordSelection {
                word: selection.word.trim().to_owned(),
                context: String::new(),
            }
        }
    };
    let cache_started = Instant::now();
    let cached_translation = cache::get(
        &connection,
        &cache_selection,
        &settings.source_language,
        &settings.target_language,
        cache_model,
    );
    timings.cache += cache_started.elapsed();
    if let Some(translation) = cached_translation.map_err(LookupError::Cache)? {
        timings.cache_hit = true;
        return Ok(translation);
    }

    let translation_started = Instant::now();
    let translated = match settings.translation_mode {
        TranslationMode::Gemini => gemini
            .with_model(&settings.model)
            .map_err(|error| LookupError::Translation(TranslationError::Gemini(error)))
            .and_then(|client| {
                translation::translate_selection(
                    &client,
                    selection,
                    &settings.source_language,
                    &settings.target_language,
                )
                .map_err(LookupError::Translation)
            }),
        TranslationMode::Argos => offline::translate(
            selection,
            &settings.source_language,
            &settings.target_language,
        )
        .map_err(|error| LookupError::Translation(TranslationError::Offline(error))),
        TranslationMode::GoogleOffline => google_offline::translate(
            selection,
            &settings.source_language,
            &settings.target_language,
        )
        .map_err(|error| LookupError::Translation(TranslationError::GoogleOffline(error))),
    };
    timings.translation = translation_started.elapsed();
    let translation = translated?;
    let cache_write_started = Instant::now();
    let cache_write = cache::put(
        &connection,
        &cache_selection,
        &settings.source_language,
        &settings.target_language,
        cache_model,
        &translation,
    );
    timings.cache_write += cache_write_started.elapsed();
    cache_write.map_err(LookupError::Cache)?;
    Ok(translation)
}

fn prewarm_translation_worker(mode: TranslationMode) {
    match mode {
        TranslationMode::Argos => {
            let _ = thread::Builder::new()
                .name("wordbubble-argos-prewarm".to_owned())
                .spawn(|| {
                    if let Err(error) = offline::prewarm() {
                        eprintln!("Could not prewarm the Argos worker: {error}");
                    }
                });
        }
        TranslationMode::GoogleOffline => {
            let _ = thread::Builder::new()
                .name("wordbubble-google-prewarm".to_owned())
                .spawn(|| {
                    if let Err(error) = google_offline::prewarm() {
                        eprintln!("Could not prewarm the Google offline worker: {error}");
                    }
                });
        }
        TranslationMode::Gemini => {}
    }
}

struct D2dRenderer {
    _factory: ID2D1Factory,
    _write_factory: IDWriteFactory,
    dc_target: ID2D1DCRenderTarget,
    target: ID2D1RenderTarget,
    text_format: IDWriteTextFormat,
    status_format: IDWriteTextFormat,
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    pixels: *mut core::ffi::c_void,
}

impl Overlay {
    pub fn create(start_hover: bool) -> Result<Box<Self>, AppError> {
        let gemini = GeminiClient::new().map_err(|_| AppError::GeminiClient)?;
        let instance = unsafe { GetModuleHandleW(None)? };
        let class_name = w!("WordBubbleAIOverlay");
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            lpszClassName: class_name,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(AppError::RegisterClass);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT,
                class_name,
                w!("UwU"),
                WS_POPUP,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                WIDTH,
                HEIGHT,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let (lookup_sender, lookup_receiver) = mpsc::channel();
        let initial_settings = AppSettings::default();
        let mut overlay = Box::new(Self {
            hwnd,
            _tray: Tray::add(hwnd)?,
            renderer: D2dRenderer::create(initial_settings.font_size)?,
            gemini,
            lookup_sender,
            lookup_receiver,
            lookup_id: 0,
            settings: initial_settings,
            settings_load_pending: true,
            settings_dialog_process: None,
            hotkey_registered: [false; 3],
            startup_hotkey_conflict: false,
            hover_enabled: start_hover,
            hover_epoch: Arc::new(AtomicU64::new(0)),
            hover_lookup_in_flight: false,
            hover_capture_in_flight: false,
            hover_region: None,
            hover_scan_cursor: None,
            hover_scan_had_match: false,
            hover_retry_attempts: 0,
            hover_refresh_after: None,
            hover_scan_pending: false,
            hover_refresh_attempts: 0,
            hover_refresh_stable_scans: 0,
            hover_candidate_selection: None,
            hover_active_selection: None,
            hover_retry_after: None,
            hover_miss_since: None,
            last_hover_selection: None,
            last_hover_translation: None,
            current_selection: None,
            current_translation: None,
            save_status: SaveStatus::NotAvailable,
            save_worker_pending: false,
            cursor: mouse::Point::default(),
            tail_on_top: false,
        });
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *overlay as *mut Self) as isize);
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)?;
            let lookup = hotkey::HotkeyBinding::default_lookup();
            let save = hotkey::HotkeyBinding::default_save();
            let hover = hotkey::HotkeyBinding::default_hover();
            match hotkey::register(hwnd, hotkey::LOOKUP_HOTKEY_ID, lookup) {
                Ok(()) => {
                    overlay.hotkey_registered[0] = true;
                    record_hotkey_diagnostic("lookup_registered");
                }
                Err(error) => {
                    record_hotkey_diagnostic("lookup_registration_failed");
                    eprintln!("Default lookup hotkey is unavailable: {error}");
                    overlay.startup_hotkey_conflict = true;
                }
            }
            match hotkey::register(hwnd, hotkey::SAVE_HOTKEY_ID, save) {
                Ok(()) => {
                    overlay.hotkey_registered[1] = true;
                    record_hotkey_diagnostic("save_registered");
                }
                Err(error) => {
                    record_hotkey_diagnostic("save_registration_failed");
                    eprintln!("Default save hotkey is unavailable: {error}");
                    overlay.startup_hotkey_conflict = true;
                }
            }
            match hotkey::register(hwnd, hotkey::HOVER_HOTKEY_ID, hover) {
                Ok(()) => {
                    overlay.hotkey_registered[2] = true;
                    record_hotkey_diagnostic("hover_registered");
                }
                Err(error) => {
                    record_hotkey_diagnostic("hover_registration_failed");
                    eprintln!("Default hover hotkey is unavailable: {error}");
                    overlay.startup_hotkey_conflict = true;
                }
            }
            if start_hover {
                if SetTimer(Some(hwnd), HOVER_TIMER, HOVER_POLL_INTERVAL_MS, None) == 0 {
                    record_hotkey_diagnostic("hover_startup_timer_failed");
                    eprintln!("Could not start hover cursor tracking.");
                    overlay.hover_enabled = false;
                } else {
                    record_hotkey_diagnostic("hover_enabled_at_startup");
                }
            }
        }
        overlay.start_settings_load()?;
        Ok(overlay)
    }

    fn start_settings_load(&self) -> Result<(), AppError> {
        let sender = self.lookup_sender.clone();
        let hwnd = self.hwnd.0 as usize;
        thread::Builder::new()
            .name("wordbubble-settings-load".to_owned())
            .spawn(move || {
                let _ = sender.send(WorkerEvent::SettingsLoaded(settings::load()));
                notify_window(hwnd);
            })
            .map_err(|_| AppError::WorkerThread)?;
        Ok(())
    }

    pub fn run(&mut self) -> Result<(), AppError> {
        let mut message = MSG::default();
        loop {
            let result = unsafe { GetMessageW(&mut message, None, 0, 0).0 };
            if result == -1 {
                return Err(windows::core::Error::from_thread().into());
            }
            if result == 0 {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Ok(())
    }

    fn lookup(&mut self) {
        let cursor = match mouse::cursor_position() {
            Ok(cursor) => cursor,
            Err(error) => {
                eprintln!("Could not read cursor position: {error}");
                return;
            }
        };
        self.hover_lookup_in_flight = false;
        self.cursor = cursor;
        self.tail_on_top = cursor.y < HEIGHT + 36;
        self.lookup_id = self.lookup_id.wrapping_add(1);
        let request_id = self.lookup_id;
        self.current_selection = None;
        self.current_translation = None;
        self.save_status = SaveStatus::NotAvailable;
        self.show_loading_bubble();

        let sender = self.lookup_sender.clone();
        let gemini = self.gemini.clone();
        let settings = self.settings.clone();
        let translation_mode = settings.translation_mode;
        let ocr_engine = settings.ocr_engine;
        let hwnd = self.hwnd.0 as usize;
        let requested_at = Instant::now();
        let spawn_result = thread::Builder::new()
            .name("wordbubble-ocr".to_owned())
            .spawn(move || {
                let mut timings = LookupTimings::default();
                let capture_started = Instant::now();
                let captured = capture::capture_around(cursor);
                timings.capture = capture_started.elapsed();
                let selection_result = captured.map_err(LookupError::Capture).and_then(|region| {
                    timings.region_width = region.width;
                    timings.region_height = region.height;
                    let ocr_started = Instant::now();
                    let selection =
                        ocr::recognize_word(region, &settings.source_language, ocr_engine);
                    timings.ocr = ocr_started.elapsed();
                    timings.ocr_upscale = match ocr_engine {
                        OcrEngineMode::Windows => 2,
                        OcrEngineMode::RapidOcr => 1,
                    };
                    selection.map_err(LookupError::Ocr)
                });
                let result = selection_result.and_then(|selection| {
                    let _ = sender.send(WorkerEvent::WordRecognized(
                        request_id,
                        selection.word.clone(),
                    ));
                    notify_window(hwnd);
                    let translation =
                        resolve_translation(&selection, &settings, &gemini, &mut timings)?;
                    Ok(LookupResult {
                        selection,
                        translation,
                    })
                });
                timings.total = requested_at.elapsed();
                record_lookup_timing(
                    translation_mode,
                    if result.is_ok() { "success" } else { "error" },
                    &timings,
                );
                let _ = sender.send(WorkerEvent::Lookup(request_id, false, result));
                notify_window(hwnd);
            });
        if let Err(error) = spawn_result {
            eprintln!("Could not start lookup worker: {error}");
            self.show_bubble("Lookup could not start");
        }
    }

    fn scan_hover_region(&mut self, cursor: mouse::Point, is_patch: bool) {
        self.hover_capture_in_flight = true;
        if !is_patch {
            self.hover_scan_pending = true;
            self.hover_scan_cursor = Some(cursor);
            self.hover_scan_had_match = false;
            self.hover_miss_since = None;
        }
        let epoch = self.hover_epoch.load(Ordering::Relaxed);
        let sender = self.lookup_sender.clone();
        let hwnd = self.hwnd.0 as usize;
        let source_language = self.settings.source_language.clone();
        let ocr_engine = self.settings.ocr_engine;
        let translation_mode = self.settings.translation_mode;
        let retry_attempt = if is_patch { 0 } else { self.hover_retry_attempts };
        let spawn_result = thread::Builder::new()
            .name("wordbubble-hover-scan".to_owned())
            .spawn(move || {
                let mut timings = LookupTimings::default();
                let capture_started = Instant::now();
                let captured = capture::capture_around_for_hover(cursor);
                timings.capture = capture_started.elapsed();
                let result = captured.map_err(LookupError::Capture).and_then(|region| {
                    timings.region_width = region.width;
                    timings.region_height = region.height;
                    let ocr_started = Instant::now();
                    let recognized =
                        ocr::recognize_region(region, &source_language, retry_attempt, ocr_engine);
                    timings.ocr = ocr_started.elapsed();
                    if let Ok(ref ocr_region) = recognized {
                        timings.ocr_upscale = ocr_region.upscale();
                    }
                    recognized.map_err(LookupError::Ocr)
                });
                timings.total = timings.capture + timings.ocr;
                record_lookup_timing(
                    translation_mode,
                    match (is_patch, result.is_ok()) {
                        (true, true) => "hover_patch_success",
                        (true, false) => "hover_patch_error",
                        (false, true) => "hover_scan_success",
                        (false, false) => "hover_scan_error",
                    },
                    &timings,
                );
                let _ = sender.send(WorkerEvent::HoverRegionReady(epoch, is_patch, result));
                notify_window(hwnd);
            });
        if let Err(error) = spawn_result {
            self.hover_capture_in_flight = false;
            self.hover_scan_pending = false;
            self.hover_refresh_after = None;
            self.hover_retry_after = Some(Instant::now() + Duration::from_millis(500));
            eprintln!("Could not start hover scan: {error}");
        }
    }

    fn lookup_hover_selection(&mut self, selection: crate::word_detection::WordSelection) {
        self.lookup_id = self.lookup_id.wrapping_add(1);
        let request_id = self.lookup_id;
        self.tail_on_top = self.cursor.y < HEIGHT + 36;
        self.hover_lookup_in_flight = true;

        if let Some(translation) = hover::repeated_word_translation(
            &selection,
            self.last_hover_selection.as_ref(),
            self.last_hover_translation.as_deref(),
        )
        .map(str::to_owned)
        {
            self.hover_lookup_in_flight = false;
            self.current_selection = Some(selection);
            self.current_translation = Some(translation.clone());
            self.save_status = SaveStatus::NotSaved;
            self.show_hover_bubble(&translation);
            return;
        }

        self.current_selection = None;
        self.current_translation = None;
        self.save_status = SaveStatus::NotAvailable;
        self.show_reading_word(&selection.word);
        let sender = self.lookup_sender.clone();
        let gemini = self.gemini.clone();
        let settings = self.settings.clone();
        let translation_mode = settings.translation_mode;
        let hwnd = self.hwnd.0 as usize;
        let requested_at = Instant::now();
        let spawn_result = thread::Builder::new()
            .name("wordbubble-hover-translation".to_owned())
            .spawn(move || {
                let mut timings = LookupTimings::default();
                let result = resolve_translation(&selection, &settings, &gemini, &mut timings).map(
                    |translation| LookupResult {
                        selection,
                        translation,
                    },
                );
                timings.total = requested_at.elapsed();
                record_lookup_timing(
                    translation_mode,
                    if result.is_ok() {
                        "hover_translation_success"
                    } else {
                        "hover_translation_error"
                    },
                    &timings,
                );
                let _ = sender.send(WorkerEvent::Lookup(request_id, true, result));
                notify_window(hwnd);
            });
        if let Err(error) = spawn_result {
            self.hover_lookup_in_flight = false;
            eprintln!("Could not start hover translation: {error}");
            self.hide();
        }
    }

    fn show_bubble(&mut self, text: &str) {
        self.show_bubble_with_duration(text, Some(self.settings.hide_after_seconds * 1000));
    }

    fn show_hover_bubble(&mut self, text: &str) {
        self.show_bubble_with_duration(text, None);
    }

    fn show_loading_bubble(&mut self) {
        self.show_bubble_with_duration("Looking up...", None);
    }

    fn show_reading_word(&mut self, word: &str) {
        let word: String = word.chars().take(32).collect();
        self.show_bubble_with_duration(&format!("Reading: {word}"), None);
    }

    fn show_status_toast(&mut self, text: &str) {
        let previous_status = self.save_status;
        self.save_status = SaveStatus::NotAvailable;
        self.show_bubble_with_duration(text, Some(1500));
        self.save_status = previous_status;
    }

    fn status_summary(&self) -> String {
        format_status_summary(
            self.hover_enabled,
            self.settings.translation_mode,
            self.settings.ocr_engine,
        )
    }

    fn update_tray_status(&self) {
        let tooltip = format!("UwU | {}", self.status_summary());
        if let Err(error) = self._tray.set_tooltip(&tooltip) {
            eprintln!("Could not update tray tooltip: {error}");
        }
    }

    fn show_bubble_with_duration(&mut self, text: &str, auto_hide_ms: Option<u32>) {
        let bounds = match capture::monitor_bounds(self.cursor) {
            Ok(bounds) => Some(bounds),
            Err(error) => {
                eprintln!("Could not read monitor bounds for bubble placement: {error}");
                None
            }
        };
        if let Some(bounds) = bounds {
            self.tail_on_top = self.cursor.y < bounds.top.saturating_add(HEIGHT + 36);
        }
        let y = if self.tail_on_top {
            self.cursor.y.saturating_add(BUBBLE_CURSOR_GAP)
        } else {
            self.cursor.y.saturating_sub(HEIGHT + BUBBLE_EDGE_GAP)
        };
        let x = self.cursor.x.saturating_sub(WIDTH / 2);
        let (x, y) = bounds
            .map(|bounds| clamp_bubble_position(x, y, bounds))
            .unwrap_or((x, y));
        let save_indicator = self.save_status.label();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
            if let Err(error) = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                WIDTH,
                HEIGHT,
                SWP_NOACTIVATE,
            ) {
                eprintln!("Could not position the bubble: {error}");
                return;
            }
            if let Err(error) = self.renderer.paint(
                self.hwnd,
                text,
                self.tail_on_top,
                self.settings.opacity as u8,
                save_indicator,
            ) {
                eprintln!("Could not draw the bubble: {error}");
                return;
            }
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            if let Some(duration_ms) = auto_hide_ms
                && SetTimer(Some(self.hwnd), HIDE_TIMER, duration_ms, None) == 0
            {
                eprintln!("Could not start the bubble hide timer.");
            }
        }
    }

    fn apply_worker_events(&mut self) {
        while let Ok(event) = self.lookup_receiver.try_recv() {
            match event {
                WorkerEvent::WordRecognized(request_id, word) if request_id == self.lookup_id => {
                    self.show_reading_word(&word);
                }
                WorkerEvent::WordRecognized(_, _) => {}
                WorkerEvent::Lookup(request_id, from_hover, result)
                    if request_id == self.lookup_id =>
                {
                    if from_hover {
                        self.hover_lookup_in_flight = false;
                    }
                    match result {
                        Ok(result) => {
                            self.current_selection = Some(result.selection.clone());
                            self.current_translation = Some(result.translation.clone());
                            self.last_hover_selection = Some(result.selection.clone());
                            self.last_hover_translation = Some(result.translation.clone());
                            self.save_status = SaveStatus::NotSaved;
                            if from_hover {
                                self.show_hover_bubble(&result.translation);
                            } else {
                                self.show_bubble(&result.translation);
                            }
                        }
                        Err(error) => {
                            self.current_selection = None;
                            self.current_translation = None;
                            self.save_status = SaveStatus::NotAvailable;
                            if from_hover && hover_error_is_silent(&error) {
                                self.hide();
                            } else {
                                self.show_bubble(lookup_error_message(&error));
                            }
                        }
                    }
                }
                WorkerEvent::Lookup(_, _, _) => {}
                WorkerEvent::HoverRegionReady(epoch, is_patch, result)
                    if epoch == self.hover_epoch.load(Ordering::Relaxed) && self.hover_enabled =>
                {
                    self.hover_capture_in_flight = false;
                    match (is_patch, result) {
                        (true, Ok(patch_region)) => {
                            if let Some(existing) = self.hover_region.as_mut() {
                                let merged = existing.merge_unoccluded_from(&patch_region);
                                if merged {
                                    // Clear active selection so the next poll refreshes if the
                                    // cursor is hovering a word that just got patched.
                                    self.hover_active_selection = None;
                                    self.hover_candidate_selection = None;
                                    self.hover_refresh_stable_scans = 0;
                                    self.hover_scan_pending = true;
                                }
                            }
                        }
                        (true, Err(error)) => {
                            if let Some(existing) = self.hover_region.as_mut() {
                                existing.mark_patched();
                            }
                            eprintln!("Hover unoccluded patch scan failed: {error:?}");
                        }
                        (false, Ok(region)) => {
                            self.hover_region = Some(region);
                            self.hover_retry_after = None;
                        }
                        (false, Err(error)) => {
                            self.hover_scan_pending = false;
                            self.hover_refresh_after = None;
                            self.hover_region = None;
                            self.hover_retry_after =
                                Some(Instant::now() + Duration::from_millis(500));
                            eprintln!("Hover OCR scan failed: {error:?}");
                        }
                    }
                }
                WorkerEvent::HoverRegionReady(_, _, _) => {}
                WorkerEvent::SettingsLoaded(Ok(settings)) => {
                    self.settings_load_pending = false;
                    self.apply_loaded_settings(settings);
                    self.show_hotkey_startup_warning();
                }
                WorkerEvent::SettingsLoaded(Err(error)) => {
                    self.settings_load_pending = false;
                    eprintln!("Could not load UwU settings: {error}");
                    self.show_bubble("Settings unavailable; using defaults");
                    self.show_hotkey_startup_warning();
                }
                WorkerEvent::SettingsReloaded(Ok(settings)) => {
                    self.settings_load_pending = false;
                    self.apply_loaded_settings(settings);
                }
                WorkerEvent::SettingsReloaded(Err(error)) => {
                    self.settings_load_pending = false;
                    eprintln!("Could not reload UwU settings: {error}");
                    self.show_bubble("Settings could not be reloaded");
                }
                WorkerEvent::VocabularySaveFinished {
                    lookup_id,
                    selection,
                    translation,
                    result,
                } => {
                    self.save_worker_pending = false;
                    if lookup_id == self.lookup_id
                        && self.current_selection.as_ref() == Some(&selection)
                        && self.current_translation.as_deref() == Some(translation.as_str())
                    {
                        match result {
                            Ok(SaveOutcome::Added) => self.save_status = SaveStatus::Saved,
                            Ok(SaveOutcome::AlreadySaved) => {
                                self.save_status = SaveStatus::AlreadySaved
                            }
                            Err(error) => {
                                eprintln!("Could not save word in the local library: {error}");
                                self.save_status = SaveStatus::Failed;
                            }
                        }
                        self.show_bubble(&translation);
                    } else if let Err(error) = result {
                        eprintln!("Could not save word in the local library: {error}");
                    }
                }
            }
        }
    }

    fn apply_loaded_settings(&mut self, settings: AppSettings) {
        let source_language_changed = self.settings.source_language != settings.source_language;
        let translation_settings_changed = self.settings.translation_mode
            != settings.translation_mode
            || self.settings.target_language != settings.target_language
            || self.settings.model != settings.model;
        if let Err(error) = apply_hotkeys(
            self.hwnd,
            &mut self.hotkey_registered,
            &self.settings,
            &settings,
        ) {
            eprintln!("Could not apply saved hotkeys: {error}");
            self.show_bubble("Hotkey conflict");
            return;
        }
        if let Err(error) = self.renderer.set_font_size(settings.font_size) {
            eprintln!("Could not apply saved bubble text size: {error}");
            let _ = apply_hotkeys(
                self.hwnd,
                &mut self.hotkey_registered,
                &settings,
                &self.settings,
            );
            self.show_bubble("Bubble settings could not be applied");
            return;
        }
        self.settings = settings;
        self.update_tray_status();
        let active_mode = self.settings.translation_mode;
        if source_language_changed || translation_settings_changed {
            if active_mode != TranslationMode::Argos
                && let Err(error) = offline::reset_worker()
            {
                eprintln!("Could not stop the unused Argos worker: {error}");
            }
            if active_mode != TranslationMode::GoogleOffline
                && let Err(error) = google_offline::reset_worker()
            {
                eprintln!("Could not stop the unused Google offline worker: {error}");
            }
        }
        prewarm_translation_worker(active_mode);
        if source_language_changed {
            self.hover_epoch.fetch_add(1, Ordering::Relaxed);
            self.hover_capture_in_flight = false;
            self.hover_region = None;
            self.hover_scan_had_match = false;
            self.hover_retry_attempts = 0;
            self.hover_retry_after = None;
            self.hover_miss_since = None;
            self.reset_hover_refresh();
        }
        if source_language_changed || translation_settings_changed {
            self.last_hover_selection = None;
            self.last_hover_translation = None;
            if self.hover_lookup_in_flight {
                self.lookup_id = self.lookup_id.wrapping_add(1);
                self.hover_lookup_in_flight = false;
            }
            self.hover_active_selection = None;
            self.reset_hover_refresh();
            self.current_selection = None;
            self.current_translation = None;
            self.hide();
        }
    }

    fn show_hotkey_startup_warning(&mut self) {
        if self.startup_hotkey_conflict
            && self.hotkey_registered.iter().any(|registered| !registered)
        {
            self.show_bubble("Hotkey conflict; change Settings");
        }
        self.startup_hotkey_conflict = false;
    }

    fn open_settings(&mut self) {
        if self.settings_load_pending {
            self.show_bubble("Settings are still loading");
            return;
        }
        if let Some(mut child) = self.settings_dialog_process.take() {
            match child.try_wait() {
                Ok(None) => {
                    self.settings_dialog_process = Some(child);
                    self.show_bubble("Settings are already open");
                    return;
                }
                Ok(Some(_)) => {}
                Err(error) => {
                    eprintln!("Could not check the Settings process: {error}");
                    self.settings_dialog_process = Some(child);
                    self.show_bubble("Settings status unavailable");
                    return;
                }
            }
        }

        let executable = match std::env::current_exe() {
            Ok(executable) => executable,
            Err(error) => {
                eprintln!("Could not locate the UwU executable: {error}");
                self.show_bubble("Settings could not be opened");
                return;
            }
        };
        let owner = self.hwnd.0 as usize;
        match Command::new(executable)
            .arg("--settings")
            .arg("--settings-owner-hwnd")
            .arg(owner.to_string())
            .spawn()
        {
            Ok(child) => self.settings_dialog_process = Some(child),
            Err(error) => {
                eprintln!("Could not start the Settings window: {error}");
                self.show_bubble("Settings could not be opened");
            }
        }
    }

    fn reload_settings(&mut self) {
        if self.settings_load_pending {
            return;
        }
        self.settings_load_pending = true;
        let sender = self.lookup_sender.clone();
        let hwnd = self.hwnd.0 as usize;
        match thread::Builder::new()
            .name("wordbubble-settings-reload".to_owned())
            .spawn(move || {
                let _ = sender.send(WorkerEvent::SettingsReloaded(settings::load()));
                notify_window(hwnd);
            }) {
            Ok(_) => {}
            Err(error) => {
                self.settings_load_pending = false;
                eprintln!("Could not start settings reload: {error}");
                self.show_bubble("Settings could not be reloaded");
            }
        }
    }

    fn save_current_to_library(&mut self) {
        if self.save_worker_pending {
            self.show_bubble("Save is still running");
            return;
        }
        let (Some(selection), Some(translation)) = (
            self.current_selection.clone(),
            self.current_translation.clone(),
        ) else {
            self.show_bubble("Look up a word before saving");
            return;
        };
        self.save_worker_pending = true;
        self.save_status = SaveStatus::Saving;
        self.show_bubble(&translation);

        let sender = self.lookup_sender.clone();
        let hwnd = self.hwnd.0 as usize;
        let lookup_id = self.lookup_id;
        let thread_selection = selection.clone();
        let thread_translation = translation.clone();
        let bubble_translation = translation.clone();
        match thread::Builder::new()
            .name("wordbubble-library-save".to_owned())
            .spawn(move || {
                let result = vocabulary::save(&thread_selection, &thread_translation);
                let _ = sender.send(WorkerEvent::VocabularySaveFinished {
                    lookup_id,
                    selection,
                    translation,
                    result,
                });
                notify_window(hwnd);
            }) {
            Ok(_) => {}
            Err(error) => {
                eprintln!("Could not start local library save worker: {error}");
                self.save_worker_pending = false;
                self.save_status = SaveStatus::Failed;
                self.show_bubble(&bubble_translation);
            }
        }
    }

    fn toggle_hover_mode(&mut self) {
        match mouse::cursor_position() {
            Ok(cursor) => {
                self.cursor = cursor;
                self.tail_on_top = cursor.y < HEIGHT + 36;
            }
            Err(error) => eprintln!("Could not position hover status bubble: {error}"),
        }
        unsafe {
            if self.hover_enabled {
                let _ = KillTimer(Some(self.hwnd), HOVER_TIMER);
                record_hotkey_diagnostic("hover_disabled");
                self.hover_enabled = false;
                self.hover_epoch.fetch_add(1, Ordering::Relaxed);
                if self.hover_lookup_in_flight {
                    self.lookup_id = self.lookup_id.wrapping_add(1);
                    self.hover_lookup_in_flight = false;
                }
                self.hover_capture_in_flight = false;
                self.hover_region = None;
                self.hover_scan_cursor = None;
                self.hover_scan_had_match = false;
                self.hover_retry_attempts = 0;
                self.hover_active_selection = None;
                self.hover_retry_after = None;
                self.hover_miss_since = None;
                self.reset_hover_refresh();
                self.update_tray_status();
                self.show_status_toast("Hover OFF");
            } else if SetTimer(Some(self.hwnd), HOVER_TIMER, HOVER_POLL_INTERVAL_MS, None) == 0 {
                record_hotkey_diagnostic("hover_timer_failed");
                eprintln!("Could not start hover cursor tracking.");
                self.hide();
            } else {
                record_hotkey_diagnostic("hover_enabled");
                self.hover_enabled = true;
                self.hover_epoch.fetch_add(1, Ordering::Relaxed);
                self.hover_capture_in_flight = false;
                self.hover_region = None;
                self.hover_scan_cursor = None;
                self.hover_scan_had_match = false;
                self.hover_retry_attempts = 0;
                self.hover_active_selection = None;
                self.hover_retry_after = None;
                self.hover_miss_since = None;
                self.reset_hover_refresh();
                self.hover_lookup_in_flight = false;
                self.update_tray_status();
                let toast = self.status_summary();
                self.show_status_toast(&toast);
            }
        }
    }

    fn check_hover(&mut self) {
        if !self.hover_enabled {
            return;
        }
        let cursor = match mouse::cursor_position() {
            Ok(cursor) => cursor,
            Err(error) => {
                record_hotkey_diagnostic("hover_cursor_read_failed");
                eprintln!("Could not read cursor position for hover mode: {error}");
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), HOVER_TIMER);
                }
                self.hover_enabled = false;
                self.hover_epoch.fetch_add(1, Ordering::Relaxed);
                self.hover_capture_in_flight = false;
                self.hover_region = None;
                self.hover_scan_cursor = None;
                self.hover_scan_had_match = false;
                self.hover_retry_attempts = 0;
                self.hover_active_selection = None;
                self.hover_miss_since = None;
                self.hover_lookup_in_flight = false;
                self.reset_hover_refresh();
                self.update_tray_status();
                self.hide();
                return;
            }
        };
        self.cursor = cursor;

        if self
            .hover_region
            .as_ref()
            .is_some_and(|region| !region.contains(cursor))
        {
            self.hover_region = None;
            self.hover_retry_attempts = 0;
            self.hover_miss_since = None;
            self.leave_hover_word();
        }

        let Some(region) = self.hover_region.as_ref() else {
            if !self.hover_capture_in_flight
                && self
                    .hover_retry_after
                    .is_none_or(|retry_after| Instant::now() >= retry_after)
            {
                self.scan_hover_region(cursor, false);
            }
            return;
        };
        let needs_patch = !self.hover_capture_in_flight && region.needs_unoccluded_patch(cursor);
        let selection = region.select_at(cursor);
        if needs_patch {
            self.scan_hover_region(cursor, true);
        }
        if selection.is_some()
            && self.hover_active_selection.is_some()
            && !self.hover_capture_in_flight
            && !self.hover_lookup_in_flight
            && !self.hover_scan_pending
            && self
                .hover_refresh_after
                .is_some_and(|refresh_after| Instant::now() >= refresh_after)
            && hover::should_continue_hover_refresh(
                self.hover_refresh_attempts,
                self.hover_refresh_stable_scans,
            )
        {
            self.hover_region = None;
            self.hover_refresh_attempts = self.hover_refresh_attempts.saturating_add(1);
            self.hover_scan_pending = true;
            self.hover_refresh_after = None;
            self.scan_hover_region(cursor, false);
            return;
        }
        match selection {
            Some(selection) => {
                self.hover_scan_had_match = true;
                self.hover_retry_attempts = 0;
                self.hover_miss_since = None;
                if self.hover_scan_pending {
                    self.hover_scan_pending = false;
                    let same_candidate = self
                        .hover_candidate_selection
                        .as_ref()
                        .is_some_and(|candidate| hover::same_selection(candidate, &selection));
                    self.hover_refresh_stable_scans = hover::next_stable_hover_refreshes(
                        self.hover_refresh_stable_scans,
                        same_candidate,
                    );
                    self.hover_candidate_selection = Some(selection.clone());

                    let is_initial_read = self.hover_active_selection.is_none();
                    let candidate_ready = hover::hover_candidate_is_ready(
                        self.hover_refresh_stable_scans,
                        self.hover_refresh_attempts,
                    );
                    let active_matches = self
                        .hover_active_selection
                        .as_ref()
                        .is_some_and(|active| hover::same_selection(active, &selection));

                    if is_initial_read || (candidate_ready && !active_matches) {
                        self.hover_active_selection = Some(selection.clone());
                        self.lookup_hover_selection(selection);
                    }

                    if hover::should_continue_hover_refresh(
                        self.hover_refresh_attempts,
                        self.hover_refresh_stable_scans,
                    ) {
                        self.schedule_hover_refresh();
                    } else {
                        self.hover_refresh_after = None;
                    }
                } else {
                    let active_matches = self
                        .hover_active_selection
                        .as_ref()
                        .is_some_and(|active| hover::same_selection(active, &selection));
                    let candidate_matches = self
                        .hover_candidate_selection
                        .as_ref()
                        .is_some_and(|candidate| hover::same_selection(candidate, &selection));
                    if active_matches {
                        return;
                    }
                    if candidate_matches
                        && !hover::hover_candidate_is_ready(
                            self.hover_refresh_stable_scans,
                            self.hover_refresh_attempts,
                        )
                    {
                        return;
                    }

                    self.hover_candidate_selection = Some(selection.clone());
                    self.hover_refresh_attempts = 0;
                    self.hover_refresh_stable_scans = 2;
                    self.hover_active_selection = Some(selection.clone());
                    self.lookup_hover_selection(selection);
                    self.schedule_hover_refresh();
                }
            }
            None => {
                self.leave_hover_word();
                let now = Instant::now();
                let miss_since = *self.hover_miss_since.get_or_insert(now);
                let miss_duration_ms = now
                    .saturating_duration_since(miss_since)
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64;
                let pointer_moved = self
                    .hover_scan_cursor
                    .is_some_and(|scan_cursor| hover::moved_after_missed_scan(scan_cursor, cursor));
                if self.hover_scan_cursor.is_some_and(|scan_cursor| {
                    hover::should_rescan_after_miss(
                        self.hover_scan_had_match,
                        self.hover_retry_attempts < MAX_HOVER_RETRY_ATTEMPTS,
                        scan_cursor,
                        cursor,
                        miss_duration_ms,
                    )
                }) && self
                    .hover_retry_after
                    .is_none_or(|retry_after| now >= retry_after)
                {
                    self.hover_region = None;
                    self.hover_miss_since = None;
                    self.hover_retry_attempts =
                        hover::next_retry_attempt(self.hover_retry_attempts, pointer_moved);
                    self.hover_retry_after = Some(now + Duration::from_millis(500));
                }
            }
        }
    }

    fn leave_hover_word(&mut self) {
        self.reset_hover_refresh();
        if self.hover_active_selection.take().is_none() {
            return;
        }
        if self.hover_lookup_in_flight {
            self.lookup_id = self.lookup_id.wrapping_add(1);
            self.hover_lookup_in_flight = false;
        }
        self.current_selection = None;
        self.current_translation = None;
        self.save_status = SaveStatus::NotAvailable;
        self.hide();
    }

    fn schedule_hover_refresh(&mut self) {
        self.hover_refresh_after =
            Some(Instant::now() + Duration::from_millis(hover::HOVER_REFRESH_INTERVAL_MS));
    }

    fn reset_hover_refresh(&mut self) {
        self.hover_refresh_after = None;
        self.hover_scan_pending = false;
        self.hover_refresh_attempts = 0;
        self.hover_refresh_stable_scans = 0;
        self.hover_candidate_selection = None;
    }

    fn hide(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), HIDE_TIMER);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

fn lookup_error_message(error: &LookupError) -> &'static str {
    match error {
        LookupError::Capture(error) => {
            eprintln!("Screen capture failed: {error}");
            "Screen capture failed"
        }
        LookupError::Ocr(ocr::OcrError::MissingLanguagePack) => "OCR language pack missing",
        LookupError::Ocr(ocr::OcrError::NoWordFound) => "No word found",
        LookupError::Ocr(error) => {
            eprintln!("OCR failed: {error}");
            "OCR failed"
        }
        LookupError::Database(error) => {
            eprintln!("Could not open the local UwU database: {error}");
            "Local storage unavailable"
        }
        LookupError::Cache(error) => {
            eprintln!("Translation cache failed: {error}");
            "Translation cache failed"
        }
        LookupError::Translation(TranslationError::MissingApiKey) => {
            "Add a Gemini API key in Settings"
        }
        LookupError::Translation(TranslationError::Credential(error)) => {
            eprintln!("Credential Manager error: {error}");
            "API key storage unavailable"
        }
        LookupError::Translation(TranslationError::Gemini(GeminiError::InvalidApiKey)) => {
            "Gemini API key problem"
        }
        LookupError::Translation(TranslationError::Gemini(GeminiError::NoInternet)) => {
            "No internet / Gemini unreachable"
        }
        LookupError::Translation(TranslationError::Gemini(GeminiError::RateLimited)) => {
            "Gemini quota/rate limit"
        }
        LookupError::Translation(TranslationError::Gemini(GeminiError::Timeout)) => {
            "Translation timed out"
        }
        LookupError::Translation(TranslationError::Gemini(GeminiError::Transport(error))) => {
            eprintln!("Gemini transport error: {error}");
            "Gemini connection failed"
        }
        LookupError::Translation(TranslationError::Gemini(error)) => {
            eprintln!("Gemini request failed: {error}");
            "Translation failed"
        }
        LookupError::Translation(TranslationError::Runtime) => "Translation failed",
        LookupError::Translation(TranslationError::Offline(
            offline::OfflineError::PythonUnavailable,
        )) => "Install Python to use Argos offline",
        LookupError::Translation(TranslationError::Offline(
            offline::OfflineError::ArgosNotInstalled,
        )) => "Install Argos Translate for offline mode",
        LookupError::Translation(TranslationError::Offline(
            offline::OfflineError::ModelNotInstalled,
        )) => "Install an Argos model for this language pair",
        LookupError::Translation(TranslationError::Offline(
            offline::OfflineError::UnsupportedLanguage,
        )) => "Language not supported by Argos mode",
        LookupError::Translation(TranslationError::Offline(error)) => {
            eprintln!("Offline translation failed: {error}");
            "Argos offline translation failed"
        }
        LookupError::Translation(TranslationError::GoogleOffline(
            google_offline::GoogleOfflineError::PythonUnavailable,
        )) => "Install Python 3.10+ for Google offline",
        LookupError::Translation(TranslationError::GoogleOffline(
            google_offline::GoogleOfflineError::PackageNotInstalled,
        )) => "Install offline-translate for Google offline",
        LookupError::Translation(TranslationError::GoogleOffline(
            google_offline::GoogleOfflineError::ModelNotInstalled,
        )) => "Download Google offline packs in Settings",
        LookupError::Translation(TranslationError::GoogleOffline(
            google_offline::GoogleOfflineError::UnsupportedLanguage
            | google_offline::GoogleOfflineError::UnsupportedModelFormat(_),
        )) => "Language unavailable in Google offline",
        LookupError::Translation(TranslationError::GoogleOffline(error)) => {
            eprintln!("Google offline translation failed: {error}");
            "Google offline translation failed"
        }
    }
}

fn hover_error_is_silent(error: &LookupError) -> bool {
    matches!(
        error,
        LookupError::Ocr(ocr::OcrError::NoWordFound) | LookupError::Capture(_)
    )
}

fn hotkey_pair(
    settings: &AppSettings,
) -> Result<[hotkey::HotkeyBinding; 3], hotkey::HotkeyUpdateError> {
    let lookup = hotkey::HotkeyBinding::parse(&settings.lookup_hotkey)
        .map_err(|_| hotkey::HotkeyUpdateError::Invalid)?;
    let save = hotkey::HotkeyBinding::parse(&settings.save_hotkey)
        .map_err(|_| hotkey::HotkeyUpdateError::Invalid)?;
    let hover = hotkey::HotkeyBinding::parse(&settings.hover_hotkey)
        .map_err(|_| hotkey::HotkeyUpdateError::Invalid)?;
    Ok([lookup, save, hover])
}

fn apply_hotkeys(
    hwnd: HWND,
    registration: &mut [bool; 3],
    previous: &AppSettings,
    next: &AppSettings,
) -> Result<(), hotkey::HotkeyUpdateError> {
    let result = hotkey::replace_all(
        hwnd,
        hotkey_pair(previous)?,
        hotkey_pair(next)?,
        *registration,
    );
    let event = match &result {
        Ok(_) => "configured_hotkeys_applied",
        Err(hotkey::HotkeyUpdateError::Invalid) => "configured_hotkeys_invalid",
        Err(hotkey::HotkeyUpdateError::Conflict) => "configured_hotkeys_conflict",
        Err(hotkey::HotkeyUpdateError::Unregister) => "configured_hotkeys_unregister_failed",
        Err(hotkey::HotkeyUpdateError::Restore) => "configured_hotkeys_restore_failed",
    };
    record_hotkey_diagnostic(event);
    *registration = result?;
    Ok(())
}

fn notify_window(hwnd: usize) {
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd as *mut core::ffi::c_void)),
            LOOKUP_RESULT_MESSAGE,
            WPARAM::default(),
            LPARAM::default(),
        );
    }
}

impl D2dRenderer {
    fn create(font_size: u32) -> Result<Self, AppError> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let text_format = write_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size as f32,
                w!("en-us"),
            )?;
            let status_format = write_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                11.0,
                w!("en-us"),
            )?;
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let dc_target = factory.CreateDCRenderTarget(&properties)?;
            let target: ID2D1RenderTarget = dc_target.cast()?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread().into());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: WIDTH,
                    biHeight: -HEIGHT,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0)?;
            let old_bitmap = SelectObject(dc, bitmap.into());
            if pixels.is_null() || old_bitmap.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                return Err(windows::core::Error::from_thread().into());
            }
            Ok(Self {
                _factory: factory,
                _write_factory: write_factory,
                dc_target,
                target,
                text_format,
                status_format,
                dc,
                bitmap,
                old_bitmap,
                pixels,
            })
        }
    }

    fn set_font_size(&mut self, font_size: u32) -> windows::core::Result<()> {
        unsafe {
            self.text_format = self._write_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size as f32,
                w!("en-us"),
            )?;
        }
        Ok(())
    }

    unsafe fn paint(
        &mut self,
        hwnd: HWND,
        text: &str,
        tail_on_top: bool,
        opacity: u8,
        save_indicator: &str,
    ) -> windows::core::Result<()> {
        unsafe {
            core::ptr::write_bytes(self.pixels, 0, (WIDTH * HEIGHT * 4) as usize);
            let bounds = windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: WIDTH,
                bottom: HEIGHT,
            };
            self.dc_target.BindDC(self.dc, &bounds)?;
            self.target.BeginDraw();
            self.target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            let background = self.target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.035,
                    g: 0.05,
                    b: 0.08,
                    a: 0.96,
                },
                None,
            )?;
            let outline = self.target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.82,
                    g: 0.88,
                    b: 0.98,
                    a: 0.95,
                },
                None,
            )?;
            let white = self.target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )?;
            let plate = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 8.0,
                    top: 8.0,
                    right: (WIDTH - 8) as f32,
                    bottom: (HEIGHT - 14) as f32,
                },
                radiusX: 16.0,
                radiusY: 16.0,
            };
            self.target.FillRoundedRectangle(&plate, &background);
            self.target.DrawRoundedRectangle(
                &plate,
                &outline,
                1.5,
                None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
            );
            let (tail_base_y, tail_tip_y) = if tail_on_top {
                (8.0, 0.0)
            } else {
                (HEIGHT as f32 - 15.0, HEIGHT as f32 - 4.0)
            };
            for (start_x, start_y, end_x, end_y) in [
                (
                    WIDTH as f32 / 2.0 - 8.0,
                    tail_base_y,
                    WIDTH as f32 / 2.0,
                    tail_tip_y,
                ),
                (
                    WIDTH as f32 / 2.0,
                    tail_tip_y,
                    WIDTH as f32 / 2.0 + 8.0,
                    tail_base_y,
                ),
            ] {
                self.target.DrawLine(
                    Vector2 {
                        x: start_x,
                        y: start_y,
                    },
                    Vector2 { x: end_x, y: end_y },
                    &background,
                    5.0,
                    None::<&windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
                );
            }
            self.target.DrawText(
                &text.encode_utf16().collect::<Vec<_>>(),
                &self.text_format,
                &D2D_RECT_F {
                    left: 20.0,
                    top: 30.0,
                    right: (WIDTH - 20) as f32,
                    bottom: 76.0,
                },
                &white,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            if !save_indicator.is_empty() {
                self.target.DrawText(
                    &save_indicator.encode_utf16().collect::<Vec<_>>(),
                    &self.status_format,
                    &D2D_RECT_F {
                        left: 18.0,
                        top: 78.0,
                        right: (WIDTH - 18) as f32,
                        bottom: (HEIGHT - 18) as f32,
                    },
                    &white,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            self.target.EndDraw(None, None)?;

            let size = SIZE {
                cx: WIDTH,
                cy: HEIGHT,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: opacity,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                hwnd,
                None,
                None,
                Some(&size),
                Some(self.dc),
                Some(&src),
                Default::default(),
                Some(&blend),
                ULW_ALPHA,
            )?;
            Ok(())
        }
    }
}

impl Drop for D2dRenderer {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.old_bitmap);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Overlay;
        if !ptr.is_null() {
            let overlay = &mut *ptr;
            match message {
                WM_HOTKEY if wparam.0 as i32 == hotkey::LOOKUP_HOTKEY_ID => {
                    record_hotkey_diagnostic("lookup_hotkey_received");
                    overlay.lookup();
                    return LRESULT(0);
                }
                WM_HOTKEY if wparam.0 as i32 == hotkey::SAVE_HOTKEY_ID => {
                    record_hotkey_diagnostic("save_hotkey_received");
                    overlay.save_current_to_library();
                    return LRESULT(0);
                }
                WM_HOTKEY if wparam.0 as i32 == hotkey::HOVER_HOTKEY_ID => {
                    record_hotkey_diagnostic("hover_hotkey_received");
                    overlay.toggle_hover_mode();
                    return LRESULT(0);
                }
                WM_TIMER if wparam.0 == HIDE_TIMER => {
                    overlay.hide();
                    return LRESULT(0);
                }
                WM_TIMER if wparam.0 == HOVER_TIMER => {
                    overlay.check_hover();
                    return LRESULT(0);
                }
                LOOKUP_RESULT_MESSAGE => {
                    overlay.apply_worker_events();
                    return LRESULT(0);
                }
                SETTINGS_DIALOG_CLOSED_MESSAGE => {
                    overlay.settings_dialog_process = None;
                    overlay.reload_settings();
                    return LRESULT(0);
                }
                SETTINGS_UPDATED_MESSAGE => {
                    overlay.reload_settings();
                    return LRESULT(0);
                }
                crate::tray::TRAY_CALLBACK if lparam.0 as u32 == 0x0205 => {
                    if let Ok(menu) = CreatePopupMenu() {
                        let status = format!("{}\0", overlay.status_summary())
                            .encode_utf16()
                            .collect::<Vec<_>>();
                        let settings = "Settings\0".encode_utf16().collect::<Vec<_>>();
                        let _ = AppendMenuW(
                            menu,
                            MF_STRING | MF_GRAYED,
                            0,
                            windows::core::PCWSTR(status.as_ptr()),
                        );
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, windows::core::PCWSTR::null());
                        if AppendMenuW(
                            menu,
                            MF_STRING,
                            MENU_SETTINGS,
                            windows::core::PCWSTR(settings.as_ptr()),
                        )
                        .is_ok()
                            && let Ok(point) = mouse::cursor_position()
                        {
                            let _ = SetForegroundWindow(hwnd);
                            let selected = TrackPopupMenu(
                                menu,
                                TPM_RETURNCMD,
                                point.x,
                                point.y,
                                None,
                                hwnd,
                                None,
                            )
                            .0 as usize;
                            if selected == MENU_SETTINGS {
                                overlay.open_settings();
                            }
                        }
                        let _ = DestroyMenu(menu);
                    }
                    return LRESULT(0);
                }
                WM_CLOSE => {
                    windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd).ok();
                    return LRESULT(0);
                }
                WM_DESTROY => {
                    hotkey::unregister(hwnd);
                    PostQuitMessage(0);
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_position_stays_inside_the_monitor_at_the_left_edge() {
        let bounds = windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };

        assert_eq!(clamp_bubble_position(-160, 200, bounds), (0, 200));
    }

    #[test]
    fn bubble_position_respects_negative_origin_monitor_bounds() {
        let bounds = windows::Win32::Foundation::RECT {
            left: -1920,
            top: -200,
            right: 0,
            bottom: 880,
        };

        assert_eq!(clamp_bubble_position(-2080, -250, bounds), (-1920, -200));
    }

    #[test]
    fn hover_lookup_without_a_word_does_not_show_an_error_bubble() {
        assert!(hover_error_is_silent(&LookupError::Ocr(
            ocr::OcrError::NoWordFound
        )));
        assert!(hover_error_is_silent(&LookupError::Capture(
            capture::CaptureError::MonitorNotFound
        )));
        assert!(!hover_error_is_silent(&LookupError::Ocr(
            ocr::OcrError::MissingLanguagePack
        )));
    }

    #[test]
    fn formats_active_mode_indicator_summary() {
        assert_eq!(
            format_status_summary(true, TranslationMode::GoogleOffline, OcrEngineMode::RapidOcr),
            "Hover ON | Google | RapidOCR"
        );
        assert_eq!(
            format_status_summary(false, TranslationMode::Argos, OcrEngineMode::Windows),
            "Hover OFF | Argos | WinOCR"
        );
    }
}
