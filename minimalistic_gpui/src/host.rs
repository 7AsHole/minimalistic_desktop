use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::*,
};

pub struct Host {
    pub handle: isize,
    scale: f32,
    pub width: f32,
    pub height: f32,
    pub available: f32,
    shape: Option<Vec<[i32; 5]>>,
    last: Option<(i32, i32, i32, i32, bool)>,
}
impl Host {
    pub fn new(window: &Window) -> Self {
        let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).unwrap().as_raw()
        else {
            unreachable!()
        };
        let handle = raw.hwnd.get();
        unsafe {
            let hwnd = HWND(handle as _);
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
            SetWindowLongW(hwnd, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as i32);
            SetWindowLongW(hwnd, GWL_STYLE, WS_POPUP.0 as i32);
        }
        Self {
            handle,
            scale: window.scale_factor(),
            last: None,
            width: 0.,
            height: 0.,
            available: 0.,
            shape: None,
        }
    }

    pub fn screen(&self, x: f32, y: f32) -> (i32, i32) {
        let (left, top, _, _, _) = self.last.unwrap_or_default();
        (
            left + (x * self.scale).round() as i32,
            top + (y * self.scale).round() as i32,
        )
    }
    pub fn local(&self, cursor: (i32, i32)) -> (f32, f32) {
        let (x, y, _, _, _) = self.last.unwrap_or_default();
        (
            (cursor.0 - x) as f32 / self.scale,
            (cursor.1 - y) as f32 / self.scale,
        )
    }
    pub fn place(&mut self, height: f32, hidden: bool) {
        // Never reveal the whole backing surface before the first frame.
        if hidden {
            self.clip(&[]);
        }
        unsafe {
            let hwnd = HWND(self.handle as _);
            let mut area = RECT::default();
            if SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut area as *mut RECT as _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_err()
            {
                return;
            }
            let unit = |v: f32| (v * self.scale).round() as i32;
            let width = area.right - area.left - unit(16.);
            self.width = width as f32 / self.scale;
            self.available = (area.bottom - area.top) as f32 / self.scale - crate::BASE - 16.;
            self.height = height;
            let height = unit(height);
            let x = (area.left + area.right - width) / 2;
            let y = area.bottom - height - unit(4.);
            let next = (x, y, width, height, hidden);
            if self.last == Some(next) {
                return;
            }
            let visibility = if hidden {
                SWP_HIDEWINDOW
            } else {
                SWP_SHOWWINDOW
            };
            // Avoid rebuilding the swap chain on visibility changes.
            let resize = self
                .last
                .map_or(true, |(_, _, w, h, _)| (w, h) != (width, height));
            let flags = if resize { SWP_FRAMECHANGED } else { SWP_NOSIZE };
            if SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | flags | visibility,
            )
            .is_ok()
            {
                // GPUI cannot re-enter its window update while placing the bar.
                // Deliver the client size after the current update returns.
                let mut client = RECT::default();
                if resize && GetClientRect(hwnd, &mut client).is_ok() {
                    let packed = (client.right as isize) | ((client.bottom as isize) << 16);
                    let _ = PostMessageW(
                        hwnd,
                        WM_SIZE,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(packed),
                    );
                }
                self.last = Some(next);
            }
        }
    }
}

impl Host {
    // One native region per frame keeps the desktop clickable between islands.
    pub fn clip(&mut self, rects: &[[f32; 5]]) {
        use windows::Win32::Graphics::Gdi::*;
        let shape: Vec<_> = rects
            .iter()
            .map(|r| r.map(|x| (x * self.scale).round() as i32))
            .collect();
        if self.shape.as_ref() == Some(&shape) {
            return;
        }
        unsafe {
            let all = CreateRectRgn(0, 0, 0, 0);
            for &[x, y, right, bottom, d] in &shape {
                let r = CreateRoundRectRgn(x, y, right + 1, bottom + 1, d, d);
                CombineRgn(all, all, r, RGN_OR);
                let _ = DeleteObject(HGDIOBJ(r.0));
            }
            if SetWindowRgn(HWND(self.handle as _), all, false) == 0 {
                let _ = DeleteObject(HGDIOBJ(all.0));
            } else {
                self.shape = Some(shape);
            }
        }
    }
}

pub fn dismiss_input(handle: isize) -> (bool, bool, bool) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
    };
    unsafe {
        let click =
            GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0;
        let escape = GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0;
        let mut point = windows::Win32::Foundation::POINT::default();
        let outside = click && GetCursorPos(&mut point).is_ok() && {
            let hit = WindowFromPoint(point);
            hit.0 as isize != handle && !IsChild(HWND(handle as _), hit).as_bool()
        };
        (click, escape, outside)
    }
}
