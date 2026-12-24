use crate::output::owned_string;
use std::{mem::size_of, ptr, thread, time::Duration};
use windows::{
    core::{Interface, Result as WinResult, HSTRING},
    Devices::{
        Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice},
        Enumeration::DeviceInformation,
        Radios::{Radio, RadioKind, RadioState},
    },
    Win32::{
        Devices::FunctionDiscovery::{
            PKEY_DeviceInterface_FriendlyName, PKEY_Device_ContainerId, PKEY_Device_FriendlyName,
        },
        Media::{Audio::*, KernelStreaming::*},
        System::Com::{
            CoCreateInstance,
            StructuredStorage::{PropVariantToGUID, PropVariantToStringAlloc},
            CLSCTX_ALL, STGM_READ,
        },
    },
};

#[derive(Clone)]
pub struct Device {
    pub name: String,
    pub connected: bool,
    pub endpoint: Option<String>,
    container: Option<windows::core::GUID>,
}
#[derive(Default)]
pub struct Inventory {
    pub enabled: bool,
    pub devices: Vec<Device>,
}

fn radio() -> Option<Radio> {
    Radio::GetRadiosAsync()
        .ok()?
        .get()
        .ok()?
        .into_iter()
        .find(|r| r.Kind().ok() == Some(RadioKind::Bluetooth))
}

fn property(id: KSPROPERTY_BTAUDIO, flags: u32) -> KSIDENTIFIER {
    KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: id.0 as u32,
                Flags: flags,
            },
        },
    }
}

// Probe the adapter filter, not the endpoint itself. BASICSUPPORT is read-only.
fn control(
    en: &IMMDeviceEnumerator,
    dev: &IMMDevice,
    id: KSPROPERTY_BTAUDIO,
) -> Option<IKsControl> {
    unsafe {
        let topology: IDeviceTopology = dev.Activate(CLSCTX_ALL, None).ok()?;
        for i in 0..topology.GetConnectorCount().ok()? {
            let probe = || -> WinResult<IKsControl> {
                let part: IPart = topology.GetConnector(i)?.GetConnectedTo()?.cast()?;
                let adapter = part.GetTopologyObject()?.GetDeviceId()?;
                let device = en.GetDevice(adapter);
                windows::Win32::System::Com::CoTaskMemFree(Some(adapter.0.cast()));
                let ks: IKsControl = device?.Activate(CLSCTX_ALL, None)?;
                let mut support = [0u32; 16];
                let mut bytes = 0;
                ks.KsProperty(
                    &property(id, KSPROPERTY_TYPE_BASICSUPPORT),
                    size_of::<KSIDENTIFIER>() as u32,
                    support.as_mut_ptr().cast(),
                    size_of::<[u32; 16]>() as u32,
                    &mut bytes,
                )?;
                Ok(ks)
            };
            if let Ok(ks) = probe() {
                return Some(ks);
            }
        }
    }
    None
}

fn operation(connect: bool) -> KSPROPERTY_BTAUDIO {
    if connect {
        KSPROPERTY_ONESHOT_RECONNECT
    } else {
        KSPROPERTY_ONESHOT_DISCONNECT
    }
}
// Multiple playback profiles can share one physical headset. Prefer a live profile,
// then the short stereo name. Never merge two unrelated devices by display name.
fn group(rows: &mut Vec<Device>, new: Device) {
    if let Some(id) = new.container {
        if let Some(old) = rows.iter_mut().find(|d| d.container == Some(id)) {
            if (!new.connected, new.name.len()) < (!old.connected, old.name.len()) {
                *old = new;
            }
            return;
        }
    }
    rows.push(new);
}
fn audio() -> WinResult<Vec<Device>> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let endpoints = en.EnumAudioEndpoints(
            eRender,
            DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0),
        )?;
        let mut rows = Vec::new();
        for i in 0..endpoints.GetCount()? {
            let Ok(dev) = endpoints.Item(i) else { continue };
            let Ok(state) = dev.GetState() else { continue };
            let connected = state == DEVICE_STATE_ACTIVE;
            if control(&en, &dev, operation(!connected)).is_none() {
                continue;
            }
            let Some(id) = dev.GetId().ok().and_then(|s| owned_string(s)) else {
                continue;
            };
            let name = dev
                .OpenPropertyStore(STGM_READ)
                .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
                .and_then(|v| PropVariantToStringAlloc(&v))
                .ok()
                .and_then(|s| owned_string(s))
                .unwrap_or_else(|| "Bluetooth audio".into());
            let container = dev
                .OpenPropertyStore(STGM_READ)
                .and_then(|s| s.GetValue(&PKEY_Device_ContainerId))
                .and_then(|v| PropVariantToGUID(&v))
                .ok()
                .filter(|id| *id != windows::core::GUID::zeroed());
            let short = dev
                .OpenPropertyStore(STGM_READ)
                .and_then(|s| s.GetValue(&PKEY_DeviceInterface_FriendlyName))
                .and_then(|v| PropVariantToStringAlloc(&v))
                .ok()
                .and_then(|s| owned_string(s));
            let name = short
                .filter(|s| {
                    !s.is_empty()
                        && name.to_lowercase().contains(&s.to_lowercase())
                        && !name.starts_with(s)
                })
                .unwrap_or(name);
            group(
                &mut rows,
                Device {
                    container,
                    name,
                    connected,
                    endpoint: Some(id),
                },
            );
        }
        Ok(rows)
    }
}

fn listed(selector: WinResult<HSTRING>) -> WinResult<Vec<(String, String)>> {
    let devices = DeviceInformation::FindAllAsyncAqsFilter(&selector?)?.get()?;
    Ok(devices
        .into_iter()
        .filter_map(|d| Some((d.Id().ok()?.to_string(), d.Name().ok()?.to_string())))
        .collect())
}

pub fn read() -> Result<Inventory, String> {
    let radio = radio().ok_or("Bluetooth adapter unavailable")?;
    let enabled = radio.State().map_err(|_| "Cannot read radio state")? == RadioState::On;
    if !enabled {
        return Ok(Inventory::default());
    }
    let mut devices = audio().unwrap_or_default();
    for le in [false, true] {
        let paired = listed(if le {
            BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)
        } else {
            BluetoothDevice::GetDeviceSelectorFromPairingState(true)
        });
        let Ok(paired) = paired else { continue };
        if paired.is_empty() {
            continue;
        }
        let connected = listed(if le {
            BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(
                BluetoothConnectionStatus::Connected,
            )
        } else {
            BluetoothDevice::GetDeviceSelectorFromConnectionStatus(
                BluetoothConnectionStatus::Connected,
            )
        })
        .unwrap_or_default();
        for (id, name) in paired {
            if name.is_empty() {
                continue;
            }
            let active = connected.iter().any(|(key, _)| *key == id);
            if let Some(row) = devices.iter_mut().find(|row| {
                row.name.eq_ignore_ascii_case(&name)
                    || row
                        .name
                        .to_lowercase()
                        .contains(&format!("({})", name.to_lowercase()))
            }) {
                if row.endpoint.is_none() {
                    row.connected |= active;
                }
            } else {
                devices.push(Device {
                    name,
                    connected: active,
                    container: None,
                    endpoint: None,
                });
            }
        }
    }
    devices.sort_by_key(|d| (d.endpoint.is_none(), !d.connected, d.name.to_lowercase()));
    Ok(Inventory { enabled, devices })
}

pub fn change(id: &str, connect: bool) -> Result<(), String> {
    if radio().and_then(|r| r.State().ok()) != Some(RadioState::On) {
        return Err("Turn Bluetooth on first".into());
    }
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|_| "Audio service unavailable")?;
        let dev = en
            .GetDevice(&HSTRING::from(id))
            .map_err(|_| "Device no longer available")?;
        let state = dev.GetState().map_err(|_| "Cannot read audio state")?;
        let target = if connect {
            DEVICE_STATE_ACTIVE
        } else {
            DEVICE_STATE_UNPLUGGED
        };
        if state == target {
            return Ok(());
        }
        if state != DEVICE_STATE_ACTIVE && state != DEVICE_STATE_UNPLUGGED {
            return Err("Device unavailable".into());
        }
        let op = operation(connect);
        let ks = control(&en, &dev, op).ok_or("Driver cannot switch this device")?;
        let mut bytes = 0;
        ks.KsProperty(
            &property(op, KSPROPERTY_TYPE_GET),
            size_of::<KSIDENTIFIER>() as u32,
            ptr::null_mut(),
            0,
            &mut bytes,
        )
        .map_err(|_| "Bluetooth request failed")?;
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(250));
            if dev.GetState().ok() == Some(target) {
                return Ok(());
            }
        }
    }
    Err("No confirmation. Refresh to retry.".into())
}

#[test]
fn explicit_actions() {
    assert_eq!(operation(true), KSPROPERTY_ONESHOT_RECONNECT);
    assert_eq!(operation(false), KSPROPERTY_ONESHOT_DISCONNECT);
}
#[test]
#[ignore = "requires a Bluetooth adapter"]
fn probe_without_connecting() {
    crate::winsys::com_init();
    let result = read().unwrap();
    println!(
        "Radio enabled: {}, paired rows: {}, driver controls: {}",
        result.enabled,
        result.devices.len(),
        result
            .devices
            .iter()
            .filter(|r| r.endpoint.is_some())
            .count()
    );
}

#[test]
fn headset_profiles_are_grouped_by_physical_id() {
    let make = |id, active, name: &str| Device {
        container: Some(windows::core::GUID::from_u128(id)),
        name: name.into(),
        endpoint: Some(name.into()),
        connected: active,
    };
    let mut rows = vec![];
    group(&mut rows, make(1, false, "Studio"));
    group(&mut rows, make(1, true, "Studio Hands-Free"));
    group(&mut rows, make(2, false, "Studio"));
    assert_eq!(rows.len(), 2);
    assert!(rows[0].connected);
    assert_eq!(rows[0].endpoint.as_deref(), Some("Studio Hands-Free"));
}
