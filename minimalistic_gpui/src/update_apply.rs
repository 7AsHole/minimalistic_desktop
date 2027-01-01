use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

pub const MAIN_EXE: &str = "Minimalistic Desktop.exe";
pub const GUARD_EXE: &str = "minimalistic_taskbar_restore.exe";
pub const PREVIEW_CMD: &str = "Preview.cmd";

pub fn run(args: &[OsString]) {
    // Expected: <pid> <payload_dir> <install_dir> <target_exe_name> [relaunch_args...]
    if args.len() < 4 {
        return;
    }
    let Ok(pid) = args[0].to_string_lossy().parse::<u32>() else {
        return;
    };
    let payload_dir = PathBuf::from(&args[1]);
    let install_dir = PathBuf::from(&args[2]);
    let target_exe = PathBuf::from(&args[3]);
    let relaunch_args: Vec<OsString> = args[4..].to_vec();

    wait_for_pid(pid, Duration::from_secs(15));

    let plan = file_plan(&payload_dir, &install_dir, &target_exe);
    if !plan.is_empty() {
        let _ = swap_with_retry(&plan, Duration::from_secs(8));
    }

    // Best-effort cleanup of the extracted staging folder (the copied helper exe
    // itself is cleaned up by the newly launched app on its next update check).
    if let Some(parent) = payload_dir.parent() {
        if parent
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("stage-"))
        {
            let _ = fs::remove_dir_all(parent);
        }
    }
    if payload_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("stage-"))
    {
        let _ = fs::remove_dir_all(&payload_dir);
    }

    let launch_path = install_dir.join(&target_exe);
    if launch_path.is_file() {
        let _ = Command::new(launch_path)
            .args(relaunch_args)
            .current_dir(&install_dir)
            .spawn();
    }
}

fn wait_for_pid(pid: u32, timeout: Duration) {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let _ = WaitForSingleObject(handle, ms);
            let _ = CloseHandle(handle);
        }
    }
}

fn file_plan(payload_dir: &Path, install_dir: &Path, target_exe: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut plan = Vec::with_capacity(3);
    let main_src = payload_dir.join(MAIN_EXE);
    let guard_src = payload_dir.join(GUARD_EXE);
    if !main_src.is_file() || !guard_src.is_file() {
        return plan;
    }
    plan.push((main_src, install_dir.join(target_exe)));
    plan.push((guard_src, install_dir.join(GUARD_EXE)));
    let preview_src = payload_dir.join(PREVIEW_CMD);
    if preview_src.is_file() {
        plan.push((preview_src, install_dir.join(PREVIEW_CMD)));
    }
    plan
}

fn swap_with_retry(plan: &[(PathBuf, PathBuf)], timeout: Duration) -> std::io::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match swap_once(plan) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(err);
                }
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

fn backup_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    dest.with_file_name(name)
}

fn swap_once(plan: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
    let mut backups: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(plan.len());
    let mut created: Vec<PathBuf> = Vec::with_capacity(plan.len());

    // 1. Move existing files aside to .old so locks fail before anything changes.
    for (_, dest) in plan {
        if dest.exists() {
            let bak = backup_path(dest);
            let _ = fs::remove_file(&bak);
            if let Err(err) = fs::rename(dest, &bak) {
                rollback(&backups, &created);
                return Err(err);
            }
            backups.push((bak, dest.clone()));
        }
    }

    // 2. Copy new files in (copy works across drives, e.g. %LOCALAPPDATA% -> D:\...).
    for (src, dest) in plan {
        if let Err(err) = fs::copy(src, dest) {
            rollback(&backups, &created);
            return Err(err);
        }
        created.push(dest.clone());
    }

    // 3. Remove .old backups now that every new file is in place.
    for (bak, _) in backups {
        let _ = fs::remove_file(bak);
    }
    Ok(())
}

fn rollback(backups: &[(PathBuf, PathBuf)], created: &[PathBuf]) {
    for dest in created {
        let _ = fs::remove_file(dest);
    }
    for (bak, dest) in backups {
        let _ = fs::rename(bak, dest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "md-update-apply-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn swaps_binaries_without_touching_user_files() {
        let root = temp_dir("swap");
        let payload = root.join("payload");
        let install = root.join("install");
        fs::create_dir_all(&payload).unwrap();
        fs::create_dir_all(&install).unwrap();

        fs::write(payload.join(MAIN_EXE), b"new-main").unwrap();
        fs::write(payload.join(GUARD_EXE), b"new-guard").unwrap();
        fs::write(payload.join(PREVIEW_CMD), b"new-preview").unwrap();

        fs::write(install.join(MAIN_EXE), b"old-main").unwrap();
        fs::write(install.join(GUARD_EXE), b"old-guard").unwrap();
        fs::write(install.join("saved_note.txt"), b"keep-me").unwrap();

        let plan = file_plan(&payload, &install, Path::new(MAIN_EXE));
        swap_once(&plan).unwrap();

        assert_eq!(fs::read(install.join(MAIN_EXE)).unwrap(), b"new-main");
        assert_eq!(fs::read(install.join(GUARD_EXE)).unwrap(), b"new-guard");
        assert_eq!(fs::read(install.join(PREVIEW_CMD)).unwrap(), b"new-preview");
        assert_eq!(fs::read(install.join("saved_note.txt")).unwrap(), b"keep-me");
        assert!(!backup_path(&install.join(MAIN_EXE)).exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rolls_back_if_copy_fails() {
        let root = temp_dir("rollback");
        let payload = root.join("payload");
        let install = root.join("install");
        fs::create_dir_all(&payload).unwrap();
        fs::create_dir_all(&install).unwrap();

        fs::write(payload.join(MAIN_EXE), b"new-main").unwrap();
        fs::write(install.join(MAIN_EXE), b"old-main").unwrap();
        fs::write(install.join(GUARD_EXE), b"old-guard").unwrap();

        let plan = vec![
            (payload.join(MAIN_EXE), install.join(MAIN_EXE)),
            (payload.join("missing.exe"), install.join(GUARD_EXE)),
        ];
        assert!(swap_once(&plan).is_err());
        assert_eq!(fs::read(install.join(MAIN_EXE)).unwrap(), b"old-main");
        assert_eq!(fs::read(install.join(GUARD_EXE)).unwrap(), b"old-guard");

        let _ = fs::remove_dir_all(&root);
    }
}
