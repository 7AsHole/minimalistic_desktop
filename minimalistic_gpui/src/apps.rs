//! Port of shortcuts.py, pins.py and the is_running half of running_apps.py.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

#[derive(Clone, Debug)]
pub struct AppItem {
    pub name: String,
    pub target: String,
    pub path: String,
}

// -------------------------------------------------------------------- pins

/// pins.json is shared with the Python overlay. Lookup order: MD_PINS env var,
/// current folder, parent folders, then folders above the exe.
fn pins_path() -> PathBuf {
    if let Some(p) = std::env::var_os("MD_PINS") {
        return PathBuf::from(p);
    }
    for c in ["pins.json", r"..\pins.json", r"..\..\pins.json"] {
        if Path::new(c).exists() {
            return PathBuf::from(c);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors().skip(1).take(5) {
            let p = anc.join("pins.json");
            if p.exists() {
                return p;
            }
        }
    }
    PathBuf::from("pins.json")
}

pub fn load_pins() -> HashSet<String> {
    std::fs::read_to_string(pins_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

// --------------------------------------------------------------- app list

const SYSTEM_TOOLS: &[(&str, &str)] = &[
    ("Add or Remove Programs", "appwiz.cpl"),
    ("Settings", "ms-settings:"),
    ("Device Manager", "devmgmt.msc"),
    ("Control Panel", "control"),
    ("Network & Internet Settings", "ms-settings:network-wifi"),
    ("Display Settings", "ms-settings:display"),
    ("Sound Settings", "ms-settings:sound"),
];

// shell:Programs can point outside the default AppData hierarchy.
fn programs(common: bool) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{SHGetKnownFolderPath, FOLDERID_CommonPrograms, FOLDERID_Programs, KF_FLAG_DEFAULT},
    };
    let (id, fallback) = if common {
        (FOLDERID_CommonPrograms, "PROGRAMDATA")
    } else {
        (FOLDERID_Programs, "APPDATA")
    };
    unsafe {
        if let Ok(raw) = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None) {
            let path = PathBuf::from(std::ffi::OsString::from_wide(raw.as_wide()));
            CoTaskMemFree(Some(raw.0.cast()));
            return Some(path);
        }
    }
    Some(PathBuf::from(std::env::var_os(fallback)?).join(r"Microsoft\Windows\Start Menu\Programs"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            // Avoid cycles when a Programs subfolder is a junction.
            use std::os::windows::fs::MetadataExt;
            if e.metadata().is_ok_and(|m| m.file_attributes() & 0x400 == 0) {
                walk(&p, out);
            }
        } else if kind.is_file() && p.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
            ["lnk", "url", "exe", "appref-ms"].iter().any(|s| ext.eq_ignore_ascii_case(s))
        }) {
            out.push(p);
        }
    }
}

pub fn get_all_apps() -> Vec<AppItem> {
    let mut seen = HashSet::new();
    let mut items = vec![];

    for (name, target) in SYSTEM_TOOLS {
        seen.insert(name.to_lowercase());
        items.push(AppItem { name: name.to_string(), target: target.to_string(), path: target.to_string() });
    }

    for dir in [programs(false), programs(true)].into_iter().flatten() {
        let mut files = vec![];
        walk(&dir, &mut files);
        for f in files {
            let name = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if name.is_empty() || !seen.insert(name.to_lowercase()) {
                continue;
            }
            let full = f.to_string_lossy().into_owned();
            items.push(AppItem { name, target: full.clone(), path: full });
        }
    }

    items.sort_by_key(|i| i.name.to_lowercase());
    items
}

#[test]
fn programs_files_include_direct_apps() {
    let root = std::env::temp_dir().join(format!("md-programs-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let sub = root.join("Tools");
    std::fs::create_dir(&sub).unwrap();
    let names = ["Drop1-Windows.exe", "Editor.LNK", "Home.url", "Game.appref-ms", "Readme.txt"];
    for name in names {
        std::fs::write(sub.join(name), []).unwrap();
    }
    let mut files = Vec::new();
    walk(&root, &mut files);
    assert_eq!(files.len(), 4);
    assert!(names[..4].iter().all(|name| files.contains(&sub.join(name))));
    for name in names {
        std::fs::remove_file(sub.join(name)).unwrap();
    }
    std::fs::remove_dir(sub).unwrap();
    std::fs::remove_dir(root).unwrap();
}

// --------------------------------------------------------------- running?

fn basename(s: &str) -> String {
    Path::new(s)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn lnk_target(path: &str) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        let mut buf = [0u16; 260];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        if s.is_empty() { None } else { Some(s) }
    }
}

static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

/// Lowercase exe name a shortcut/target ends up running. Needs COM on the
/// calling thread for .lnk files.
pub fn resolve_exe_name(target: &str) -> String {
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = cache.lock().unwrap().get(target) {
        return v.clone();
    }
    let name = if target.to_lowercase().ends_with(".lnk") {
        match lnk_target(target) {
            Some(p) => basename(&p).to_lowercase(),
            None => basename(target).to_lowercase().replace(".lnk", ".exe"),
        }
    } else {
        basename(target).to_lowercase()
    };
    cache.lock().unwrap().insert(target.to_string(), name.clone());
    name
}

pub fn is_running(target: &str, procs: &HashSet<String>) -> bool {
    let t = target.trim_matches(|c| c == '"' || c == '\'');
    if t.is_empty() {
        return false;
    }
    let real = resolve_exe_name(t);
    if real.ends_with(".exe") && procs.contains(&real) {
        return true;
    }
    procs.contains(&basename(t).to_lowercase().replace(".lnk", ".exe"))
}

/// Pinned apps in the same order as the Python bar (sorted by path). Matching
/// is case/slash-insensitive, and a pin missing from the Start Menu scan is
/// still shown if the file exists.
pub fn pinned_items(pins: &HashSet<String>, all: &[AppItem]) -> Vec<AppItem> {
    let norm = |s: &str| s.replace('/', "\\").to_lowercase();
    let map: HashMap<String, &AppItem> = all.iter().map(|a| (norm(&a.path), a)).collect();
    let mut sorted: Vec<&String> = pins.iter().collect();
    sorted.sort();
    let mut out = vec![];
    for p in sorted {
        if let Some(a) = map.get(&norm(p)) {
            out.push((*a).clone());
        } else if Path::new(p).exists() {
            let name = Path::new(p)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.push(AppItem { name, target: p.clone(), path: p.clone() });
        }
    }
    out
}
