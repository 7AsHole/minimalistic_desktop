use crate::{media, winsys};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{RegisterHotKey, MOD_ALT, MOD_NOREPEAT},
        WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY},
    },
};

pub const SPOTIFY: &str = "spotify.exe";

#[derive(Default, PartialEq, Clone)]
pub struct Snapshot {
    pub master: Option<(u32, bool)>,
    pub mic: Option<bool>,
    pub apps: Vec<(String, String, u32)>,
    pub player: Player,
    pub clock: String,
    pub battery: Option<(Option<u8>, bool)>,
}

#[derive(Default, PartialEq, Clone)]
pub struct Player {
    pub track: Option<(String, String, bool)>,
    pub art: Option<std::sync::Arc<gpui::RenderImage>>,
    pub time: Option<(u64, u64)>,
}

enum PlayerCommand {
    Playback(&'static str),
    Seek(f32),
}

impl Player {
    fn confirm(&mut self, reported: Option<(String, String, bool)>, pending: bool) -> bool {
        if pending
            && self
                .track
                .as_ref()
                .zip(reported.as_ref())
                .is_some_and(|(old, new)| old.0 == new.0 && old.1 == new.1 && old.2 != new.2)
        {
            return false;
        }
        self.track = reported;
        true
    }
}

#[test]
fn delayed_playback_confirmation() {
    let song = |playing| Some(("Song".to_string(), "Artist".to_string(), playing));
    for playing in [true, false] {
        let mut player = Player {
            track: song(playing),
            ..Default::default()
        };
        assert!(!player.confirm(song(!playing), true));
        assert_eq!(player.track, song(playing));
        assert!(player.confirm(song(playing), true));
        assert!(player.confirm(song(!playing), false));
        assert_eq!(player.track, song(!playing));
    }
}

// One COM worker shares a single decoded cover and timeline across all views.
// A stalled Windows media call must not delay mic, volume or tray updates.
fn player_worker(
    events: async_channel::Sender<Event>,
) -> mpsc::SyncSender<(Instant, PlayerCommand)> {
    let (tx, rx) = mpsc::sync_channel::<(Instant, PlayerCommand)>(8);
    winsys::spawn_com(move || {
        let mut player = Player::default();
        let mut sent = Player::default();
        let mut thumb = None;
        let mut settling = None;
        let mut refresh = Instant::now();
        while !events.is_closed() {
            if Instant::now() >= refresh {
                match media::try_info(true) {
                    Ok(info) => {
                        let reported = info
                            .as_ref()
                            .map(|m| (m.title.clone(), m.artist.clone(), m.playing));
                        let pending = settling.is_some_and(|t| Instant::now() < t);
                        if player.confirm(reported, pending) {
                            settling = None;
                            let next = info.and_then(|m| m.thumb);
                            if thumb != next {
                                player.art =
                                    next.as_deref().and_then(|data| crate::devices::cover(data));
                                thumb = next;
                            }
                            player.time = if player.track.is_some() {
                                media::timeline()
                            } else {
                                None
                            };
                        }
                        refresh = Instant::now()
                            + Duration::from_millis(if settling.is_some() { 150 } else { 1200 });
                    }
                    Err(_) => {
                        refresh = Instant::now() + Duration::from_secs(2);
                    }
                }
            }
            if player != sent {
                if events.send_blocking(Event::Media(player.clone())).is_err() {
                    break;
                }
                sent = player.clone();
            }
            let cmd = match rx.recv_timeout(refresh.saturating_duration_since(Instant::now())) {
                Ok((at, c)) if at.elapsed() < Duration::from_secs(1) => c,
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            };
            match cmd {
                PlayerCommand::Seek(f) => {
                    let _ = media::seek(f);
                    refresh = Instant::now() + Duration::from_millis(200);
                }
                PlayerCommand::Playback(c) => {
                    let accepted = media::command(c);
                    settling = None;
                    refresh = Instant::now();
                    if accepted && matches!(c, "toggle" | "play" | "pause") {
                        if let Some((_, _, playing)) = &mut player.track {
                            *playing = match c {
                                "play" => true,
                                "pause" => false,
                                _ => !*playing,
                            };
                            settling = Some(refresh + Duration::from_millis(850));
                            refresh += Duration::from_millis(120);
                        }
                    }
                }
            }
        }
    });
    tx
}

pub enum Event {
    Media(Player),
    State(Snapshot),
    Mixer,
    Preview(crate::Panel),
    Outputs,
    Wifi,
    Bluetooth,
    Reveal(bool),
    Pointer((i32, i32)),
    MicStatus(Option<bool>),

    Tasks(Vec<crate::tasks::Item>, crate::tasks::Icons),
    Update(crate::updater::Status),
    Warning(String),
    Exit,
}

#[derive(Clone)]
pub enum Command {
    Set(String, u32),
    Adjust(String, i32),
    MasterMute,
    Seek(f32),
    Mic,
    Playback(&'static str),
    Expanded(bool),
    InstallUpdate(crate::updater::Release),
}

fn keys(events: async_channel::Sender<Event>, commands: mpsc::Sender<Command>) {
    thread::spawn(move || unsafe {
        for (id, key) in [(1, b'V'), (2, b'M'), (3, b'S')] {
            if RegisterHotKey(HWND::default(), id, MOD_ALT | MOD_NOREPEAT, key.into()).is_err() {
                let _ = events.send_blocking(Event::Warning(format!("Alt+{} in use", key as char)));
            }
        }
        let hook = crate::winkey::install();
        if hook.is_err() {
            let _ = events.try_send(Event::Warning("Win unavailable · Alt+S".into()));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            if msg.message == WM_HOTKEY {
                dispatch(msg.wParam.0, &events, &commands);
            } else if msg.message == crate::winkey::TOGGLE {
                let _ = events.try_send(Event::Preview(crate::Panel::Start));
            }
        }
        if let Ok(hook) = hook {
            let _ = windows::Win32::UI::WindowsAndMessaging::UnhookWindowsHookEx(hook);
        }
    });
}

// The first scan warms icons. After that, sleep indefinitely while hidden
// and refresh immediately on reveal, including Start opened by the Win key.
fn next_scan(visibility: &mpsc::Receiver<bool>, shown: &mut bool) -> bool {
    loop {
        let next = if *shown {
            match visibility.recv_timeout(Duration::from_millis(1200)) {
                Ok(value) => value,
                Err(mpsc::RecvTimeoutError::Timeout) => return true,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        } else {
            let Ok(value) = visibility.recv() else {
                return false;
            };
            value
        };
        *shown = visibility.try_iter().last().unwrap_or(next);
        if *shown {
            return true;
        }
    }
}

#[test]
fn scan_tracks_visibility_and_disconnect() {
    let (tx, rx) = mpsc::channel();
    let mut shown = false;
    tx.send(true).unwrap();
    assert!(next_scan(&rx, &mut shown));
    tx.send(false).unwrap();
    tx.send(true).unwrap();
    tx.send(false).unwrap();
    drop(tx);
    assert!(!next_scan(&rx, &mut shown));
    assert!(!shown);
}

pub fn start(
    scale: f32,
    visibility: mpsc::Receiver<bool>,
) -> (mpsc::Sender<Command>, async_channel::Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let (events, stream) = async_channel::bounded(32);
    let smoke_test = std::env::args().any(|arg| arg == "--smoke-test");
    crate::autohide::watch(events.clone(), scale, smoke_test, tx.clone());
    if smoke_test {
        // Exercise the same toggle path without reserving keys or changing audio.
        let test = events.clone();
        thread::spawn(move || {
            for (seconds, event) in [
                (1, Event::Preview(crate::Panel::Start)),
                (3, Event::Preview(crate::Panel::Control)),
                (4, Event::Outputs),
                (2, Event::Wifi),
                (3, Event::Bluetooth),
                (3, Event::Preview(crate::Panel::Calendar)),
                (3, Event::MicStatus(Some(true))),
                (2, Event::MicStatus(Some(false))),
                (3, Event::Mixer),
                (1, Event::MicStatus(None)),
                (3, Event::Mixer),
                (3, Event::Exit),
            ] {
                thread::sleep(Duration::from_secs(seconds));
                if test.send_blocking(event).is_err() {
                    break;
                }
            }
        });
    } else {
        if !std::env::args().any(|a| a == "--desktop-preview") {
            keys(events.clone(), tx.clone());
            crate::updater::start(events.clone());
        }
    }
    let icons = !std::env::args().any(|a| a == "--labels");
    let dock = events.clone();
    winsys::spawn_com(move || {
        let mut cache = crate::tasks::Icons::new();
        let mut previous = None;
        let mut shown = false;
        loop {
            let rows = crate::tasks::scan();
            if previous.as_ref() != Some(&rows) {
                if icons {
                    cache.retain(|path, _| rows.iter().any(|r| &r.path == path));
                    for row in &rows {
                        cache
                            .entry(row.path.clone())
                            .or_insert_with(|| crate::tasks::icon(&row.path));
                    }
                }
                previous = Some(rows.clone());
                if dock
                    .send_blocking(Event::Tasks(rows, cache.clone()))
                    .is_err()
                {
                    break;
                }
            }
            if !next_scan(&visibility, &mut shown) {
                break;
            }
        }
    });
    let player = player_worker(events.clone());
    winsys::spawn_com(move || {
        let mut expanded = false;
        let mut sent = None;
        loop {
            let mut state = Snapshot {
                master: winsys::get_volume(),
                mic: winsys::is_mic_muted(),
                apps: if expanded {
                    winsys::list_sessions()
                        .into_iter()
                        .map(|app| (app.key, app.label, (app.volume * 100.).round() as u32))
                        .collect()
                } else {
                    // The dock and desktop need just the first Spotify session.
                    winsys::get_app_volume(SPOTIFY)
                        .map(|v| (SPOTIFY.into(), "Spotify".into(), (v * 100.).round() as u32))
                        .into_iter()
                        .collect()
                },
                player: Player::default(),
                battery: winsys::get_battery(),
                clock: chrono::Local::now().format("%H:%M").to_string(),
            };
            if sent.as_ref() != Some(&state) {
                if events.send_blocking(Event::State(state.clone())).is_err() {
                    break;
                }
                sent = Some(state.clone());
            }
            let delay = Duration::from_millis(if expanded { 400 } else { 1500 });

            let first = match rx.recv_timeout(delay) {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            };
            // Merge consecutive drag positions so slow audio drivers cannot build up a backlog.
            let mut pending = std::iter::once(first).chain(rx.try_iter()).peekable();
            while let Some(command) = pending.next() {
                match command {
                    Command::Set(key, v) => {
                        state.apply_volume(&key, Some(v), 0);
                        if !matches!(pending.peek(),Some(Command::Set(next,_)|Command::Adjust(next,_)) if *next==key)
                        {
                            write_volume(&key, v);
                        }
                    }
                    Command::Adjust(key, delta) => {
                        let Some(v) = state.apply_volume(&key, None, delta) else {
                            continue;
                        };
                        if !matches!(pending.peek(),Some(Command::Set(next,_)|Command::Adjust(next,_)) if *next==key)
                        {
                            write_volume(&key, v);
                        }
                    }
                    Command::Seek(fraction) => {
                        if !matches!(pending.peek(), Some(Command::Seek(_))) {
                            let _ =
                                player.try_send((Instant::now(), PlayerCommand::Seek(fraction)));
                        }
                    }
                    Command::MasterMute => winsys::toggle_volume_mute(),
                    Command::Mic => {
                        winsys::toggle_mic_mute();
                        // Report the endpoint state, even if the requested change failed.
                        if events
                            .send_blocking(Event::MicStatus(winsys::is_mic_muted()))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Command::Playback(c) => {
                        let _ = player.try_send((Instant::now(), PlayerCommand::Playback(c)));
                    }
                    Command::Expanded(value) => expanded = value,
                    Command::InstallUpdate(release) => {
                        crate::updater::install(release, events.clone());
                    }
                }
            }
        }
    });
    (tx, stream)
}

// Apply each relative step to the last value in this batch, even if the GUI
// hasn't received a fresh Windows snapshot between wheel events.
impl Snapshot {
    pub fn spotify_volume(&self) -> Option<u32> {
        self.apps
            .iter()
            .find(|app| app.0 == SPOTIFY)
            .map(|app| app.2)
    }
    pub fn desktop_changed(&self, next: &Self) -> bool {
        self.clock != next.clock
            || self.battery != next.battery
            || self.spotify_volume() != next.spotify_volume()
    }
    fn apply_volume(&mut self, key: &str, absolute: Option<u32>, delta: i32) -> Option<u32> {
        let volume = if key.is_empty() {
            &mut self.master.as_mut()?.0
        } else {
            &mut self.apps.iter_mut().find(|a| a.0 == key)?.2
        };
        *volume = absolute.unwrap_or_else(|| crate::wheel::shifted(*volume, delta));
        Some(*volume)
    }
}
fn write_volume(key: &str, value: u32) {
    if key.is_empty() {
        winsys::set_volume(value)
    } else {
        winsys::set_app_volume(key, value as f32 / 100.)
    }
}
#[test]
fn desktop_ignores_unrelated_audio_changes() {
    let a = Snapshot::default();
    let mut b = a.clone();
    b.master = Some((20, false));
    b.mic = Some(true);
    b.apps.push(("other.exe".into(), "Other".into(), 30));
    assert!(!a.desktop_changed(&b));
    b.apps.push((SPOTIFY.into(), "Spotify".into(), 50));
    assert!(a.desktop_changed(&b));
    b.apps.clear();
    b.clock = "10:10".into();
    assert!(a.desktop_changed(&b));
}
#[test]
fn queued_volume_steps_stay_on_target() {
    let mut state = Snapshot {
        master: Some((50, false)),
        apps: vec![(SPOTIFY.into(), "Spotify".into(), 50)],
        ..Default::default()
    };
    for _ in 0..4 {
        state.apply_volume(SPOTIFY, None, 2);
    }
    assert_eq!(state.apps[0].2, 58);
    assert_eq!(state.apply_volume("", None, -2), Some(48));
    assert_eq!(state.apply_volume("closed.exe", None, 2), None);
    assert_eq!(state.master, Some((48, false)));
}
// Global shortcuts stay independent of the GPUI window visibility.
fn dispatch(id: usize, events: &async_channel::Sender<Event>, commands: &mpsc::Sender<Command>) {
    match id {
        1 => {
            let _ = events.send_blocking(Event::Mixer);
        }
        2 => {
            let _ = commands.send(Command::Mic);
        }
        3 => {
            let _ = events.send_blocking(Event::Preview(crate::Panel::Start));
        }
        _ => {}
    }
}

#[test]
fn shortcuts_work_without_a_window() {
    let (events, stream) = async_channel::unbounded();
    let (commands, rx) = mpsc::channel();
    dispatch(2, &events, &commands);
    assert!(matches!(rx.try_recv(), Ok(Command::Mic)));
    assert!(stream.is_empty());
    dispatch(1, &events, &commands);
    assert!(matches!(stream.try_recv(), Ok(Event::Mixer)));
    dispatch(3, &events, &commands);
    assert!(matches!(
        stream.try_recv(),
        Ok(Event::Preview(crate::Panel::Start))
    ));
    assert!(stream.is_empty());
}
