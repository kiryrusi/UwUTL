use std::mem::size_of;

use windows::Win32::{
    Foundation::HWND,
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::{HICON, IDI_APPLICATION, LoadIconW},
    },
};

pub const TRAY_CALLBACK: u32 = 0x8001;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

impl Tray {
    pub fn add(hwnd: HWND) -> windows::core::Result<Self> {
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION)? };
        let tray = Self { hwnd, icon };
        tray.notify(NIM_ADD, "UwU")?;
        Ok(tray)
    }

    pub fn set_tooltip(&self, text: &str) -> windows::core::Result<()> {
        self.notify(NIM_MODIFY, text)
    }

    fn notify(
        &self,
        message: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE,
        tooltip_text: &str,
    ) -> windows::core::Result<()> {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY_CALLBACK,
            hIcon: self.icon,
            ..Default::default()
        };
        let max_len = data.szTip.len().saturating_sub(1);
        let mut tooltip: Vec<u16> = tooltip_text.encode_utf16().take(max_len).collect();
        tooltip.push(0);
        data.szTip[..tooltip.len()].copy_from_slice(&tooltip);
        unsafe { Shell_NotifyIconW(message, &data).ok() }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.notify(NIM_DELETE, "UwU");
    }
}
