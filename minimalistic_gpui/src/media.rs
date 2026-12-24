//! Port of SpotifyMediaController. Blocking calls: run on a COM-initialised
//! worker thread (see winsys::spawn_com), never on the UI thread.

use std::sync::{Arc, Mutex};

use windows::core::Interface;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub thumb: Option<Arc<Vec<u8>>>,
}

type ThumbCache = Option<((String, String), Option<Arc<Vec<u8>>>)>;
static LAST_THUMB: Mutex<ThumbCache> = Mutex::new(None);

fn read_thumb(props: &Props) -> Option<Arc<Vec<u8>>> {
    use windows::Storage::Streams::{DataReader, IInputStream};
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
    let size = u32::try_from(stream.Size().ok()?).ok()?;
    if size == 0 || size > 8 * 1024 * 1024 {
        return None;
    }
    let input: IInputStream = stream.cast().ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size).ok()?.get().ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(Arc::new(buf))
}

fn spotify_session() -> windows::core::Result<Option<GlobalSystemMediaTransportControlsSession>> {
    // Keep one media manager across the dock, artwork and timeline polls.
    // Always re-enumerate sessions so restarting Spotify does not pin an old session.
    static MANAGER: Mutex<Option<GlobalSystemMediaTransportControlsSessionManager>> = Mutex::new(None);
    let sessions = {
        let mut cache = MANAGER.lock().unwrap();
        if cache.is_none() {
            *cache = Some(GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()?);
        }
        match cache.as_ref().unwrap().GetSessions() {
            Ok(sessions) => sessions,
            Err(error) => {
                *cache = None;
                return Err(error);
            }
        }
    };
    let mut fallback = None;
    for s in sessions {
        let Ok(id) = s.SourceAppUserModelId() else { continue };
        if !id.to_string().to_lowercase().contains("spotify") { continue; }
        if s.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).ok() == Some(Status::Playing) {
            return Ok(Some(s));
        }
        fallback.get_or_insert(s);
    }
    Ok(fallback)
}

#[allow(dead_code)]
pub fn playback_state() -> windows::core::Result<Option<bool>> {
    let Some(s)=spotify_session()? else {return Ok(None)};
    Ok(Some(s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing))
}

pub fn try_info(with_art: bool) -> windows::core::Result<Option<MediaInfo>> {
    let Some(s) = spotify_session()? else { return Ok(None) };
    let props = s.TryGetMediaPropertiesAsync()?.get()?;
    // Compared by enum value (Playing == 4), not by string, as learned earlier.
    let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
    let title = props.Title()?.to_string();
    let artist = props.Artist()?.to_string();
    // Only re-read the album art when the track changes.
    let key = (title.clone(), artist.clone());
    let thumb = if with_art {
        let mut last = LAST_THUMB.lock().unwrap();
        match &*last {
            Some((k, t)) if *k == key => t.clone(),
            _ => {
                let t = read_thumb(&props);
                *last = Some((key, t.clone()));
                t
            }
        }
    } else {
        None
    };
    Ok(Some(MediaInfo {
        title: if title.is_empty() { "Unknown Song".into() } else { title },
        artist: if artist.is_empty() { "Unknown Artist".into() } else { artist },
        playing,
        thumb,
    }))
}

pub fn get_info() -> Option<MediaInfo> {
    try_info(true).ok().flatten()
}

/// Compact views only need text and playback state.
#[allow(dead_code)]
pub fn get_info_without_art() -> Option<MediaInfo> {
    try_info(false).ok().flatten()
}

/// "toggle" | "next" | "previous"
pub fn command(cmd: &str) -> bool {
    let run = || -> windows::core::Result<bool> {
        let Some(s) = spotify_session()? else { return Ok(false) };
        match cmd {
            "play" => s.TryPlayAsync()?.get(),
            "pause" => s.TryPauseAsync()?.get(),
            "toggle" => s.TryTogglePlayPauseAsync()?.get(),
            "next" => s.TrySkipNextAsync()?.get(),
            "previous" => s.TrySkipPreviousAsync()?.get(),
            _ => Ok(false),
        }
    };
    run().unwrap_or(false)
}

/// Current position and duration in seconds for the desktop player.
pub fn timeline() -> Option<(u64,u64)> {
    let t=spotify_session().ok()??.GetTimelineProperties().ok()?;
    let start=t.StartTime().ok()?.Duration;
    let end=t.EndTime().ok()?.Duration;
    if end<=start{return None;}
    Some((((t.Position().ok()?.Duration-start).max(0)/10_000_000) as u64, ((end-start)/10_000_000) as u64))
}

pub fn seek(fraction:f32)->Option<bool>{
    let s=spotify_session().ok()??;
    let t=s.GetTimelineProperties().ok()?;
    let start=t.StartTime().ok()?.Duration;
    let end=t.EndTime().ok()?.Duration;
    if end<=start{return None;}
    let target=start+((end-start) as f64*fraction.clamp(0.,1.) as f64) as i64;
    s.TryChangePlaybackPositionAsync(target).ok()?.get().ok()
}
