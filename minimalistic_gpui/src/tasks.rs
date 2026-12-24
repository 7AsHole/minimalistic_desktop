use crate::{apps, winsys};
use gpui::RenderImage;
use std::{collections::HashMap, path::Path, sync::Arc};
use windows::Win32::{
    Foundation::{BOOL, HWND, LPARAM},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    UI::WindowsAndMessaging::*,
};

#[derive(Clone, PartialEq)]
pub struct Item {
    pub path: String,
    pub name: String,
    pub hwnd: isize,
    pub windows: Vec<isize>,
    pub active: bool,
}

pub type Icons = HashMap<String, Option<Arc<RenderImage>>>;

pub fn icon(path: &str) -> Option<Arc<RenderImage>> {
    let (side, mut pixels) = large_icon(path)
        .or_else(|| winsys::icon_rgba(path).map(|data| (winsys::ICON_PX as u32, data)))?;
    for p in pixels.chunks_exact_mut(4) {
        // GPUI stores BGRA pixels.
        p.swap(0, 2);
    }

    let frame = image::Frame::new(image::RgbaImage::from_raw(side, side, pixels)?);
    Some(Arc::new(RenderImage::new(vec![frame])))
}

fn app_window(style: u32, cloaked: u32, class: &str) -> bool {
    cloaked == 0
        && style & WS_EX_TOOLWINDOW.0 == 0
        && (style & WS_EX_NOACTIVATE.0 == 0 || style & WS_EX_APPWINDOW.0 != 0)
        && !matches!(
            class,
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Composition.DesktopWindowContentBridge"
                | "NotifyIconOverflowWindow"
                | "MultitaskingViewFrame"
                | "TaskListThumbnailWnd"
                | "tooltips_class32"
        )
}

fn shell_component(exe: &str) -> bool {
    matches!(
        exe,
        "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "textinputhost.exe"
            | "searchapp.exe"
            | "searchui.exe"
            | "sihost.exe"
            | "shellhost.exe"
            | "lockapp.exe"
            | "widgets.exe"
            | "widgetservice.exe"
    )
}

#[test]
fn app_windows_exclude_hidden_shell_surfaces() {
    assert!(app_window(0, 0, "CabinetWClass"));
    assert!(app_window(0, 0, "ApplicationFrameWindow"));
    assert!(app_window(0, 0, "Windows.UI.Core.CoreWindow"));
    for flag in [1, 2, 4, 6] {
        assert!(!app_window(0, flag, "ApplicationFrameWindow"));
    }
    assert!(!app_window(WS_EX_TOOLWINDOW.0, 0, "Popup"));
    assert!(!app_window(WS_EX_NOACTIVATE.0, 0, "Overlay"));
    assert!(app_window(WS_EX_NOACTIVATE.0 | WS_EX_APPWINDOW.0, 0, "App"));
    assert!(!app_window(0, 0, "WorkerW"));
    assert!(shell_component("textinputhost.exe"));
    assert!(!shell_component("explorer.exe"));
    assert!(!shell_component("systemsettings.exe"));
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn check_live_dock_windows() {
    let mut handles: Vec<(u32, isize)> = Vec::new();
    unsafe {
        EnumWindows(Some(collect), LPARAM(&mut handles as *mut _ as isize)).unwrap();
    }
    let mut minimized = 0;
    for (pid, id) in &handles {
        let hwnd = HWND(*id as _);
        let mut cloak = 0u32;
        unsafe {
            DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloak as *mut u32).cast(), 4).unwrap();
            assert_eq!(cloak, 0);
            minimized += usize::from(IsIconic(hwnd).as_bool());
        }
        assert_ne!(*pid, std::process::id());
    }
    println!(
        "{} eligible windows including {minimized} minimized",
        handles.len()
    );
}

unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool()
        || GetWindowTextLengthW(hwnd) == 0
        || GetWindow(hwnd, GW_OWNER).is_ok()
        || hwnd == GetShellWindow()
    {
        return BOOL(1);
    }
    // WS_VISIBLE can stay set on suspended UWP frames and shell flyouts.
    // Ordinary minimized windows remain eligible. Fall back to style checks
    // when DWM cannot report the cloak state.
    let mut cloak = 0u32;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        (&mut cloak as *mut u32).cast(),
        std::mem::size_of::<u32>() as u32,
    );
    let mut class = [0u16; 128];
    let n = GetClassNameW(hwnd, &mut class) as usize;
    if !app_window(
        GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
        cloak,
        &String::from_utf16_lossy(&class[..n]),
    ) {
        return BOOL(1);
    }
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != std::process::id() {
        let out = &mut *(data.0 as *mut Vec<(u32, isize)>);
        out.push((pid, hwnd.0 as isize));
    }
    BOOL(1)
}

pub fn scan() -> Vec<Item> {
    let mut rows = Vec::new();
    let pins = if std::env::var_os("MD_PINS").is_some() {
        apps::load_pins()
    } else {
        std::fs::read(crate::desktop::layout::file("pins.json"))
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_else(apps::load_pins)
    };
    for app in apps::pinned_items(&pins, &[]) {
        rows.push(Item {
            path: app.path,
            name: app.name,
            hwnd: 0,
            windows: Vec::new(),
            active: false,
        });
    }
    let mut handles: Vec<(u32, isize)> = vec![];
    let active = unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut handles as *mut _ as isize));
        GetForegroundWindow().0 as isize
    };
    let pins = rows.len();
    let mut lookup = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        lookup.insert(apps::resolve_exe_name(&row.path), i);
    }
    for (pid, hwnd) in handles {
        let Some(path) = winsys::exe_of_pid(pid) else {
            continue;
        };
        let name = Path::new(&path)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let exe = format!("{}.exe", name.to_lowercase());
        if shell_component(&exe) {
            continue;
        }
        if let Some(&i) = lookup.get(&exe) {
            rows[i].windows.push(hwnd);
            if rows[i].hwnd == 0 || hwnd == active {
                rows[i].hwnd = hwnd;
                rows[i].active = hwnd == active;
            }
        } else {
            lookup.insert(exe, rows.len());
            rows.push(Item {
                path,
                name,
                windows: vec![hwnd],
                hwnd,
                active: hwnd == active,
            });
        }
    }
    // EnumWindows follows Z order. Keep cards stable when focus changes.
    for item in &mut rows {
        item.windows.sort_unstable();
    }
    rows[pins..].sort_by_cached_key(|a| a.name.to_lowercase());
    rows
}

pub fn title(source: isize) -> String {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(HWND(source as _), &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

pub fn click(item: &Item, new: bool) {
    let hwnd = HWND(item.hwnd as _);
    unsafe {
        if new || !IsWindow(hwnd).as_bool() {
            let path = item.path.clone();
            winsys::spawn_com(move || winsys::launch(&path));
        } else if GetForegroundWindow() == hwnd {
            let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
        } else {
            activate(item.hwnd);
        }
    }
}

pub fn activate(source: isize) {
    let hwnd = HWND(source as _);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn request_close(source: isize) {
    use windows::Win32::Foundation::WPARAM;
    let hwnd = HWND(source as _);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            // Let the window handle unsaved changes and close cancellation.
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

// Ask the shell for a bitmap for high-DPI displays, once per path.
fn large_icon(path: &str) -> Option<(u32, Vec<u8>)> {
    use windows::{
        core::HSTRING,
        Win32::{Foundation::SIZE, Graphics::Gdi::*, UI::Shell::*},
    };
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bmp = factory
            .GetImage(SIZE { cx: 48, cy: 48 }, SIIGBF_ICONONLY)
            .ok()?;
        let mut info = BITMAP::default();
        let read = GetObjectW(
            HGDIOBJ(bmp.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut info as *mut _ as _),
        );
        let n = info.bmWidth;
        let result = if read > 0 && n == info.bmHeight && (40..=256).contains(&n) {
            let mut data = vec![0u8; (n * n * 4) as usize];
            let mut format = BITMAPINFO::default();
            format.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: n,
                biHeight: -n,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let dc = CreateCompatibleDC(HDC::default());
            let lines = GetDIBits(
                dc,
                bmp,
                0,
                n as u32,
                Some(data.as_mut_ptr() as _),
                &mut format,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            for p in data.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            (lines == n && data.chunks_exact(4).any(|p| p[3] > 0)).then_some((n as u32, data))
        } else {
            None
        };
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        result
    }
}
