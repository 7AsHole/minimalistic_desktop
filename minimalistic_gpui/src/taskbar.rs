use crate::tray_window::tray;
use std::{
    process::{Child, Command, Stdio},
    sync::Mutex,
};
#[cfg(test)]
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::{
    core::w,
    Win32::Foundation::{HWND, LPARAM, RECT, WPARAM},
};

static GUARD: Mutex<Option<Child>> = Mutex::new(None);

fn enabled(args: impl Iterator<Item = String>) -> bool {
    !args.into_iter().any(|s| {
        matches!(
            s.as_str(),
            "--desktop-preview" | "--smoke-test" | "--keep-taskbar"
        )
    })
}

pub fn start_guard() {
    if !enabled(std::env::args()) {
        return;
    }
    let Ok(mut exe) = std::env::current_exe() else {
        return;
    };
    exe.set_file_name("minimalistic_taskbar_restore.exe");
    // Keep the only write end of the pipe here. Windows closes it even
    // when Task Manager terminates the UI without running destructors.
    if let Ok(child) = Command::new(exe)
        .arg("--watch-dock")
        .stdin(Stdio::piped())
        .spawn()
    {
        *GUARD.lock().unwrap() = Some(child);
    }
}

pub fn refresh() {
    let mut guard = GUARD.lock().unwrap();
    let Some(child) = guard.as_mut() else { return };
    if matches!(child.try_wait(), Ok(None)) {
        crate::tray_window::hide();
    } else {
        // If the helper was closed, stop hiding the taskbar immediately.
        guard.take();
        crate::tray_window::restore();
    }
}

pub fn stop_guard() {
    if let Some(mut child) = GUARD.lock().unwrap().take() {
        drop(child.stdin.take());
        crate::tray_window::restore();
        let _ = child.wait();
    }
}

// The classic notification area owns the popup and all icon interactions.
pub fn overflow_button() -> Option<HWND> {
    unsafe {
        let area = FindWindowExW(tray()?, None, w!("TrayNotifyWnd"), None).ok()?;
        let button = FindWindowExW(area, None, w!("Button"), None).ok()?;
        (GetDlgCtrlID(button) == 1502).then_some(button)
    }
}

fn popup_origin(anchor: (i32, i32), right: i32, size: (i32, i32)) -> (i32, i32) {
    (
        (anchor.0 - size.0 / 2).clamp(0, (right - size.0).max(0)),
        (anchor.1 - size.1).max(0),
    )
}

pub fn overflow_visible() -> bool {
    unsafe {
        FindWindowW(w!("NotifyIconOverflowWindow"), None)
            .is_ok_and(|h| IsWindowVisible(h).as_bool())
    }
}

pub fn toggle_overflow(anchor: (i32, i32), right: i32) {
    let Some(button) = overflow_button() else {
        return;
    };
    unsafe {
        // Bound the wait in case Explorer is busy. Resolve handles again after
        // every click because Explorer may recreate its overflow window.
        if SendMessageTimeoutW(
            button,
            BM_CLICK,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            180,
            None,
        )
        .0 == 0
        {
            return;
        }
        let Ok(popup) = FindWindowW(w!("NotifyIconOverflowWindow"), None) else {
            return;
        };
        let mut rect = RECT::default();
        if !IsWindowVisible(popup).as_bool() || GetWindowRect(popup, &mut rect).is_err() {
            return;
        }
        let (x, y) = popup_origin(
            anchor,
            right,
            (rect.right - rect.left, rect.bottom - rect.top),
        );
        let _ = SetWindowPos(
            popup,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let _ = SetForegroundWindow(popup);
    }
}

#[test]
fn overflow_above_dock_and_inside_screen() {
    assert_eq!(popup_origin((1090, 708), 1358, (120, 120)), (1030, 588));
    assert_eq!(popup_origin((950, 500), 1000, (250, 180)), (750, 320));
    assert_eq!(popup_origin((50, 90), 800, (200, 160)), (0, 0));
}

// Search can own keyboard focus while Start is displayed. Cache the shell
// window and check its compositor visibility without polling process paths.
#[derive(Default)]
pub struct StartMenu {
    window: Option<(HWND, u32)>,
    retry: Option<std::time::Instant>,
}
impl StartMenu {
    fn find(&mut self) -> Option<(HWND, u32)> {
        unsafe {
            if let Some((hwnd, pid)) = self.window {
                let mut current = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut current));
                if current == pid {
                    return self.window;
                }
                self.window = None;
            }
            let now = std::time::Instant::now();
            if self.retry.is_some_and(|t| now < t) {
                return None;
            }
            self.retry = Some(now + std::time::Duration::from_millis(600));
            let mut after = HWND::default();
            while let Ok(hwnd) = FindWindowExW(None, after, w!("Windows.UI.Core.CoreWindow"), None)
            {
                after = hwnd;
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if crate::winsys::exe_of_pid(pid)
                    .is_some_and(|p| p.to_lowercase().ends_with("startmenuexperiencehost.exe"))
                {
                    self.window = Some((hwnd, pid));
                    self.retry = None;
                    break;
                }
            }
            self.window
        }
    }
    pub fn visible(&mut self) -> bool {
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
        let Some((hwnd, _)) = self.find() else {
            return false;
        };
        let mut cloaked = 0u32;
        unsafe {
            IsWindowVisible(hwnd).as_bool()
                && DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
                .is_ok()
                && cloaked == 0
        }
    }
}

#[cfg(test)]
fn open_start() {
    // Tap Win on click release. Never release a modifier held by the user.
    unsafe {
        if [VK_LWIN, VK_RWIN, VK_CONTROL, VK_MENU, VK_SHIFT]
            .iter()
            .any(|k| GetAsyncKeyState(k.0 as i32) < 0)
        {
            return;
        }
        let keys = [
            KEYEVENTF_EXTENDEDKEY,
            KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
        ]
        .map(|flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        });
        SendInput(&keys, std::mem::size_of::<INPUT>() as i32);
    }
}

#[test]
fn only_real_docks_hide_taskbar() {
    for flag in ["--desktop-preview", "--smoke-test", "--keep-taskbar"] {
        assert!(!enabled(["dock".into(), flag.into()].into_iter()));
    }
    assert!(enabled(["dock".into()].into_iter()));
    assert!(enabled(["dock".into(), "--dock-only".into()].into_iter()));
}

#[test]
#[ignore = "briefly hides the primary taskbar and toggles Start"]
fn start_with_hidden_taskbar() {
    use std::{thread::sleep, time::Duration};
    let wait = || sleep(Duration::from_millis(100));
    let visible = || unsafe { IsWindowVisible(tray().unwrap()).as_bool() };
    let mut menu = StartMenu::default();
    let mut start_open = || menu.visible();
    assert!(visible() && !start_open());
    let (tx, rx) = async_channel::unbounded();
    let (cmd, _commands) = std::sync::mpsc::channel();
    crate::autohide::watch(tx, 1., false, cmd);
    let revealed = |expected: bool| {
        for _ in 0..20 {
            while let Ok(event) = rx.try_recv() {
                if let crate::service::Event::Reveal(value) = event {
                    if value == expected {
                        return true;
                    }
                }
            }
            wait();
        }
        false
    };
    {
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                crate::tray_window::restore();
            }
        }
        let _restore = Restore;
        crate::tray_window::hide();
        for _ in 0..10 {
            if !visible() {
                break;
            }
            wait();
        }
        assert!(!visible());
        open_start();
        for _ in 0..25 {
            if start_open() {
                break;
            }
            wait();
        }
        assert!(start_open(), "Start did not appear");
        for _ in 0..5 {
            crate::tray_window::hide();
            wait();
        }
        let stayed = start_open() && !visible() && revealed(true);
        if start_open() {
            open_start();
        }
        assert!(
            stayed,
            "Expected both Start and the dock with the taskbar hidden"
        );
        assert!(revealed(false), "Dock did not hide when Start closed");
    }
    for _ in 0..15 {
        if visible() && !start_open() {
            break;
        }
        wait();
    }
    assert!(visible() && !start_open());
}
