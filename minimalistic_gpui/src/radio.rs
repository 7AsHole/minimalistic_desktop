use std::{
    thread,
    time::{Duration, Instant},
};
use windows::{
    Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState},
    Foundation::IAsyncOperation,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Wifi,
    Bluetooth,
}
impl Kind {
    fn native(self) -> RadioKind {
        match self {
            Self::Wifi => RadioKind::WiFi,
            Self::Bluetooth => RadioKind::Bluetooth,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum State {
    #[default]
    Loading,
    Unavailable,
    Blocked,
    On,
    Off,
}
impl State {
    fn from_windows(s: RadioState) -> Self {
        match s {
            RadioState::On => Self::On,
            RadioState::Off => Self::Off,
            RadioState::Disabled => Self::Blocked,
            _ => Self::Unavailable,
        }
    }
    pub fn target(self) -> Option<bool> {
        match self {
            Self::On => Some(false),
            Self::Off => Some(true),
            _ => None,
        }
    }
}
#[derive(Default)]
pub struct Snapshot {
    pub wifi: State,
    pub bluetooth: State,
    pub sampled: Option<Instant>,
}
impl Snapshot {
    pub fn get(&self, kind: Kind) -> State {
        match kind {
            Kind::Wifi => self.wifi,
            Kind::Bluetooth => self.bluetooth,
        }
    }
}
fn adapters() -> Vec<Radio> {
    Radio::GetRadiosAsync()
        .and_then(|op| op.get())
        .map(|list| list.into_iter().collect())
        .unwrap_or_default()
}
fn find(list: &[Radio], kind: Kind) -> Option<&Radio> {
    list.iter().find(|r| r.Kind().ok() == Some(kind.native()))
}
pub fn read() -> Snapshot {
    let sampled = Some(Instant::now());
    let list = adapters();
    let state = |kind| {
        find(&list, kind)
            .and_then(|r| r.State().ok())
            .map(State::from_windows)
            .unwrap_or(State::Unavailable)
    };
    Snapshot {
        wifi: state(Kind::Wifi),
        bluetooth: state(Kind::Bluetooth),
        sampled,
    }
}

pub fn set(
    access: IAsyncOperation<RadioAccessStatus>,
    kind: Kind,
    on: bool,
) -> Result<(), &'static str> {
    if access.get().ok() != Some(RadioAccessStatus::Allowed) {
        return Err("Access denied");
    }
    let list = adapters();
    let r = find(&list, kind).ok_or("Unavailable")?;
    let target = if on { RadioState::On } else { RadioState::Off };
    if r.State().ok() == Some(target) {
        return Ok(());
    }
    if r.SetStateAsync(target).and_then(|op| op.get()).ok() != Some(RadioAccessStatus::Allowed) {
        return Err("Not allowed");
    }
    // Acceptance is asynchronous. Only mark the change when Windows reports it.
    for _ in 0..40 {
        if r.State().ok() == Some(target) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("Not confirmed")
}

#[test]
fn only_available_radios_toggle() {
    assert_eq!(State::from_windows(RadioState::On).target(), Some(false));
    assert_eq!(State::from_windows(RadioState::Off).target(), Some(true));
    for state in [
        State::Loading,
        State::from_windows(RadioState::Disabled),
        State::from_windows(RadioState::Unknown),
    ] {
        assert_eq!(state.target(), None);
    }
    assert_eq!(Kind::Wifi.native(), RadioKind::WiFi);
    assert_eq!(Kind::Bluetooth.native(), RadioKind::Bluetooth);
}

#[test]
#[ignore = "reads the Windows radio list without changing it"]
fn read_only_probe() {
    crate::winsys::com_init();
    let s = read();
    println!("Wi-Fi {:?}, Bluetooth {:?}", s.wifi, s.bluetooth);
    assert!(s.wifi.target().is_some() && s.bluetooth.target().is_some());
}
