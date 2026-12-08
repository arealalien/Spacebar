use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, BufRead, BufReader, Cursor, Read, Write},
    mem::size_of,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    ptr::null,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tauri::{path::BaseDirectory, AppHandle, Emitter, Manager, State, WebviewWindow};
use windows::{
    core::{w, GUID, PCWSTR, PWSTR},
    Win32::{
        Foundation::S_OK,
        Media::DirectShow::ICreateDevEnum,
        System::{
            Com::{
                CoCreateInstance, CoTaskMemFree, CreateBindCtx, StructuredStorage::IPropertyBag,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            Variant::{VariantClear, VariantToStringAlloc, VARIANT},
        },
    },
};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    },
    Threading::CREATE_NO_WINDOW,
};

mod mouse;

use mouse::MouseGesture;

const MAX_RECORD_BYTES: u64 = 128 * 1024;
const POINT_INTERVAL: Duration = Duration::from_millis(40);
const MAX_ACTION_AGE: Duration = Duration::from_millis(350);
const PREVIEW_INTERVAL: Duration = Duration::from_millis(100);
const MAX_PREVIEW_AGE: Duration = Duration::from_secs(1);
const MAX_JPEG_BASE64: usize = 80 * 1024;
const PREVIEW_ON: u8 = 2;
const PREVIEW_OFF: u8 = 3;
const RESET_RECOGNIZER: u8 = 4;
const MOUSE_RECOGNIZER: u8 = 5;
const DOCK_RECOGNIZER: u8 = 6;
const MIN_CALIBRATION_SPAN: f64 = 0.08;
const SETUP_HINT: &str = "Run the webcam gesture setup helper, then try again.";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum GestureAction {
    Reveal,
    Point {
        x: f64,
        y: f64,
        #[serde(default)]
        reanchor: bool,
    },
    #[serde(rename = "window-preview")]
    WindowPreview {
        open: bool,
    },
    Activate,
    Dismiss,
}

impl GestureAction {
    fn valid(self) -> bool {
        match self {
            Self::Point { x, y, .. } => (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
            _ => true,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum HostEvent {
    Ready,
    Reset,
    Error {
        message: String,
    },
    Preview {
        #[serde(flatten)]
        frame: GesturePreviewFrame,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum HostRecord {
    Event(HostEvent),
    Action(GestureAction),
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum GesturePose {
    Searching,
    Hand,
    Palm,
    Armed,
    Pointing,
    Previewing,
    Pinching,
    Release,
    Activated,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct GesturePreviewFrame {
    #[serde(skip_deserializing)]
    sequence: u64,
    jpeg: String,
    width: u32,
    height: u32,
    landmarks: Vec<[f64; 2]>,
    pose: GesturePose,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pointer: Option<[f64; 2]>,
}

impl GesturePreviewFrame {
    fn valid(&self) -> bool {
        let normalized = |value: f64| (0.0..=1.0).contains(&value);
        let point = |[x, y]: [f64; 2]| normalized(x) && normalized(y);
        if !(1..=480).contains(&self.width)
            || !(1..=360).contains(&self.height)
            || !matches!(self.landmarks.len(), 0 | 21)
            || !self.landmarks.iter().copied().all(point)
            || self.pointer.is_some_and(|position| !point(position))
            || self.progress.is_some_and(|value| !normalized(value))
            || self.jpeg.len() > MAX_JPEG_BASE64
        {
            return false;
        }
        let Ok(jpeg) = STANDARD.decode(&self.jpeg) else {
            return false;
        };
        jpeg.starts_with(&[0xff, 0xd8, 0xff])
            && jpeg.ends_with(&[0xff, 0xd9])
            && image::ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg)
                .into_dimensions()
                .is_ok_and(|dimensions| dimensions == (self.width, self.height))
    }
}

#[derive(Default)]
struct GesturePreview {
    requested: bool,
    latest: Option<(Instant, Arc<GesturePreviewFrame>)>,
}

#[derive(Serialize)]
pub(crate) struct GestureCamera {
    id: String,
    name: String,
    #[serde(skip)]
    index: usize,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    #[default]
    Off,
    Starting,
    Active,
    Paused,
    Error,
}

#[derive(Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GestureStatus {
    enabled: bool,
    phase: Phase,
    camera_id: Option<String>,
    calibrating: bool,
    calibration: Option<GestureCalibration>,
    show_cursor: bool,
    control_mode: ControlMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ControlMode {
    #[default]
    Dock,
    Mouse,
}

impl ControlMode {
    fn reset_command(self) -> u8 {
        match self {
            Self::Dock => DOCK_RECOGNIZER,
            Self::Mouse => MOUSE_RECOGNIZER,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct GestureRange {
    min: f64,
    max: f64,
}

impl GestureRange {
    fn valid(self) -> bool {
        (0.0..=1.0).contains(&self.min)
            && (0.0..=1.0).contains(&self.max)
            && self.max >= self.min + MIN_CALIBRATION_SPAN
    }

    fn project(self, position: f64) -> f64 {
        ((position - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CalibrationAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct GestureCalibration {
    #[serde(skip_serializing_if = "Option::is_none")]
    horizontal: Option<GestureRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vertical: Option<GestureRange>,
}

impl GestureCalibration {
    fn normalized(self) -> Option<Self> {
        let horizontal = self.horizontal.filter(|range| range.valid());
        let vertical = self.vertical.filter(|range| range.valid());
        (horizontal.is_some() || vertical.is_some()).then_some(Self {
            horizontal,
            vertical,
        })
    }

    fn project_mouse(self, x: f64, y: f64) -> (f64, f64) {
        let comfortable_range = GestureRange { min: 0.2, max: 0.8 };
        (
            self.horizontal.unwrap_or(comfortable_range).project(x),
            self.vertical.unwrap_or(comfortable_range).project(y),
        )
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct GesturePreferences {
    default_camera: Option<GestureCalibration>,
    cameras: BTreeMap<String, GestureCalibration>,
    show_cursor: bool,
    control_mode: ControlMode,
}

impl Default for GesturePreferences {
    fn default() -> Self {
        Self {
            default_camera: None,
            cameras: BTreeMap::new(),
            show_cursor: true,
            control_mode: ControlMode::Dock,
        }
    }
}

impl GesturePreferences {
    fn read(path: &Path) -> Result<Self, String> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.to_string()),
        };
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())
    }

    fn get(&self, camera_id: Option<&str>) -> Option<GestureCalibration> {
        match camera_id {
            Some(id) => self.cameras.get(id).copied(),
            None => self.default_camera,
        }
        .and_then(GestureCalibration::normalized)
    }

    fn set(&mut self, camera_id: Option<String>, calibration: Option<GestureCalibration>) {
        match (camera_id, calibration) {
            (Some(id), Some(calibration)) => {
                self.cameras.insert(id, calibration);
            }
            (Some(id), None) => {
                self.cameras.remove(&id);
            }
            (None, calibration) => self.default_camera = calibration,
        }
    }
}

impl GestureStatus {
    fn set_phase(&mut self, phase: Phase) {
        self.enabled = matches!(phase, Phase::Starting | Phase::Active);
        self.phase = phase;
        self.message = None;
    }

    fn set_error(&mut self, message: String) {
        self.set_phase(Phase::Error);
        self.message = Some(message);
    }

    fn publish(&self, app: &AppHandle) {
        let status = self.clone();
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if handle.state::<Gestures>().status() != status {
                return;
            }
            if let Some(tray) = handle.tray_by_id("spacebar") {
                let tooltip = match status.phase {
                    Phase::Starting => "Spacebar — Starting gesture camera…",
                    Phase::Active => "Spacebar — Gesture camera active",
                    _ => "Spacebar",
                };
                let _ = tray.set_tooltip(Some(tooltip));
            }
            let _ = handle.emit_to("settings", "gesture-status", status);
        });
    }
}

struct CameraJob(OwnedHandle);

impl CameraJob {
    fn new() -> io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let success = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    fn assign(&self, child: &Child) -> io::Result<()> {
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

struct CameraProcess(Child);

impl Drop for CameraProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct CameraControl {
    // Closing stdin also stops a Python interpreter started by a Windows launcher.
    input: ChildStdin,
    _job: CameraJob,
}

struct Worker {
    id: u64,
    stopping: bool,
    control: Option<CameraControl>,
    pending_resets: u32,
}

#[derive(Default)]
struct Session {
    last_worker: u64,
    status: GestureStatus,
    worker: Option<Worker>,
    preview: GesturePreview,
    preview_sequence: u64,
    action_cutoff: Option<Instant>,
    preferences: GesturePreferences,
    mouse: MouseGesture,
}

impl Session {
    fn calibration(&self) -> Option<GestureCalibration> {
        self.preferences.get(self.status.camera_id.as_deref())
    }

    fn status(&self) -> GestureStatus {
        GestureStatus {
            calibration: self.calibration(),
            show_cursor: self.preferences.show_cursor,
            control_mode: self.preferences.control_mode,
            ..self.status.clone()
        }
    }

    fn worker_mut(&mut self, id: u64) -> Option<&mut Worker> {
        self.worker.as_mut().filter(|worker| worker.id == id)
    }

    fn current_worker_mut(&mut self, id: u64) -> Option<&mut Worker> {
        self.worker_mut(id).filter(|worker| !worker.stopping)
    }

    fn stop_worker(&mut self) -> Option<CameraControl> {
        self.mouse.clear();
        self.preview.latest = None;
        let worker = self.worker.as_mut()?;
        worker.stopping = true;
        worker.control.take()
    }

    fn accepting_preview(&self, id: u64) -> bool {
        self.preview.requested
            && self.status.phase == Phase::Active
            && self.worker.as_ref().is_some_and(|worker| {
                worker.id == id && !worker.stopping && worker.pending_resets == 0
            })
            && !crate::dock_session::SESSION.paused()
    }

    fn latest_preview(&self) -> Option<Arc<GesturePreviewFrame>> {
        if !self.preview.requested
            || self.status.phase != Phase::Active
            || crate::dock_session::SESSION.paused()
        {
            return None;
        }
        self.preview.latest.as_ref().and_then(|(received, frame)| {
            (received.elapsed() < MAX_PREVIEW_AGE).then(|| Arc::clone(frame))
        })
    }

    fn set_calibrating(&mut self, enabled: bool) {
        if self.status.calibrating == enabled {
            return;
        }
        self.status.calibrating = enabled;
        self.action_cutoff = Some(Instant::now());
        self.preview.latest = None;
        self.mouse.clear();
    }

    fn request_reset(&mut self, command: u8) -> Result<(), String> {
        let worker = self
            .worker
            .as_mut()
            .filter(|worker| !worker.stopping)
            .ok_or("Start the gesture camera first.")?;
        let control = worker
            .control
            .as_mut()
            .ok_or("Start the gesture camera first.")?;
        // Stop forwarding while the helper could still be sending stale actions.
        worker.pending_resets += 1;
        control
            .input
            .write_all(&[command])
            .map_err(|error| format!("Could not reset hand tracking. {error}"))
    }

    fn configure_control_mode(&mut self, mode: ControlMode) -> Option<CameraControl> {
        self.action_cutoff = Some(Instant::now());
        self.preview.latest = None;
        self.mouse.clear();
        match self.request_reset(mode.reset_command()) {
            Ok(()) => None,
            Err(error) => {
                self.status.set_error(error);
                self.stop_worker()
            }
        }
    }

    fn acknowledge_reset(&mut self, id: u64, received: Instant) {
        let Some(worker) = self
            .current_worker_mut(id)
            .filter(|worker| worker.pending_resets > 0)
        else {
            return;
        };
        worker.pending_resets -= 1;
        // The reset acknowledgement follows any earlier actions in the helper's stdout.
        self.action_cutoff = Some(received);
    }

    fn accepts_action(&self, id: u64, received: Instant) -> bool {
        self.status.phase == Phase::Active
            && !self.status.calibrating
            && self.action_cutoff.is_none_or(|cutoff| received > cutoff)
            && self.worker.as_ref().is_some_and(|worker| {
                worker.id == id && !worker.stopping && worker.pending_resets == 0
            })
    }
}

pub(crate) struct Gestures {
    state: Mutex<Session>,
    preferences_path: PathBuf,
}

fn dismiss_gesture_surfaces(app: &AppHandle) {
    crate::desktop::hide_gesture_cursor(app);
    crate::desktop::handle_dock_gesture(app, GestureAction::Dismiss);
}

impl Gestures {
    pub(crate) fn load(config_directory: &Path) -> Self {
        let preferences_path = config_directory.join("gestures/calibration.json");
        let preferences = GesturePreferences::read(&preferences_path).unwrap_or_else(|error| {
            eprintln!("Could not load the gesture preferences. {error}");
            GesturePreferences::default()
        });
        Self {
            state: Mutex::new(Session {
                preferences,
                ..Session::default()
            }),
            preferences_path,
        }
    }

    fn session(&self) -> MutexGuard<'_, Session> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn status(&self) -> GestureStatus {
        self.session().status()
    }

    pub(crate) fn calibration(&self) -> Option<GestureCalibration> {
        self.session().calibration()
    }

    pub(crate) fn owns_visual_cursor(&self) -> bool {
        let session = self.session();
        session.preferences.control_mode == ControlMode::Mouse
            && session.preferences.show_cursor
            && session.status.phase == Phase::Active
            && !session.status.calibrating
            && !crate::dock_session::SESSION.paused()
            && session.mouse.owns_cursor(Instant::now())
    }

    pub(crate) fn dismiss_unowned_mouse_cursor(&self, app: &AppHandle) {
        let mut session = self.session();
        if session.mouse.owns_cursor(Instant::now()) {
            return;
        }
        session.mouse.clear();
        drop(session);
        crate::desktop::hide_gesture_cursor(app);
    }

    pub(crate) fn active(&self) -> bool {
        self.state.lock().is_ok_and(|session| {
            session.status.phase == Phase::Active
                && session.preferences.control_mode == ControlMode::Dock
                && !session.status.calibrating
                && session.worker.as_ref().is_some_and(|worker| {
                    worker.control.is_some() && !worker.stopping && worker.pending_resets == 0
                })
        })
    }

    fn start(&self, app: &AppHandle) -> GestureStatus {
        if crate::dock_session::SESSION.paused() {
            return self.status();
        }
        let status = {
            let mut session = self.session();
            if session.status.enabled {
                return session.status();
            }
            session.status.set_phase(Phase::Starting);
            session.status()
        };
        status.publish(app);
        self.start_worker(app);
        status
    }

    fn start_worker(&self, app: &AppHandle) {
        let (id, camera_id) = {
            let mut session = self.session();
            if session.worker.is_some()
                || session.status.phase != Phase::Starting
                || crate::dock_session::SESSION.paused()
            {
                return;
            }
            session.last_worker = session.last_worker.wrapping_add(1);
            let id = session.last_worker;
            session.worker = Some(Worker {
                id,
                stopping: false,
                control: None,
                pending_resets: 0,
            });
            (id, session.status.camera_id.clone())
        };
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let result = run_recognizer(&app, id, camera_id.as_deref());
            let handle = app.clone();
            let _ = app
                .run_on_main_thread(move || handle.state::<Gestures>().finish(&handle, id, result));
        });
    }

    fn finish(&self, app: &AppHandle, id: u64, result: Result<(), String>) {
        let status = {
            let mut session = self.session();
            let Some(worker) = session.worker_mut(id) else {
                return;
            };
            let stopping = worker.stopping;
            session.worker = None;
            if stopping {
                drop(session);
                self.start_worker(app);
                return;
            }
            session.preview = GesturePreview::default();
            session.mouse.clear();
            session.set_calibrating(false);
            session.status.set_error(
                result
                    .err()
                    .unwrap_or_else(|| format!("Webcam hand tracking stopped. {SETUP_HINT}")),
            );
            session.status()
        };
        dismiss_gesture_surfaces(app);
        status.publish(app);
    }

    fn set_inactive(&self, app: &AppHandle, phase: Phase) -> GestureStatus {
        let (status, control, was_running, changed) = {
            let mut session = self.session();
            let was_running = session.status.enabled;
            if phase == Phase::Paused && !was_running {
                return session.status();
            }
            let changed = session.status.phase != phase;
            let control = session.stop_worker();
            session.preview.requested = false;
            session.set_calibrating(false);
            session.status.set_phase(phase);
            (session.status(), control, was_running, changed)
        };
        drop(control);
        if was_running {
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || dismiss_gesture_surfaces(&handle));
        }
        if changed {
            status.publish(app);
        }
        status
    }

    pub(crate) fn stop(&self, app: &AppHandle) {
        self.set_inactive(app, Phase::Off);
    }

    pub(crate) fn suspend(&self, app: &AppHandle) {
        self.set_inactive(app, Phase::Paused);
    }

    pub(crate) fn resume(&self, app: &AppHandle) {
        let status = {
            let mut session = self.session();
            if session.status.phase != Phase::Paused {
                return;
            }
            session.status.set_phase(Phase::Off);
            session.status()
        };
        status.publish(app);
    }

    pub(crate) fn shutdown(&self, app: &AppHandle) {
        self.stop(app);
    }

    fn ready(&self, app: &AppHandle, id: u64) {
        let (status, stopped) = {
            let mut session = self.session();
            if session.status.phase != Phase::Starting
                || session.current_worker_mut(id).is_none()
                || crate::dock_session::SESSION.paused()
            {
                return;
            }
            let stopped = if session.preferences.control_mode == ControlMode::Mouse {
                session.configure_control_mode(ControlMode::Mouse)
            } else {
                None
            };
            if session.status.phase != Phase::Error {
                session.status.set_phase(Phase::Active);
            }
            (session.status(), stopped)
        };
        drop(stopped);
        if status.phase == Phase::Active
            && status.control_mode == ControlMode::Mouse
            && status.show_cursor
        {
            crate::desktop::prepare_gesture_cursor(app);
        }
        status.publish(app);
    }

    fn forward(&self, app: &AppHandle, id: u64, action: GestureAction, received: Instant) {
        if crate::dock_session::SESSION.paused()
            || (matches!(
                action,
                GestureAction::Point { .. }
                    | GestureAction::Activate
                    | GestureAction::WindowPreview { open: true }
            ) && received.elapsed() > MAX_ACTION_AGE)
        {
            return;
        }
        let mut session = self.session();
        if !session.accepts_action(id, received)
            || session
                .worker
                .as_ref()
                .is_none_or(|worker| worker.control.is_none())
        {
            return;
        }
        if session.preferences.control_mode == ControlMode::Mouse {
            let calibration = session.calibration().unwrap_or_default();
            let target = session.mouse.handle(action, calibration, received);
            let show_cursor = session.preferences.show_cursor;
            drop(session);
            if show_cursor {
                if let Some((monitor, point)) = target {
                    crate::desktop::show_gesture_cursor(app, monitor, point);
                } else {
                    crate::desktop::hide_gesture_cursor(app);
                }
            }
            return;
        }
        drop(session);
        crate::desktop::handle_dock_gesture(app, action);
    }

    fn set_camera(&self, app: &AppHandle, camera_id: Option<String>) -> GestureStatus {
        let (status, control, restart) = {
            let mut session = self.session();
            if session.status.camera_id == camera_id {
                return session.status();
            }
            let restart = session.status.enabled && !crate::dock_session::SESSION.paused();
            let control = session.stop_worker();
            session.set_calibrating(false);
            session.status.camera_id = camera_id;
            if restart {
                session.status.set_phase(Phase::Starting);
            } else {
                session.preview.requested = false;
                if session.status.enabled {
                    session.status.set_phase(Phase::Paused);
                } else if session.status.phase == Phase::Error {
                    session.status.set_phase(Phase::Off);
                }
            }
            (session.status(), control, restart)
        };
        drop(control);
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || dismiss_gesture_surfaces(&handle));
        status.publish(app);
        if restart {
            self.start_worker(app);
        }
        status
    }

    fn set_preview(&self, enabled: bool) -> Result<(), String> {
        let mut session = self.session();
        let enabled = enabled && session.status.enabled && !crate::dock_session::SESSION.paused();
        if session.preview.requested == enabled {
            return Ok(());
        }
        if !enabled {
            session.preview = GesturePreview::default();
        }
        if let Some(control) = session
            .worker
            .as_mut()
            .filter(|worker| !worker.stopping)
            .and_then(|worker| worker.control.as_mut())
        {
            let command = if enabled { PREVIEW_ON } else { PREVIEW_OFF };
            control
                .input
                .write_all(&[command])
                .map_err(|error| format!("Could not update the gesture preview. {error}"))?;
        }
        session.preview.requested = enabled;
        Ok(())
    }

    pub(crate) fn hide_preview(&self, app: &AppHandle) {
        let _ = self.set_calibration_mode(app, false);
        let _ = self.set_preview(false);
    }

    fn set_calibration_mode(
        &self,
        app: &AppHandle,
        enabled: bool,
    ) -> Result<GestureStatus, String> {
        let status = {
            let mut session = self.session();
            if session.status.calibrating == enabled {
                return Ok(session.status());
            }
            if enabled
                && (session.status.phase != Phase::Active || crate::dock_session::SESSION.paused())
            {
                return Err("Start the gesture camera before calibrating.".into());
            }
            let reset = session.request_reset(RESET_RECOGNIZER);
            if enabled {
                reset?;
            }
            session.set_calibrating(enabled);
            session.status()
        };
        dismiss_gesture_surfaces(app);
        status.publish(app);
        Ok(status)
    }

    fn update_calibration(
        &self,
        app: &AppHandle,
        axis: CalibrationAxis,
        range: Option<GestureRange>,
    ) -> Result<GestureStatus, String> {
        let status = {
            let mut session = self.session();
            if let Some(range) = range {
                if !session.status.calibrating || crate::dock_session::SESSION.paused() {
                    return Err("Start gesture calibration before saving your range.".into());
                }
                if !range.valid() {
                    return Err("Move your finger farther before saving your range.".into());
                }
            }
            let mut profile = session.calibration().unwrap_or_default();
            match axis {
                CalibrationAxis::Horizontal => profile.horizontal = range,
                CalibrationAxis::Vertical => profile.vertical = range,
            }
            let profile = profile.normalized();
            if profile != session.calibration() {
                let mut updated = session.preferences.clone();
                updated.set(session.status.camera_id.clone(), profile);
                crate::settings::save_json(&self.preferences_path, &updated)?;
                session.preferences = updated;
            }
            if range.is_some() {
                let _ = session.request_reset(RESET_RECOGNIZER);
                session.set_calibrating(false);
            }
            session.status()
        };
        if range.is_some() {
            dismiss_gesture_surfaces(app);
        }
        status.publish(app);
        Ok(status)
    }

    fn set_show_cursor(&self, app: &AppHandle, enabled: bool) -> Result<GestureStatus, String> {
        let status = {
            let mut session = self.session();
            if session.preferences.show_cursor == enabled {
                return Ok(session.status());
            }
            let mut updated = session.preferences.clone();
            updated.show_cursor = enabled;
            crate::settings::save_json(&self.preferences_path, &updated)?;
            session.preferences = updated;
            session.status()
        };
        if !enabled {
            crate::desktop::hide_gesture_cursor(app);
        } else if status.phase == Phase::Active && status.control_mode == ControlMode::Mouse {
            crate::desktop::prepare_gesture_cursor(app);
        }
        status.publish(app);
        Ok(status)
    }

    fn set_control_mode(
        &self,
        app: &AppHandle,
        mode: ControlMode,
    ) -> Result<GestureStatus, String> {
        let (status, stopped) = {
            let mut session = self.session();
            if session.preferences.control_mode == mode {
                return Ok(session.status());
            }
            if session.status.calibrating {
                return Err("Finish or cancel gesture calibration before changing how gestures control Spacebar.".into());
            }
            let mut updated = session.preferences.clone();
            updated.control_mode = mode;
            crate::settings::save_json(&self.preferences_path, &updated)?;
            session.preferences = updated;
            let stopped = if session.status.phase == Phase::Active {
                session.configure_control_mode(mode)
            } else {
                None
            };
            (session.status(), stopped)
        };
        drop(stopped);
        dismiss_gesture_surfaces(app);
        if status.phase == Phase::Active
            && status.control_mode == ControlMode::Mouse
            && status.show_cursor
        {
            crate::desktop::prepare_gesture_cursor(app);
        }
        status.publish(app);
        Ok(status)
    }

    fn store_preview(&self, id: u64, mut frame: GesturePreviewFrame) {
        if !self.session().accepting_preview(id) || !frame.valid() {
            return;
        }
        let mut session = self.session();
        if session.accepting_preview(id) {
            session.preview_sequence = session.preview_sequence.wrapping_add(1);
            frame.sequence = session.preview_sequence;
            session.preview.latest = Some((Instant::now(), Arc::new(frame)));
        }
    }
}

fn settings_source(source: &WebviewWindow) -> Result<(), String> {
    if source.label() == "settings" {
        return Ok(());
    }
    Err("Open Spacebar Settings to control the gesture camera.".into())
}

fn settings_visible(source: &WebviewWindow) -> Result<bool, String> {
    Ok(source.is_visible().map_err(|error| error.to_string())?
        && !source.is_minimized().map_err(|error| error.to_string())?)
}

#[tauri::command]
pub(crate) fn read_gesture_status(
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    Ok(gestures.status())
}

#[tauri::command]
pub(crate) fn set_gestures_enabled(
    app: AppHandle,
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
    enabled: bool,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    if enabled {
        return Ok(gestures.start(&app));
    }
    Ok(gestures.set_inactive(&app, Phase::Off))
}

#[tauri::command]
pub(crate) fn set_gesture_cursor(
    app: AppHandle,
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
    enabled: bool,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    gestures.set_show_cursor(&app, enabled)
}

#[tauri::command]
pub(crate) fn set_gesture_control_mode(
    app: AppHandle,
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
    mode: ControlMode,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    gestures.set_control_mode(&app, mode)
}

#[tauri::command]
pub(crate) async fn list_gesture_cameras(
    source: WebviewWindow,
) -> Result<Vec<GestureCamera>, String> {
    settings_source(&source)?;
    gesture_cameras().await
}

#[tauri::command]
pub(crate) async fn set_gesture_camera(
    app: AppHandle,
    source: WebviewWindow,
    camera_id: Option<String>,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    if let Some(id) = camera_id.as_deref() {
        camera_index(&gesture_cameras().await?, id)?;
    }
    Ok(app.state::<Gestures>().set_camera(&app, camera_id))
}

#[tauri::command]
pub(crate) fn set_gesture_preview(
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
    enabled: bool,
) -> Result<(), String> {
    settings_source(&source)?;
    gestures.set_preview(enabled && settings_visible(&source)?)
}

#[tauri::command]
pub(crate) fn read_gesture_preview(
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
) -> Result<Option<Arc<GesturePreviewFrame>>, String> {
    settings_source(&source)?;
    Ok(gestures.session().latest_preview())
}

#[tauri::command]
pub(crate) fn set_gesture_calibration_mode(
    app: AppHandle,
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
    enabled: bool,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    if enabled && !settings_visible(&source)? {
        return Err("Open the Gestures tab to calibrate your webcam.".into());
    }
    gestures.set_calibration_mode(&app, enabled)
}

#[tauri::command]
pub(crate) fn save_gesture_calibration(
    app: AppHandle,
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
    axis: CalibrationAxis,
    range: GestureRange,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    if !settings_visible(&source)? {
        return Err("Open the Gestures tab to save your range.".into());
    }
    gestures.update_calibration(&app, axis, Some(range))
}

#[tauri::command]
pub(crate) fn clear_gesture_calibration(
    app: AppHandle,
    source: WebviewWindow,
    gestures: State<'_, Gestures>,
    axis: CalibrationAxis,
) -> Result<GestureStatus, String> {
    settings_source(&source)?;
    gestures.update_calibration(&app, axis, None)
}

async fn gesture_cameras() -> Result<Vec<GestureCamera>, String> {
    tauri::async_runtime::spawn_blocking(list_directshow_cameras)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Could not list Windows webcams. {error}"))
}

fn camera_index(cameras: &[GestureCamera], id: &str) -> Result<usize, String> {
    cameras
        .iter()
        .find(|camera| camera.id == id)
        .map(|camera| camera.index)
        .ok_or_else(|| {
            "The selected webcam is no longer available. Refresh the camera list.".into()
        })
}

fn list_directshow_cameras() -> windows::core::Result<Vec<GestureCamera>> {
    const SYSTEM_DEVICE_ENUM: GUID = GUID::from_u128(0x62be5d10_60eb_11d0_bd3b_00a0c911ce86);
    const VIDEO_INPUT_DEVICES: GUID = GUID::from_u128(0x860bb310_5d01_11d0_bd3b_00a0c911ce86);
    // OpenCV's DirectShow backend accepts indices up to this limit.
    const DSHOW_LIMIT: usize = 20;
    let _com = crate::system_widgets::Com::enter(COINIT_APARTMENTTHREADED)?;
    let mut cameras = Vec::new();
    unsafe {
        let system: ICreateDevEnum =
            CoCreateInstance(&SYSTEM_DEVICE_ENUM, None, CLSCTX_INPROC_SERVER)?;
        let mut devices = None;
        system.CreateClassEnumerator(&VIDEO_INPUT_DEVICES, &mut devices, 0)?;
        let Some(devices) = devices else {
            return Ok(cameras);
        };
        let bind = CreateBindCtx(0)?;
        for index in 0..DSHOW_LIMIT {
            let mut moniker = [None];
            let next = devices.Next(&mut moniker, None);
            if next != S_OK {
                next.ok()?;
                break;
            }
            let Some(moniker) = moniker[0].take() else {
                continue;
            };
            // Bind to metadata storage only. Binding to the filter itself could initialize the camera.
            let Ok(bag) = moniker.BindToStorage::<_, _, IPropertyBag>(None, None) else {
                continue;
            };
            let Some(name) = camera_property(&bag, w!("FriendlyName")) else {
                continue;
            };
            let Some(id) = moniker
                .GetDisplayName(&bind, None)
                .ok()
                .and_then(|raw| take_com_string(raw))
                .or_else(|| camera_property(&bag, w!("DevicePath")))
            else {
                continue;
            };
            // The index tracks the raw moniker ordinal even if some entries cannot be shown.
            cameras.push(GestureCamera { id, name, index });
        }
    }
    Ok(cameras)
}

unsafe fn camera_property(bag: &IPropertyBag, key: PCWSTR) -> Option<String> {
    let mut property = VARIANT::default();
    let value = bag
        .Read(key, &mut property, None)
        .and_then(|()| VariantToStringAlloc(&property));
    let _ = VariantClear(&mut property);
    value.ok().and_then(|raw| take_com_string(raw))
}

unsafe fn take_com_string(raw: PWSTR) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    let text = raw.to_string();
    CoTaskMemFree(Some(raw.0.cast()));
    text.ok().filter(|value| !value.is_empty())
}

fn python_on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(name))
        .find(|path| {
            path.metadata()
                .is_ok_and(|file| file.is_file() && file.len() > 0)
        })
}

fn recognizer_command(app: &AppHandle, camera_id: Option<&str>) -> Result<Command, String> {
    let config = app
        .path()
        .app_config_dir()
        .map_err(|error| error.to_string())?
        .join("gestures");
    let script = app
        .path()
        .resolve("gestures/hand_gestures.py", BaseDirectory::Resource)
        .map_err(|error| error.to_string())?;
    let mut script = script.is_file().then_some(script);
    let mut model = config.join("hand_landmarker.task");
    let mut environment = config.join(".venv/Scripts/python.exe");
    if cfg!(debug_assertions) {
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let dev_script = project.join("scripts/hand_gestures.py");
        if dev_script.is_file() {
            script = Some(dev_script);
            model = project.join("scripts/hand_landmarker.task");
            environment = project.join(".venv/Scripts/python.exe");
        }
    }
    let script = script.ok_or("The Spacebar hand recognition script is missing.")?;
    if !model.is_file() {
        return Err(format!("The MediaPipe hand model is missing. {SETUP_HINT}"));
    }

    let mut command = if let Some(interpreter) = env::var_os("SPACEBAR_GESTURE_PYTHON") {
        let interpreter = PathBuf::from(interpreter);
        if !interpreter.is_absolute()
            || !interpreter.is_file()
            || !interpreter
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(
                "SPACEBAR_GESTURE_PYTHON must point to an installed Python executable.".into(),
            );
        }
        Command::new(interpreter)
    } else if environment.is_file() {
        Command::new(environment)
    } else if let Some(interpreter) = python_on_path("python.exe") {
        Command::new(interpreter)
    } else if let Some(launcher) = python_on_path("py.exe") {
        let mut command = Command::new(launcher);
        command.arg("-3");
        command
    } else {
        return Err(format!("Python was not found. {SETUP_HINT}"));
    };

    command
        .arg("-u")
        .arg(script)
        .arg("--host")
        .arg("--model")
        .arg(model)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(id) = camera_id {
        let cameras = list_directshow_cameras()
            .map_err(|error| format!("Could not list Windows webcams. {error}"))?;
        command
            .arg("--camera")
            .arg(camera_index(&cameras, id)?.to_string());
    }
    Ok(command)
}

fn run_recognizer(app: &AppHandle, id: u64, camera_id: Option<&str>) -> Result<(), String> {
    let mut command = recognizer_command(app, camera_id)?;
    let job = CameraJob::new()
        .map_err(|error| format!("Couldn’t prepare webcam hand tracking. {error}"))?;
    let mut process = CameraProcess(
        command
            .spawn()
            .map_err(|error| format!("Couldn’t start Python hand tracking. {error}"))?,
    );
    job.assign(&process.0)
        .map_err(|error| format!("Couldn’t manage the Python camera process. {error}"))?;
    let mut input = process
        .0
        .stdin
        .take()
        .ok_or("The Python camera control pipe is unavailable.")?;
    let output = process
        .0
        .stdout
        .take()
        .ok_or("The Python gesture output pipe is unavailable.")?;
    let gestures = app.state::<Gestures>();
    {
        let mut session = gestures.session();
        let preview = session.preview.requested;
        let Some(worker) = session.current_worker_mut(id) else {
            return Ok(());
        };
        if crate::dock_session::SESSION.paused() {
            return Ok(());
        }
        // The helper will not touch the camera until the live request grants this byte.
        input
            .write_all(if preview { &[1, PREVIEW_ON] } else { &[1] })
            .map_err(|error| format!("Couldn’t start the gesture camera. {error}"))?;
        worker.control = Some(CameraControl { input, _job: job });
    }

    let result = read_records(app, id, output);
    let control = {
        let mut session = gestures.session();
        session
            .worker_mut(id)
            .and_then(|worker| worker.control.take())
    };
    drop(control);
    result
}

fn read_records(app: &AppHandle, id: u64, output: ChildStdout) -> Result<(), String> {
    let mut reader = BufReader::new(output);
    let mut line = Vec::new();
    let mut last_point: Option<Instant> = None;
    let mut last_frame: Option<Instant> = None;
    let mut ready = false;
    loop {
        let Some(packet) = read_host_record(&mut reader, &mut line)? else {
            return if ready {
                Ok(())
            } else {
                Err(format!("Python hand tracking did not start. {SETUP_HINT}"))
            };
        };
        let handle = app.clone();
        match packet {
            HostRecord::Event(HostEvent::Ready) if !ready => {
                ready = true;
                let _ =
                    app.run_on_main_thread(move || handle.state::<Gestures>().ready(&handle, id));
            }
            HostRecord::Event(HostEvent::Reset) if ready => {
                let received = Instant::now();
                app.state::<Gestures>()
                    .session()
                    .acknowledge_reset(id, received);
                last_point = None;
                last_frame = None;
            }
            HostRecord::Event(HostEvent::Preview { frame }) if ready => {
                let received = Instant::now();
                if last_frame.is_none_or(|last| received.duration_since(last) >= PREVIEW_INTERVAL) {
                    last_frame = Some(received);
                    app.state::<Gestures>().store_preview(id, frame);
                }
            }
            HostRecord::Action(action) if ready && action.valid() => {
                let received = Instant::now();
                if !app
                    .state::<Gestures>()
                    .session()
                    .accepts_action(id, received)
                {
                    continue;
                }
                if let GestureAction::Point { reanchor, .. } = action {
                    if !reanchor
                        && last_point
                            .is_some_and(|last| received.duration_since(last) < POINT_INTERVAL)
                    {
                        continue;
                    }
                    last_point = Some(received);
                } else if matches!(action, GestureAction::Reveal) {
                    last_point = None;
                }
                let _ = app.run_on_main_thread(move || {
                    handle
                        .state::<Gestures>()
                        .forward(&handle, id, action, received)
                });
            }
            HostRecord::Event(HostEvent::Error { message }) => return Err(message),
            _ => {}
        }
    }
}

fn read_host_record(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
) -> Result<Option<HostRecord>, String> {
    line.clear();
    let bytes = reader
        .by_ref()
        .take(MAX_RECORD_BYTES)
        .read_until(b'\n', line)
        .map_err(|error| format!("Couldn’t read webcam gestures. {error}"))?;
    if bytes == 0 {
        return Ok(None);
    }
    let invalid = "The Python gesture helper sent an invalid record.";
    if line.last() != Some(&b'\n') {
        return Err(invalid.into());
    }
    serde_json::from_slice::<HostRecord>(line)
        .map(Some)
        .map_err(|_| invalid.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview_frame() -> GesturePreviewFrame {
        let mut jpeg = Vec::new();
        let pixels = [128; 16 * 12 * 3];
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&pixels, 16, 12, image::ExtendedColorType::Rgb8)
            .unwrap();
        GesturePreviewFrame {
            sequence: 0,
            jpeg: STANDARD.encode(jpeg),
            width: 16,
            height: 12,
            landmarks: vec![[0.5, 0.5]; 21],
            pose: GesturePose::Pointing,
            pointer: Some([0.5, 0.5]),
            progress: None,
        }
    }

    #[test]
    fn calibration_ranges_persist_separately_for_each_camera_and_axis() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("gestures/calibration.json");
        let horizontal = GestureRange {
            min: 0.0,
            max: 0.08,
        };
        let vertical = GestureRange {
            min: 0.25,
            max: 0.65,
        };
        let profile = GestureCalibration {
            horizontal: Some(horizontal),
            vertical: Some(vertical),
        };
        let mut saved = GesturePreferences::read(&path).unwrap();
        saved.set(None, Some(profile));
        saved.set(
            Some("camera-b".into()),
            Some(GestureCalibration {
                horizontal: None,
                vertical: Some(vertical),
            }),
        );
        crate::settings::save_json(&path, &saved).unwrap();
        let mut saved = GesturePreferences::read(&path).unwrap();
        assert_eq!(saved.get(None), Some(profile));
        assert_eq!(saved.get(Some("camera-b")).unwrap().horizontal, None);
        assert_eq!(
            saved.get(Some("camera-b")).unwrap().vertical,
            Some(vertical)
        );
        assert_eq!(saved.get(Some("unconfigured")), None);

        saved.set(
            None,
            Some(GestureCalibration {
                horizontal: Some(GestureRange {
                    min: 0.6,
                    max: 0.62,
                }),
                vertical: Some(vertical),
            }),
        );
        assert_eq!(saved.get(None).unwrap().horizontal, None);
        assert_eq!(saved.get(None).unwrap().vertical, Some(vertical));
        assert!(!GestureRange {
            min: -0.1,
            max: 0.5
        }
        .valid());
        assert!(!GestureRange {
            min: 0.2,
            max: f64::NAN
        }
        .valid());
    }

    #[test]
    fn existing_profiles_default_to_dock_control_and_keep_their_calibration() {
        let old_profile =
            r#"{"defaultCamera":{"horizontal":{"min":0.25,"max":0.75}},"cameras":{}}"#;
        let mut preferences: GesturePreferences = serde_json::from_str(old_profile).unwrap();
        assert!(preferences.show_cursor);
        assert_eq!(preferences.control_mode, ControlMode::Dock);
        let range = preferences.get(None).unwrap();
        preferences.show_cursor = false;
        preferences.control_mode = ControlMode::Mouse;
        let json = serde_json::to_string(&preferences).unwrap();
        let preferences: GesturePreferences = serde_json::from_str(&json).unwrap();
        assert!(!preferences.show_cursor);
        assert_eq!(preferences.control_mode, ControlMode::Mouse);
        assert_eq!(preferences.get(None), Some(range));
    }

    #[test]
    fn mouse_uses_calibration_on_either_axis_with_a_reachable_default_sweep() {
        let profile = GestureCalibration::default();
        assert_eq!(profile.project_mouse(0.18, 0.2), (0.0, 0.0));
        assert_eq!(profile.project_mouse(0.8, 0.83), (1.0, 1.0));
        let profile = GestureCalibration {
            horizontal: None,
            vertical: Some(GestureRange {
                min: 0.125,
                max: 0.625,
            }),
        };
        let (x, y) = profile.project_mouse(0.5, 0.5);
        assert!((x - 0.5).abs() < f64::EPSILON);
        assert_eq!(y, 0.75);
        assert_eq!(profile.project_mouse(0.2, 0.625), (0.0, 1.0));
    }

    #[test]
    fn practice_and_pending_resets_block_actions_until_fresh_input() {
        let mut session = Session::default();
        session.status.set_phase(Phase::Active);
        session.worker = Some(Worker {
            id: 1,
            stopping: false,
            control: None,
            pending_resets: 0,
        });
        session.preview.requested = true;
        let before_practice = Instant::now();
        assert!(session.accepts_action(1, before_practice));

        session.set_calibrating(true);
        let during_practice = Instant::now();
        assert!(!session.accepts_action(1, during_practice));

        session.set_calibrating(false);
        session.current_worker_mut(1).unwrap().pending_resets = 2;
        let resetting = Instant::now();
        session.acknowledge_reset(2, resetting);
        session.acknowledge_reset(1, resetting);
        assert!(!session.accepts_action(1, resetting));
        assert!(!session.accepting_preview(1));
        let reset = resetting + Duration::from_millis(10);
        session.acknowledge_reset(1, reset);
        assert!(!session.accepts_action(1, before_practice));
        assert!(!session.accepts_action(1, during_practice));
        assert!(!session.accepts_action(1, resetting));
        assert!(session.accepts_action(1, reset + Duration::from_millis(1)));
    }

    #[test]
    fn camera_ids_resolve_indices_without_using_display_names_or_filtered_ordinals() {
        let cameras = [
            GestureCamera {
                id: "camera-a".into(),
                name: "USB Camera".into(),
                index: 0,
            },
            GestureCamera {
                id: "camera-b".into(),
                name: "USB Camera".into(),
                index: 3,
            },
        ];
        assert_eq!(camera_index(&cameras, "camera-a").unwrap(), 0);
        assert_eq!(camera_index(&cameras, "camera-b").unwrap(), 3);
        assert!(camera_index(&cameras, "unplugged-camera").is_err());
        let default = serde_json::to_value(GestureStatus::default()).unwrap();
        assert_eq!(default["cameraId"], serde_json::Value::Null);
    }

    #[test]
    fn camera_listing_returns_metadata_without_opening_a_device() {
        let cameras = list_directshow_cameras().unwrap();
        assert!(cameras
            .iter()
            .all(|camera| !camera.name.is_empty() && !camera.id.is_empty()));
        assert!(cameras.windows(2).all(|pair| pair[0].index < pair[1].index));
    }

    #[test]
    fn frame_protocol_preserves_boundaries_and_rejects_oversize_or_partial_lines() {
        let jpeg = preview_frame().jpeg;
        let json = format!(
            "{{\"type\":\"ready\"}}\n{{\"type\":\"preview\",\"jpeg\":\"{jpeg}\",\"width\":16,\"height\":12,\"landmarks\":[],\"pose\":\"searching\"}}\n"
        );
        let mut stream = BufReader::with_capacity(7, json.as_bytes());
        let mut line = Vec::new();
        assert!(matches!(
            read_host_record(&mut stream, &mut line).unwrap(),
            Some(HostRecord::Event(HostEvent::Ready))
        ));
        let Some(HostRecord::Event(HostEvent::Preview { frame })) =
            read_host_record(&mut stream, &mut line).unwrap()
        else {
            panic!("Expected one complete preview frame");
        };
        assert!(frame.valid());
        assert!(read_host_record(&mut stream, &mut line).unwrap().is_none());
        let mut partial: &[u8] = b"{\"type\":\"preview\",\"jpeg\":";
        assert!(read_host_record(&mut partial, &mut line).is_err());
        let oversized = vec![b'a'; MAX_RECORD_BYTES as usize + 1];
        assert!(read_host_record(&mut oversized.as_slice(), &mut line).is_err());
        assert_eq!(line.len(), MAX_RECORD_BYTES as usize);
    }

    #[test]
    fn preview_validation_rejects_mismatched_jpeg_dimensions_and_invalid_tracking() {
        let mut frame = preview_frame();
        assert!(frame.valid());
        frame.width = 15;
        assert!(!frame.valid());
        frame.width = 16;
        frame.landmarks[0] = [0.5, 1.1];
        assert!(!frame.valid());
    }

    #[test]
    fn disabled_or_stale_previews_return_no_frame() {
        let frame = Arc::new(preview_frame());
        let mut session = Session::default();
        session.status.set_phase(Phase::Active);
        session.preview.latest = Some((Instant::now(), Arc::clone(&frame)));
        assert!(session.latest_preview().is_none());
        session.preview.requested = true;
        assert!(session.latest_preview().is_some());
        session.preview.latest = Some((Instant::now() - MAX_PREVIEW_AGE, frame));
        assert!(session.latest_preview().is_none());
    }

    #[test]
    fn accepts_only_finite_normalized_pointer_positions() {
        let point = |x, y| GestureAction::Point {
            x,
            y,
            reanchor: false,
        };
        assert!(point(0.0, 1.0).valid());
        assert!(!point(2.0, 0.0).valid());
        assert!(!point(f64::NAN, 0.0).valid());
        assert!(!point(0.0, -0.001).valid());
    }

    #[test]
    fn recognizes_only_the_typed_helper_records() {
        let point =
            serde_json::from_str::<HostRecord>(r#"{"type":"point","x":0.2,"y":0.8}"#).unwrap();
        assert!(matches!(
            point,
            HostRecord::Action(GestureAction::Point {
                x: 0.2,
                y: 0.8,
                reanchor: false
            })
        ));
        assert!(matches!(
            serde_json::from_str::<HostRecord>(r#"{"type":"window-preview","open":true}"#).unwrap(),
            HostRecord::Action(GestureAction::WindowPreview { open: true })
        ));
        assert!(matches!(
            serde_json::from_str::<HostRecord>(r#"{"type":"ready"}"#).unwrap(),
            HostRecord::Event(HostEvent::Ready)
        ));
        assert!(
            serde_json::from_str::<HostRecord>(r#"{"type":"point","x":"0.2","y":0.8}"#).is_err()
        );
        assert!(
            serde_json::from_str::<HostRecord>(r#"{"type":"launch","path":"other.exe"}"#).is_err()
        );
    }

    #[test]
    fn closing_the_job_stops_a_helper_with_an_open_control_pipe() {
        let job = CameraJob::new().unwrap();
        let mut process = CameraProcess(
            Command::new(env::var_os("ComSpec").expect("Windows command processor"))
                .args(["/d", "/q"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        job.assign(&process.0).unwrap();
        assert!(process.0.try_wait().unwrap().is_none());
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(2);
        while process.0.try_wait().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "the helper outlived its camera job"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}
