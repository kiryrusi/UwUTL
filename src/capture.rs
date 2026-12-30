use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

use thiserror::Error;
use windows::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    },
};
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
};

use crate::mouse::Point;

const LOOKUP_REGION_WIDTH: i32 = 1280;
const HOVER_REGION_WIDTH: i32 = 1280;
const REGION_HEIGHT: i32 = 192;
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);
const STATIC_FALLBACK_WAIT: Duration = Duration::from_millis(45);
const MIN_CAPTURE_INTERVAL: Duration = Duration::from_millis(50);
const CACHE_REFRESH_INTERVAL: Duration = Duration::from_millis(80);
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

type CaptureHandlerError = Box<dyn std::error::Error + Send + Sync>;

static PERSISTENT_SESSION: OnceLock<Mutex<Option<PersistentSession>>> = OnceLock::new();

#[derive(Debug)]
pub struct CapturedRegion {
    pub width: u32,
    pub height: u32,
    pub screen_left: i32,
    pub screen_top: i32,
    pub cursor_x: u32,
    pub cursor_y: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Crop {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
    screen_left: i32,
    screen_top: i32,
    cursor_x: u32,
    cursor_y: u32,
}

#[derive(Clone)]
struct Request {
    crop: Crop,
    sender: SyncSender<Result<CapturedRegion, String>>,
}

struct CachedFullFrame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    captured_at: Instant,
}

struct SharedCaptureState {
    pending: Mutex<Option<Request>>,
    latest_frame: Mutex<Option<CachedFullFrame>>,
    last_used_at: Mutex<Instant>,
    closed: AtomicBool,
}

impl SharedCaptureState {
    fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            latest_frame: Mutex::new(None),
            last_used_at: Mutex::new(Instant::now()),
            closed: AtomicBool::new(false),
        }
    }

    fn touch(&self) {
        if let Ok(mut last_used) = self.last_used_at.lock() {
            *last_used = Instant::now();
        }
    }

    fn is_idle(&self, now: Instant) -> bool {
        self.last_used_at
            .lock()
            .is_ok_and(|last_used| now.saturating_duration_since(*last_used) >= SESSION_IDLE_TIMEOUT)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    fn mark_closed(&self) {
        self.closed.store(true, Ordering::Relaxed);
        if let Ok(mut pending) = self.pending.lock() {
            pending.take();
        }
    }

    fn crop_from_cached(&self, crop: Crop) -> Option<CapturedRegion> {
        let guard = self.latest_frame.lock().ok()?;
        let frame = guard.as_ref()?;
        crop_from_full_frame(&frame.rgba, frame.width, frame.height, crop).ok()
    }
}

struct PersistentSession {
    monitor: isize,
    state: Arc<SharedCaptureState>,
    control: Option<CaptureControl<PersistentCapture, CaptureHandlerError>>,
}

impl PersistentSession {
    fn start(monitor: HMONITOR) -> Result<Self, CaptureError> {
        let state = Arc::new(SharedCaptureState::new());
        let item = Monitor::from_raw_hmonitor(monitor.0);
        let settings = Settings::new(
            item,
            CursorCaptureSettings::WithoutCursor,
            DrawBorderSettings::WithoutBorder,
            SecondaryWindowSettings::Exclude,
            MinimumUpdateIntervalSettings::Custom(MIN_CAPTURE_INTERVAL),
            DirtyRegionSettings::Default,
            ColorFormat::Rgba8,
            Arc::clone(&state),
        );
        let control = PersistentCapture::start_free_threaded(settings)
            .map_err(|error| CaptureError::Initialization(error.to_string()))?;
        Ok(Self {
            monitor: monitor.0 as isize,
            state,
            control: Some(control),
        })
    }

    fn is_alive_for(&self, monitor: HMONITOR) -> bool {
        self.monitor == monitor.0 as isize && !self.state.is_closed()
    }
}

impl Drop for PersistentSession {
    fn drop(&mut self) {
        self.state.mark_closed();
        if let Some(control) = self.control.take() {
            let _ = control.stop();
        }
    }
}

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("Could not identify the monitor at the cursor")]
    MonitorNotFound,
    #[error("Could not read the monitor bounds")]
    MonitorBounds,
    #[error("Capture item initialization failed: {0}")]
    Initialization(String),
    #[error("Timed out waiting for the first screen frame")]
    Timeout,
    #[error("Could not read the captured region: {0}")]
    Frame(String),
}

pub fn capture_around(cursor: Point) -> Result<CapturedRegion, CaptureError> {
    capture_around_with_width(cursor, LOOKUP_REGION_WIDTH)
}

pub fn capture_around_for_hover(cursor: Point) -> Result<CapturedRegion, CaptureError> {
    capture_around_with_width(cursor, HOVER_REGION_WIDTH)
}

fn capture_around_with_width(
    cursor: Point,
    region_width: i32,
) -> Result<CapturedRegion, CaptureError> {
    let (monitor, bounds) = monitor_for_point(cursor)?;
    let crop = crop_for_monitor_with_width(cursor, bounds, region_width)?;

    let (sender, receiver) = mpsc::sync_channel(1);
    let state = {
        let slot = PERSISTENT_SESSION.get_or_init(|| Mutex::new(None));
        let mut session_guard = slot
            .lock()
            .map_err(|_| CaptureError::Initialization("Capture session state is unavailable".to_owned()))?;
        if session_guard
            .as_ref()
            .is_none_or(|session| !session.is_alive_for(monitor))
        {
            *session_guard = Some(PersistentSession::start(monitor)?);
        }
        let Some(session) = session_guard.as_ref() else {
            return Err(CaptureError::Initialization(
                "Capture session could not be created".to_owned(),
            ));
        };
        session.state.touch();
        if let Ok(mut pending) = session.state.pending.lock() {
            *pending = Some(Request { crop, sender });
        }
        Arc::clone(&session.state)
    };

    let has_cached = state
        .latest_frame
        .lock()
        .is_ok_and(|frame| frame.is_some());
    let wait = if has_cached {
        STATIC_FALLBACK_WAIT
    } else {
        CAPTURE_TIMEOUT
    };

    match receiver.recv_timeout(wait) {
        Ok(frame) => frame.map_err(CaptureError::Frame),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            if let Ok(mut pending) = state.pending.lock() {
                pending.take();
            }
            if let Some(region) = state.crop_from_cached(crop) {
                return Ok(region);
            }
            reset_session_if_same(&state);
            Err(CaptureError::Timeout)
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            if let Some(region) = state.crop_from_cached(crop) {
                return Ok(region);
            }
            reset_session_if_same(&state);
            Err(CaptureError::Frame(
                "Capture stopped without returning a frame".to_owned(),
            ))
        }
    }
}

fn reset_session_if_same(state: &Arc<SharedCaptureState>) {
    let slot = PERSISTENT_SESSION.get_or_init(|| Mutex::new(None));
    if let Ok(mut session_guard) = slot.lock()
        && session_guard
            .as_ref()
            .is_some_and(|session| Arc::ptr_eq(&session.state, state))
    {
        *session_guard = None;
    }
}

pub fn monitor_bounds(cursor: Point) -> Result<RECT, CaptureError> {
    monitor_for_point(cursor).map(|(_, bounds)| bounds)
}

fn monitor_for_point(cursor: Point) -> Result<(HMONITOR, RECT), CaptureError> {
    let monitor = unsafe {
        MonitorFromPoint(
            POINT {
                x: cursor.x,
                y: cursor.y,
            },
            MONITOR_DEFAULTTONEAREST,
        )
    };
    if monitor.is_invalid() {
        return Err(CaptureError::MonitorNotFound);
    }

    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        return Err(CaptureError::MonitorBounds);
    }

    Ok((monitor, info.rcMonitor))
}

fn crop_for_monitor_with_width(
    cursor: Point,
    bounds: RECT,
    region_width: i32,
) -> Result<Crop, CaptureError> {
    let monitor_width = bounds.right - bounds.left;
    let monitor_height = bounds.bottom - bounds.top;
    if monitor_width <= 0 || monitor_height <= 0 {
        return Err(CaptureError::MonitorBounds);
    }

    let width = region_width.min(monitor_width);
    let height = REGION_HEIGHT.min(monitor_height);
    let cursor_x = cursor.x.clamp(bounds.left, bounds.right - 1);
    let cursor_y = cursor.y.clamp(bounds.top, bounds.bottom - 1);
    let screen_left = (cursor_x - width / 2).clamp(bounds.left, bounds.right - width);
    let screen_top = (cursor_y - height / 2).clamp(bounds.top, bounds.bottom - height);
    Ok(Crop {
        left: u32::try_from(screen_left - bounds.left).map_err(|_| CaptureError::MonitorBounds)?,
        top: u32::try_from(screen_top - bounds.top).map_err(|_| CaptureError::MonitorBounds)?,
        right: u32::try_from(screen_left - bounds.left + width)
            .map_err(|_| CaptureError::MonitorBounds)?,
        bottom: u32::try_from(screen_top - bounds.top + height)
            .map_err(|_| CaptureError::MonitorBounds)?,
        screen_left,
        screen_top,
        cursor_x: u32::try_from(cursor_x - screen_left).map_err(|_| CaptureError::MonitorBounds)?,
        cursor_y: u32::try_from(cursor_y - screen_top).map_err(|_| CaptureError::MonitorBounds)?,
    })
}

struct PersistentCapture {
    state: Arc<SharedCaptureState>,
}

impl GraphicsCaptureApiHandler for PersistentCapture {
    type Flags = Arc<SharedCaptureState>;
    type Error = CaptureHandlerError;

    fn new(context: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self {
            state: context.flags,
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        let now = Instant::now();
        let pending = self
            .state
            .pending
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());

        if let Some(request) = pending {
            let result = read_crop(frame, request.crop);
            let _ = request.sender.send(result);
        } else if self.state.is_idle(now) {
            self.state.mark_closed();
            control.stop();
            return Ok(());
        }

        let should_refresh = self.state.latest_frame.lock().is_ok_and(|cached| {
            cached.as_ref().is_none_or(|existing| {
                now.saturating_duration_since(existing.captured_at) >= CACHE_REFRESH_INTERVAL
            })
        });
        if should_refresh {
            update_cached_full_frame(&self.state, frame, now);
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        self.state.mark_closed();
        Ok(())
    }
}

fn update_cached_full_frame(state: &SharedCaptureState, frame: &mut Frame, now: Instant) {
    let width = frame.width();
    let height = frame.height();
    let Ok(buffer) = frame.buffer() else {
        return;
    };
    let mut compact = Vec::new();
    let src = buffer.as_nopadding_buffer(&mut compact);
    let expected = width as usize * height as usize * 4;
    if src.len() != expected {
        return;
    }
    if let Ok(mut slot) = state.latest_frame.lock() {
        let entry = slot.get_or_insert_with(|| CachedFullFrame {
            width,
            height,
            rgba: Vec::with_capacity(expected),
            captured_at: now,
        });
        entry.width = width;
        entry.height = height;
        entry.captured_at = now;
        entry.rgba.clear();
        entry.rgba.extend_from_slice(src);
    }
}

fn crop_from_full_frame(
    full_rgba: &[u8],
    full_width: u32,
    full_height: u32,
    crop: Crop,
) -> Result<CapturedRegion, String> {
    if crop.right > full_width || crop.bottom > full_height {
        return Err("Cursor crop is outside the cached monitor frame".to_owned());
    }
    let width = crop.right - crop.left;
    let height = crop.bottom - crop.top;
    let row_bytes = width as usize * 4;
    let full_stride = full_width as usize * 4;
    let mut rgba = Vec::with_capacity(row_bytes * height as usize);
    for y in crop.top..crop.bottom {
        let start = y as usize * full_stride + crop.left as usize * 4;
        let end = start + row_bytes;
        let slice = full_rgba
            .get(start..end)
            .ok_or_else(|| "Cached frame buffer is too small".to_owned())?;
        rgba.extend_from_slice(slice);
    }
    Ok(CapturedRegion {
        width,
        height,
        screen_left: crop.screen_left,
        screen_top: crop.screen_top,
        cursor_x: crop.cursor_x,
        cursor_y: crop.cursor_y,
        rgba,
    })
}

fn read_crop(frame: &mut Frame, crop: Crop) -> Result<CapturedRegion, String> {
    if crop.right > frame.width() || crop.bottom > frame.height() {
        return Err("Cursor crop is outside the captured monitor frame".to_owned());
    }
    let width = crop.right - crop.left;
    let height = crop.bottom - crop.top;
    let buffer = frame
        .buffer_crop(crop.left, crop.top, crop.right, crop.bottom)
        .map_err(|error| error.to_string())?;
    let mut compact = Vec::new();
    let rgba = buffer.as_nopadding_buffer(&mut compact).to_vec();
    Ok(CapturedRegion {
        width,
        height,
        screen_left: crop.screen_left,
        screen_top: crop.screen_top,
        cursor_x: crop.cursor_x,
        cursor_y: crop.cursor_y,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_coordinates_are_relative_to_negative_origin_monitor() {
        let crop = crop_for_monitor_with_width(
            Point { x: -1900, y: 8 },
            RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1080,
            },
            LOOKUP_REGION_WIDTH,
        )
        .unwrap();

        assert_eq!((crop.left, crop.top), (0, 0));
        assert_eq!((crop.cursor_x, crop.cursor_y), (20, 8));
        assert_eq!((crop.right, crop.bottom), (1280, 192));
        assert_eq!((crop.screen_left, crop.screen_top), (-1920, 0));
    }

    #[test]
    fn crop_clamps_at_monitor_bottom_right_edges() {
        let crop = crop_for_monitor_with_width(
            Point { x: 1919, y: 1079 },
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            LOOKUP_REGION_WIDTH,
        )
        .unwrap();

        assert_eq!((crop.right, crop.bottom), (1920, 1080));
        assert_eq!((crop.cursor_x, crop.cursor_y), (1279, 191));
        assert_eq!((crop.screen_left, crop.screen_top), (640, 888));
    }

    #[test]
    fn hover_crop_clamps_cleanly_at_monitor_edges() {
        let crop = crop_for_monitor_with_width(
            Point { x: 1919, y: 1079 },
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            HOVER_REGION_WIDTH,
        )
        .unwrap();

        assert_eq!((crop.right, crop.bottom), (1920, 1080));
        assert_eq!((crop.cursor_x, crop.cursor_y), (1279, 191));
        assert_eq!((crop.screen_left, crop.screen_top), (640, 888));
    }

    #[test]
    fn crops_subregion_accurately_from_cached_full_frame() {
        let full_width = 4u32;
        let full_height = 3u32;
        let mut full_rgba = Vec::new();
        for y in 0..full_height {
            for x in 0..full_width {
                full_rgba.extend_from_slice(&[x as u8, y as u8, 10, 255]);
            }
        }
        let crop = Crop {
            left: 1,
            top: 1,
            right: 3,
            bottom: 3,
            screen_left: 1,
            screen_top: 1,
            cursor_x: 0,
            cursor_y: 0,
        };
        let region = crop_from_full_frame(&full_rgba, full_width, full_height, crop).unwrap();
        assert_eq!((region.width, region.height), (2, 2));
        assert_eq!(
            region.rgba,
            vec![
                1, 1, 10, 255, 2, 1, 10, 255, // row 1
                1, 2, 10, 255, 2, 2, 10, 255, // row 2
            ]
        );
    }
}
