//! Shell operations run on a dedicated STA so Explorer or a UAC prompt
//! cannot block the panel or the keyboard hook.
use std::path::Path;
use windows::{
    core::{w, Result, HSTRING},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::{
            Shell::{
                SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteExW,
                SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
            },
            WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL},
        },
    },
};

fn select(path: &HSTRING) -> Result<()> {
    unsafe {
        let mut item = std::ptr::null_mut();
        SHParseDisplayName(path, None, &mut item, 0, None)?;
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        CoTaskMemFree(Some(item.cast()));
        result
    }
}

fn elevate(path: &HSTRING) -> Result<()> {
    // Let the Windows shell handle shortcuts, including arguments and the
    // original working directory. Never run a fallback command on cancellation.
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: windows::core::PCWSTR(path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
}

pub(super) fn perform(path: &Path, admin: bool) {
    let path = HSTRING::from(path.as_os_str());
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = init.ok().and_then(|_| {
        let result = if admin { elevate(&path) } else { select(&path) };
        unsafe { CoUninitialize() };
        result
    });
    if let Err(err) = result {
        if err.code() != ERROR_CANCELLED.to_hresult() {
            let reason = if admin {
                "Could not run as administrator"
            } else {
                "Could not open file location"
            };
            let msg = HSTRING::from(format!("{reason}\n\n{path}\n\n{err}"));
            unsafe {
                MessageBoxW(
                    HWND::default(),
                    &msg,
                    w!("Minimalistic Desktop"),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }
}
