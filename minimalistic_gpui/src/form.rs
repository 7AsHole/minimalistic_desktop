use crate::{
    host::Host,
    wifi::{Join, Network, Secret, Security},
};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        UI::{
            Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_SHIFT},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};

pub enum Input {
    Navigate(u16),
    Changed,
    Next,
    Submit,
}
fn search_navigation(key: u16, empty: bool, editing: bool) -> bool {
    match key {
        8 => empty,
        37 | 39 => !editing,
        27 | 33 | 34 | 38 | 40 => true,
        _ => false,
    }
}

#[test]
fn search_arrows_with_text() {
    for key in 37..=40 {
        assert!(search_navigation(key, false, false));
    }
    for key in [37, 39] {
        assert!(!search_navigation(key, false, true));
    }
    assert!(!search_navigation(8, false, false));
    assert!(search_navigation(8, true, false));
}

// Forward edit notifications only. Password characters stay in the native field.
unsafe extern "system" fn edit(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    is_search: usize,
    data: usize,
) -> LRESULT {
    let tx = &*(data as *const async_channel::Sender<Input>);
    if msg == WM_KEYDOWN && is_search != 0 {
        let key = w.0 as u16;
        let editing = matches!(key, 37 | 39)
            && (GetKeyState(VK_CONTROL.0 as i32) < 0 || GetKeyState(VK_SHIFT.0 as i32) < 0);
        if search_navigation(key, key == 8 && GetWindowTextLengthW(h) == 0, editing) {
            if (key != 8 && key != 27) || l.0 & (1 << 30) == 0 {
                let _ = tx.try_send(Input::Navigate(key));
            }
            return LRESULT(0);
        }
    }
    if msg == WM_CHAR && matches!(w.0, 9 | 13) {
        let _ = tx.try_send(if w.0 == 9 { Input::Next } else { Input::Submit });
        return LRESULT(0);
    }
    if matches!(
        msg,
        WM_CHAR
            | WM_KEYDOWN
            | WM_SETTEXT
            | WM_PASTE
            | WM_CLEAR
            | WM_CUT
            | WM_UNDO
            | WM_SETFOCUS
            | WM_KILLFOCUS
    ) {
        let _ = tx.try_send(Input::Changed);
    }
    DefSubclassProc(h, msg, w, l)
}
// Keep native text editing and password masking scoped to this panel.
pub struct Form {
    search: bool,
    tx: Box<async_channel::Sender<Input>>,
    parent: HWND,
    previous: HWND,
    name: Option<HWND>,
    pass: Option<HWND>,
    pub network: Option<Network>,
    pub security: Security,
    pub remember: bool,
    pub note: String,
}
impl Form {
    pub fn new(
        host: &Host,
        network: Option<Network>,
        tx: async_channel::Sender<Input>,
    ) -> windows::core::Result<Self> {
        Self::create(host, network, tx, false)
    }
    pub fn search(host: &Host, tx: async_channel::Sender<Input>) -> windows::core::Result<Self> {
        Self::create(host, None, tx, true)
    }
    pub fn query(&self) -> String {
        let mut text = [0u16; 66];
        let n = unsafe { GetWindowTextW(self.name.unwrap(), &mut text) } as usize;
        String::from_utf16_lossy(&text[..n])
    }
    pub fn clear_query(&self) {
        unsafe {
            let _ = SetWindowTextW(self.name.unwrap(), w!(""));
        }
    }
    fn create(
        host: &Host,
        network: Option<Network>,
        tx: async_channel::Sender<Input>,
        search: bool,
    ) -> windows::core::Result<Self> {
        unsafe {
            let parent = HWND(host.handle as _);
            let security = network.as_ref().map_or(Security::Wpa2, |n| n.security);
            let mut f = Self {
                search,
                tx: Box::new(tx),
                parent,
                previous: GetForegroundWindow(),
                name: None,
                pass: None,
                network,
                security,
                remember: false,
                note: String::new(),
            };
            SetWindowLongW(
                parent,
                GWL_EXSTYLE,
                GetWindowLongW(parent, GWL_EXSTYLE) & !(WS_EX_NOACTIVATE.0 as i32),
            );
            // GPUI owns the swap chain. Render the label and masked length in GPUI
            // and keep the native keyboard targets outside the visible region.
            let field = |password: bool| -> windows::core::Result<HWND> {
                let style = ES_AUTOHSCROLL | if password { ES_PASSWORD } else { 0 };
                let h = CreateWindowExW(
                    WS_EX_NOPARENTNOTIFY,
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD | WS_TABSTOP | WS_VISIBLE | WINDOW_STYLE(style as u32),
                    -2,
                    -2,
                    1,
                    1,
                    parent,
                    None,
                    None,
                    None,
                )?;
                if !SetWindowSubclass(h, Some(edit), search as usize, &*f.tx as *const _ as usize)
                    .as_bool()
                {
                    let _ = DestroyWindow(h);
                    return Err(windows::core::Error::from_win32());
                }
                SendMessageW(
                    h,
                    0xc5,
                    WPARAM(if password || search { 65 } else { 33 }),
                    LPARAM(0),
                ); // EM_SETLIMITTEXT
                Ok(h)
            };
            if f.network.is_none() {
                f.name = Some(field(false)?);
            }
            if !search && security != Security::Open {
                f.pass = Some(field(true)?);
            }
            if let Some(first) = f.name.or(f.pass) {
                let _ = SetForegroundWindow(parent);
                let _ = SetFocus(first);
            }
            Ok(f)
        }
    }
    pub fn set_security(&mut self, s: Security) {
        self.security = s;
        self.note.clear();
        if let Some(h) = self.pass {
            unsafe {
                let _ = ShowWindow(
                    h,
                    if s == Security::Open {
                        SW_HIDE
                    } else {
                        SW_SHOWNA
                    },
                );
            }
        }
    }
    pub fn focus_field(&self, password: bool) {
        if let Some(h) = if password { self.pass } else { self.name } {
            unsafe {
                let _ = SetForegroundWindow(self.parent);
                let _ = SetFocus(h);
            }
        }
    }
    pub fn display(&self, password: bool) -> (String, bool) {
        let Some(h) = (if password { self.pass } else { self.name }) else {
            return (String::new(), false);
        };
        unsafe {
            let focus = windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() == h;
            let mut buf = [0u16; 66];
            let value = if password {
                "•".repeat(GetWindowTextLengthW(h) as usize)
            } else {
                let n = GetWindowTextW(h, &mut buf) as usize;
                String::from_utf16_lossy(&buf[..n])
            };
            let sel = SendMessageW(h, 0xb0, WPARAM(0), LPARAM(0)).0 as usize;
            let start = sel & 65535;
            let end = sel >> 16;
            let mut shown = String::new();
            let mut pos = 0;
            for c in value.chars() {
                if focus && pos == start {
                    shown.push(if start == end { '│' } else { '[' });
                }
                if focus && start != end && pos == end {
                    shown.push(']');
                }
                shown.push(c);
                pos += c.len_utf16();
            }
            if focus && pos == end {
                shown.push(if start == end { '│' } else { ']' });
            }
            (shown, focus)
        }
    }
    pub fn next(&self) {
        self.focus_field(self.security != Security::Open && !self.display(true).1);
    }
    pub fn entry(&self) -> Join {
        let read = |h: HWND| {
            let mut v = Secret(vec![0; 66]);
            let len = unsafe { GetWindowTextW(h, &mut v.0) } as usize;
            v.0.truncate(len);
            v
        };
        let name = if let Some(h) = self.name {
            String::from_utf16_lossy(&read(h).0)
        } else {
            self.network.as_ref().unwrap().name.clone()
        };
        let password = if self.security == Security::Open {
            Secret(vec![])
        } else {
            read(self.pass.unwrap())
        };
        Join {
            selected: self.network.clone(),
            name,
            password,
            security: self.security,
            remember: self.remember,
        }
    }
}
impl Drop for Form {
    fn drop(&mut self) {
        unsafe {
            for h in [self.name, self.pass].into_iter().flatten() {
                let _ = RemoveWindowSubclass(h, Some(edit), self.search as usize);
                let _ = SetWindowTextW(h, w!(""));
                let _ = DestroyWindow(h);
            }

            SetWindowLongW(
                self.parent,
                GWL_EXSTYLE,
                GetWindowLongW(self.parent, GWL_EXSTYLE) | WS_EX_NOACTIVATE.0 as i32,
            );
            if GetForegroundWindow() == self.parent && self.previous != self.parent {
                let _ = SetForegroundWindow(self.previous);
            }
        }
    }
}
