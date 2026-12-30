use std::ffi::OsString;

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE},
};

use crate::{
    error::AppError,
    ocr,
    overlay::{Overlay, SETTINGS_DIALOG_CLOSED_MESSAGE},
    settings, settings_dialog,
};

#[derive(Debug, Default, PartialEq, Eq)]
struct StartupOptions {
    start_hover: bool,
    open_settings_on_start: bool,
    settings_owner_hwnd: Option<usize>,
    save_ocr_debug: bool,
}

fn parse_arguments(arguments: impl Iterator<Item = OsString>) -> Result<StartupOptions, AppError> {
    let mut options = StartupOptions::default();
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        if argument == "--hover" {
            options.start_hover = true;
        } else if argument == "--settings" {
            options.open_settings_on_start = true;
        } else if argument == "--save-ocr-debug" {
            options.save_ocr_debug = true;
        } else if argument == "--settings-owner-hwnd" {
            options.settings_owner_hwnd = Some(
                arguments
                    .next()
                    .and_then(|value| value.into_string().ok())
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|value| *value != 0)
                    .ok_or(AppError::InvalidSettingsOwner)?,
            );
        }
    }

    if options.settings_owner_hwnd.is_some() && !options.open_settings_on_start {
        return Err(AppError::InvalidSettingsOwner);
    }
    Ok(options)
}

pub fn run() -> Result<(), AppError> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
    }

    let options = parse_arguments(std::env::args_os().skip(1))?;
    ocr::set_debug_dump_enabled(options.save_ocr_debug);

    if options.open_settings_on_start {
        let current_settings = settings::load()?;
        match settings_dialog::show_on_current_thread(
            &current_settings,
            options.settings_owner_hwnd,
        )? {
            Some(settings_dialog::SettingsDialogResult::Exit) => {
                if let Some(owner) = options.settings_owner_hwnd {
                    unsafe {
                        PostMessageW(
                            Some(HWND(owner as *mut core::ffi::c_void)),
                            WM_CLOSE,
                            WPARAM::default(),
                            LPARAM::default(),
                        )?;
                    }
                }
                return Ok(());
            }
            None => {}
        }
        if let Some(owner) = options.settings_owner_hwnd {
            unsafe {
                PostMessageW(
                    Some(HWND(owner as *mut core::ffi::c_void)),
                    SETTINGS_DIALOG_CLOSED_MESSAGE,
                    WPARAM::default(),
                    LPARAM::default(),
                )?;
            }
            return Ok(());
        }
    }

    let mut overlay = Overlay::create(options.start_hover)?;
    overlay.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combined_hover_and_settings_arguments() {
        let options = parse_arguments(
            ["--hover", "--settings", "--save-ocr-debug"]
                .into_iter()
                .map(OsString::from),
        )
        .unwrap();
        assert!(options.start_hover);
        assert!(options.open_settings_on_start);
        assert!(options.save_ocr_debug);
        assert_eq!(options.settings_owner_hwnd, None);
    }

    #[test]
    fn rejects_invalid_settings_owner_handles() {
        let options = ["--settings", "--settings-owner-hwnd", "0"]
            .into_iter()
            .map(OsString::from);
        assert!(matches!(
            parse_arguments(options),
            Err(AppError::InvalidSettingsOwner)
        ));
    }
}
