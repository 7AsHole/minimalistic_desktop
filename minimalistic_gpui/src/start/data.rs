use super::*;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};
use windows::{
    core::{Interface, HSTRING},
    Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ},
        UI::Shell::{IShellLinkW, ShellLink},
    },
};

// Store apps can have no shortcut on disk. Ask the shell for launchable IDs.
fn packaged(list: &mut Vec<AppItem>) -> windows::core::Result<()> {
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
    fn read(item: &IShellItem, kind: SIGDN) -> Option<String> {
        unsafe {
            let raw = item.GetDisplayName(kind).ok()?;
            let value = raw.to_string().ok();
            CoTaskMemFree(Some(raw.0.cast()));
            value
        }
    }
    let mut names: HashSet<_> = list.iter().map(|a| a.name.to_lowercase()).collect();
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            items.Next(&mut next, None)?;
            let Some(item) = next[0].take() else { break };
            let Some(id) = read(&item, SIGDN_PARENTRELATIVEPARSING) else {
                continue;
            };
            if !id.contains('!') || id.contains(['\\', '/', ':']) {
                continue;
            }
            let Some(name) = read(&item, SIGDN_NORMALDISPLAY) else {
                continue;
            };
            if name.is_empty() || !names.insert(name.to_lowercase()) {
                continue;
            }
            let path = format!(r"shell:AppsFolder\{id}");
            list.push(AppItem {
                name,
                target: path.clone(),
                path,
            });
        }
    }
    Ok(())
}

pub(super) fn catalog() -> (Vec<AppItem>, Vec<String>) {
    let mut list = apps::get_all_apps();
    let _ = packaged(&mut list);
    let pins = std::fs::read(file("start-pins.json"))
        .or_else(|_| std::fs::read(file("pins.json")))
        .ok()
        .and_then(|buf| serde_json::from_slice::<Vec<String>>(&buf).ok())
        .unwrap_or_default();
    let mut known: HashSet<_> = list.iter().map(|a| a.path.to_lowercase()).collect();
    for a in apps::pinned_items(&pins.iter().cloned().collect(), &list) {
        if known.insert(a.path.to_lowercase()) {
            list.push(a);
        }
    }
    list.sort_by_cached_key(|a| a.name.to_lowercase());
    (list, pins)
}

fn document(path: &Path) -> Option<PathBuf> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        let mut buf = [0u16; 1024];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let text = String::from_utf16_lossy(&buf[..buf.iter().position(|&v| v == 0)?]);
        let root = text.get(..3)?;
        if !root.ends_with(":\\") || GetDriveTypeW(&HSTRING::from(root)) != 3 {
            return None;
        }
        let target = PathBuf::from(text);
        let ext = target.extension()?.to_str()?.to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "exe" | "lnk" | "url" | "bat" | "cmd" | "ps1" | "scr" | "msi"
        ) {
            return None;
        }
        target.is_file().then_some(target)
    }
}
fn age(t: SystemTime) -> String {
    match t.elapsed().unwrap_or_default().as_secs() / 60 {
        0 => "Just now".into(),
        m @ 1..60 => format!("{m} min ago"),
        m @ 60..1440 => format!("{} h ago", m / 60),
        _ => chrono::DateTime::<chrono::Local>::from(t)
            .format("%d %b %Y")
            .to_string(),
    }
}
pub(super) fn recent() -> Vec<Recent> {
    let Some(base) = std::env::var_os("APPDATA") else {
        return vec![];
    };
    let root = PathBuf::from(base).join(r"Microsoft\Windows\Recent");
    let mut files: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| {
            f.path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
        })
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let mut seen = HashSet::new();
    let start = Instant::now();
    files
        .into_iter()
        .take(48)
        .take_while(|_| start.elapsed().as_secs() < 3)
        .filter_map(|(t, f)| {
            let target = document(&f)?;
            let path = target.to_string_lossy().into_owned();
            if !seen.insert(path.to_lowercase()) {
                return None;
            }
            Some(Recent {
                name: target.file_name()?.to_string_lossy().into_owned(),
                path,
                age: age(t),
            })
        })
        .take(6)
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Power {
    Lock,
    Sleep,
    SignOut,
    Restart,
    Shutdown,
}
impl Power {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Lock => "Lock",
            Self::Sleep => "Sleep",
            Self::SignOut => "Sign out",
            Self::Restart => "Restart",
            Self::Shutdown => "Shut down",
        }
    }
    pub(super) fn run(self) {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::{Power::SetSuspendState, Shutdown::LockWorkStation};
        let args: &[&str] = match self {
            Self::Lock => {
                unsafe {
                    let _ = LockWorkStation();
                }
                return;
            }
            Self::Sleep => {
                unsafe {
                    let _ = SetSuspendState(false, false, false);
                }
                return;
            }
            Self::SignOut => &["/l"],
            Self::Restart => &["/r", "/t", "0"],
            Self::Shutdown => &["/s", "/t", "0"],
        };
        if let Some(root) = std::env::var_os("SystemRoot") {
            let _ = std::process::Command::new(PathBuf::from(root).join(r"System32\shutdown.exe"))
                .args(args)
                .creation_flags(0x08000000)
                .spawn();
        }
    }
}
