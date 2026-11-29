use crate::{
    desktop::{
        center, dock_popup_anchor, foreground_for_dock, handle, monitor_info, popup_bounds,
        popup_space, screen_anchor, window, window_monitor, PanelTrigger, PopupAnchor,
    },
    dock_config::DockStore,
    popups, previews,
    settings::{DockEdge, StartMenuLayout},
    start_backdrop,
    start_menu::StartMenu,
    system_widgets::{com_worker, shell_worker},
    tray_icons::{self, TrayIcon},
    usb_drives::{self, UsbDrive},
};
use serde::{Deserialize, Serialize};
use std::{
    ptr::null_mut,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::DwmFlush,
        Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn},
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE},
};

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Panel {
    Tray,
    QuickSettings,
    AudioOutput,
    Microphone,
    Notifications,
    QuickNote,
    DrawingPad,
    Agenda,
    QuickTasks,
    CountdownTimer,
    ColorPicker,
    SpacebarStart,
}

struct PanelOrigin {
    edge: DockEdge,
    folder: bool,
    scale: f64,
    anchor: RECT,
    trigger: Option<PanelTrigger>,
}

impl PanelOrigin {
    fn start(app: &AppHandle, folder: bool, trigger: Option<PanelTrigger>) -> Result<Self, String> {
        let (anchor, edge, scale) = dock_popup_anchor(app)?;
        Ok(Self {
            edge,
            folder,
            scale,
            anchor,
            trigger,
        })
    }
}

struct OpenPanel {
    id: usize,
    panel: Panel,
    folder: bool,
    trigger: Option<PanelTrigger>,
    backdrop: Option<String>,
    start: Option<StartFrame>,
    closing: Option<usize>,
}

// Keep the surface visible through the webview’s exit transition.
const FULL_SCREEN_CLOSE_DELAY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
struct StartFrame {
    bounds: RECT,
    space: RECT,
    scale: f64,
    layout: StartMenuLayout,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum StartPickerSide {
    Right,
    Left,
    Top,
    Bottom,
}

#[derive(Serialize)]
pub(crate) struct StartPickerPlacement {
    side: StartPickerSide,
    size: f64,
    gap: f64,
}

impl StartFrame {
    fn with_picker(self) -> (RECT, StartPickerPlacement) {
        let px = |value: f64| (value * self.scale).round() as i32;
        let mut bounds = self.bounds;
        let gap = px(8.0);
        let (side, size, gap) = if self.space.right - bounds.right >= px(194.0) + gap {
            let size = (self.space.right - bounds.right - gap).min(px(228.0));
            bounds.right += size + gap;
            (StartPickerSide::Right, size, gap)
        } else if bounds.left - self.space.left >= px(194.0) + gap {
            let size = (bounds.left - self.space.left - gap).min(px(228.0));
            bounds.left -= size + gap;
            (StartPickerSide::Left, size, gap)
        } else if bounds.top - self.space.top >= px(160.0) + gap {
            let size = (bounds.top - self.space.top - gap).min(px(183.0));
            bounds.top -= size + gap;
            (StartPickerSide::Top, size, gap)
        } else if self.space.bottom - bounds.bottom >= px(160.0) + gap {
            let size = (self.space.bottom - bounds.bottom - gap).min(px(183.0));
            bounds.bottom += size + gap;
            (StartPickerSide::Bottom, size, gap)
        } else {
            let height = bounds.bottom - bounds.top;
            let size = (height / 3).min(px(173.0));
            (StartPickerSide::Top, size, gap.min(height / 16))
        };
        (bounds, StartPickerPlacement {
            side,
            size: f64::from(size) / self.scale,
            gap: f64::from(gap) / self.scale,
        })
    }
}

#[derive(Default)]
pub struct SystemPanel {
    open: Mutex<Option<OpenPanel>>,
    next_id: AtomicUsize,
}

static START_WINDOW: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn start_window() -> HWND {
    START_WINDOW.load(Ordering::Acquire) as HWND
}

impl SystemPanel {
    pub(crate) fn panel(&self) -> Option<Panel> {
        self.open.lock().ok()?.as_ref().map(|open| open.panel)
    }

    pub fn active(&self) -> bool {
        self.panel().is_some()
    }

    pub(crate) fn start_active(&self) -> bool {
        self.open.lock().is_ok_and(|state| {
            state.as_ref().is_some_and(|open| {
                open.panel == Panel::SpacebarStart && open.closing.is_none()
            })
        })
    }

    fn start_frame(&self) -> Option<StartFrame> {
        self.open.lock().ok()?.as_ref()?.start
    }

    pub(crate) fn start_layout(&self) -> Option<StartMenuLayout> {
        self.start_frame().map(|frame| frame.layout)
    }

    pub(crate) fn full_screen_start_bounds(&self) -> Option<RECT> {
        self.start_frame()
            .filter(|frame| frame.layout == StartMenuLayout::FullScreen)
            .map(|frame| frame.bounds)
    }

    fn take_panel(&self, closing: Option<usize>) -> Option<OpenPanel> {
        let mut state = self.open.lock().ok()?;
        if closing.is_some_and(|token| state.as_ref().and_then(|open| open.closing) != Some(token)) {
            return None;
        }
        state.take()
    }

    pub fn from_folder(&self) -> bool {
        self.open
            .lock()
            .is_ok_and(|state| state.as_ref().is_some_and(|open| open.folder))
    }

    pub fn points_at_trigger(&self, cursor: POINT, root: HWND) -> bool {
        self.open.lock().is_ok_and(|state| {
            state
                .as_ref()
                .and_then(|open| open.trigger)
                .is_some_and(|trigger| trigger.hit(cursor, root))
        })
    }
}

#[tauri::command]
pub fn read_system_panel(state: State<'_, SystemPanel>) -> Option<Panel> {
    state.panel()
}

#[tauri::command]
pub fn read_start_backdrop(source: WebviewWindow, state: State<'_, SystemPanel>) -> Option<String> {
    if source.label() != "system" {
        return None;
    }
    state.open.lock().ok()?.as_ref()?.backdrop.clone()
}

#[tauri::command]
pub fn read_start_closing(source: WebviewWindow, state: State<'_, SystemPanel>) -> bool {
    source.label() == "system" && state.open.lock().is_ok_and(|state| {
        state.as_ref().is_some_and(|open| open.closing.is_some())
    })
}

#[tauri::command]
pub fn set_start_widget_picker(
    source: WebviewWindow,
    state: State<'_, SystemPanel>,
    visible: bool,
) -> Result<Option<StartPickerPlacement>, String> {
    let frame = (source.label() == "system")
        .then(|| state.start_frame())
        .flatten()
        .filter(|frame| frame.layout == StartMenuLayout::Compact)
        .ok_or("Open the compact Spacebar Start to position the widget gallery.")?;
    let (bounds, picker) = if visible {
        let (bounds, picker) = frame.with_picker();
        (bounds, Some(picker))
    } else {
        (frame.bounds, None)
    };
    let hwnd = handle(&source)?;
    if unsafe {
        SetWindowPos(
            hwnd, HWND_TOPMOST, bounds.left, bounds.top, bounds.right - bounds.left,
            bounds.bottom - bounds.top, SWP_NOACTIVATE,
        )
    } == 0 {
        return Err("Couldn’t position the widget picker.".into());
    }
    set_panel_region(hwnd, bounds, (52.0 * frame.scale).round() as i32, true);
    Ok(picker)
}

#[tauri::command]
pub fn close_system_panel(app: AppHandle, state: State<'_, SystemPanel>) {
    request_panel_close(&app, &state);
}

fn request_panel_close(app: &AppHandle, state: &SystemPanel) {
    let token = {
        let Ok(mut state_open) = state.open.lock() else { return };
        let Some(open) = state_open.as_mut() else { return };
        if open.closing.is_some() {
            return;
        }
        open.start.filter(|frame| frame.layout == StartMenuLayout::FullScreen).map(|_| {
            let token = state.next_id.fetch_add(1, Ordering::Relaxed);
            open.closing = Some(token);
            START_WINDOW.store(0, Ordering::Release);
            token
        })
    };
    let Some(token) = token else {
        hide_panel(app, state, None);
        return;
    };
    let _ = app.emit_to("system", "start-closing-changed", true);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        std::thread::sleep(FULL_SCREEN_CLOSE_DELAY);
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            hide_panel(&handle, &handle.state::<SystemPanel>(), Some(token));
        });
    });
}

fn resume_start(
    app: &AppHandle,
    state: &SystemPanel,
    folder: bool,
    trigger: Option<PanelTrigger>,
) -> Result<bool, String> {
    let mut state = state.open.lock().map_err(|error| error.to_string())?;
    let Some(open) = state.as_mut().filter(|open| open.closing.is_some()) else {
        return Ok(false);
    };
    let surface = window(app, "system")?;
    let hwnd = handle(&surface)?;
    open.closing = None;
    open.folder = folder;
    open.trigger = trigger;
    drop(state);
    START_WINDOW.store(hwnd as usize, Ordering::Release);
    let _ = app.emit_to("system", "start-closing-changed", false);
    surface.set_focus().map_err(|error| error.to_string())?;
    Ok(true)
}

pub(crate) fn hide_system_panel(app: AppHandle, state: State<'_, SystemPanel>) {
    hide_panel(&app, &state, None);
}

fn hide_panel(app: &AppHandle, state: &SystemPanel, closing: Option<usize>) {
    let Some(open) = state.take_panel(closing) else { return };
    if open.panel == Panel::SpacebarStart {
        START_WINDOW.store(0, Ordering::Release);
        let _ = app.run_on_main_thread(crate::start_launcher::discard_start_menu);
    }
    if let Ok(surface) = window(app, "system") {
        let restore_folder = open.folder
            && app.state::<crate::widgets::OpenFolder>().active()
            && handle(&surface).is_ok_and(|hwnd| unsafe { GetForegroundWindow() == hwnd });
        let _ = surface.hide();
        if restore_folder {
            if let Ok(folder) = window(app, "folder") {
                let _ = folder.set_focus();
            }
        }
    }
    let _ = app.emit_to("system", "system-panel-changed", Option::<Panel>::None);
    if open.backdrop.is_some() {
        let _ = app.emit_to("system", "start-backdrop-changed", Option::<String>::None);
    }
    app.state::<previews::Previews>().wake_watcher();
}

pub(crate) fn close_spacebar_start(app: &AppHandle) {
    let state = app.state::<SystemPanel>();
    if state.panel() == Some(Panel::SpacebarStart) {
        hide_panel(app, &state, None);
    }
}

pub(crate) fn toggle_start_from_keyboard(app: &AppHandle) -> Result<(), String> {
    let visible = !app.state::<SystemPanel>().start_active();
    set_start_visible(app, visible)?;
    app.state::<StartMenu>().note_spacebar_toggle(visible);
    Ok(())
}

pub(crate) fn set_start_visible(app: &AppHandle, visible: bool) -> Result<(), String> {
    let state = app.state::<SystemPanel>();
    if !visible {
        if state.panel() == Some(Panel::SpacebarStart) {
            request_panel_close(app, &state);
        }
        return Ok(());
    }
    if state.start_active() {
        if app.state::<StartMenu>().native_start_transition()
            && unsafe { GetForegroundWindow() } != start_window()
        {
            return window(app, "system")?
                .set_focus()
                .map_err(|error| error.to_string());
        }
        return Ok(());
    }
    toggle_panel(
        app,
        state,
        Panel::SpacebarStart,
        PanelOrigin::start(app, false, None)?,
    )
}

#[tauri::command]
pub fn open_system_panel(
    app: AppHandle,
    webview: WebviewWindow,
    state: State<'_, SystemPanel>,
    panel: Panel,
    anchor: PopupAnchor,
) -> Result<(), String> {
    let (edge, folder) = match webview.label() {
        "dock" => (app.state::<DockStore>().current().edge, false),
        "folder" if app.state::<crate::widgets::OpenFolder>().active() => (DockEdge::Bottom, true),
        _ => return Err("The system panel is unavailable here.".into()),
    };
    let scale = webview.scale_factor().map_err(|error| error.to_string())?;
    let anchor = screen_anchor(&webview, anchor, scale)?;
    let trigger = Some(PanelTrigger::new(handle(&webview)?, anchor));
    let origin = if panel == Panel::SpacebarStart {
        PanelOrigin::start(&app, folder, trigger)?
    } else {
        PanelOrigin {
            edge,
            folder,
            scale,
            anchor,
            trigger,
        }
    };
    if panel == Panel::SpacebarStart {
        let visible = !state.start_active();
        toggle_panel(&app, state, panel, origin)?;
        app.state::<StartMenu>().note_spacebar_toggle(visible);
        Ok(())
    } else {
        toggle_panel(&app, state, panel, origin)
    }
}

fn toggle_panel(
    app: &AppHandle,
    state: State<'_, SystemPanel>,
    panel: Panel,
    origin: PanelOrigin,
) -> Result<(), String> {
    let PanelOrigin {
        edge,
        folder,
        scale,
        anchor,
        trigger,
    } = origin;
    if state.panel() == Some(panel)
        && (panel == Panel::SpacebarStart || state.from_folder() == folder)
    {
        if panel != Panel::SpacebarStart || !resume_start(app, &state, folder, trigger)? {
            request_panel_close(app, &state);
        }
        return Ok(());
    }
    let start = panel == Panel::SpacebarStart;
    let settings = app.state::<DockStore>().current();
    let full_screen = start && settings.start_menu_layout == StartMenuLayout::FullScreen;
    let glass = matches!(
        panel,
        Panel::SpacebarStart
            | Panel::QuickSettings
            | Panel::AudioOutput
            | Panel::Microphone
            | Panel::Tray
    );
    let rounded = glass || matches!(panel, Panel::QuickTasks | Panel::CountdownTimer | Panel::ColorPicker);
    let foreground_monitor = if full_screen && trigger.is_none() {
        window_monitor(foreground_for_dock(app))
    } else {
        None
    };
    let monitor = match foreground_monitor {
        Some(monitor) => monitor,
        None => monitor_info(center(anchor))?,
    };
    let area = if glass && !settings.replace_taskbar {
        monitor.rcWork
    } else {
        monitor.rcMonitor
    };
    let bounds = if full_screen {
        monitor.rcMonitor
    } else {
        panel_bounds(panel, area, anchor, edge, scale)
    };
    let surface = window(app, "system")?;
    let hwnd = handle(&surface)?;
    if state.active() {
        surface.hide().map_err(|error| error.to_string())?;
        if glass {
            unsafe { DwmFlush() };
        }
    }
    if unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            SWP_NOACTIVATE,
        )
    } == 0
    {
        hide_system_panel(app.clone(), state);
        return Err("Couldn’t position the system panel.".into());
    }
    set_panel_region(
        hwnd,
        bounds,
        ((if glass { 52.0 } else { 40.0 }) * scale).round() as i32,
        rounded && !full_screen,
    );
    previews::close_all(app);
    app.state::<crate::widget_popup::WidgetPopup>().close(app);
    popups::close_context_menu(app.clone(), app.state());
    // Sample before showing the panel so the backdrop never captures the panel itself.
    // A native Start window may still be fading after it has lost foreground focus.
    let native_transition = start && app.state::<StartMenu>().native_start_transition();
    let capture = if glass && !native_transition {
        start_backdrop::capture(bounds, full_screen)
    } else {
        None
    };
    let (backdrop, deferred) = if start {
        (None, capture)
    } else {
        (capture.and_then(start_backdrop::BackdropCapture::encode), None)
    };
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    *state.open.lock().map_err(|error| error.to_string())? = Some(OpenPanel {
        id,
        panel,
        folder,
        trigger,
        backdrop: backdrop.clone(),
        start: start.then(|| StartFrame {
            bounds,
            space: if full_screen {
                bounds
            } else {
                popup_space(area, anchor, edge, (9.0 * scale).round() as i32)
            },
            scale,
            layout: settings.start_menu_layout,
        }),
        closing: None,
    });
    START_WINDOW.store(if start { hwnd as usize } else { 0 }, Ordering::Release);
    if start {
        let _ = app.emit_to("system", "start-closing-changed", false);
    }
    let _ = app.emit_to("system", "start-backdrop-changed", backdrop);
    let _ = app.emit_to("system", "system-panel-changed", panel);
    if let Err(error) = surface.show().and_then(|()| surface.set_focus()) {
        hide_system_panel(app.clone(), state);
        return Err(error.to_string());
    }
    if let Some(capture) = deferred {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Some(backdrop) = capture.encode() else {
                return;
            };
            let state = app.state::<SystemPanel>();
            let Ok(mut current) = state.open.lock() else {
                return;
            };
            if let Some(open) = current.as_mut().filter(|open| open.id == id) {
                open.backdrop = Some(backdrop.clone());
                let _ = app.emit_to("system", "start-backdrop-changed", backdrop);
            }
        });
    }
    app.state::<previews::Previews>().wake_watcher();
    Ok(())
}

fn panel_bounds(panel: Panel, area: RECT, anchor: RECT, edge: DockEdge, scale: f64) -> RECT {
    let px = |value: f64| (value * scale).round() as i32;
    let (width, height) = match panel {
        Panel::Tray => (370.0, 342.0),
        Panel::QuickSettings | Panel::AudioOutput | Panel::Microphone => (440.0, 426.0),
        Panel::Notifications => (292.0, 298.0),
        Panel::QuickNote => (360.0, 282.0),
        Panel::DrawingPad => (704.0, 484.0),
        Panel::Agenda => (382.0, 404.0),
        Panel::QuickTasks => (360.0, 346.0),
        Panel::CountdownTimer => (342.0, 412.0),
        Panel::ColorPicker => (332.0, 370.0),
        Panel::SpacebarStart => (868.0, 714.0),
    };
    let space = popup_space(area, anchor, edge, px(9.0));
    popup_bounds(space, anchor, edge, px(width), px(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delayed_full_screen_close_cannot_hide_a_reopened_panel() {
        let state = SystemPanel::default();
        *state.open.lock().unwrap() = Some(OpenPanel {
            id: 1,
            panel: Panel::SpacebarStart,
            folder: false,
            trigger: None,
            backdrop: None,
            start: None,
            closing: Some(2),
        });
        assert!(!state.start_active());
        state.open.lock().unwrap().as_mut().unwrap().closing = None;
        assert!(state.start_active());
        assert!(state.take_panel(Some(2)).is_none());
        state.open.lock().unwrap().as_mut().unwrap().closing = Some(3);
        assert!(state.take_panel(Some(2)).is_none());
        assert!(state.take_panel(Some(3)).is_some());
        assert!(!state.active());
    }

    #[test]
    fn start_is_centered_over_the_dock_body() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let dock = RECT {
            left: 120,
            top: 942,
            right: 1180,
            bottom: 1024,
        };
        let bounds = panel_bounds(Panel::SpacebarStart, area, dock, DockEdge::Bottom, 1.0);
        assert_eq!(center(bounds).x, center(dock).x);
        assert_eq!(bounds.bottom, dock.top - 9);
        assert_eq!(bounds.bottom - bounds.top, 714);
    }

    #[test]
    fn start_fits_above_the_dock_on_a_small_scaled_secondary_monitor() {
        let area = RECT {
            left: -1080,
            top: 120,
            right: 0,
            bottom: 1320,
        };
        let dock = RECT {
            left: -690,
            top: 1100,
            right: -390,
            bottom: 1260,
        };
        let bounds = panel_bounds(Panel::SpacebarStart, area, dock, DockEdge::Bottom, 1.5);
        assert_eq!(center(bounds).x, center(dock).x);
        assert_eq!((bounds.left, bounds.right), (-1066, -14));
        assert_eq!((bounds.top, bounds.bottom), (134, 1086));
    }

    #[test]
    fn start_widget_picker_extends_into_the_monitor_and_reserves_space_when_full() {
        let bounds = RECT { left: 200, top: 190, right: 1068, bottom: 904 };
        let mut frame = StartFrame {
            bounds,
            space: RECT { left: 0, top: 0, right: 1400, bottom: 904 },
            scale: 1.0,
            layout: StartMenuLayout::Compact,
        };

        let (with_picker, placement) = frame.with_picker();
        assert!(matches!(placement.side, StartPickerSide::Right));
        assert_eq!((with_picker.left, with_picker.right), (bounds.left, bounds.right + 236));

        frame.space.right = bounds.right + 10;
        let (with_picker, placement) = frame.with_picker();
        assert!(matches!(placement.side, StartPickerSide::Top));
        assert_eq!((with_picker.top, with_picker.bottom), (0, bounds.bottom));
        assert_eq!(placement.size, 182.0);

        frame.space.top = bounds.top;
        let (with_picker, placement) = frame.with_picker();
        assert!(matches!(placement.side, StartPickerSide::Top));
        assert_eq!((with_picker.top, with_picker.bottom), (bounds.top, bounds.bottom));
        assert_eq!(placement.size, 173.0);

        frame.space.left -= 10;
        let (with_picker, placement) = frame.with_picker();
        assert!(matches!(placement.side, StartPickerSide::Left));
        assert_eq!((with_picker.left, with_picker.right), (frame.space.left, bounds.right));
    }
}

pub(crate) fn set_panel_region(hwnd: HWND, bounds: RECT, corner: i32, enabled: bool) {
    let rounded = enabled
        && unsafe {
            let region = CreateRoundRectRgn(
                0,
                0,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                corner,
                corner,
            );
            if region.is_null() {
                false
            } else if SetWindowRgn(hwnd, region, 1) != 0 {
                true
            } else {
                DeleteObject(region);
                false
            }
        };
    if !rounded {
        unsafe {
            SetWindowRgn(hwnd, null_mut(), 1);
        }
    }
}

#[tauri::command]
pub async fn read_tray_icons(webview: WebviewWindow) -> Result<Vec<TrayIcon>, String> {
    if webview.label() != "system" {
        return Err("The system tray is unavailable here.".into());
    }
    com_worker(tray_icons::list).await
}

#[tauri::command]
pub async fn activate_tray_icon(
    app: AppHandle,
    webview: WebviewWindow,
    id: String,
) -> Result<(), String> {
    if webview.label() != "system" {
        return Err("The system tray is unavailable here.".into());
    }
    let own = com_worker(move || {
        let entry = tray_entry(&id)?;
        if entry.own_process() {
            return Ok(true);
        }
        tray_icons::activate(&entry)?;
        Ok(false)
    })
    .await?;
    if own {
        crate::desktop::open_settings(app, None)?;
    }
    Ok(())
}

fn tray_entry(id: &str) -> Result<TrayIcon, String> {
    tray_icons::list()?
        .into_iter()
        .find(|entry| entry.id() == id)
        .ok_or_else(|| "This tray icon has closed.".into())
}

fn require_tray(webview: &WebviewWindow, state: &SystemPanel) -> Result<(), String> {
    if webview.label() == "system" && state.panel() == Some(Panel::Tray) {
        Ok(())
    } else {
        Err("Open the System Tray widget first.".into())
    }
}

#[tauri::command]
pub async fn reveal_tray_app(
    app: AppHandle,
    webview: WebviewWindow,
    id: String,
) -> Result<(), String> {
    require_tray(&webview, &app.state::<SystemPanel>())?;
    shell_worker(move || tray_entry(&id)?.reveal()).await
}

#[tauri::command]
pub async fn read_tray_usb_drives(
    app: AppHandle,
    webview: WebviewWindow,
) -> Result<Vec<UsbDrive>, String> {
    require_tray(&webview, &app.state::<SystemPanel>())?;
    com_worker(usb_drives::list).await
}

#[tauri::command]
pub async fn eject_tray_usb_drive(
    app: AppHandle,
    webview: WebviewWindow,
    id: String,
) -> Result<(), String> {
    require_tray(&webview, &app.state::<SystemPanel>())?;
    com_worker(move || usb_drives::eject(&id)).await
}
