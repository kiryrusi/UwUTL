use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

pub fn cursor_position() -> windows::core::Result<Point> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point)? };
    Ok(Point {
        x: point.x,
        y: point.y,
    })
}
