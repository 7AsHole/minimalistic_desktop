//! Thin wrappers over Win32 / COM. Port of sysinfo.py + the Win32 bits of
//! statusbar.py and running_apps.py.
//!
//! Every function here may block (COM, subprocess), so call them from a worker
//! thread, never from the UI thread. `spawn_com` does that and initialises COM.

use std::collections::{BTreeMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use windows::core::{w, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, AudioSessionStateExpired, EDataFlow, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_ALT, MOD_NOREPEAT};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, SetWindowPos,
    ShowWindow, GWL_STYLE, HWND_TOPMOST, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE, SW_SHOWNORMAL, WM_HOTKEY, WS_CAPTION, WS_THICKFRAME,
};

const NO_WINDOW: u32 = 0x0800_0000; // CREATE_NO_WINDOW

// ---------------------------------------------------------------- threading

pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

pub fn spawn_com(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe { windows::Win32::System::Com::CoUninitialize() }
            }
        }
        let _apartment = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .is_ok().then(|| Apartment);
        f();
    });
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn basename_lower(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|f| f.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

// ------------------------------------------------------------------- audio

fn endpoint_volume(flow: EDataFlow) -> windows::core::Result<IAudioEndpointVolume> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(flow, eConsole)?;
        dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
    }
}

/// (percent, muted)
pub fn get_volume() -> Option<(u32, bool)> {
    let v = endpoint_volume(eRender).ok()?;
    unsafe {
        let pct = (v.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as u32;
        let muted = v.GetMute().ok()?.as_bool();
        Some((pct, muted))
    }
}

pub fn set_volume(percent: u32) {
    if let Ok(v) = endpoint_volume(eRender) {
        unsafe {
            let _ = v.SetMasterVolumeLevelScalar(percent.min(100) as f32 / 100.0, std::ptr::null());
        }
    }
}

pub fn toggle_volume_mute() {
    if let Ok(v) = endpoint_volume(eRender) {
        unsafe {
            if let Ok(m) = v.GetMute() {
                let _ = v.SetMute(BOOL::from(!m.as_bool()), std::ptr::null());
            }
        }
    }
}

/// None = no microphone.
pub fn is_mic_muted() -> Option<bool> {
    let v = endpoint_volume(eCapture).ok()?;
    unsafe { v.GetMute().ok().map(|m| m.as_bool()) }
}

pub fn toggle_mic_mute() {
    if let Ok(v) = endpoint_volume(eCapture) {
        unsafe {
            if let Ok(m) = v.GetMute() {
                let _ = v.SetMute(BOOL::from(!m.as_bool()), std::ptr::null());
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppVol {
    pub key: String,
    pub label: String,
    pub volume: f32,
}

const SYSTEM_KEY: &str = "__system__";

fn friendly_name(exe: &str) -> String {
    match exe {
        "chrome.exe" => "Google Chrome".into(),
        "msedge.exe" => "Microsoft Edge".into(),
        "firefox.exe" => "Firefox".into(),
        "brave.exe" => "Brave".into(),
        "opera.exe" => "Opera".into(),
        "opera_gx.exe" => "Opera GX".into(),
        "spotify.exe" => "Spotify".into(),
        "discord.exe" => "Discord".into(),
        "steam.exe" | "steamwebhelper.exe" => "Steam".into(),
        "vlc.exe" => "VLC".into(),
        "code.exe" => "VS Code".into(),
        other => {
            let stem = other.trim_end_matches(".exe");
            let mut c = stem.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => other.to_string(),
            }
        }
    }
}

fn key_for(pid: u32) -> (String, String) {
    if pid == 0 {
        (SYSTEM_KEY.into(), "System sounds".into())
    } else if let Some(path) = exe_of_pid(pid) {
        let exe = basename_lower(&path);
        let label = friendly_name(&exe);
        (exe, label)
    } else {
        (format!("pid-{pid}"), format!("PID {pid}"))
    }
}

fn for_each_session(mut f: impl FnMut(u32, &ISimpleAudioVolume)) {
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let Ok(dev) = en.GetDefaultAudioEndpoint(eRender, eConsole) else { return };
        let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return };
        let Ok(list) = mgr.GetSessionEnumerator() else { return };
        let count = list.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(ctl) = list.GetSession(i) else { continue };
            if let Ok(state) = ctl.GetState() {
                if state == AudioSessionStateExpired {
                    continue;
                }
            }
            let Ok(c2) = ctl.cast::<IAudioSessionControl2>() else { continue };
            let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() else { continue };
            let pid = c2.GetProcessId().unwrap_or(0);
            f(pid, &vol);
        }
    }
}

/// Audio sessions grouped per executable ("volume mixer").
pub fn list_sessions() -> Vec<AppVol> {
    let mut groups: BTreeMap<String, AppVol> = BTreeMap::new();
    for_each_session(|pid, vol| {
        let (key, label) = key_for(pid);
        let v = unsafe { vol.GetMasterVolume().unwrap_or(1.0) };
        groups.entry(key.clone()).or_insert(AppVol { key, label, volume: v });
    });
    let mut out: Vec<AppVol> = groups.into_values().collect();
    out.sort_by_key(|g| (g.key != SYSTEM_KEY, g.label.to_lowercase()));
    out
}

pub fn get_app_volume(key: &str) -> Option<f32> {
    let mut out = None;
    for_each_session(|pid, vol| {
        if out.is_none() && key_for(pid).0 == key {
            out = unsafe { vol.GetMasterVolume().ok() };
        }
    });
    out
}

pub fn set_app_volume(key: &str, value: f32) {
    let value = value.clamp(0.0, 1.0);
    for_each_session(|pid, vol| {
        if key_for(pid).0 == key {
            unsafe {
                let _ = vol.SetMasterVolume(value, std::ptr::null());
            }
        }
    });
}

// ----------------------------------------------------------------- battery

/// None = no battery. Some((percent, charging)).
pub fn get_battery() -> Option<(Option<u8>, bool)> {
    unsafe {
        let mut s = SYSTEM_POWER_STATUS::default();
        GetSystemPowerStatus(&mut s).ok()?;
        if s.BatteryFlag == 0x80 || s.BatteryFlag == 0xFF {
            return None;
        }
        let pct = if s.BatteryLifePercent > 100 { None } else { Some(s.BatteryLifePercent) };
        Some((pct, s.ACLineStatus == 1))
    }
}

// -------------------------------------------------------------------- wifi

pub fn get_wifi_ssid() -> Option<String> {
    let out = run_cmd("netsh", &["wlan", "show", "interfaces"])?;
    for line in out.lines() {
        let t = line.trim();
        let lo = t.to_lowercase();
        if lo.starts_with("ssid") && !lo.contains("bssid") {
            if let Some((_, v)) = t.split_once(':') {
                let v = v.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

/// (connected, ssid). Falls back to ipconfig like the Python version, because
/// `netsh wlan show interfaces` often returns no SSID on newer Windows 11.
pub fn get_wifi_status() -> (bool, Option<String>) {
    if let Some(ssid) = get_wifi_ssid() {
        return (true, Some(ssid));
    }
    if let Some(out) = run_cmd("ipconfig", &[]) {
        let mut in_wifi = false;
        for raw in out.lines() {
            let line = raw.trim();
            if line.ends_with(':') && !line.contains('.') {
                let h = line.to_lowercase();
                in_wifi = ["wi-fi", "wireless", "wlan"].iter().any(|t| h.contains(t));
                continue;
            }
            if in_wifi {
                if let Some((k, v)) = line.split_once(':') {
                    let k = k.to_lowercase();
                    if (k.contains("ipv4") || k.contains("ipv6") || k.contains("default gateway"))
                        && !v.trim().is_empty()
                    {
                        return (true, None);
                    }
                }
            }
        }
    }
    (false, None)
}

// -------------------------------------------------------------- brightness
// Still PowerShell, same as the Python version. A direct WMI call through the
// `wmi` crate would remove the subprocess; left for a later pass.

pub fn get_brightness() -> Option<u32> {
    let out = run_cmd(
        "powershell",
        &[
            "-NoProfile",
            "-Command",
            "(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -ErrorAction Stop | Select-Object -First 1 -ExpandProperty CurrentBrightness)",
        ],
    )?;
    out.trim().parse::<u32>().ok().map(|v| v.min(100))
}

pub fn set_brightness(percent: u32) {
    let v = percent.min(100);
    let cmd = format!(
        "$m = Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods -ErrorAction Stop; \
         if ($null -eq $m) {{ exit 1 }}; \
         $m | ForEach-Object {{ Invoke-CimMethod -InputObject $_ -MethodName WmiSetBrightness -Arguments @{{Timeout=1; Brightness={v}}} -ErrorAction Stop }}"
    );
    let _ = run_cmd("powershell", &["-NoProfile", "-Command", &cmd]);
}

// ------------------------------------------------------------ tray (hidden)

#[derive(Clone, Debug)]
pub struct TrayApp {
    pub exe: String,
    pub name: String,
    pub promoted: bool,
}

pub fn notify_icon_apps() -> Vec<TrayApp> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hk = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(base) = hk.open_subkey(r"Control Panel\NotifyIconSettings") else {
        return vec![];
    };
    let mut seen = HashSet::new();
    let mut out = vec![];
    for name in base.enum_keys().flatten() {
        let Ok(sub) = base.open_subkey(&name) else { continue };
        let Ok(exe) = sub.get_value::<String, _>("ExecutablePath") else { continue };
        let promoted = sub.get_value::<u32, _>("IsPromoted").unwrap_or(0) != 0;
        if !Path::new(&exe).exists() || !seen.insert(exe.clone()) {
            continue;
        }
        let name = Path::new(&exe)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push(TrayApp { exe, name, promoted });
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

// ------------------------------------------------------- processes / windows

pub fn exe_of_pid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

struct EnumData {
    exe: String,
    found: Vec<HWND>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    let data = &mut *(lp.0 as *mut EnumData);
    if IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if let Some(p) = exe_of_pid(pid) {
            if basename_lower(&p) == data.exe {
                data.found.push(hwnd);
            }
        }
    }
    BOOL(1)
}

pub fn launch(target: &str) {
    let t = wide(target.trim_matches(|c| c == '"' || c == '\''));
    unsafe {
        ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(t.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Focus an existing window of `exe_name` (lowercase, e.g. "spotify.exe") or
/// launch `target` if there is none.
pub fn focus_or_launch(target: &str, exe_name: &str) {
    let mut data = EnumData { exe: exe_name.to_lowercase(), found: vec![] };
    if exe_name.ends_with(".exe") {
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut data as *mut EnumData as isize));
        }
    }
    if let Some(&hwnd) = data.found.first() {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    } else {
        launch(target);
    }
}

// ------------------------------------------------------------ screen / bar

pub fn screen_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

pub fn find_window(title: &str) -> Option<HWND> {
    let t = wide(title);
    unsafe { FindWindowW(PCWSTR::null(), PCWSTR(t.as_ptr())).ok() }
}

/// Move/resize a window (physical pixels) and keep it topmost.
pub fn place_window(title: &str, x: i32, y: i32, w: i32, h: i32) {
    if let Some(hwnd) = find_window(title) {
        unsafe {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
        }
    }
}

pub fn pin_topmost(title: &str) {
    if let Some(hwnd) = find_window(title) {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n.min(buf.len())])
}

/// Returns None when the foreground window belongs to this process (so the
/// caller keeps its previous state), else (borderless_fs, bordered_fs).
pub fn foreground_fullscreen(sw: i32, sh: i32) -> Option<(bool, bool)> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return Some((false, false));
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return None;
        }
        let class = class_name(hwnd);
        let title = window_text(hwnd);
        if class == "Progman" || class == "WorkerW" || title.contains("MinimalisticDesktop") {
            return Some((false, false));
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return Some((false, false));
        }
        if r.right - r.left >= sw && r.bottom - r.top >= sh {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let bordered = style & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0;
            return Some(if bordered { (false, true) } else { (true, false) });
        }
        Some((false, false))
    }
}

pub fn debug_dump() {
    unsafe {
        let fg = GetForegroundWindow();
        println!(
            "---- statusbar dump ---- foreground: {:?} {:?}",
            class_name(fg),
            window_text(fg)
        );
    }
}

// ----------------------------------------------------------------- hotkeys

/// Registers Alt+S(1) Alt+M(2) Alt+V(3) Alt+D(4) and calls `on_key(id)`.
pub fn start_hotkeys(on_key: impl Fn(i32) + Send + 'static) {
    std::thread::spawn(move || unsafe {
        for (id, vk) in [(1, 0x53u32), (2, 0x4D), (3, 0x56), (4, 0x44)] {
            if RegisterHotKey(HWND::default(), id, MOD_ALT | MOD_NOREPEAT, vk).is_err() {
                eprintln!("[hotkeys] Alt+{:#x} is already in use.", vk);
            }
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            if msg.message == WM_HOTKEY {
                on_key(msg.wParam.0 as i32);
            }
        }
    });
}

// -------------------------------------------------------------------- icons

pub const ICON_PX: usize = 32;

/// Premultiplied RGBA pixels of the shell icon for `path` (works for .lnk).
pub fn icon_rgba(path: &str) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBRUSH, HDC, HGDIOBJ,
    };
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, DrawIconEx, DI_NORMAL};

    let size = ICON_PX as i32;
    unsafe {
        let w = wide(path.trim_matches(|c| c == '"' || c == '\''));
        let mut info = SHFILEINFOW::default();
        let r = SHGetFileInfoW(
            PCWSTR(w.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info as *mut SHFILEINFOW),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if r == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let hicon = info.hIcon;

        let hdc = CreateCompatibleDC(HDC::default());
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = size;
        bmi.bmiHeader.biHeight = -size; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0);
        let Ok(hbmp) = hbmp else {
            let _ = DeleteDC(hdc);
            let _ = DestroyIcon(hicon);
            return None;
        };
        let old = SelectObject(hdc, HGDIOBJ(hbmp.0));
        let _ = DrawIconEx(hdc, 0, 0, hicon, size, size, 0, HBRUSH::default(), DI_NORMAL);

        let n = ICON_PX * ICON_PX * 4;
        let src = std::slice::from_raw_parts(bits as *const u8, n);
        let mut out = Vec::with_capacity(n);
        let any_alpha = src.chunks_exact(4).any(|p| p[3] != 0);
        for p in src.chunks_exact(4) {
            let a = if any_alpha { p[3] } else if p[0] | p[1] | p[2] != 0 { 255 } else { 0 };
            out.extend_from_slice(&[p[2], p[1], p[0], a]);
        }

        SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(hdc);
        let _ = DestroyIcon(hicon);
        Some(out)
    }
}
