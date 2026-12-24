//! Leave Win-down and every chord in the normal Windows input stream.
//! Only a clean tap gets a masked release and a local Start message.
use std::cell::Cell;
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub const TOGGLE: u32 = WM_APP + 41;
const MARK: usize = 0x4d44574b;

#[derive(Default, Clone, Copy)]
struct Tap {
    held: u8,
    solo: bool,
}
impl Tap {
    fn update(&mut self, key: VIRTUAL_KEY, up: bool, modified: bool) -> bool {
        let bit = match key {
            VK_LWIN => 1,
            VK_RWIN => 2,
            _ => {
                self.solo = false;
                return false;
            }
        };
        if up {
            let tap = self.solo && self.held == bit && !modified;
            self.held &= !bit;
            self.solo = false;
            return tap;
        }
        if self.held & bit == 0 {
            self.solo = self.held == 0 && !modified;
            self.held |= bit;
        }
        false
    }
}
thread_local! {static TAP:Cell<Tap>=Cell::new(Tap::default());}

unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let event = &*(l.0 as *const KBDLLHOOKSTRUCT);
        if event.dwExtraInfo != MARK {
            let key = VIRTUAL_KEY(event.vkCode as u16);
            let up = event.flags.contains(LLKHF_UP);
            let mut state = TAP.get();
            let win = matches!(key, VK_LWIN | VK_RWIN);
            let down = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) < 0;
            if win && !up && !down(VK_LWIN) && !down(VK_RWIN) {
                // A release can be lost on a secure desktop transition (Win+L).
                state = Tap::default();
            }
            let modified = win
                && [
                    VK_CONTROL, VK_MENU, VK_SHIFT, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON,
                ]
                .into_iter()
                .any(down);
            let tap = state.update(key, up, modified);
            TAP.set(state);
            if tap {
                // An unassigned VK marks Win as used for Explorer. Keep the
                // release in the same batch so no other input can intervene.
                let mask = VIRTUAL_KEY(0xe8);
                let inputs = [
                    (mask, KEYBD_EVENT_FLAGS(0)),
                    (mask, KEYEVENTF_KEYUP),
                    (key, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
                ]
                .map(|(vk, flags)| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: vk,
                            dwFlags: flags,
                            dwExtraInfo: MARK,
                            ..Default::default()
                        },
                    },
                });
                if SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) == 3 {
                    let _ = PostThreadMessageW(GetCurrentThreadId(), TOGGLE, WPARAM(0), LPARAM(0));
                    return LRESULT(1);
                }
                // If Windows disallows injection, always pass the real release.
            }
        }
    }
    CallNextHookEx(None, code, w, l)
}
pub fn install() -> windows::core::Result<HHOOK> {
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), None, 0) }
}
#[test]
fn only_solo_releases_toggle() {
    for win in [VK_LWIN, VK_RWIN] {
        let mut t = Tap::default();
        assert!(!t.update(win, true, false));
        assert!(!t.update(win, false, false));
        assert!(!t.update(win, false, false));
        assert!(t.update(win, true, false));
        assert!(!t.update(win, false, true));
        assert!(!t.update(win, true, false));
        for other in [VK_R, VK_E, VK_D, VK_TAB, VK_SHIFT, VK_SPACE, VK_LEFT] {
            assert!(!t.update(win, false, false));
            assert!(!t.update(other, false, false));
            assert!(!t.update(other, true, false));
            assert!(!t.update(win, false, false));
            assert!(!t.update(win, true, false));
        }
    }
}
