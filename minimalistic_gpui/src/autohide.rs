use crate::{service::Event, winsys};
use std::{
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};

mod idle;
const DELAY: Duration = Duration::from_millis(350);

#[derive(Default)]
struct Reveal {
    visible: bool,
    away: Option<Instant>,
    start_open: bool,
    wait_for_exit: bool,
}

impl Reveal {
    fn sync(
        &mut self,
        now: Instant,
        start_open: bool,
        blocked: bool,
        edge: bool,
        keep: bool,
    ) -> Option<bool> {
        let closed = self.start_open && !start_open;
        self.start_open = start_open;
        if closed {
            self.wait_for_exit = edge;
        }
        if !edge {
            self.wait_for_exit = false;
        }
        if start_open {
            return self.update(now, true, true);
        }
        if blocked || closed {
            self.away = None;
            return std::mem::take(&mut self.visible).then_some(false);
        }
        self.update(now, edge && !self.wait_for_exit, keep)
    }
    // The taskbar can sit between the physical edge and our islands. Crossing
    // this strip keeps the dock open but cannot reveal a hidden dock.
    fn update(&mut self, now: Instant, edge: bool, strip: bool) -> Option<bool> {
        let old = self.visible;
        if edge || (self.visible && strip) {
            self.away = None;
            self.visible = true;
        } else if self.visible && now.duration_since(*self.away.get_or_insert(now)) >= DELAY {
            self.visible = false;
            self.away = None;
        }
        (old != self.visible).then_some(self.visible)
    }
}

fn zone((x, y): (i32, i32), (w, h): (i32, i32), top: i32, narrow: bool) -> (bool, bool) {
    let primary = (0..w).contains(&x) && (0..h).contains(&y);
    (
        primary && y >= h - if narrow { 2 } else { 5 },
        primary && y >= top,
    )
}

// Compare the client area with the physical primary display. A normal
// maximized window can have invisible resize borders beyond the screen.
fn blocks_dock(rect: RECT, (w, h): (i32, i32), style: u32) -> bool {
    let on_primary = rect.right > 0 && rect.bottom > 0 && rect.left < w && rect.top < h;
    let fullscreen = rect.left <= 0 && rect.top <= 0 && rect.right >= w && rect.bottom >= h;
    let borderless = style & (WS_CAPTION.0 | WS_THICKFRAME.0) == 0;
    // Maximized Explorer can extend its client area into the resize border
    // and cover every pixel when the taskbar is hidden.
    let framed_maximized = style & WS_MAXIMIZE.0 != 0
        && style & WS_CAPTION.0 == WS_CAPTION.0
        && style & WS_THICKFRAME.0 != 0;
    on_primary && (borderless || (fullscreen && !framed_maximized))
}

fn foreground(size: (i32, i32)) -> (bool, bool) {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return (false, false);
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return (false, false);
        }
        // The companion desktop overlay is intentionally borderless.
        let mut title = [0u16; 48];
        let len = GetWindowTextW(hwnd, &mut title) as usize;
        if title[..len]
            .iter()
            .copied()
            .eq("MinimalisticDesktop".encode_utf16())
        {
            return (false, false);
        }
        let mut class = [0u16; 96];
        let n = GetClassNameW(hwnd, &mut class);
        if matches!(
            String::from_utf16_lossy(&class[..n as usize]).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return (false, false);
        }
        let mut rect = RECT::default();
        let mut origin = windows::Win32::Foundation::POINT::default();
        if GetClientRect(hwnd, &mut rect).is_ok()
            && windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut origin).as_bool()
        {
            rect.left += origin.x;
            rect.right += origin.x;
            rect.top += origin.y;
            rect.bottom += origin.y;
        } else if GetWindowRect(hwnd, &mut rect).is_err() {
            return (false, false);
        }
        (
            blocks_dock(rect, size, GetWindowLongW(hwnd, GWL_STYLE) as u32),
            IsZoomed(hwnd).as_bool(),
        )
    }
}

#[test]
fn maximized_explorer_with_hidden_taskbar_allows_reveal() {
    let client = RECT {
        left: 0,
        top: -8,
        right: 1366,
        bottom: 768,
    };
    assert!(!blocks_dock(client, (1366, 768), 0x15cf0000));
    assert!(blocks_dock(client, (1366, 768), WS_POPUP.0 | WS_MAXIMIZE.0));
}

#[test]
fn suppress_fullscreen_and_borderless_on_primary() {
    let size = (1920, 1080);
    let full = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let normal = WS_CAPTION.0 | WS_THICKFRAME.0;
    assert!(blocks_dock(full, size, normal));
    assert!(blocks_dock(full, size, WS_POPUP.0 | WS_MAXIMIZE.0));
    let work = RECT {
        top: 30,
        bottom: 1040,
        ..full
    };
    assert!(!blocks_dock(work, size, normal | WS_MAXIMIZE.0));
    assert!(blocks_dock(work, size, WS_POPUP.0));
    assert!(!blocks_dock(
        RECT {
            left: 1920,
            right: 3840,
            ..full
        },
        size,
        WS_POPUP.0
    ));
}
pub fn watch(
    events: async_channel::Sender<Event>,
    scale: f32,
    smoke: bool,
    commands: std::sync::mpsc::Sender<crate::service::Command>,
) {
    thread::spawn(move || {
        let start = Instant::now();
        let mut reveal = Reveal::default();
        let mut idle = if smoke { None } else { idle::IdleWake::new() };
        let mut previous = None;
        let mut stationary_since = start;
        let mut menu = crate::taskbar::StartMenu::default();
        let mut start_open = false;
        let mut top = 0;
        let mut last_cursor = None;
        let mut next = start;
        let mut keys = crate::playback::PlaybackKeys::default();
        let mut size = winsys::screen_size();
        while !events.is_closed() {
            let now = Instant::now();
            let cursor = winsys::cursor_pos();
            if previous != Some(cursor) {
                previous = Some(cursor);
                stationary_since = now;
            }
            if now >= next {
                crate::taskbar::refresh();
                size = winsys::screen_size();
                let mut area = RECT::default();
                unsafe {
                    let ok = SystemParametersInfoW(
                        SPI_GETWORKAREA,
                        0,
                        Some(&mut area as *mut RECT as _),
                        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                    )
                    .is_ok();
                    top = if ok { area.bottom } else { size.1 }
                        - ((crate::dock::HEIGHT + 4.) * scale).round() as i32;
                }
                next = now + Duration::from_millis(300);
                if !reveal.visible {
                    start_open = !smoke && menu.visible();
                }
            }
            // Solo Win is event-driven. Only poll native Start at full rate while revealed.
            if reveal.visible {
                start_open = !smoke && menu.visible();
            }
            // Explorer's overflow popup is borderless. Let it hold a dock
            // that is already open, without making it an edge trigger.
            let tray_open = !smoke && reveal.visible && crate::taskbar::overflow_visible();
            // Check immediately on entry so a recently focused game cannot leak a reveal.
            let (blocked, narrow) = if !smoke
                && !start_open
                && !tray_open
                && (reveal.visible || zone(cursor, size, top, false).0)
            {
                foreground(size)
            } else {
                (false, false)
            };
            let (edge, strip) = if smoke {
                // Drive the real reveal timer without moving the user's cursor.
                let t = now.duration_since(start).as_secs();
                (t == 2, (2..6).contains(&t))
            } else if blocked {
                (false, false)
            } else {
                zone(cursor, size, top, narrow)
            };
            let over_preview = reveal.visible && !strip && crate::preview::contains(cursor);
            let change = reveal.sync(
                now,
                start_open,
                blocked,
                edge,
                strip || over_preview || tray_open,
            );
            keys.update(
                !smoke && !start_open && !tray_open && reveal.visible && strip,
                &commands,
            );
            if let Some(visible) = change {
                if events.send_blocking(Event::Reveal(visible)).is_err() {
                    break;
                }
            }
            // Clipped islands don't always receive a mouse-leave event.
            let pointer = (!smoke && reveal.visible).then_some(cursor);
            if pointer != last_cursor {
                last_cursor = pointer;
                if let Some(pos) = pointer {
                    let _ = events.send_blocking(Event::Pointer(pos));
                }
            }
            if let Some(wake) = &mut idle {
                if !reveal.visible
                    && !zone(cursor, size, top, false).0
                    && now.duration_since(stationary_since) >= Duration::from_millis(750)
                {
                    match wake.wait(cursor, next.saturating_duration_since(Instant::now())) {
                        idle::Wake::Timeout => continue,
                        idle::Wake::Input => {
                            // Handle movement immediately, then stay on the fast path during a burst.
                            stationary_since = Instant::now();
                            continue;
                        }
                        idle::Wake::Unavailable => idle = None,
                    }
                } else {
                    wake.disarm();
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
}

#[test]
fn start_holds_dock_until_dismissed() {
    let mut r = Reveal::default();
    let now = Instant::now();
    assert_eq!(r.sync(now, true, true, false, false), Some(true));
    assert_eq!(r.sync(now + DELAY * 2, true, false, false, false), None);
    assert!(r.visible);
    assert_eq!(
        r.sync(now + DELAY * 3, false, false, false, false),
        Some(false)
    );
}
#[test]
fn start_from_dock_needs_fresh_edge_after_close() {
    let mut r = Reveal::default();
    let now = Instant::now();
    assert_eq!(r.sync(now, false, false, true, true), Some(true));
    assert_eq!(r.sync(now, true, false, false, true), None);
    assert_eq!(r.sync(now, false, false, true, true), Some(false));
    assert_eq!(r.sync(now, false, false, true, true), None);
    assert_eq!(r.sync(now, false, false, false, false), None);
    assert_eq!(r.sync(now, false, false, true, true), Some(true));
    assert_eq!(r.sync(now, false, true, false, false), Some(false));
}
#[test]
#[ignore = "opens the native tray popup briefly"]
fn native_tray_holds_dock() {
    use crate::taskbar::{overflow_button, overflow_visible, toggle_overflow};
    assert!(overflow_button().is_some() && !overflow_visible());
    struct Close;
    impl Drop for Close {
        fn drop(&mut self) {
            if overflow_visible() {
                toggle_overflow((0, 0), 0);
            }
        }
    }
    let _close = Close;
    let mut reveal = Reveal::default();
    let t = Instant::now();
    reveal.sync(t, false, false, true, true);
    toggle_overflow((900, 640), 1200);
    for n in 1..=12 {
        thread::sleep(Duration::from_millis(60));
        let tray = overflow_visible();
        assert!(tray);
        assert_eq!(
            reveal.sync(t + Duration::from_millis(n * 60), false, false, false, tray),
            None
        );
        assert!(reveal.visible);
    }
    drop(_close);
    thread::sleep(Duration::from_millis(250));
    assert!(!overflow_visible());
    let now = Instant::now();
    reveal.sync(now, false, false, false, false);
    assert_eq!(
        reveal.sync(now + DELAY, false, false, false, false),
        Some(false)
    );
}
#[test]
fn tray_holds_open_until_it_closes() {
    let mut r = Reveal::default();
    let t = Instant::now();
    assert_eq!(r.sync(t, false, false, true, true), Some(true));
    assert_eq!(r.sync(t + DELAY * 4, false, false, false, true), None);
    assert!(r.visible);
    assert_eq!(r.sync(t + DELAY * 5, false, false, false, false), None);
    assert_eq!(
        r.sync(t + DELAY * 6, false, false, false, false),
        Some(false)
    );
}
#[test]
fn only_edge_reveals_and_leave_has_grace() {
    let now = Instant::now();
    let mut r = Reveal::default();
    assert_eq!(r.update(now, false, true), None);
    assert_eq!(r.update(now, true, true), Some(true));
    assert_eq!(r.update(now, false, false), None);
    assert_eq!(
        r.update(now + Duration::from_millis(349), false, false),
        None
    );
    assert_eq!(r.update(now + DELAY, false, true), None);
    assert_eq!(r.update(now + DELAY, false, false), None);
    assert_eq!(r.update(now + DELAY * 2, false, false), Some(false));
}
#[test]
fn edge_is_on_primary_monitor() {
    let check = |x, y, narrow| zone((x, y), (1366, 768), 676, narrow);
    assert_eq!(check(0, 763, false), (true, true));
    assert_eq!(check(0, 763, true), (false, true));
    assert_eq!(check(1365, 766, true), (true, true));
    assert_eq!(check(1366, 767, false), (false, false));
    assert_eq!(check(5, 768, false), (false, false));
    assert_eq!(check(25, 690, false), (false, true));
}
