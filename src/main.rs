#![windows_subsystem = "windows"]
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(not(windows))]
compile_error!("UwU currently supports Windows only.");

mod cache;
mod capture;
mod config;
mod credentials;
mod database;
mod error;
mod gemini;
mod google_offline;
mod hotkey;
mod hover;
mod modern_ui;
mod mouse;
mod ocr;
mod offline;
mod overlay;
mod performance;
mod settings;
mod settings_dialog;
mod startup;
mod translation;
mod tray;
mod vocabulary;
mod word_detection;

fn main() {
    if let Err(error) = config::run() {
        let message = format!("{error}\0").encode_utf16().collect::<Vec<_>>();
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                None,
                windows::core::PCWSTR(message.as_ptr()),
                windows::core::w!("UwU"),
                windows::Win32::UI::WindowsAndMessaging::MB_OK
                    | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
            );
        }
    }
}
