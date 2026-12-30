use std::{
    sync::mpsc::{self, SyncSender},
    time::Duration,
};

use thiserror::Error;
use windows::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    },
};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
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
    #[error("Could not stop the screen capture: {0}")]
    Stop(String),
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
    let item = Monitor::from_raw_hmonitor(monitor.0);
    let settings = Settings::new(
        item,
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Exclude,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        Request { crop, sender },
    );
    let control = OneFrameCapture::start_free_threaded(settings)
        .map_err(|error| CaptureError::Initialization(error.to_string()))?;

    match receiver.recv_timeout(CAPTURE_TIMEOUT) {
        Ok(frame) => {
            control
                .wait()
                .map_err(|error| CaptureError::Stop(error.to_string()))?;
            frame.map_err(CaptureError::Frame)
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            control
                .stop()
                .map_err(|error| CaptureError::Stop(error.to_string()))?;
            Err(CaptureError::Timeout)
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            control
                .wait()
                .map_err(|error| CaptureError::Stop(error.to_string()))?;
            Err(CaptureError::Frame(
                "Capture stopped without returning a frame".to_owned(),
            ))
        }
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

struct OneFrameCapture {
    request: Request,
}

impl GraphicsCaptureApiHandler for OneFrameCapture {
    type Flags = Request;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(context: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self {
            request: context.flags,
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        let result = read_crop(frame, self.request.crop);
        let _ = self.request.sender.send(result);
        control.stop();
        Ok(())
    }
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
}
