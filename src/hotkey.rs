use thiserror::Error;
use windows::Win32::{
    Foundation::HWND,
    UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey, VK_Q,
    },
};

pub const LOOKUP_HOTKEY_ID: i32 = 1;
pub const SAVE_HOTKEY_ID: i32 = 2;
pub const HOVER_HOTKEY_ID: i32 = 3;
const VK_ESCAPE_VALUE: u32 = 0x1B;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HotkeyBinding {
    pub modifiers: u32,
    pub virtual_key: u32,
}

impl HotkeyBinding {
    pub fn default_lookup() -> Self {
        Self {
            modifiers: MOD_ALT.0,
            virtual_key: u32::from(VK_Q.0),
        }
    }

    pub fn default_save() -> Self {
        parse_binding("Alt+S").expect("Alt+S is a valid default hotkey")
    }

    pub fn default_hover() -> Self {
        parse_binding("Alt+W").expect("Alt+W is a valid default hotkey")
    }

    pub fn parse(value: &str) -> Result<Self, HotkeyParseError> {
        parse_binding(value)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum HotkeyParseError {
    #[error("A hotkey must include a modifier and one supported key")]
    Invalid,
}

#[derive(Debug, Error)]
pub enum HotkeyUpdateError {
    #[error("The saved hotkey configuration is invalid")]
    Invalid,
    #[error("The requested hotkey is already registered by another application")]
    Conflict,
    #[error("Could not unregister the previous hotkey")]
    Unregister,
    #[error("Could not restore the previous hotkey")]
    Restore,
}

pub fn parse_binding(value: &str) -> Result<HotkeyBinding, HotkeyParseError> {
    let mut modifiers = 0;
    let mut virtual_key = None;
    for token in value.split('+').map(str::trim) {
        if token.is_empty() {
            return Err(HotkeyParseError::Invalid);
        }
        let upper = token.to_ascii_uppercase();
        let modifier = match upper.as_str() {
            "ALT" => Some(MOD_ALT.0),
            "CTRL" | "CONTROL" => Some(MOD_CONTROL.0),
            "SHIFT" => Some(MOD_SHIFT.0),
            "WIN" | "WINDOWS" => Some(MOD_WIN.0),
            _ => None,
        };
        if let Some(modifier) = modifier {
            if modifiers & modifier != 0 {
                return Err(HotkeyParseError::Invalid);
            }
            modifiers |= modifier;
        } else if virtual_key.replace(parse_key(&upper)?).is_some() {
            return Err(HotkeyParseError::Invalid);
        }
    }

    let virtual_key = virtual_key.ok_or(HotkeyParseError::Invalid)?;
    if modifiers == 0 || virtual_key == VK_ESCAPE_VALUE {
        return Err(HotkeyParseError::Invalid);
    }
    Ok(HotkeyBinding {
        modifiers,
        virtual_key,
    })
}

pub fn format_binding(binding: HotkeyBinding) -> String {
    let mut parts = Vec::new();
    if binding.modifiers & MOD_ALT.0 != 0 {
        parts.push("Alt".to_owned());
    }
    if binding.modifiers & MOD_CONTROL.0 != 0 {
        parts.push("Ctrl".to_owned());
    }
    if binding.modifiers & MOD_SHIFT.0 != 0 {
        parts.push("Shift".to_owned());
    }
    if binding.modifiers & MOD_WIN.0 != 0 {
        parts.push("Win".to_owned());
    }
    parts.push(format_key(binding.virtual_key));
    parts.join("+")
}

pub fn register(hwnd: HWND, id: i32, binding: HotkeyBinding) -> windows::core::Result<()> {
    unsafe {
        RegisterHotKey(
            Some(hwnd),
            id,
            windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS(binding.modifiers),
            binding.virtual_key,
        )
    }
}

pub fn replace(
    hwnd: HWND,
    id: i32,
    previous: HotkeyBinding,
    next: HotkeyBinding,
) -> Result<(), HotkeyUpdateError> {
    if previous == next {
        return Ok(());
    }
    unsafe { UnregisterHotKey(Some(hwnd), id) }.map_err(|_| HotkeyUpdateError::Unregister)?;
    if register(hwnd, id, next).is_ok() {
        return Ok(());
    }
    if register(hwnd, id, previous).is_err() {
        return Err(HotkeyUpdateError::Restore);
    }
    Err(HotkeyUpdateError::Conflict)
}

pub fn replace_all(
    hwnd: HWND,
    previous: [HotkeyBinding; 3],
    next: [HotkeyBinding; 3],
    registered: [bool; 3],
) -> Result<[bool; 3], HotkeyUpdateError> {
    let ids = [LOOKUP_HOTKEY_ID, SAVE_HOTKEY_ID, HOVER_HOTKEY_ID];
    let mut current_registration = registered;
    let mut changed = Vec::new();
    for index in 0..ids.len() {
        if previous[index] == next[index] {
            continue;
        }
        let result = if registered[index] {
            replace(hwnd, ids[index], previous[index], next[index])
        } else {
            register(hwnd, ids[index], next[index]).map_err(|_| HotkeyUpdateError::Conflict)
        };
        if let Err(error) = result {
            for rollback_index in changed.into_iter().rev() {
                let rollback = if registered[rollback_index] {
                    replace(
                        hwnd,
                        ids[rollback_index],
                        next[rollback_index],
                        previous[rollback_index],
                    )
                } else {
                    unsafe { UnregisterHotKey(Some(hwnd), ids[rollback_index]) }
                        .map_err(|_| HotkeyUpdateError::Restore)
                };
                if rollback.is_err() {
                    return Err(HotkeyUpdateError::Restore);
                }
                current_registration[rollback_index] = registered[rollback_index];
            }
            return Err(error);
        }
        current_registration[index] = true;
        changed.push(index);
    }
    Ok(current_registration)
}

pub fn unregister(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), LOOKUP_HOTKEY_ID);
        let _ = UnregisterHotKey(Some(hwnd), SAVE_HOTKEY_ID);
        let _ = UnregisterHotKey(Some(hwnd), HOVER_HOTKEY_ID);
    }
}

fn parse_key(key: &str) -> Result<u32, HotkeyParseError> {
    if key.len() == 1 {
        let byte = key.as_bytes()[0];
        if byte.is_ascii_alphanumeric() {
            return Ok(byte as u32);
        }
    }
    if let Some(number) = key
        .strip_prefix('F')
        .and_then(|value| value.parse::<u32>().ok())
        && (1..=24).contains(&number)
    {
        return Ok(0x70 + number - 1);
    }
    let key = match key {
        "BACKSPACE" => 0x08,
        "TAB" => 0x09,
        "ENTER" | "RETURN" => 0x0D,
        "SPACE" => 0x20,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        "END" => 0x23,
        "HOME" => 0x24,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "INSERT" => 0x2D,
        "DELETE" => 0x2E,
        _ => return Err(HotkeyParseError::Invalid),
    };
    Ok(key)
}

fn format_key(key: u32) -> String {
    if (u32::from(b'A')..=u32::from(b'Z')).contains(&key)
        || (u32::from(b'0')..=u32::from(b'9')).contains(&key)
    {
        return char::from_u32(key).unwrap_or('?').to_string();
    }
    if (0x70..=0x87).contains(&key) {
        return format!("F{}", key - 0x70 + 1);
    }
    match key {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x20 => "Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Insert",
        0x2E => "Delete",
        other => return format!("VK-{other:02X}"),
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_configurable_modifier_combinations() {
        let binding = parse_binding("Ctrl+Shift+F8").unwrap();
        assert_eq!(
            binding,
            HotkeyBinding {
                modifiers: MOD_CONTROL.0 | MOD_SHIFT.0,
                virtual_key: 0x77,
            }
        );
        assert_eq!(format_binding(binding), "Ctrl+Shift+F8");
        assert_eq!(
            parse_binding("Alt+Q").unwrap(),
            HotkeyBinding::default_lookup()
        );
        assert_eq!(
            parse_binding("Alt+S").unwrap(),
            HotkeyBinding::default_save()
        );
        assert_eq!(
            parse_binding("Alt+W").unwrap(),
            HotkeyBinding::default_hover()
        );
    }

    #[test]
    fn rejects_escape_missing_modifiers_and_ambiguous_keys() {
        assert!(parse_binding("Alt+Esc").is_err());
        assert!(parse_binding("Q").is_err());
        assert!(parse_binding("Alt+Q+W").is_err());
    }
}
