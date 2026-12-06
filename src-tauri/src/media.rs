use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::sync_channel,
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use windows::{
    core::{Error, RuntimeType, HRESULT},
    Foundation::TypedEventHandler,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as ManagerApi,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackControls as Controls,
        GlobalSystemMediaTransportControlsSessionPlaybackInfo as Playback,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        GlobalSystemMediaTransportControlsSessionTimelineProperties as Timeline,
    },
    Storage::Streams::DataReader,
    Win32::{
        Foundation::ERROR_TIMEOUT,
        System::{
            Com::{CoDecrementMTAUsage, CoIncrementMTAUsage, CO_MTA_USAGE_COOKIE},
            WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
        },
    },
};
use windows_future::{AsyncOperationCompletedHandler, AsyncStatus, IAsyncOperation};

const TICKS_PER_SECOND: f64 = 10_000_000.0;
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(1050);
const MEDIA_RETRY_INTERVAL: Duration = Duration::from_secs(2);
const METADATA_RECHECK_INTERVAL: Duration = Duration::from_secs(15);
const MEDIA_OPERATION_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SpotifyTimeline {
    position: f64,
    duration: f64,
    updated_at: Option<f64>,
    playback_rate: f64,
    can_seek: bool,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Spotify {
    available: bool,
    title: String,
    artist: String,
    artwork: Option<String>,
    #[serde(flatten)]
    buttons: PlaybackButtons,
    timeline: Option<SpotifyTimeline>,
}

#[derive(Default)]
pub struct MediaState {
    spotify: Mutex<SpotifyReader>,
    revision: AtomicU64,
}

#[derive(Default)]
struct SpotifyReader {
    session: Option<SpotifySession>,
    manager: Option<ManagerApi>,
    latest: Option<Snapshot>,
    apartment: Option<MediaApartment>,
}

struct Snapshot {
    revision: u64,
    read_at: Instant,
    result: Result<Spotify, String>,
}

impl Snapshot {
    fn is_current(&self, revision: u64) -> bool {
        let interval = if self.result.is_ok() {
            SNAPSHOT_INTERVAL
        } else {
            MEDIA_RETRY_INTERVAL
        };
        self.revision == revision && self.read_at.elapsed() < interval
    }
}

struct SpotifySession {
    handle: Session,
    metadata_changed: Arc<AtomicBool>,
    token: Option<i64>,
    metadata_next_check: Instant,
    track: Option<Track>,
}

struct Track {
    title: String,
    artist: String,
    album: String,
    artwork: Option<String>,
}

#[derive(Clone)]
pub(crate) struct MediaIdentity {
    pub(crate) model_ids: Vec<String>,
    pub(crate) executable: Option<PathBuf>,
}

impl MediaIdentity {
    pub(crate) fn is_known(&self) -> bool {
        !self.model_ids.is_empty() || self.executable.is_some()
    }

    fn match_strength(&self, source: &str) -> Option<u8> {
        if self.model_ids.iter().any(|id| id.eq_ignore_ascii_case(source)) {
            return Some(2);
        }
        let executable = self.executable.as_deref()?;
        let source_path = Path::new(source);
        if source_path.is_absolute() {
            return executable
                .as_os_str()
                .eq_ignore_ascii_case(source)
                .then_some(2);
        }
        // Unpackaged sessions can report an executable name instead of an explicit AppUserModelID.
        ([executable.file_name(), executable.file_stem()]
            .into_iter()
            .flatten()
            .any(|name| name.eq_ignore_ascii_case(source)))
        .then_some(1)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlaybackButtons {
    playing: bool,
    can_previous: bool,
    can_toggle: bool,
    can_next: bool,
}

impl PlaybackButtons {
    fn read(playback: &Playback, controls: &Controls) -> windows::core::Result<Self> {
        let status = playback.PlaybackStatus()?;
        if status == Status::Closed {
            return Ok(Self::default());
        }
        let playing = status == Status::Playing;
        let can_toggle = controls.IsPlayPauseToggleEnabled().unwrap_or(false)
            || if playing {
                controls.IsPauseEnabled()
            } else {
                controls.IsPlayEnabled()
            }
            .unwrap_or(false);
        Ok(Self {
            playing,
            can_previous: controls.IsPreviousEnabled().unwrap_or(false),
            can_toggle,
            can_next: controls.IsNextEnabled().unwrap_or(false),
        })
    }

    fn available(self) -> bool {
        self.can_previous || self.can_toggle || self.can_next
    }
}

struct WinRt;
impl WinRt {
    fn enter() -> windows::core::Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self)
    }
}
impl Drop for WinRt {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

struct MediaApartment(CO_MTA_USAGE_COOKIE);

// Windows allows the usage cookie to be released from a different thread.
unsafe impl Send for MediaApartment {}

impl Drop for MediaApartment {
    fn drop(&mut self) {
        let _ = unsafe { CoDecrementMTAUsage(self.0) };
    }
}

fn wait_for_media<T: RuntimeType + 'static>(
    operation: IAsyncOperation<T>,
) -> windows::core::Result<T> {
    if operation.Status()? == AsyncStatus::Started {
        let (complete, wait) = sync_channel(1);
        operation.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
            let _ = complete.try_send(());
            Ok(())
        }))?;
        if wait.recv_timeout(MEDIA_OPERATION_TIMEOUT).is_err() {
            let _ = operation.Cancel();
            return Err(Error::new(
                HRESULT::from_win32(ERROR_TIMEOUT.0),
                "Windows media request timed out.",
            ));
        }
    }
    operation.GetResults()
}

fn spotify_session(manager: &ManagerApi) -> windows::core::Result<Option<Session>> {
    let sessions = manager.GetSessions()?;
    for index in 0..sessions.Size()? {
        let Ok(session) = sessions.GetAt(index) else {
            continue;
        };
        if session
            .SourceAppUserModelId()
            .is_ok_and(|source| source.to_string().to_ascii_lowercase().contains("spotify"))
        {
            return Ok(Some(session));
        }
    }
    Ok(None)
}

fn album_art(properties: &Properties) -> Option<String> {
    let stream = wait_for_media(properties.Thumbnail().ok()?.OpenReadAsync().ok()?).ok()?;
    let length = stream.Size().ok()?.min(u32::MAX as u64) as u32;
    if length == 0 || length > 2 * 1024 * 1024 {
        return None;
    }
    let mime = stream.ContentType().ok()?.to_string();
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let read = wait_for_media(reader.LoadAsync(length).ok()?).ok()?;
    let mut bytes = vec![0; read as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let mime = match mime.as_str() {
        "image/jpeg" | "image/png" | "image/webp" | "image/gif" => mime.as_str(),
        _ if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => "image/png",
        _ if bytes.starts_with(b"\xff\xd8\xff") => "image/jpeg",
        _ => return None,
    };
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

fn track_range(timeline: &Timeline) -> Option<RangeInclusive<i64>> {
    let start = timeline.StartTime().ok()?.Duration;
    let end = timeline.EndTime().ok()?.Duration;
    (end.checked_sub(start)? > 0).then_some(start..=end)
}

fn seek_range(timeline: &Timeline, track: &RangeInclusive<i64>) -> Option<RangeInclusive<i64>> {
    let start = timeline.MinSeekTime().ok()?.Duration.max(*track.start());
    let end = timeline.MaxSeekTime().ok()?.Duration.min(*track.end());
    (start < end).then_some(start..=end)
}

fn read_timeline(
    session: &Session,
    playback: &Playback,
    controls: &Controls,
) -> Option<SpotifyTimeline> {
    let timeline = session.GetTimelineProperties().ok()?;
    let track = track_range(&timeline)?;
    let position = timeline
        .Position()
        .ok()?
        .Duration
        .clamp(*track.start(), *track.end());
    let updated_at = timeline.LastUpdatedTime().ok().and_then(|updated| {
        (updated.UniversalTime >= UNIX_EPOCH_TICKS)
            .then(|| (updated.UniversalTime - UNIX_EPOCH_TICKS) as f64 / 10_000.0)
    });
    let playback_rate = playback
        .PlaybackRate()
        .and_then(|rate| rate.Value())
        .ok()
        .filter(|rate| rate.is_finite() && *rate > 0.0)
        .unwrap_or(1.0);
    Some(SpotifyTimeline {
        position: (position - track.start()) as f64 / TICKS_PER_SECOND,
        duration: (track.end() - track.start()) as f64 / TICKS_PER_SECOND,
        updated_at,
        playback_rate,
        can_seek: controls.IsPlaybackPositionEnabled().unwrap_or(false)
            && seek_range(&timeline, &track).is_some(),
    })
}

impl SpotifySession {
    fn new(handle: Session) -> Self {
        let metadata_changed = Arc::new(AtomicBool::new(true));
        let changed = Arc::clone(&metadata_changed);
        let token = handle
            .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                changed.store(true, Ordering::Release);
                Ok(())
            }))
            .ok();
        Self {
            handle,
            metadata_changed,
            token,
            metadata_next_check: Instant::now(),
            track: None,
        }
    }

    fn refresh_track(&mut self, force: bool) {
        let changed = self.metadata_changed.swap(false, Ordering::AcqRel);
        if !force && !changed && Instant::now() < self.metadata_next_check {
            return;
        }
        let track = (|| -> windows::core::Result<Track> {
            let properties = wait_for_media(self.handle.TryGetMediaPropertiesAsync()?)?;
            let title = properties.Title()?.to_string();
            let artist = properties.Artist()?.to_string();
            let album = properties.AlbumTitle()?.to_string();
            let artwork = self
                .track
                .as_ref()
                .filter(|track| {
                    track.title == title && track.artist == artist && track.album == album
                })
                .and_then(|track| track.artwork.clone())
                .or_else(|| album_art(&properties));
            Ok(Track {
                title,
                artist,
                album,
                artwork,
            })
        })();
        let interval = if track.is_ok() && self.token.is_some() {
            METADATA_RECHECK_INTERVAL
        } else {
            MEDIA_RETRY_INTERVAL
        };
        self.metadata_next_check = Instant::now() + interval;
        if let Ok(track) = track {
            self.track = Some(track);
        }
    }
}

impl Drop for SpotifySession {
    fn drop(&mut self) {
        if let Some(token) = self.token {
            let _ = self.handle.RemoveMediaPropertiesChanged(token);
        }
    }
}

impl SpotifyReader {
    fn snapshot(&mut self, revision: u64) -> Result<Spotify, String> {
        if let Some(snapshot) = self
            .latest
            .as_ref()
            .filter(|snapshot| snapshot.is_current(revision))
        {
            return snapshot.result.clone();
        }
        let force = self
            .latest
            .as_ref()
            .is_some_and(|snapshot| snapshot.revision != revision);
        let result = self.poll(force).map_err(|error| error.to_string());
        self.latest = Some(Snapshot {
            revision,
            read_at: Instant::now(),
            result: result.clone(),
        });
        result
    }

    fn poll(&mut self, force: bool) -> windows::core::Result<Spotify> {
        let _runtime = WinRt::enter()?;
        if self.apartment.is_none() {
            // Keep the media manager and event registration alive between blocking tasks.
            self.apartment = Some(MediaApartment(unsafe { CoIncrementMTAUsage()? }));
        }
        let result = self.read_windows(force);
        if result.is_err() {
            self.session = None;
            self.manager = None;
            self.apartment = None;
        }
        result
    }

    fn read_windows(&mut self, force: bool) -> windows::core::Result<Spotify> {
        let manager = match self.manager.as_ref() {
            Some(manager) => manager,
            None => self
                .manager
                .insert(wait_for_media(ManagerApi::RequestAsync()?)?),
        };
        let Some(handle) = spotify_session(manager)? else {
            self.session = None;
            return Ok(Spotify::default());
        };
        let playback = handle.GetPlaybackInfo()?;
        if playback.PlaybackStatus()? == Status::Closed {
            self.session = None;
            return Ok(Spotify::default());
        }
        let controls = playback.Controls()?;
        let session = match self.session.as_mut() {
            Some(session) if session.handle == handle => session,
            _ => self.session.insert(SpotifySession::new(handle)),
        };
        session.refresh_track(force);
        let track = session.track.as_ref();
        Ok(Spotify {
            available: true,
            title: track.map(|track| track.title.clone()).unwrap_or_default(),
            artist: track.map(|track| track.artist.clone()).unwrap_or_default(),
            artwork: track.and_then(|track| track.artwork.clone()),
            buttons: PlaybackButtons::read(&playback, &controls)?,
            timeline: read_timeline(&session.handle, &playback, &controls),
        })
    }
}

#[tauri::command]
pub async fn spotify_snapshot(app: AppHandle) -> Result<Spotify, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let media = app.state::<MediaState>();
        let mut spotify = media.spotify.lock().map_err(|error| error.to_string())?;
        spotify.snapshot(media.revision.load(Ordering::Acquire))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Previous,
    Toggle,
    Next,
    Seek,
}

fn seek(session: &Session, position: f64) -> windows::core::Result<bool> {
    if !position.is_finite()
        || !session
            .GetPlaybackInfo()?
            .Controls()?
            .IsPlaybackPositionEnabled()?
    {
        return Ok(false);
    }
    let timeline = session.GetTimelineProperties()?;
    let Some(track) = track_range(&timeline) else {
        return Ok(false);
    };
    let Some(range) = seek_range(&timeline, &track) else {
        return Ok(false);
    };
    let offset = (position * TICKS_PER_SECOND).round() as i64;
    let target = track
        .start()
        .saturating_add(offset)
        .clamp(*range.start(), *range.end());
    wait_for_media(session.TryChangePlaybackPositionAsync(target)?)
}

fn control(action: Action, position: Option<f64>) -> windows::core::Result<bool> {
    let _runtime = WinRt::enter()?;
    let manager = wait_for_media(ManagerApi::RequestAsync()?)?;
    let Some(session) = spotify_session(&manager)? else {
        return Ok(false);
    };
    apply_control(&session, action, position)
}

fn apply_control(
    session: &Session,
    action: Action,
    position: Option<f64>,
) -> windows::core::Result<bool> {
    match action {
        Action::Previous => wait_for_media(session.TrySkipPreviousAsync()?),
        Action::Toggle
            if session
                .GetPlaybackInfo()?
                .Controls()?
                .IsPlayPauseToggleEnabled()? =>
        {
            wait_for_media(session.TryTogglePlayPauseAsync()?)
        }
        Action::Toggle if session.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing => {
            wait_for_media(session.TryPauseAsync()?)
        }
        Action::Toggle => wait_for_media(session.TryPlayAsync()?),
        Action::Next => wait_for_media(session.TrySkipNextAsync()?),
        Action::Seek => position.map_or(Ok(false), |position| seek(session, position)),
    }
}

fn matching_session(
    identity: &MediaIdentity,
) -> windows::core::Result<Option<(Session, PlaybackButtons)>> {
    let manager = wait_for_media(ManagerApi::RequestAsync()?)?;
    let sessions = manager.GetSessions()?;
    let mut best = None;
    for index in 0..sessions.Size()? {
        let Ok(session) = sessions.GetAt(index) else {
            continue;
        };
        let Ok(source) = session.SourceAppUserModelId() else {
            continue;
        };
        let Some(strength) = identity.match_strength(&source.to_string()) else {
            continue;
        };
        let Ok(buttons) = session
            .GetPlaybackInfo()
            .and_then(|playback| PlaybackButtons::read(&playback, &playback.Controls()?))
        else {
            continue;
        };
        let rank = (strength, buttons.playing);
        if buttons.available()
            && best
                .as_ref()
                .is_none_or(|(previous, _, _)| rank > *previous)
        {
            best = Some((rank, session, buttons));
        }
    }
    Ok(best.map(|(_, session, buttons)| (session, buttons)))
}

pub(crate) async fn preview_playback(
    identity: MediaIdentity,
    action: Option<Action>,
) -> Result<Option<PlaybackButtons>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _runtime = WinRt::enter().map_err(|error| error.to_string())?;
        let session = matching_session(&identity).map_err(|error| error.to_string())?;
        let Some(action) = action else {
            return Ok(session.map(|(_, buttons)| buttons));
        };
        let unavailable = "This app’s media session couldn’t perform that action.";
        let (session, _) = session.ok_or(unavailable)?;
        if !apply_control(&session, action, None).map_err(|error| error.to_string())? {
            return Err(unavailable.into());
        }
        let buttons = session
            .GetPlaybackInfo()
            .and_then(|playback| PlaybackButtons::read(&playback, &playback.Controls()?))
            .map_err(|error| error.to_string())?;
        Ok(buttons.available().then_some(buttons))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn spotify_control(
    app: AppHandle,
    action: Action,
    position: Option<f64>,
) -> Result<(), String> {
    let accepted = tauri::async_runtime::spawn_blocking(move || {
        control(action, position).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;
    if accepted {
        app.state::<MediaState>()
            .revision
            .fetch_add(1, Ordering::Release);
        let _ = app.emit("spotify-changed", ());
        Ok(())
    } else {
        Err(
            "Spotify couldn’t perform that action. Check that a track is open in the desktop app."
                .into(),
        )
    }
}

#[tauri::command]
pub fn open_spotify() -> Result<(), String> {
    if crate::apps::launch_file(Path::new("spotify:"), None) {
        Ok(())
    } else {
        Err("Couldn’t open Spotify. Check that the desktop app is installed.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_recent_spotify_snapshots_and_retries_failures_less_often() {
        let mut reader = SpotifyReader {
            latest: Some(Snapshot {
                revision: 1,
                read_at: Instant::now(),
                result: Ok(Spotify {
                    title: "Shared track".into(),
                    ..Spotify::default()
                }),
            }),
            ..SpotifyReader::default()
        };
        assert_eq!(reader.snapshot(1).unwrap().title, "Shared track");
        assert_eq!(reader.snapshot(1).unwrap().title, "Shared track");
        let snapshot = reader.latest.as_mut().unwrap();
        assert!(!snapshot.is_current(2));
        snapshot.read_at -= SNAPSHOT_INTERVAL;
        assert!(!snapshot.is_current(1));

        snapshot.result = Err("Session disconnected".into());
        assert!(snapshot.is_current(1));
        assert_eq!(
            reader.snapshot(1).err().as_deref(),
            Some("Session disconnected")
        );
    }

    #[test]
    fn a_stalled_media_request_times_out() {
        let _runtime = WinRt::enter().unwrap();
        let (finish, release) = sync_channel(1);
        let operation = IAsyncOperation::<u32>::spawn(move || {
            let _ = release.recv_timeout(Duration::from_secs(10));
            Ok(1)
        });
        let result = wait_for_media(operation);
        let _ = finish.try_send(());
        assert_eq!(
            result.unwrap_err().code(),
            HRESULT::from_win32(ERROR_TIMEOUT.0)
        );
    }

    #[test]
    fn matches_only_the_apps_packaged_id_or_its_executable_identity() {
        let desktop = MediaIdentity {
            model_ids: vec!["Player.Shortcut".into(), "Player.Window".into()],
            executable: Some(PathBuf::from(r"C:\Players\Spotify.exe")),
        };
        assert_eq!(desktop.match_strength(r"c:\players\SPOTIFY.exe"), Some(2));
        assert_eq!(desktop.match_strength("Spotify.exe"), Some(1));
        assert_eq!(desktop.match_strength("Spotify"), Some(1));
        assert_eq!(desktop.match_strength("Player.Window"), Some(2));
        assert_eq!(desktop.match_strength("Player.Shortcut"), Some(2));
        assert_eq!(desktop.match_strength("Player.OtherWindow"), None);
        assert_eq!(desktop.match_strength(r"C:\Other\Spotify.exe"), None);
        assert_eq!(desktop.match_strength("OtherSpotify.exe"), None);
        let packaged = MediaIdentity {
            model_ids: vec!["SpotifyAB.SpotifyMusic_example!Spotify".into()],
            executable: None,
        };
        assert_eq!(
            packaged.match_strength("spotifyab.spotifymusic_example!spotify"),
            Some(2)
        );
        assert_eq!(
            packaged.match_strength("SpotifyAB.SpotifyMusic_example!AnotherApp"),
            None
        );
    }
}
