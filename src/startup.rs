use std::io;

use thiserror::Error;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegSetValueExW,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "UwU";
const LEGACY_VALUE_NAME: &str = "WordBubble AI";

#[derive(Debug, Error)]
pub enum StartupError {
    #[error("Could not locate the application executable: {0}")]
    Executable(#[from] io::Error),
    #[error("Could not update Windows startup settings (registry error {0:?})")]
    Registry(WIN32_ERROR),
}

pub fn set_enabled(enabled: bool) -> Result<(), StartupError> {
    let mut key = HKEY::default();
    let subkey = RUN_KEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(subkey.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut key,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(StartupError::Registry(status));
    }

    let result = if enabled {
        let executable = std::env::current_exe()?;
        let value = format!("\"{}\"", executable.to_string_lossy());
        let mut value_utf16 = value.encode_utf16().collect::<Vec<u16>>();
        value_utf16.push(0);
        let bytes = unsafe {
            std::slice::from_raw_parts(
                value_utf16.as_ptr().cast::<u8>(),
                value_utf16.len() * std::mem::size_of::<u16>(),
            )
        };
        let name = VALUE_NAME
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let status = unsafe {
            RegSetValueExW(
                key,
                windows::core::PCWSTR(name.as_ptr()),
                None,
                REG_SZ,
                Some(bytes),
            )
        };
        if status == ERROR_SUCCESS {
            delete_value(key, LEGACY_VALUE_NAME)
        } else {
            Err(StartupError::Registry(status))
        }
    } else {
        delete_value(key, VALUE_NAME).and_then(|()| delete_value(key, LEGACY_VALUE_NAME))
    };

    let _ = unsafe { RegCloseKey(key) };
    result
}

fn delete_value(key: HKEY, name: &str) -> Result<(), StartupError> {
    let name = name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let status = unsafe { RegDeleteValueW(key, windows::core::PCWSTR(name.as_ptr())) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(StartupError::Registry(status))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn startup_value_is_quoted_for_windows() {
        let executable = r"C:\Tools\WordBubbleAI.exe";
        let value = format!("\"{}\"", executable);
        assert_eq!(value, "\"C:\\Tools\\WordBubbleAI.exe\"");
    }
}
