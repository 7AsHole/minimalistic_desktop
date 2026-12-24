use windows::{
    core::w,
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
};

pub fn tray() -> Option<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None).ok() }
}

#[allow(dead_code)]
pub fn hide() {
    if let Some(hwnd) = tray() {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_HIDE);
            }
        }
    }
}

pub fn restore() {
    // A previous forced shutdown can leave the taskbar hidden before startup.
    // Queue a show even if a pending hide hasn't reached Explorer yet.
    for _ in 0..12 {
        if let Some(hwnd) = tray() {
            unsafe {
                let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        if tray().is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() }) {
            break;
        }
    }
}
