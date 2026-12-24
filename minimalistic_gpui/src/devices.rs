use crate::{radio, winsys};
use gpui::RenderImage;
use std::{sync::Arc, time::Duration};
use windows::{
    Devices::{
        Bluetooth::{BluetoothConnectionStatus, BluetoothDevice},
        Enumeration::DeviceInformation,
    },
    Networking::Connectivity::NetworkInformation,
};

#[derive(Default)]
pub struct Devices {
    pub radios: radio::Snapshot,
    pub network: String,
    pub bluetooth: String,
    pub outputs: Vec<crate::output::Output>,
}

fn network() -> Option<String> {
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    if p.IsWlanConnectionProfile().ok()? {
        return Some(
            p.WlanConnectionProfileDetails()
                .and_then(|d| d.GetConnectedSsid())
                .map(|s| s.to_string())
                .unwrap_or_else(|_| "Wi-Fi connected".into()),
        );
    }
    Some(match p.NetworkAdapter().ok()?.IanaInterfaceType().ok()? {
        6 => "Ethernet".into(),
        _ => p.ProfileName().ok()?.to_string(),
    })
}

fn bluetooth() -> Option<String> {
    let connected = || -> Option<String> {
        let query = BluetoothDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        )
        .ok()?;
        let list = DeviceInformation::FindAllAsyncAqsFilter(&query)
            .ok()?
            .get()
            .ok()?;
        let count = list.Size().ok()?;
        let name = list.GetAt(0).ok()?.Name().ok()?.to_string();
        Some(if count > 1 {
            format!("{name} +{}", count - 1)
        } else {
            name
        })
    };
    Some(connected().unwrap_or_else(|| "On".into()))
}

pub enum Update {
    Devices(Devices),
    Brightness(Option<u32>),
}

pub(crate) fn cover(data: &[u8]) -> Option<Arc<RenderImage>> {
    let mut image = image::load_from_memory(data)
        .ok()?
        .thumbnail(112, 112)
        .grayscale()
        .into_rgba8();
    for p in image.pixels_mut() {
        p.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

// Dropping the panel receiver cancels refreshes. The worker never blocks the audio thread.
pub fn watch() -> async_channel::Receiver<Update> {
    let (tx, rx) = async_channel::bounded(4);
    let light = tx.clone();
    winsys::spawn_com(move || {
        let _ = light.send_blocking(Update::Brightness(winsys::get_brightness()));
    });
    winsys::spawn_com(move || {
        while !tx.is_closed() {
            let radios = radio::read();
            let devices = Devices {
                network: if radios.wifi == radio::State::On {
                    network().unwrap_or_else(|| "Not connected".into())
                } else {
                    String::new()
                },
                outputs: crate::output::outputs().unwrap_or_default(),
                bluetooth: if radios.bluetooth == radio::State::On {
                    bluetooth().unwrap_or_else(|| "On".into())
                } else {
                    String::new()
                },
                radios,
            };
            if tx.send_blocking(Update::Devices(devices)).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    });
    rx
}
