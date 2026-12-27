//! Let a stationary, hidden dock wait until its next shell check. A mouse
//! notification wakes it immediately. No packets are read or forwarded.
use std::{mem::size_of, time::Duration};
use windows::{
    core::w,
    Win32::{
        Foundation::{HWND, WAIT_FAILED},
        UI::{
            Input::{
                GetRegisteredRawInputDevices, RegisterRawInputDevices, RAWINPUTDEVICE,
                RIDEV_INPUTSINK, RIDEV_REMOVE,
            },
            WindowsAndMessaging::*,
        },
    },
};

fn wait_ms(timeout: Duration) -> u32 {
    timeout.as_nanos().div_ceil(1_000_000).max(1) as u32
}

#[test]
fn never_spin_before_deadline() {
    assert_eq!(wait_ms(Duration::ZERO), 1);
    assert_eq!(wait_ms(Duration::from_micros(299_750)), 300);
    assert_eq!(wait_ms(Duration::from_millis(300)), 300);
}

pub(super) enum Wake {
    Timeout,
    Input,
    Unavailable,
}

const DEVICE_SIZE: u32 = size_of::<RAWINPUTDEVICE>() as u32;

pub(super) struct IdleWake {
    window: HWND,
    armed: bool,
}

impl IdleWake {
    pub(super) fn new() -> Option<Self> {
        unsafe {
            // Keep the existing polling path for remote and touch input.
            if GetSystemMetrics(SM_REMOTESESSION) != 0 || GetSystemMetrics(SM_DIGITIZER) != 0 {
                return None;
            }
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                None,
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                None,
                None,
            )
            .ok()?;
            Some(Self {
                window,
                armed: false,
            })
        }
    }

    fn arm(&mut self) -> bool {
        if self.armed {
            return true;
        }
        unsafe {
            // Windows allows a single target per device class per process.
            // Never replace a registration owned by GPUI or another component.
            let mut count = 0;
            if GetRegisteredRawInputDevices(None, &mut count, DEVICE_SIZE) != 0 || count != 0 {
                return false;
            }
            let mouse = RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 2,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: self.window,
            };
            self.armed = RegisterRawInputDevices(&[mouse], DEVICE_SIZE).is_ok();
            self.armed
        }
    }

    pub(super) fn disarm(&mut self) {
        if !self.armed {
            return;
        }
        unsafe {
            let remove = RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 2,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: HWND::default(),
            };
            if RegisterRawInputDevices(&[remove], DEVICE_SIZE).is_ok() {
                self.armed = false;
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, self.window, WM_INPUT, WM_INPUT, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }

    pub(super) fn wait(&mut self, cursor: (i32, i32), timeout: Duration) -> Wake {
        if !self.arm() {
            return Wake::Unavailable;
        }
        // Close the race between the last cursor sample and registration.
        if crate::winsys::cursor_pos() != cursor {
            self.disarm();
            return Wake::Input;
        }
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(None, wait_ms(timeout), QS_RAWINPUT, MWMO_INPUTAVAILABLE)
        };
        if result == windows::Win32::Foundation::WAIT_TIMEOUT {
            return Wake::Timeout;
        }
        self.disarm();
        if result == WAIT_FAILED {
            Wake::Unavailable
        } else {
            Wake::Input
        }
    }
}

impl Drop for IdleWake {
    fn drop(&mut self) {
        self.disarm();
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}
