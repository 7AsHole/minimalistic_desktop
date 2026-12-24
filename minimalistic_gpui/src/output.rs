// Windows media-render endpoints only. Leave the communications role alone.
use std::{ffi::c_void, thread, time::Duration};
use windows::{
    core::{IUnknown_Vtbl, Interface, GUID, HRESULT, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::*,
        System::Com::{
            CoCreateInstance, CoTaskMemFree, StructuredStorage::PropVariantToStringAlloc,
            CLSCTX_ALL, STGM_READ,
        },
    },
};

pub struct Output {
    pub id: String,
    pub name: String,
    pub current: bool,
}

// IPolicyConfig is undocumented. Bind only the known IID and the one setter
// after the ten format, period, share-mode and property methods.
windows::core::imp::define_interface!(Policy, PolicyVtable, 0xf8679f50_850a_41cf_9c72_430f290290c8);
#[repr(C)]
pub struct PolicyVtable {
    base: IUnknown_Vtbl,
    unused: [usize; 10],
    set_default: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
}
fn policy() -> windows::core::Result<Policy> {
    unsafe {
        CoCreateInstance(
            &GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9),
            None,
            CLSCTX_ALL,
        )
    }
}

pub(crate) unsafe fn owned_string(p: PWSTR) -> Option<String> {
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0.cast()));
    s
}
fn default_id(devices: &IMMDeviceEnumerator, role: ERole) -> Option<String> {
    unsafe {
        owned_string(
            devices
                .GetDefaultAudioEndpoint(eRender, role)
                .ok()?
                .GetId()
                .ok()?,
        )
    }
}

pub fn outputs() -> windows::core::Result<Vec<Output>> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let current = default_id(&devices, eConsole);
        let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut rows = vec![];
        for i in 0..list.GetCount()? {
            let Ok(device) = list.Item(i) else { continue };
            let Some(id) = device.GetId().ok().and_then(|p| owned_string(p)) else {
                continue;
            };
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
                .and_then(|v| PropVariantToStringAlloc(&v))
                .ok()
                .and_then(|p| owned_string(p))
                .unwrap_or_else(|| format!("Output {}", i + 1));
            rows.push(Output {
                current: current.as_ref() == Some(&id),
                id,
                name,
            });
        }
        rows.sort_by_key(|r| !r.current);
        Ok(rows)
    }
}

pub fn select(id: &str) -> Result<(), String> {
    let available = outputs().map_err(|_| "Cannot read audio devices")?;
    if !available.iter().any(|item| item.id == id) {
        return Err("Device disconnected".into());
    }
    let policy = policy().map_err(|_| "Switching unavailable on this Windows build")?;
    let wide = HSTRING::from(id);
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|_| "Audio service unavailable")?;
    for role in [eConsole, eMultimedia] {
        if default_id(&devices, role).as_deref() != Some(id) {
            unsafe { (policy.vtable().set_default)(policy.as_raw(), PCWSTR(wide.as_ptr()), role) }
                .ok()
                .map_err(|_| "Windows could not set both playback roles")?;
        }
    }
    for _ in 0..10 {
        if [eConsole, eMultimedia]
            .iter()
            .all(|&r| default_id(&devices, r).as_deref() == Some(id))
        {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Windows did not confirm the switch".into())
}

#[test]
#[ignore = "requires Windows audio service"]
fn probe_without_switching() {
    crate::winsys::com_init();
    assert!(policy().is_ok());
    let rows = outputs().unwrap();
    assert!(rows.iter().any(|r| r.current));
    assert!(rows.iter().all(|r| !r.id.is_empty()));
    assert!(select("").is_err());
}
