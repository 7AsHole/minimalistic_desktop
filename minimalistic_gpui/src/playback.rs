use crate::service::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};
use windows::Win32::{
    Foundation::HWND,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const SHORTCUTS: [(VIRTUAL_KEY, &str); 3] = [
    (VK_OEM_COMMA, "previous"),
    (VK_OEM_PERIOD, "next"),
    (VK_SPACE, "toggle"),
];

// The dock never takes keyboard focus. Reserve these keys only during a
// reveal, and never while editing a network name or password.
static READY: AtomicBool = AtomicBool::new(false);
pub fn set_ready(visible: bool, spotify: bool, editing: bool) {
    READY.store(visible && spotify && !editing, Ordering::Relaxed);
}

#[derive(Default)]
pub struct PlaybackKeys {
    active: bool,
    registered: [bool; 3],
}
impl PlaybackKeys {
    // Registration and WM_HOTKEY delivery both belong to the edge watcher.
    pub fn update(&mut self, hovering: bool, commands: &Sender<Command>) {
        let enabled = hovering && READY.load(Ordering::Relaxed);
        if !enabled && !self.active {
            return;
        }
        unsafe {
            if enabled != self.active {
                for (id, (key, _)) in SHORTCUTS.iter().enumerate() {
                    if enabled {
                        self.registered[id] =
                            RegisterHotKey(HWND::default(), id as i32, MOD_NOREPEAT, key.0.into())
                                .is_ok();
                    } else if self.registered[id] {
                        let _ = UnregisterHotKey(HWND::default(), id as i32);
                        self.registered[id] = false;
                    }
                }
                self.active = enabled;
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, HWND::default(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool()
            {
                if let Some(&(_, action)) = SHORTCUTS.get(msg.wParam.0) {
                    if enabled && self.registered[msg.wParam.0] {
                        let _ = commands.send(Command::Playback(action));
                    }
                }
            }
        }
    }
}
#[test]
fn playback_only_during_music_reveal() {
    for (visible, spotify, editing, want) in [
        (false, true, false, false),
        (true, false, false, false),
        (true, true, true, false),
        (true, true, false, true),
    ] {
        set_ready(visible, spotify, editing);
        assert_eq!(READY.load(Ordering::Relaxed), want);
    }
    set_ready(false, false, false);
    assert_eq!(SHORTCUTS.map(|(_, s)| s), ["previous", "next", "toggle"]);
}
#[test]
#[ignore = "briefly registers the three playback keys on Windows"]
fn windows_shortcut_routing() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut keys = PlaybackKeys::default();
    set_ready(true, true, false);
    keys.update(true, &tx);
    let registered = keys.registered;
    for id in 0..3 {
        unsafe {
            PostThreadMessageW(
                windows::Win32::System::Threading::GetCurrentThreadId(),
                WM_HOTKEY,
                windows::Win32::Foundation::WPARAM(id),
                windows::Win32::Foundation::LPARAM(0),
            )
            .unwrap();
        }
    }
    keys.update(true, &tx);
    keys.update(false, &tx);
    assert_eq!(registered, [true; 3]);
    assert_eq!(keys.registered, [false; 3]);
    for expected in ["previous", "next", "toggle"] {
        assert!(matches!(rx.try_recv(),Ok(Command::Playback(action)) if action==expected));
    }
}
