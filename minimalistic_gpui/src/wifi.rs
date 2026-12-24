use std::{ptr, thread, time::Duration};
use windows::{
    core::{GUID, HSTRING, PCWSTR},
    Win32::{Foundation::HANDLE, NetworkManagement::WiFi::*},
};

#[derive(Clone)]
pub struct Network {
    adapter: GUID,
    profile: String,
    pub name: String,
    pub current: bool,
    ssid: Vec<u8>,
    pub security: Security,
    pub signal: Option<u32>,
}

impl Network {
    pub fn known(&self) -> bool {
        !self.profile.is_empty()
    }
}
struct Session(HANDLE);
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            WlanCloseHandle(self.0, None);
        }
    }
}
struct Allocation<T>(*mut T);
impl<T> Drop for Allocation<T> {
    fn drop(&mut self) {
        unsafe {
            WlanFreeMemory(self.0.cast());
        }
    }
}

fn check(code: u32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        5 => Err("Allow location access for Wi-Fi".into()),
        1062 => Err("Wi-Fi service is stopped".into()),
        0x80342002 => Err("Wi-Fi is turned off".into()),
        _ => Err(format!("Wi-Fi error {code}")),
    }
}
fn profile_name(data: &[u16]) -> String {
    String::from_utf16_lossy(&data[..data.iter().position(|x| *x == 0).unwrap_or(data.len())])
}
impl Session {
    fn open() -> Result<Self, String> {
        let mut handle = HANDLE::default();
        let mut version = 0;
        unsafe {
            check(WlanOpenHandle(2, None, &mut version, &mut handle))?;
        }
        Ok(Self(handle))
    }
    fn adapters(&self) -> Result<Vec<GUID>, String> {
        unsafe {
            let mut data = ptr::null_mut();
            check(WlanEnumInterfaces(self.0, None, &mut data))?;
            let list = Allocation(data);
            if list.0.is_null() || (*data).dwNumberOfItems == 0 {
                return Err("No Wi-Fi adapter".into());
            }
            // WLAN buffers end with a variable-length array owned by the API.
            let items = std::slice::from_raw_parts(
                ptr::addr_of!((*data).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
                (*data).dwNumberOfItems as usize,
            );
            Ok(items.iter().map(|i| i.InterfaceGuid).collect())
        }
    }

    // Location permission controls nearby scans. Saved profile names are a
    // separate list and do not imply that an access point is within reach.
    fn profiles(&self, adapter: GUID) -> Result<Vec<Network>, String> {
        use windows::Networking::Connectivity::NetworkInformation;
        let current = NetworkInformation::GetInternetConnectionProfile()
            .ok()
            .filter(|p| p.IsWlanConnectionProfile().unwrap_or(false))
            .and_then(|p| p.ProfileName().ok())
            .map(|s| s.to_string());
        unsafe {
            let mut data = ptr::null_mut();
            check(WlanGetProfileList(self.0, &adapter, None, &mut data))?;
            let list = Allocation(data);
            if list.0.is_null() || (*data).dwNumberOfItems == 0 {
                return Ok(vec![]);
            }
            let items = std::slice::from_raw_parts(
                ptr::addr_of!((*data).ProfileInfo).cast::<WLAN_PROFILE_INFO>(),
                (*data).dwNumberOfItems as usize,
            );
            Ok(items
                .iter()
                .map(|r| profile_name(&r.strProfileName))
                .filter(|p| !p.is_empty())
                .map(|profile| Network {
                    adapter,
                    current: current.as_ref() == Some(&profile),
                    name: profile.clone(),
                    profile,
                    signal: None,
                    ssid: vec![],
                    security: Security::Unsupported,
                })
                .collect())
        }
    }
    fn saved(&self, adapter: GUID) -> Result<Vec<Network>, String> {
        unsafe {
            let mut data = ptr::null_mut();
            let code = WlanGetAvailableNetworkList(self.0, &adapter, 0, None, &mut data);
            if code == 5 {
                let saved = self.profiles(adapter)?;
                if saved.is_empty() {
                    return Err("Allow location access for nearby Wi-Fi".into());
                }
                return Ok(saved);
            }
            check(code)?;
            let list = Allocation(data);
            if list.0.is_null() || (*data).dwNumberOfItems == 0 {
                return Ok(vec![]);
            }
            let items = std::slice::from_raw_parts(
                ptr::addr_of!((*data).Network).cast::<WLAN_AVAILABLE_NETWORK>(),
                (*data).dwNumberOfItems as usize,
            );
            let mut result = vec![];
            for n in items {
                let current = n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0;
                if n.dot11BssType != dot11_BSS_type_infrastructure {
                    continue;
                }
                let profile = if n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 {
                    profile_name(&n.strProfileName)
                } else {
                    String::new()
                };
                let bytes = &n.dot11Ssid.ucSSID[..(n.dot11Ssid.uSSIDLength as usize).min(32)];
                if bytes.is_empty() && profile.is_empty() {
                    continue;
                }
                let name = if bytes.is_empty() {
                    profile.clone()
                } else {
                    String::from_utf8_lossy(bytes).into_owned()
                };
                result.push(Network {
                    adapter,
                    profile,
                    name,
                    current,
                    signal: Some(n.wlanSignalQuality.min(100)),
                    ssid: bytes.to_vec(),
                    security: if n.bNetworkConnectable.as_bool() {
                        Security::detect(n)
                    } else {
                        Security::Unsupported
                    },
                });
            }
            Ok(result)
        }
    }
}

pub fn saved(refresh: bool) -> Result<Vec<Network>, String> {
    let client = Session::open()?;
    let adapters = client.adapters()?;
    if refresh {
        let mut scanning = false;
        for a in &adapters {
            scanning |= unsafe { WlanScan(client.0, a, None, None, None) == 0 };
        }
        if scanning {
            thread::sleep(Duration::from_millis(1800));
        }
    }
    let mut rows = vec![];
    let mut error = None;
    for a in adapters {
        match client.saved(a) {
            Ok(mut networks) => rows.append(&mut networks),
            Err(e) => error = Some(e),
        }
    }
    if rows.is_empty() {
        if let Some(e) = error {
            return Err(e);
        }
    }
    rows.sort_by_key(|r| (!r.current, std::cmp::Reverse(r.signal)));
    Ok(rows)
}

pub fn connect(n: &Network) -> Result<(), String> {
    if !n.known() {
        return Err("Select a saved profile".into());
    }
    let client = Session::open()?;
    let matches = |row: &Network| row.profile == n.profile && row.name == n.name;
    let available = client.saved(n.adapter)?;
    let row = available
        .iter()
        .find(|r| matches(r))
        .ok_or("Network is no longer available")?;
    if row.current {
        return Ok(());
    }
    let profile = HSTRING::from(&n.profile);
    let request = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(profile.as_ptr()),
        dot11BssType: dot11_BSS_type_infrastructure,
        ..Default::default()
    };
    unsafe {
        check(WlanConnect(client.0, &n.adapter, &request, None))?;
    }
    // WlanConnect acknowledges the request before the connection is complete.
    for _ in 0..30 {
        thread::sleep(Duration::from_millis(500));
        if client
            .saved(n.adapter)?
            .iter()
            .any(|r| r.current && matches(r))
        {
            return Ok(());
        }
    }
    Err("Connection not confirmed. Try again.".into())
}

#[test]
fn profile_preserves_spaces_and_unicode() {
    assert_eq!(profile_name(&[65, 32, 0x3a9, 0, 66]), "A Ω");
}
#[test]
#[ignore = "requires Windows Wi-Fi service"]
fn list_without_connecting() {
    crate::winsys::com_init();
    let rows = saved(false).unwrap();
    println!(
        "{} network entries, {} connected",
        rows.len(),
        rows.iter().filter(|r| r.current).count()
    );
    println!(
        "visible networks: {}",
        rows.iter().filter(|r| r.signal.is_some()).count()
    );
    assert!(rows.iter().all(|r| r.known() || !r.ssid.is_empty()));
}

// New connections use temporary native WLAN profiles. Nothing is written to a
// profile file, shell command or log. Wipe password-bearing buffers on drop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Security {
    Open,
    Wpa2,
    Wpa3,
    Unsupported,
}
impl Security {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Wpa2 => "WPA2",
            Self::Wpa3 => "WPA3",
            Self::Unsupported => "Unsupported",
        }
    }
    fn detect(n: &WLAN_AVAILABLE_NETWORK) -> Self {
        match (
            n.dot11DefaultAuthAlgorithm,
            n.dot11DefaultCipherAlgorithm,
            n.bSecurityEnabled.as_bool(),
        ) {
            (DOT11_AUTH_ALGO_80211_OPEN, DOT11_CIPHER_ALGO_NONE, false) => Self::Open,
            (DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP, true) => Self::Wpa2,
            (DOT11_AUTH_ALGO_WPA3_SAE, DOT11_CIPHER_ALGO_CCMP, true) => Self::Wpa3,
            _ => Self::Unsupported,
        }
    }
}
pub struct Secret(pub Vec<u16>);
impl Drop for Secret {
    fn drop(&mut self) {
        for unit in &mut self.0 {
            unsafe { std::ptr::write_volatile(unit, 0) }
        }
    }
}
pub struct Join {
    pub selected: Option<Network>,
    pub name: String,
    pub security: Security,
    pub password: Secret,
    pub remember: bool,
}
impl Join {
    fn ssid(&self) -> &[u8] {
        self.selected
            .as_ref()
            .map(|n| n.ssid.as_slice())
            .unwrap_or_else(|| self.name.as_bytes())
    }
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=32).contains(&self.ssid().len()) || self.name.chars().any(char::is_control) {
            return Err("Enter a network name (1–32 bytes)".into());
        }
        let key = &self.password.0;
        match self.security {
            Security::Unsupported => Err("Unsupported network security".into()),
            Security::Open => Ok(()),
            Security::Wpa2
                if key.len() == 64
                    && key
                        .iter()
                        .all(|v| *v < 128 && (*v as u8).is_ascii_hexdigit()) =>
            {
                Ok(())
            }
            _ if !(8..=63).contains(&key.len())
                || key.iter().any(|&v| !(32..=126).contains(&v)) =>
            {
                Err("Use 8–63 printable ASCII characters".into())
            }
            _ => Ok(()),
        }
    }
    fn xml(&self) -> Result<Secret, String> {
        self.validate()?;
        let mut out = Secret(Vec::with_capacity(2400));
        let add = |out: &mut Secret, s: &str| out.0.extend(s.encode_utf16());
        fn escaped(out: &mut Secret, unit: u16) {
            let escape = match unit {
                38 => "&amp;",
                60 => "&lt;",
                62 => "&gt;",
                _ => {
                    out.0.push(unit);
                    return;
                }
            };
            out.0.extend(escape.encode_utf16());
        }
        add(
            &mut out,
            r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>"#,
        );
        for u in self.name.encode_utf16() {
            escaped(&mut out, u);
        }
        add(&mut out, "</name><SSIDConfig><SSID><hex>");
        for b in self.ssid() {
            add(&mut out, &format!("{b:02X}"));
        }
        add(&mut out,"</hex></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>manual</connectionMode><MSM><security><authEncryption><authentication>");
        add(
            &mut out,
            match self.security {
                Security::Wpa2 => "WPA2PSK",
                Security::Wpa3 => "WPA3SAE",
                Security::Open => "open",
                Security::Unsupported => unreachable!(),
            },
        );
        add(&mut out, "</authentication><encryption>");
        add(
            &mut out,
            if self.security == Security::Open {
                "none"
            } else {
                "AES"
            },
        );
        add(
            &mut out,
            "</encryption><useOneX>false</useOneX></authEncryption>",
        );
        if self.security != Security::Open {
            add(&mut out, "<sharedKey><keyType>");
            add(
                &mut out,
                if self.password.0.len() == 64 {
                    "networkKey"
                } else {
                    "passPhrase"
                },
            );
            add(
                &mut out,
                "</keyType><protected>false</protected><keyMaterial>",
            );
            for &u in &self.password.0 {
                escaped(&mut out, u);
            }
            add(&mut out, "</keyMaterial></sharedKey>");
        }
        add(&mut out, "</security></MSM></WLANProfile>");
        out.0.push(0);
        Ok(out)
    }
}
fn active_ssid() -> Option<String> {
    let p = windows::Networking::Connectivity::NetworkInformation::GetInternetConnectionProfile()
        .ok()?;
    if !p.IsWlanConnectionProfile().ok()? {
        return None;
    }
    p.WlanConnectionProfileDetails()
        .and_then(|d| d.GetConnectedSsid())
        .or_else(|_| p.ProfileName())
        .ok()
        .map(|v| v.to_string())
}
pub fn join(new: Join) -> Result<String, String> {
    let client = Session::open()?;
    let adapter = match &new.selected {
        Some(n) => n.adapter,
        None => client.adapters()?[0],
    };
    if new.selected.is_none() && active_ssid().as_ref() == Some(&new.name) {
        return Err("Already connected".into());
    }
    let manual = new.selected.is_none();
    let xml = new.xml()?;
    let request = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_temporary_profile,
        strProfile: PCWSTR(xml.0.as_ptr()),
        dot11BssType: dot11_BSS_type_infrastructure,
        ..Default::default()
    };
    unsafe {
        check(WlanConnect(client.0, &adapter, &request, None))?;
    }
    drop(xml);
    let name = new.name.clone();
    let remember = new.remember;
    let ssid = new.ssid().to_vec();
    drop(new);
    for _ in 0..30 {
        thread::sleep(Duration::from_millis(500));
        if (manual && active_ssid().as_ref() == Some(&name))
            || client
                .saved(adapter)?
                .iter()
                .any(|r| r.current && r.ssid == ssid)
        {
            if remember {
                let title = HSTRING::from(&name);
                let code = unsafe {
                    WlanSaveTemporaryProfile(
                        client.0,
                        &adapter,
                        &title,
                        PCWSTR::null(),
                        WLAN_PROFILE_USER,
                        false,
                        None,
                    )
                };
                if code != 0 {
                    return Ok("Connected · Windows could not save".into());
                }
            }
            return Ok("Connected".into());
        }
    }
    Err("Not confirmed. Check password and range.".into())
}

#[test]
fn temporary_profiles_escape_text_and_preserve_ssid_bytes() {
    let mut entry = Join {
        selected: None,
        name: "A&B".into(),
        security: Security::Wpa2,
        password: Secret("test<&>1".encode_utf16().collect()),
        remember: false,
    };
    let xml = String::from_utf16(&entry.xml().unwrap().0).unwrap();
    assert!(xml.contains("<name>A&amp;B</name>"));
    assert!(xml.contains("<hex>412642</hex>"));
    assert!(xml.contains("test&lt;&amp;&gt;1"));
    entry.password = Secret(vec![65; 7]);
    assert!(entry.validate().is_err());
    entry.security = Security::Open;
    assert!(!String::from_utf16(&entry.xml().unwrap().0)
        .unwrap()
        .contains("sharedKey"));
    entry.name = "x".repeat(33);
    assert!(entry.validate().is_err());
}

#[test]
fn personal_keys_and_unsupported_security() {
    let mut j = Join {
        selected: None,
        name: "Test".into(),
        security: Security::Wpa2,
        password: Secret(vec![65; 64]),
        remember: false,
    };
    assert!(String::from_utf16(&j.xml().unwrap().0)
        .unwrap()
        .contains("<keyType>networkKey</keyType>"));
    j.password.0[0] = 90;
    assert!(j.validate().is_err());
    j.security = Security::Wpa3;
    assert!(j.validate().is_err());
    j.password.0.pop();
    assert!(String::from_utf16(&j.xml().unwrap().0)
        .unwrap()
        .contains("WPA3SAE"));
    j.security = Security::Unsupported;
    assert!(j.xml().is_err());
    let enterprise = WLAN_AVAILABLE_NETWORK {
        dot11DefaultAuthAlgorithm: DOT11_AUTH_ALGO_RSNA,
        dot11DefaultCipherAlgorithm: DOT11_CIPHER_ALGO_CCMP,
        bSecurityEnabled: true.into(),
        ..Default::default()
    };
    assert_eq!(Security::detect(&enterprise), Security::Unsupported);
}
