//! ウィンドウの外にあるマウスの位置。

use winit::{dpi::PhysicalPosition, window::Window};

/// ウィンドウの中身の左上から測った位置。OS から調べられなければ `None`。
#[cfg(windows)]
pub fn position_from(window: &Window) -> Option<PhysicalPosition<f64>> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

    let origin = window.inner_position().ok()?;
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: `point` は書き込める `POINT` を指す。
    let is_known = unsafe { GetCursorPos(&mut point) } != 0;
    is_known.then(|| PhysicalPosition::new(f64::from(point.x - origin.x), f64::from(point.y - origin.y)))
}

#[cfg(not(windows))]
pub fn position_from(_window: &Window) -> Option<PhysicalPosition<f64>> {
    None
}
