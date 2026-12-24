use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::*,
    UI::{
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};
// Desktop stays at the bottom even after clicking a control.
unsafe extern "system" fn bottom(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING && l.0 != 0 {
        let p = &mut *(l.0 as *mut WINDOWPOS);
        if !p.flags.contains(SWP_NOZORDER) {
            p.hwndInsertAfter = HWND_BOTTOM;
        }
    }
    DefSubclassProc(h, msg, w, l)
}
pub fn place(window: &Window, preview: bool) -> isize {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).unwrap().as_raw()
    else {
        unreachable!()
    };
    let id = raw.hwnd.get();
    unsafe {
        let h = HWND(id as _);
        let _ = SetWindowTextW(h, windows::core::w!("MinimalisticDesktop"));
        SetWindowLongW(h, GWL_STYLE, WS_POPUP.0 as i32);
        SetWindowLongW(
            h,
            GWL_EXSTYLE,
            ((GetWindowLongW(h, GWL_EXSTYLE) as u32 | WS_EX_TOOLWINDOW.0)
                & !(WS_EX_APPWINDOW.0 | WS_EX_NOACTIVATE.0)) as i32,
        );
        if !preview {
            let _ = SetWindowSubclass(h, Some(bottom), 850, 0);
        }
        let (w, hgt) = crate::winsys::screen_size();
        let _ = SetWindowPos(
            h,
            if preview { HWND_TOP } else { HWND_BOTTOM },
            0,
            0,
            w,
            hgt,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = PostMessageW(
            h,
            WM_SIZE,
            WPARAM(0),
            LPARAM(w as isize | ((hgt as isize) << 16)),
        );
    }
    id
}
pub fn covered(id: isize) -> bool {
    unsafe {
        let hwnd = HWND(id as _);
        if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return true;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return false;
        }
        for x in [1, 5, 9] {
            for y in [1, 5, 9] {
                if WindowFromPoint(POINT {
                    x: r.left + (r.right - r.left) * x / 10,
                    y: r.top + (r.bottom - r.top) * y / 10,
                }) == hwnd
                {
                    return false;
                }
            }
        }
        true
    }
}
