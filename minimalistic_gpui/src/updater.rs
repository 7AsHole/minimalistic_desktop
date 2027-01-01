use crate::service::Event;
use std::{
    ffi::c_void,
    fs,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Networking::WinHttp::{
            WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
            WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
            WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
            WINHTTP_QUERY_STATUS_CODE,
        },
        Security::Cryptography::{
            BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
            BCryptHashData, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
        },
    },
};

const API_URL: &str =
    "https://api.github.com/repos/7AsHole/minimalistic_desktop/releases?per_page=10";
const USER_AGENT: &str = "MinimalisticDesktop-Updater/1";
const INITIAL_DELAY: Duration = Duration::from_secs(12);
const CHECK_INTERVAL: Duration = Duration::from_secs(12 * 3600);
const MAX_API_BYTES: usize = 1024 * 1024;
const MAX_ZIP_BYTES: u64 = 100 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAIN_EXE: &str = "Minimalistic Desktop.exe";
const GUARD_EXE: &str = "minimalistic_taskbar_restore.exe";

static INSTALLING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub asset_name: String,
    pub download_url: String,
    pub sha256: Option<String>,
    pub html_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Available(Release),
    Downloading(Release),
    Installing(String),
    Error(Release, String),
}

pub fn start(events: async_channel::Sender<Event>) {
    if std::env::args().any(|a| matches!(a.as_str(), "--desktop-preview" | "--smoke-test")) {
        return;
    }
    thread::spawn(move || {
        thread::sleep(INITIAL_DELAY);
        cleanup_staging();
        let mut last_tag: Option<String> = None;
        loop {
            if events.is_closed() {
                break;
            }
            if !INSTALLING.load(Ordering::Relaxed) {
                if let Ok(Some(release)) = check_latest(env!("CARGO_PKG_VERSION")) {
                    if last_tag.as_deref() != Some(release.tag.as_str()) {
                        last_tag = Some(release.tag.clone());
                        if events
                            .send_blocking(Event::Update(Status::Available(release)))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
            thread::sleep(CHECK_INTERVAL);
        }
    });
}

pub fn install(release: Release, events: async_channel::Sender<Event>) {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = events.send_blocking(Event::Update(Status::Downloading(release.clone())));
    thread::spawn(move || {
        let result = download_and_spawn(&release);
        match result {
            Ok(()) => {
                let _ = events.send_blocking(Event::Update(Status::Installing(
                    release.version.clone(),
                )));
            }
            Err(err) => {
                INSTALLING.store(false, Ordering::SeqCst);
                let _ = events.send_blocking(Event::Update(Status::Error(release, err)));
            }
        }
    });
}

fn updates_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(local)
            .join("MinimalisticDesktop")
            .join("updates")
    } else {
        std::env::temp_dir().join("MinimalisticDesktop-updates")
    }
}

fn cleanup_staging() {
    let dir = updates_dir();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

fn check_latest(current: &str) -> Result<Option<Release>, String> {
    let mut body = Vec::new();
    http_get(
        API_URL,
        Some("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n"),
        15_000,
        |chunk| {
            if body.len() + chunk.len() > MAX_API_BYTES {
                return Err("Release response too large".into());
            }
            body.extend_from_slice(chunk);
            Ok(())
        },
    )?;
    let json: serde_json::Value =
        serde_json::from_slice(&body).map_err(|_| "Invalid release response".to_owned())?;
    Ok(select_release(&json, current))
}

fn download_and_spawn(release: &Release) -> Result<(), String> {
    if !allowed_download_url(&release.download_url) {
        return Err("Blocked unexpected download URL".into());
    }
    let exe = std::env::current_exe().map_err(|_| "Cannot locate current executable".to_owned())?;
    let install_dir = exe
        .parent()
        .ok_or_else(|| "Cannot locate install folder".to_owned())?;
    let target_exe_name = exe
        .file_name()
        .ok_or_else(|| "Cannot locate executable name".to_owned())?;
    let guard_exe = install_dir.join(GUARD_EXE);
    if !guard_exe.is_file() {
        return Err("Taskbar recovery helper not found".into());
    }
    if !is_dir_writable(install_dir) {
        crate::winsys::launch(&release.html_url);
        return Err("Folder is read-only · opened release page".into());
    }

    let dir = updates_dir();
    fs::create_dir_all(&dir).map_err(|_| "Cannot create update folder".to_owned())?;
    let pid = std::process::id();
    let zip_path = dir.join(format!("update-{pid}.zip"));
    let stage_dir = dir.join(format!("stage-{pid}"));
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_dir_all(&stage_dir);

    let download_res = download_and_hash(&release.download_url, &zip_path);
    let digest = match download_res {
        Ok(d) => d,
        Err(e) => {
            let _ = fs::remove_file(&zip_path);
            return Err(e);
        }
    };
    if let Some(expected) = &release.sha256 {
        if !expected.eq_ignore_ascii_case(&digest) {
            let _ = fs::remove_file(&zip_path);
            return Err("Checksum mismatch — download aborted".into());
        }
    }

    fs::create_dir_all(&stage_dir).map_err(|_| "Cannot create staging folder".to_owned())?;
    let status = Command::new("tar.exe")
        .args(["-xf"])
        .arg(&zip_path)
        .arg("-C")
        .arg(&stage_dir)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|_| "Failed to extract update".to_owned())?;
    let _ = fs::remove_file(&zip_path);
    if !status.success() {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err("Failed to extract update archive".into());
    }

    let payload_dir = find_payload_dir(&stage_dir).ok_or_else(|| {
        let _ = fs::remove_dir_all(&stage_dir);
        "Update archive is missing app binaries".to_owned()
    })?;

    // Run a temporary copy of our own guard binary outside install_dir so both
    // executables in install_dir are completely unlocked when swapped.
    let helper_copy = dir.join(format!("apply-{pid}.exe"));
    fs::copy(&guard_exe, &helper_copy).map_err(|_| {
        let _ = fs::remove_dir_all(&stage_dir);
        "Failed to prepare update helper".to_owned()
    })?;

    let mut cmd = Command::new(&helper_copy);
    cmd.arg("--apply-update")
        .arg(pid.to_string())
        .arg(&payload_dir)
        .arg(install_dir)
        .arg(target_exe_name);
    for arg in std::env::args().skip(1) {
        if matches!(arg.as_str(), "--keep-taskbar" | "--dock-only" | "--labels") {
            cmd.arg(arg);
        }
    }
    cmd.creation_flags(CREATE_NO_WINDOW).spawn().map_err(|_| {
        let _ = fs::remove_dir_all(&stage_dir);
        let _ = fs::remove_file(&helper_copy);
        "Failed to launch update helper".to_owned()
    })?;
    Ok(())
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".md-write-test-{}", std::process::id()));
    let ok = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if ok {
        let _ = fs::remove_file(&probe);
    }
    ok
}

fn find_payload_dir(stage_dir: &Path) -> Option<PathBuf> {
    if has_binaries(stage_dir) {
        return Some(stage_dir.to_path_buf());
    }
    let entries = fs::read_dir(stage_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && has_binaries(&path) {
            return Some(path);
        }
    }
    None
}

fn has_binaries(dir: &Path) -> bool {
    let main_ok = fs::metadata(dir.join(MAIN_EXE)).is_ok_and(|m| m.is_file() && m.len() > 0);
    let guard_ok = fs::metadata(dir.join(GUARD_EXE)).is_ok_and(|m| m.is_file() && m.len() > 0);
    main_ok && guard_ok
}

fn download_and_hash(url: &str, dest: &Path) -> Result<String, String> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(dest)
        .map_err(|_| "Cannot write update file".to_owned())?;
    let mut hasher = Sha256::new()?;
    let mut written: u64 = 0;
    let mut header = [0u8; 4];
    let mut header_len = 0usize;

    http_get(url, None, 60_000, |chunk| {
        if written + chunk.len() as u64 > MAX_ZIP_BYTES {
            return Err("Update archive exceeds size limit".into());
        }
        if header_len < 4 {
            let take = (4 - header_len).min(chunk.len());
            header[header_len..header_len + take].copy_from_slice(&chunk[..take]);
            header_len += take;
        }
        file.write_all(chunk)
            .map_err(|_| "Disk write failed".to_owned())?;
        hasher.update(chunk)?;
        written += chunk.len() as u64;
        Ok(())
    })?;
    file.flush().map_err(|_| "Disk flush failed".to_owned())?;
    if header_len < 4 || &header != b"PK\x03\x04" {
        return Err("Downloaded file is not a valid ZIP".into());
    }
    Ok(hasher.finish_hex()?)
}

fn allowed_download_url(url: &str) -> bool {
    let Some((host, _)) = split_https_url(url) else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    host == "github.com" || host.ends_with(".githubusercontent.com")
}

fn split_https_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        return None;
    }
    Some((host, path))
}

struct InternetHandle(*mut c_void);
impl Drop for InternetHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn http_get(
    url: &str,
    extra_headers: Option<&str>,
    receive_timeout_ms: i32,
    mut on_chunk: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let (host, path) = split_https_url(url).ok_or_else(|| "Only HTTPS URLs are allowed".to_owned())?;
    let agent = wide_null(USER_AGENT);
    let host_w = wide_null(host);
    let path_w = wide_null(path);
    let headers_w: Option<Vec<u16>> = extra_headers.map(|h| h.encode_utf16().collect());

    unsafe {
        let session = InternetHandle(WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err("Network unavailable".into());
        }
        let _ = WinHttpSetTimeouts(session.0, 5_000, 5_000, 10_000, receive_timeout_ms);

        let connect = InternetHandle(WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0));
        if connect.0.is_null() {
            return Err("Connection failed".into());
        }

        let accept = [PCWSTR::null()];
        let request = InternetHandle(WinHttpOpenRequest(
            connect.0,
            w!("GET"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            accept.as_ptr(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err("Request failed".into());
        }

        WinHttpSendRequest(
            request.0,
            headers_w.as_deref(),
            None,
            0,
            0,
            0,
        )
        .map_err(|_| "Request failed".to_owned())?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|_| "No response from server".to_owned())?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut status_len,
            &mut index,
        )
        .map_err(|_| "Failed to read HTTP status".to_owned())?;
        if status != 200 {
            return Err(format!("Server returned HTTP {status}"));
        }

        let mut buf = [0u8; 16 * 1024];
        loop {
            let mut avail = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut avail)
                .map_err(|_| "Download interrupted".to_owned())?;
            if avail == 0 {
                break;
            }
            let want = (avail as usize).min(buf.len()) as u32;
            let mut read = 0u32;
            WinHttpReadData(request.0, buf.as_mut_ptr().cast(), want, &mut read)
                .map_err(|_| "Download interrupted".to_owned())?;
            if read == 0 {
                break;
            }
            on_chunk(&buf[..read as usize])?;
        }
    }
    Ok(())
}

struct Sha256 {
    alg: BCRYPT_ALG_HANDLE,
    hash: BCRYPT_HASH_HANDLE,
}

impl Sha256 {
    fn new() -> Result<Self, String> {
        unsafe {
            let mut alg = BCRYPT_ALG_HANDLE::default();
            if BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_SHA256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
            .is_err()
            {
                return Err("SHA-256 unavailable".into());
            }
            let mut hash = BCRYPT_HASH_HANDLE::default();
            if BCryptCreateHash(alg, &mut hash, None, None, 0).is_err() {
                let _ = BCryptCloseAlgorithmProvider(alg, 0);
                return Err("SHA-256 unavailable".into());
            }
            Ok(Self { alg, hash })
        }
    }
    fn update(&mut self, data: &[u8]) -> Result<(), String> {
        unsafe {
            if BCryptHashData(self.hash, data, 0).is_err() {
                return Err("Checksum calculation failed".into());
            }
        }
        Ok(())
    }
    fn finish_hex(self) -> Result<String, String> {
        let mut out = [0u8; 32];
        unsafe {
            if BCryptFinishHash(self.hash, &mut out, 0).is_err() {
                return Err("Checksum calculation failed".into());
            }
        }
        let mut hex = String::with_capacity(64);
        for b in out {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyHash(self.hash);
            let _ = BCryptCloseAlgorithmProvider(self.alg, 0);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Version {
    core: [u64; 3],
    pre: Option<String>,
}

fn parse_version(raw: &str) -> Option<Version> {
    let trimmed = raw.trim().strip_prefix('v').or_else(|| raw.trim().strip_prefix('V')).unwrap_or(raw.trim());
    let without_build = trimmed.split('+').next()?;
    let (core_str, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p.to_owned())),
        Some((c, _)) => (c, None),
        None => (without_build, None),
    };
    let mut parts = core_str.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(Version {
        core: [major, minor, patch],
        pre,
    })
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => std::cmp::Ordering::Equal,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some(_), None) => std::cmp::Ordering::Less,
                (Some(a), Some(b)) => cmp_prerelease(a, b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn cmp_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    for (x, y) in a.split('.').zip(b.split('.')) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(nx), Ok(ny)) => nx.cmp(&ny),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.split('.').count().cmp(&b.split('.').count())
}

fn extract_sha256(asset: &serde_json::Value, body: &str, asset_name: &str) -> Option<String> {
    if let Some(digest) = asset.get("digest").and_then(|v| v.as_str()) {
        if let Some(hex) = digest.strip_prefix("sha256:") {
            if is_sha256_hex(hex) {
                return Some(hex.to_ascii_lowercase());
            }
        }
    }
    for line in body.lines() {
        if !line.contains(asset_name) {
            continue;
        }
        for token in line.split(|c: char| !c.is_ascii_hexdigit()) {
            if is_sha256_hex(token) {
                return Some(token.to_ascii_lowercase());
            }
        }
    }
    None
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn select_release(json: &serde_json::Value, current: &str) -> Option<Release> {
    let current_ver = parse_version(current)?;
    let releases = json.as_array()?;
    let mut best: Option<(Version, Release)> = None;

    for item in releases {
        if item.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(tag) = item.get("tag_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(ver) = parse_version(tag) else {
            continue;
        };
        if ver <= current_ver {
            continue;
        }
        let Some(assets) = item.get("assets").and_then(|v| v.as_array()) else {
            continue;
        };
        let Some(asset) = assets.iter().find(|a| {
            a.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|n| n.to_ascii_lowercase().ends_with("windows-x64.zip"))
        }) else {
            continue;
        };
        let Some(asset_name) = asset.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(download_url) = asset.get("browser_download_url").and_then(|v| v.as_str()) else {
            continue;
        };
        if !allowed_download_url(download_url) {
            continue;
        }
        let html_url = item
            .get("html_url")
            .and_then(|v| v.as_str())
            .unwrap_or("https://github.com/7AsHole/minimalistic_desktop/releases")
            .to_owned();
        let body = item.get("body").and_then(|v| v.as_str()).unwrap_or("");
        let sha256 = extract_sha256(asset, body, asset_name);

        if best.as_ref().is_none_or(|(b, _)| ver > *b) {
            best = Some((
                ver,
                Release {
                    tag: tag.to_owned(),
                    version: tag.trim_start_matches(['v', 'V']).to_owned(),
                    asset_name: asset_name.to_owned(),
                    download_url: download_url.to_owned(),
                    sha256,
                    html_url,
                },
            ));
        }
    }

    best.map(|(_, r)| r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_betas() {
        assert!(parse_version("v0.1.0-beta.1") < parse_version("0.1.0"));
        assert!(parse_version("v0.1.0-beta.1") < parse_version("v0.1.0-beta.2"));
        assert!(parse_version("v0.1.0-beta.2") < parse_version("v0.1.0-beta.10"));
        assert!(parse_version("v0.1.1-beta.1") > parse_version("0.1.0"));
        assert!(parse_version("v0.2") > parse_version("0.1.9"));
        assert_eq!(parse_version("v0.1.0+build.5"), parse_version("0.1.0"));
    }

    #[test]
    fn selects_newest_windows_zip_release() {
        let hash = "a".repeat(64);
        let json = serde_json::json!([
            {
                "tag_name": "v0.1.0-beta.1",
                "draft": false,
                "html_url": "https://github.com/7AsHole/minimalistic_desktop/releases/tag/v0.1.0-beta.1",
                "assets": [{
                    "name": "Minimalistic-Desktop-v0.1.0-beta.1-windows-x64.zip",
                    "browser_download_url": "https://github.com/7AsHole/minimalistic_desktop/releases/download/v0.1.0-beta.1/Minimalistic-Desktop-v0.1.0-beta.1-windows-x64.zip"
                }]
            },
            {
                "tag_name": "v0.1.2-beta.1",
                "draft": false,
                "html_url": "https://github.com/7AsHole/minimalistic_desktop/releases/tag/v0.1.2-beta.1",
                "body": format!("SHA256: {hash} Minimalistic-Desktop-v0.1.2-beta.1-windows-x64.zip"),
                "assets": [{
                    "name": "Minimalistic-Desktop-v0.1.2-beta.1-windows-x64.zip",
                    "browser_download_url": "https://github.com/7AsHole/minimalistic_desktop/releases/download/v0.1.2-beta.1/Minimalistic-Desktop-v0.1.2-beta.1-windows-x64.zip"
                }]
            },
            {
                "tag_name": "v0.9.0",
                "draft": true,
                "assets": [{
                    "name": "Minimalistic-Desktop-v0.9.0-windows-x64.zip",
                    "browser_download_url": "https://github.com/7AsHole/minimalistic_desktop/releases/download/v0.9.0/Minimalistic-Desktop-v0.9.0-windows-x64.zip"
                }]
            }
        ]);

        assert!(select_release(&json, "0.1.2").is_none());
        let picked = select_release(&json, "0.1.0").unwrap();
        assert_eq!(picked.tag, "v0.1.2-beta.1");
        assert_eq!(picked.sha256.as_deref(), Some(hash.as_str()));
    }

    #[test]
    fn prefers_github_asset_digest() {
        let digest_hex = "b".repeat(64);
        let asset = serde_json::json!({
            "digest": format!("sha256:{digest_hex}")
        });
        assert_eq!(
            extract_sha256(&asset, "other text", "app.zip").as_deref(),
            Some(digest_hex.as_str())
        );
    }

    #[test]
    fn validates_download_url_hosts() {
        assert!(allowed_download_url(
            "https://github.com/7AsHole/minimalistic_desktop/releases/download/v0.1.1/app.zip"
        ));
        assert!(allowed_download_url(
            "https://objects.githubusercontent.com/some/path/app.zip"
        ));
        assert!(!allowed_download_url("http://github.com/app.zip"));
        assert!(!allowed_download_url("https://evil.example/app.zip"));
    }

    #[test]
    fn sha256_matches_known_vector() {
        let mut h = Sha256::new().unwrap();
        h.update(b"abc").unwrap();
        assert_eq!(
            h.finish_hex().unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
