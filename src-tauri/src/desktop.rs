use crate::{
    apps::{self, AppCatalog},
    connectivity,
    countdown_timer::{self, CountdownStore},
    dock_config::{self, DockStore},
    dock_session,
    dock_visibility::{self, ForegroundVisibility},
    gestures::{self, GestureAction, Gestures},
    image_editor_backdrop,
    media::{self, MediaState},
    popups::{self, PopupState},
    previews::{self, Previews},
    replacement::Replacement,
    screen_color,
    settings::DockEdge,
    widget_popup::{self, WidgetPopup},
    start_launcher::{self, StartApps},
    start_menu::{self, Panel, StartMenu},
    startup,
    system_panel::{self, SystemPanel},
    system_widgets,
    taskbar::{self, TaskbarOrder},
    telemetry::{self, Telemetry},
    widget_content::{self, WidgetContentStore},
    widget_image,
    widgets::{self, OpenFolder, WidgetDrag},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, PhysicalPosition, RunEvent, State, Url, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::*,
        Gdi::{
            ClientToScreen, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW,
            MonitorFromPoint, MonitorFromWindow, SetWindowRgn, HMONITOR, MONITORINFO,
            MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
        },
    },
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VK_LBUTTON, VK_RBUTTON,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, Default, PartialEq)]
struct Bounds {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct DockLayout {
    edge: DockEdge,
    window: Bounds,
    body: Bounds,
    monitor: Bounds,
    has_content: bool,
    scale: f64,
    corner: i32,
    margin: i32,
    top_margin: i32,
    snow_headroom: i32,
}

#[derive(Clone, Copy)]
struct DockMeasurements {
    count: usize,
    width: Option<f64>,
    height: Option<f64>,
    icon_size: Option<f64>,
}

#[derive(Default)]
struct DockPlacement {
    measurements: Option<DockMeasurements>,
    layout: Option<DockLayout>,
    needs_reposition: bool,
    behind_start: bool,
    start_revealed: bool,
    expanded: bool,
    revealed: bool,
    suppressed: bool,
    notification_until: Option<Instant>,
    gesture: DockGesture,
    idle_since: Option<Instant>,
    hide_at: Option<Instant>,
    effects: Option<DockEffectScene>,
    effects_position: Option<(Bounds, bool)>,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct DockEffectScene {
    opacity: f64,
    offset_x: f64,
    offset_y: f64,
}

#[derive(Default)]
struct DockEffectsWindow(Mutex<()>);

#[derive(Clone, Copy, PartialEq, Serialize)]
struct GestureCursorPoint {
    x: f64,
    y: f64,
}

#[derive(Default)]
struct GestureCursorWindow(Mutex<GestureCursorScene>);

#[derive(Default)]
struct GestureCursorScene {
    preparing: bool,
    hwnd: Option<usize>,
    visible_bounds: Option<Bounds>,
    target: Option<(Bounds, GestureCursorPoint)>,
}

impl GestureCursorScene {
    fn show(&mut self, app: &AppHandle) {
        let Some((bounds, point)) = self.target else {
            return;
        };
        let Some(hwnd) = self.hwnd else {
            return;
        };
        if self.visible_bounds != Some(bounds) {
            let positioned = unsafe {
                SetWindowPos(
                    hwnd as HWND,
                    HWND_TOPMOST,
                    bounds.left,
                    bounds.top,
                    bounds.width,
                    bounds.height,
                    SWP_SHOWWINDOW | SWP_NOACTIVATE,
                ) != 0
            };
            if !positioned {
                return;
            }
            self.visible_bounds = Some(bounds);
        }
        let _ = app.emit_to("gesture-cursor", "gesture-cursor-changed", point);
    }
}

fn overlaps_start(layout: DockLayout, panel: Option<Panel>) -> bool {
    let Some(panel) = panel else { return false };
    let body = layout.body;
    let panel = panel.bounds;
    layout.has_content
        && panel.left < body.left + body.width
        && panel.right > body.left
        && panel.top < body.top + body.height
        && panel.bottom > body.top
}

fn dock_behind_start(app: &AppHandle, layout: DockLayout, native_start: Option<Panel>) -> bool {
    let full_screen = app.state::<SystemPanel>().full_screen_start_bounds();
    overlaps_start(layout, native_start)
        || overlaps_start(layout, full_screen.map(|bounds| Panel { bounds }))
}

#[derive(Default)]
struct Placement(Mutex<DockPlacement>);

#[derive(Default)]
struct DockGesture {
    armed_until: Option<Instant>,
    activate_until: Option<Instant>,
    previewing: bool,
}

impl DockGesture {
    fn accept(&mut self, action: &GestureAction, now: Instant) -> bool {
        let idle = Duration::from_secs(3);
        match action {
            GestureAction::Reveal => {
                self.activate_until = None;
                self.previewing = false;
                self.armed_until = Some(now + idle);
            }
            GestureAction::Point { .. } if self.armed(now) => {
                self.previewing = false;
                self.armed_until = Some(now + idle);
            }
            GestureAction::WindowPreview { open } if self.armed(now) => {
                self.previewing = *open;
                self.armed_until = Some(now + idle);
            }
            GestureAction::Activate if self.armed(now) && !self.previewing => {
                self.armed_until = None;
                self.activate_until = Some(now + Duration::from_secs(1));
            }
            _ => return false,
        }
        true
    }

    fn armed(&self, now: Instant) -> bool {
        self.armed_until.is_some_and(|until| now < until)
    }

    fn clear(&mut self) -> bool {
        self.activate_until = None;
        self.previewing = false;
        self.armed_until.take().is_some()
    }

    fn take_activation(&mut self, now: Instant) -> bool {
        self.activate_until.take().is_some_and(|until| now < until)
    }
}

#[derive(Default)]
struct PreviousForeground(AtomicUsize);

pub(crate) fn foreground_for_dock(app: &AppHandle) -> HWND {
    let foreground = unsafe { GetForegroundWindow() };
    let dock = window(app, "dock").and_then(|dock| handle(&dock)).ok();
    if dock.is_some_and(|dock| foreground == dock) {
        return app.state::<PreviousForeground>().0.load(Ordering::Relaxed) as HWND;
    }
    foreground
}

pub(crate) fn window(app: &AppHandle, label: &str) -> Result<WebviewWindow, String> {
    app.get_webview_window(label)
        .ok_or_else(|| format!("Spacebar’s {label} window is unavailable."))
}

pub(crate) fn handle(window: &WebviewWindow) -> Result<HWND, String> {
    window
        .hwnd()
        .map(|handle| handle.0 as HWND)
        .map_err(|error| error.to_string())
}

pub(crate) fn monitor_info(point: POINT) -> Result<MONITORINFO, String> {
    read_monitor(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY) })
}

pub(crate) fn window_monitor(hwnd: HWND) -> Option<MONITORINFO> {
    if hwnd.is_null() {
        return None;
    }
    read_monitor(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }).ok()
}

fn read_monitor(monitor: HMONITOR) -> Result<MONITORINFO, String> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err("Windows couldn’t report the monitor usable area.".into());
        }
    }
    Ok(info)
}

pub(crate) fn dock_popup_anchor(app: &AppHandle) -> Result<(RECT, DockEdge, f64), String> {
    let layout = app
        .state::<Placement>()
        .0
        .lock()
        .ok()
        .and_then(|state| state.layout);
    if let Some(layout) = layout {
        let body = layout.body;
        let anchor = RECT {
            left: body.left,
            top: body.top,
            right: body.left + body.width,
            bottom: body.top + body.height,
        };
        return Ok((anchor, layout.edge, layout.scale));
    }

    // A shortcut can arrive before the dock has reported its first layout.
    let settings = app.state::<DockStore>().current();
    let monitor = monitor_info(POINT::default())?;
    let area = if settings.replace_taskbar {
        monitor.rcMonitor
    } else {
        monitor.rcWork
    };
    let scale = app
        .primary_monitor()
        .map_err(|error| error.to_string())?
        .map_or(1.0, |monitor| monitor.scale_factor());
    let inset = (f64::from(settings.offset + settings.icon_size + 26) * scale).round() as i32;
    let mut point = center(area);
    match settings.edge {
        DockEdge::Bottom => point.y = area.bottom - inset,
        DockEdge::Top => point.y = area.top + inset,
        DockEdge::Left => point.x = area.left + inset,
        DockEdge::Right => point.x = area.right - inset,
    }
    let anchor = RECT {
        left: point.x,
        top: point.y,
        right: point.x,
        bottom: point.y,
    };
    Ok((anchor, settings.edge, scale))
}

#[derive(Deserialize)]
pub struct PopupAnchor {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

pub(crate) fn screen_anchor(
    source: &WebviewWindow,
    anchor: PopupAnchor,
    scale: f64,
) -> Result<RECT, String> {
    let mut origin = POINT::default();
    if unsafe { ClientToScreen(handle(source)?, &mut origin) } == 0 {
        return Err("Couldn’t locate the dock.".into());
    }
    let px = |value: f64| (value * scale).round() as i32;
    Ok(RECT {
        left: origin.x + px(anchor.left),
        top: origin.y + px(anchor.top),
        right: origin.x + px(anchor.right),
        bottom: origin.y + px(anchor.bottom),
    })
}

#[derive(Clone, Copy)]
pub(crate) struct PanelTrigger {
    owner: usize,
    bounds: RECT,
}

impl PanelTrigger {
    pub fn new(owner: HWND, bounds: RECT) -> Self {
        Self {
            owner: owner as usize,
            bounds,
        }
    }

    pub fn hit(self, cursor: POINT, root: HWND) -> bool {
        self.owner == root as usize
            && (self.bounds.left..self.bounds.right).contains(&cursor.x)
            && (self.bounds.top..self.bounds.bottom).contains(&cursor.y)
    }
}

pub(crate) fn center(rect: RECT) -> POINT {
    POINT {
        x: rect.left + (rect.right - rect.left) / 2,
        y: rect.top + (rect.bottom - rect.top) / 2,
    }
}

pub(crate) fn popup_space(area: RECT, anchor: RECT, edge: DockEdge, gap: i32) -> RECT {
    let mut space = RECT {
        left: area.left + gap,
        top: area.top + gap,
        right: area.right - gap,
        bottom: area.bottom - gap,
    };
    match edge {
        DockEdge::Bottom => space.bottom = space.bottom.min(anchor.top - gap).max(space.top + 1),
        DockEdge::Top => space.top = space.top.max(anchor.bottom + gap).min(space.bottom - 1),
        DockEdge::Left => space.left = space.left.max(anchor.right + gap).min(space.right - 1),
        DockEdge::Right => space.right = space.right.min(anchor.left - gap).max(space.left + 1),
    }
    space
}

pub(crate) fn popup_bounds(
    space: RECT,
    anchor: RECT,
    edge: DockEdge,
    width: i32,
    height: i32,
) -> RECT {
    let center = center(anchor);
    let width = width.min(space.right - space.left).max(1);
    let height = height.min(space.bottom - space.top).max(1);
    let left = match edge {
        DockEdge::Left => space.left,
        DockEdge::Right => space.right - width,
        _ => (center.x - width / 2).clamp(space.left, space.right - width),
    };
    let top = match edge {
        DockEdge::Top => space.top,
        DockEdge::Bottom => space.bottom - height,
        _ => (center.y - height / 2).clamp(space.top, space.bottom - height),
    };
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub(crate) fn follow_popup_bounds(
    mut space: RECT,
    anchor: RECT,
    edge: DockEdge,
    panel: RECT,
) -> RECT {
    let width = panel.right - panel.left;
    let height = panel.bottom - panel.top;
    // Keep the existing content inside the monitor as its anchor moves.
    match edge {
        DockEdge::Bottom => space.bottom = space.bottom.max(space.top + height),
        DockEdge::Top => space.top = space.top.min(space.bottom - height),
        DockEdge::Left => space.left = space.left.min(space.right - width),
        DockEdge::Right => space.right = space.right.max(space.left + width),
    }
    popup_bounds(space, anchor, edge, width, height)
}

pub(crate) fn move_popup(hwnd: HWND, bounds: RECT) -> bool {
    unsafe {
        SetWindowPos(
            hwnd,
            0 as HWND,
            bounds.left,
            bounds.top,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        ) != 0
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn gesture_cursor_matches_the_pixel_on_its_monitor() {
        let monitor = RECT {
            left: -1920,
            top: -1080,
            right: 0,
            bottom: 0,
        };
        let (bounds, corner) = gesture_cursor_target(monitor, POINT { x: -1920, y: -1080 }).unwrap();
        assert_eq!((bounds.left, bounds.top), (-1920, -1080));
        assert_eq!((bounds.width, bounds.height), (1920, 1080));
        assert_eq!((corner.x, corner.y), (0.0, 0.0));

        let (_, point) = gesture_cursor_target(monitor, POINT { x: -1, y: -270 }).unwrap();
        assert_eq!(point.x, 1919.0 / 1920.0);
        assert_eq!(point.y, 0.75);
        assert!(gesture_cursor_target(monitor, POINT { x: 0, y: -270 }).is_none());
        assert!(gesture_cursor_target(RECT::default(), POINT::default()).is_none());
    }

    #[test]
    fn dock_gestures_require_a_fresh_wake_and_authorize_each_pinch_once() {
        let now = Instant::now();
        let mut gesture = DockGesture::default();
        let point = GestureAction::Point {
            x: 0.5,
            y: 0.5,
            reanchor: false,
        };
        assert!(!gesture.accept(&GestureAction::Activate, now));
        assert!(!gesture.accept(&point, now));
        assert!(gesture.accept(&GestureAction::Reveal, now));
        let pointed_at = now + Duration::from_secs(2);
        assert!(gesture.accept(&point, pointed_at));
        let pinched_at = pointed_at + Duration::from_secs(2);
        assert!(gesture.accept(&GestureAction::Activate, pinched_at));
        assert!(!gesture.accept(&point, pinched_at));
        assert!(!gesture.accept(&GestureAction::Activate, pinched_at));
        assert!(gesture.take_activation(pinched_at));
        assert!(!gesture.take_activation(pinched_at));
    }

    #[test]
    fn holding_a_preview_keeps_the_dock_armed_until_pointing_resumes() {
        let start = Instant::now();
        let mut gesture = DockGesture::default();
        let preview = GestureAction::WindowPreview { open: true };
        assert!(!gesture.accept(&preview, start));
        assert!(gesture.accept(&GestureAction::Reveal, start));
        assert!(gesture.accept(&preview, start + Duration::from_secs(2)));
        assert!(gesture.accept(&preview, start + Duration::from_secs(4)));
        assert!(gesture.previewing);
        assert!(!gesture.accept(&GestureAction::Activate, start + Duration::from_secs(4)));
        let point = GestureAction::Point {
            x: 0.4,
            y: 0.4,
            reanchor: true,
        };
        assert!(gesture.accept(&point, start + Duration::from_secs(5)));
        assert!(!gesture.previewing);
        assert!(gesture.accept(&GestureAction::Activate, start + Duration::from_secs(5)));
    }

    #[test]
    fn stale_gestures_and_dismissed_pinch_tickets_cannot_open_apps() {
        let now = Instant::now();
        let mut gesture = DockGesture::default();
        assert!(gesture.accept(&GestureAction::Reveal, now));
        assert!(!gesture.accept(&GestureAction::Activate, now + Duration::from_secs(3)));
        assert!(gesture.accept(&GestureAction::Reveal, now));
        assert!(gesture.accept(&GestureAction::Activate, now));
        assert!(!gesture.take_activation(now + Duration::from_secs(1)));
        assert!(gesture.accept(&GestureAction::Reveal, now));
        assert!(gesture.accept(&GestureAction::Activate, now));
        gesture.clear();
        assert!(!gesture.take_activation(now));
    }

    #[test]
    fn dock_effects_leave_room_for_snow_and_stop_at_the_monitor_edges() {
        let monitor = Bounds {
            left: -1000,
            top: -20,
            width: 1000,
            height: 800,
        };
        let layout = DockLayout {
            edge: DockEdge::Left,
            window: Bounds {
                left: -984,
                top: -12,
                width: 160,
                height: 790,
            },
            monitor,
            scale: 1.5,
            ..DockLayout::default()
        };
        let effects = dock_effects_bounds(layout);
        assert_eq!(effects.left, monitor.left);
        assert_eq!(effects.left + effects.width, -716);
        assert_eq!(effects.top, monitor.top);
        assert_eq!(effects.top + effects.height, monitor.top + monitor.height);

        let layout = DockLayout {
            edge: DockEdge::Top,
            window: Bounds {
                left: -1000,
                top: 0,
                width: 1000,
                height: 260,
            },
            ..layout
        };
        let effects = dock_effects_bounds(layout);
        assert_eq!(effects.top, monitor.top);
        assert_eq!(effects.top + effects.height, 368);
        assert_eq!(effects.width, monitor.width);

        let layout = DockLayout {
            edge: DockEdge::Bottom,
            window: Bounds {
                left: -750,
                top: 360,
                width: 500,
                height: 260,
            },
            ..layout
        };
        let effects = dock_effects_bounds(layout);
        assert_eq!(effects.left, layout.window.left - 108);
        assert_eq!(effects.width, layout.window.width + 216);
        assert_eq!(effects.top + effects.height, 728);
    }

    #[test]
    fn unlock_repairs_dock_bounds_and_input_region_on_the_same_window() {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Graphics::Gdi::GetWindowRgnBox;

        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                windows::core::w!("STATIC").0,
                null(),
                WS_POPUP,
                0,
                0,
                100,
                100,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!hwnd.is_null());
        let _window = Window(hwnd);
        dock_session::attach(hwnd).unwrap();
        let layout = DockLayout {
            edge: DockEdge::Bottom,
            window: Bounds {
                left: 100,
                top: 80,
                width: 300,
                height: 150,
            },
            body: Bounds {
                left: 120,
                top: 170,
                width: 260,
                height: 60,
            },
            ..DockLayout::default()
        };
        let mut placement = DockPlacement::default();
        position_dock_window(hwnd, &mut placement, layout, false).unwrap();
        let mut original_region = RECT::default();
        assert_ne!(unsafe { GetWindowRgnBox(hwnd, &mut original_region) }, 0);
        placement.expanded = true;
        apply_dock_region(hwnd, layout, true).unwrap();

        unsafe {
            SendMessageW(hwnd, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK as usize, 0);
            SendMessageW(hwnd, WM_POWERBROADCAST, PBT_APMSUSPEND as usize, 0);
            assert_ne!(
                SetWindowPos(hwnd, null_mut(), 180, 100, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER),
                0
            );
            SendMessageW(hwnd, WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC as usize, 0);
        }
        assert!(dock_session::SESSION.paused());
        assert!(!dock_session::SESSION.take_recovery());

        unsafe { SendMessageW(hwnd, WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK as usize, 0) };
        assert!(dock_session::SESSION.take_recovery());
        placement.needs_reposition = true;
        assert!(placement.layout == Some(layout));
        position_dock_window(hwnd, &mut placement, layout, false).unwrap();

        let mut bounds = RECT::default();
        let mut region = RECT::default();
        assert_ne!(unsafe { GetWindowRect(hwnd, &mut bounds) }, 0);
        assert_ne!(unsafe { GetWindowRgnBox(hwnd, &mut region) }, 0);
        assert_eq!(
            (bounds.left, bounds.top, bounds.right, bounds.bottom),
            (100, 80, 400, 230)
        );
        assert_eq!(
            (region.left, region.top, region.right, region.bottom),
            (original_region.left, original_region.top, original_region.right, original_region.bottom)
        );
        assert!(!placement.expanded);
        assert!(!placement.needs_reposition);
        assert_eq!(unsafe { IsWindowVisible(hwnd) }, 0);
    }

    #[test]
    fn panel_trigger_matches_its_widget_after_the_panel_loses_focus() {
        let dock = 1usize as HWND;
        let other = 2usize as HWND;
        let trigger = PanelTrigger::new(
            dock,
            RECT {
                left: 100,
                top: 140,
                right: 148,
                bottom: 190,
            },
        );
        assert!(trigger.hit(POINT { x: 124, y: 162 }, dock));
        assert!(!trigger.hit(POINT { x: 124, y: 162 }, other));
        assert!(!trigger.hit(POINT { x: 149, y: 162 }, dock));
    }

    #[test]
    fn panels_stay_inside_the_monitor_and_open_inward() {
        let area = RECT {
            left: -800,
            top: 40,
            right: 400,
            bottom: 840,
        };
        let anchors = [
            (
                DockEdge::Top,
                RECT {
                    left: -790,
                    top: 40,
                    right: -734,
                    bottom: 96,
                },
            ),
            (
                DockEdge::Bottom,
                RECT {
                    left: 286,
                    top: 772,
                    right: 342,
                    bottom: 828,
                },
            ),
            (
                DockEdge::Left,
                RECT {
                    left: -800,
                    top: 750,
                    right: -744,
                    bottom: 806,
                },
            ),
            (
                DockEdge::Right,
                RECT {
                    left: 344,
                    top: 40,
                    right: 400,
                    bottom: 96,
                },
            ),
        ];
        for (edge, anchor) in anchors {
            let bounds = popup_bounds(popup_space(area, anchor, edge, 10), anchor, edge, 260, 186);
            assert!(bounds.left >= area.left && bounds.right <= area.right);
            assert!(bounds.top >= area.top && bounds.bottom <= area.bottom);
            match edge {
                DockEdge::Top => assert_eq!(bounds.top, anchor.bottom + 10),
                DockEdge::Bottom => assert_eq!(bounds.bottom, anchor.top - 10),
                DockEdge::Left => assert_eq!(bounds.left, anchor.right + 10),
                DockEdge::Right => assert_eq!(bounds.right, anchor.left - 10),
            }
        }
    }
}

#[repr(usize)]
enum FramelessWindow {
    Interactive,
    NoActivate,
    ImageEditor,
}

fn native_frame_styles(mode: usize) -> u32 {
    if mode == FramelessWindow::ImageEditor as usize {
        WS_CAPTION
    } else {
        WS_CAPTION | WS_THICKFRAME
    }
}

fn suppress_frame(hwnd: HWND, mode: FramelessWindow) {
    let mode = mode as usize;
    let policy = DWMNCRP_DISABLED;
    let border = 0xffff_fffe_u32; // DWMWA_COLOR_NONE
    let flags = 1_i32;
    unsafe {
        SetWindowSubclass(
            hwnd,
            Some(frameless_surface_proc),
            1,
            mode,
        );
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let frameless = style & !(native_frame_styles(mode) as isize);
        if frameless != style {
            SetWindowLongPtrW(hwnd, GWL_STYLE, frameless);
            SetWindowPos(
                hwnd,
                0 as HWND,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY as u32,
            (&policy as *const i32).cast(),
            4,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            (&border as *const u32).cast(),
            4,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            (&flags as *const i32).cast(),
            4,
        );
    }
}

unsafe extern "system" fn frameless_surface_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    mode: usize,
) -> LRESULT {
    match message {
        // Deliver clicks to the WebView without activating its top-level tool window.
        WM_MOUSEACTIVATE if mode == FramelessWindow::NoActivate as usize => {
            return MA_NOACTIVATE as LRESULT
        }
        WM_STYLECHANGING if wparam as i32 == GWL_STYLE && lparam != 0 => {
            // The runtime can restore its window styles when showing a hidden surface.
            (*(lparam as *mut STYLESTRUCT)).styleNew &= !native_frame_styles(mode);
            return 0;
        }
        WM_NCCALCSIZE | WM_NCPAINT => return 0,
        WM_NCACTIVATE => return 1,
        WM_MOUSEMOVE if mode == FramelessWindow::ImageEditor as usize && move_image_editor(hwnd) => {
            return 0
        }
        WM_LBUTTONUP if mode == FramelessWindow::ImageEditor as usize => {
            if end_image_editor_move(hwnd) {
                return 0;
            }
        }
        WM_CANCELMODE | WM_CAPTURECHANGED if mode == FramelessWindow::ImageEditor as usize => {
            end_image_editor_move(hwnd);
        }
        WM_NCDESTROY => {
            if mode == FramelessWindow::ImageEditor as usize {
                end_image_editor_move(hwnd);
                image_editor_backdrop::detach(hwnd);
            }
            RemoveWindowSubclass(hwnd, Some(frameless_surface_proc), subclass);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}

pub(crate) fn animations_enabled() -> bool {
    let mut enabled = 1_i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        );
    }
    enabled != 0
}

#[derive(Default)]
struct SettingsWindow {
    widgets: AtomicBool,
    opening: AtomicBool,
}

#[derive(Default)]
struct ImageEditorWindow {
    opening: Mutex<()>,
    backdrop: AtomicBool,
}

#[derive(Clone, Copy)]
struct ImageEditorMove {
    window: HWND,
    offset: POINT,
    dpi: u32,
}

thread_local! {
    static IMAGE_EDITOR_MOVE: Cell<Option<ImageEditorMove>> = const { Cell::new(None) };
}

#[tauri::command]
fn start_image_editor_move(app: AppHandle, source: WebviewWindow) -> Result<(), String> {
    if source.label() != "image-editor" {
        return Err("Only the image editor can move this window.".into());
    }
    let hwnd = handle(&source)? as usize;
    app.run_on_main_thread(move || unsafe {
        let window = hwnd as HWND;
        let primary = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        let mut cursor = POINT::default();
        let mut bounds = RECT::default();
        if GetForegroundWindow() != window
            || GetAsyncKeyState(i32::from(primary)) >= 0
            || GetCursorPos(&mut cursor) == 0
            || GetWindowRect(window, &mut bounds) == 0
        {
            return;
        }
        // Capture the pointer in the client window without starting a Windows caption drag.
        SetCapture(window);
        if GetCapture() == window {
            IMAGE_EDITOR_MOVE.set(Some(ImageEditorMove {
                window,
                offset: POINT {
                    x: cursor.x - bounds.left,
                    y: cursor.y - bounds.top,
                },
                dpi: GetDpiForWindow(window).max(1),
            }));
        }
    })
    .map_err(|error| error.to_string())
}

fn move_image_editor(hwnd: HWND) -> bool {
    let Some(drag) = IMAGE_EDITOR_MOVE.get().filter(|drag| drag.window == hwnd) else {
        return false;
    };
    let mut cursor = POINT::default();
    unsafe {
        if GetCursorPos(&mut cursor) != 0 {
            let dpi = GetDpiForWindow(hwnd).max(1);
            let scale = f64::from(dpi) / f64::from(drag.dpi);
            let left = cursor.x - (f64::from(drag.offset.x) * scale).round() as i32;
            let mut top = cursor.y - (f64::from(drag.offset.y) * scale).round() as i32;
            if let Ok(monitor) = monitor_info(cursor) {
                let header = (64.0 * f64::from(dpi) / 96.0).round() as i32;
                top = top.clamp(
                    monitor.rcWork.top,
                    (monitor.rcWork.bottom - header).max(monitor.rcWork.top),
                );
            }
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                left,
                top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    true
}

fn end_image_editor_move(hwnd: HWND) -> bool {
    if !IMAGE_EDITOR_MOVE.get().is_some_and(|drag| drag.window == hwnd) {
        return false;
    }
    IMAGE_EDITOR_MOVE.set(None);
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
    }
    true
}

#[tauri::command]
fn read_image_editor_backdrop(source: WebviewWindow, state: State<'_, ImageEditorWindow>) -> bool {
    source.label() == "image-editor" && state.backdrop.load(Ordering::Relaxed)
}

fn set_image_editor_backdrop(app: &AppHandle, ready: bool) {
    let state = app.state::<ImageEditorWindow>();
    if state.backdrop.swap(ready, Ordering::Relaxed) != ready {
        let _ = app.emit_to("image-editor", "image-editor-backdrop-changed", ready);
    }
}

#[tauri::command]
fn read_settings_page(settings: State<'_, SettingsWindow>) -> bool {
    settings.widgets.load(Ordering::Relaxed)
}

#[tauri::command]
async fn open_image_editor(
    app: AppHandle,
    source: WebviewWindow,
    id: Option<String>,
) -> Result<(), String> {
    if !matches!(source.label(), "settings" | "dock" | "folder" | "context")
        || (id.is_none() && source.label() != "settings")
    {
        return Err("The image editor is unavailable here.".into());
    }
    if let Some(id) = id.as_deref() {
        if !widgets::is_image_widget(&app.state::<DockStore>().widgets()?.items, id) {
            return Err("This image widget is no longer available.".into());
        }
    }

    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<ImageEditorWindow>();
        let _opening = state.opening.lock().map_err(|error| error.to_string())?;
        if let Some(editor) = app.get_webview_window("image-editor") {
            return editor
                .unminimize()
                .and_then(|()| editor.show())
                .and_then(|()| editor.set_focus())
                .map_err(|error| error.to_string());
        }
        state.backdrop.store(false, Ordering::Relaxed);

        let mut config = app
            .config()
            .app
            .windows
            .iter()
            .find(|config| config.label == "image-editor")
            .cloned()
            .ok_or("The image editor is unavailable.")?;
        if let Some(id) = id {
            let url = Url::parse_with_params(
                "http://localhost/index.html",
                &[("surface", "image-editor"), ("widget", id.as_str())],
            )
            .map_err(|error| error.to_string())?;
            config.url =
                WebviewUrl::App(format!("index.html?{}", url.query().unwrap_or_default()).into());
        }
        let position = source.current_monitor().ok().flatten().map(|monitor| {
            let area = monitor.work_area();
            let scale = monitor.scale_factor();
            config.width = config.width.min(f64::from(area.size.width) / scale);
            config.height = config.height.min(f64::from(area.size.height) / scale);
            config.min_width = config.min_width.map(|width| width.min(config.width));
            config.min_height = config.min_height.map(|height| height.min(config.height));
            config.center = false;
            PhysicalPosition::new(
                area.position.x
                    + ((f64::from(area.size.width) - config.width * scale) / 2.0).round() as i32,
                area.position.y
                    + ((f64::from(area.size.height) - config.height * scale) / 2.0).round() as i32,
            )
        });
        let editor = WebviewWindowBuilder::from_config(&app, &config)
            .and_then(|builder| builder.visible(false).focused(false).build())
            .map_err(|error| error.to_string())?;
        if let Some(position) = position {
            let _ = editor.set_position(position);
        }
        let hwnd = handle(&editor)? as usize;
        let app_for_backdrop = app.clone();
        app.run_on_main_thread(move || {
            let hwnd = hwnd as HWND;
            suppress_frame(hwnd, FramelessWindow::ImageEditor);
            let ready = image_editor_backdrop::update_frame(hwnd).is_ok()
                && image_editor_backdrop::attach(hwnd);
            set_image_editor_backdrop(&app_for_backdrop, ready);
        })
        .map_err(|error| error.to_string())?;
        editor
            .show()
            .and_then(|()| editor.set_focus())
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn show_settings(app: &AppHandle, settings: &WebviewWindow) -> Result<(), String> {
    settings
        .show()
        .and_then(|()| settings.unminimize())
        .and_then(|()| settings.set_focus())
        .map_err(|error| error.to_string())?;
    let _ = app.emit_to("settings", "settings-visibility-changed", true);
    let _ = app.emit("dock-apps-changed", ());
    Ok(())
}

#[tauri::command]
pub(crate) fn open_settings(app: AppHandle, widgets: Option<bool>) -> Result<(), String> {
    let state = app.state::<SettingsWindow>();
    let widgets = widgets.unwrap_or(false);
    state.widgets.store(widgets, Ordering::Relaxed);
    let _ = app.emit_to("settings", "settings-page", widgets);
    show_or_create_settings(app)
}

fn show_or_create_settings(app: AppHandle) -> Result<(), String> {
    if let Some(settings) = app.get_webview_window("settings") {
        return show_settings(&app, &settings);
    }
    let state = app.state::<SettingsWindow>();
    if !state.opening.swap(true, Ordering::AcqRel) {
        tauri::async_runtime::spawn_blocking(move || {
            let result = (|| {
                let config = app.config().app.windows.iter().find(|window| window.label == "settings")
                    .ok_or("Spacebar’s settings window is unavailable.")?;
                let settings = WebviewWindowBuilder::from_config(&app, config)
                    .and_then(|builder| builder.visible(false).build())
                    .map_err(|error| error.to_string())?;
                show_settings(&app, &settings)
            })();
            app.state::<SettingsWindow>().opening.store(false, Ordering::Release);
            if let Err(error) = result {
                eprintln!("Couldn’t open Spacebar Settings. {error}");
            }
        });
    }
    Ok(())
}

#[tauri::command]
fn quit_spacebar(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn place_dock(
    app: AppHandle,
    placement: State<'_, Placement>,
    count: usize,
    layout_width: Option<f64>,
    layout_height: Option<f64>,
    layout_icon_size: Option<f64>,
) -> Result<bool, String> {
    placement
        .0
        .lock()
        .map_err(|error| error.to_string())?
        .measurements = Some(DockMeasurements {
        count,
        width: layout_width,
        height: layout_height,
        icon_size: layout_icon_size,
    });
    update_dock_placement(&app)?;
    Ok(read_dock_revealed(placement))
}

fn update_dock_placement(app: &AppHandle) -> Result<(), String> {
    if dock_session::SESSION.paused() {
        return Ok(());
    }
    let placement = app.state::<Placement>();
    let measurements = placement.0.lock().map_err(|error| error.to_string())?.measurements;
    let Some(DockMeasurements {
        count,
        width,
        height,
        icon_size,
    }) = measurements else {
        return Ok(());
    };
    let dock = window(app, "dock")?;
    let hwnd = handle(&dock)?;
    let monitor = monitor_info(POINT::default())?;
    let settings = app.state::<DockStore>().current();
    let replacement = app.state::<Replacement>();
    if !settings.replace_taskbar {
        replacement.update(false, false)?;
    }
    let area = if settings.replace_taskbar {
        monitor.rcMonitor
    } else {
        monitor.rcWork
    };
    if area.right <= area.left || area.bottom <= area.top {
        return Err("Windows couldn’t report the monitor usable area.".into());
    }
    let scale = dock
        .primary_monitor()
        .map_err(|error| error.to_string())?
        .map_or(1.0, |monitor| monitor.scale_factor());
    let px = |logical: f64| (logical * scale).round() as i32;
    let size = icon_size
        .filter(|value| value.is_finite())
        .map_or(settings.icon_size as f64, |value| value.clamp(12.0, 112.0));
    let per_app = size + settings.spacing as f64;
    let padding = 2.0 * settings.padding as f64;
    let legacy_width = if settings.hide_settings_icon {
        per_app * count.min(4096) as f64 + padding
            - if count > 0 {
                settings.spacing as f64
            } else {
                0.0
            }
    } else {
        per_app * count.min(4096) as f64
            + padding + 31.0
            + if count > 0 {
                1.0 + settings.spacing as f64
            } else {
                0.0
            }
    };
    let has_content = width.map_or(count > 0 || !settings.hide_settings_icon, |width| {
        width > 0.0
    });
    let base_width = width
        .filter(|width| width.is_finite() && *width > 0.0)
        .unwrap_or(if has_content { legacy_width } else { 170.0 })
        .clamp(20.0, 32768.0);
    let spread = if settings.magnify && count > 0 {
        size * (settings.zoom - 1.0) * (settings.falloff + 1.2)
    } else {
        0.0
    };
    let vertical = settings.edge.vertical();
    let along = if vertical {
        area.bottom - area.top
    } else {
        area.right - area.left
    };
    let across = if vertical {
        area.right - area.left
    } else {
        area.bottom - area.top
    };
    let frame_length = if settings.full_span {
        along
    } else {
        px((base_width + (spread * 2.0).max(130.0)).max(184.0)).min(along)
    };
    let body_length = if settings.full_span {
        frame_length
    } else {
        px(base_width).min(frame_length)
    };
    let strip_height = height
        .filter(|height| height.is_finite())
        .map_or(size + 7.0 + padding, |height| height.clamp(10.0, 260.0));
    let zoom = if settings.magnify { settings.zoom } else { 1.0 };
    let frame_depth = px((size * zoom + 75.0)
        .max(strip_height + size * (zoom - 1.0) + 34.0)
        .max(206.0))
    .min(across);
    let body_depth = px(strip_height + 4.0).min(frame_depth);
    let offset = px(settings.offset as f64);
    let snow_headroom = if settings.dock_snow { px(24.0) } else { 0 };
    let axis_start = if vertical { area.top } else { area.left }
        + settings.alignment.offset(along - frame_length);
    let body_start = axis_start + settings.alignment.offset(frame_length - body_length);
    let (window, body) = match settings.edge {
        DockEdge::Bottom => (
            Bounds {
                left: axis_start,
                top: area.bottom - offset - frame_depth,
                width: frame_length,
                height: frame_depth,
            },
            Bounds {
                left: body_start,
                top: area.bottom - offset - body_depth,
                width: body_length,
                height: body_depth,
            },
        ),
        DockEdge::Top => {
            // The WebView starts above the strip when the offset leaves room for snow.
            let headroom = offset.min(snow_headroom);
            (
                Bounds {
                    left: axis_start,
                    top: area.top + offset - headroom,
                    width: frame_length,
                    height: frame_depth + headroom,
                },
                Bounds {
                    left: body_start,
                    top: area.top + offset,
                    width: body_length,
                    height: body_depth,
                },
            )
        }
        DockEdge::Left => (
            Bounds {
                left: area.left + offset,
                top: axis_start,
                width: frame_depth,
                height: frame_length,
            },
            Bounds {
                left: area.left + offset,
                top: body_start,
                width: body_depth,
                height: body_length,
            },
        ),
        DockEdge::Right => (
            Bounds {
                left: area.right - offset - frame_depth,
                top: axis_start,
                width: frame_depth,
                height: frame_length,
            },
            Bounds {
                left: area.right - offset - body_depth,
                top: body_start,
                width: body_depth,
                height: body_length,
            },
        ),
    };
    let new_layout = DockLayout {
        edge: settings.edge,
        window,
        body,
        monitor: Bounds {
            left: monitor.rcMonitor.left,
            top: monitor.rcMonitor.top,
            width: monitor.rcMonitor.right - monitor.rcMonitor.left,
            height: monitor.rcMonitor.bottom - monitor.rcMonitor.top,
        },
        has_content,
        scale,
        corner: px(34.0),
        margin: px(8.0),
        top_margin: px(if settings.auto_hide { 26.0 } else { 8.0 }),
        snow_headroom,
    };
    let mut dock_placement = placement.0.lock().map_err(|error| error.to_string())?;
    let repositioning = dock_placement.needs_reposition;
    if repositioning || dock_placement.layout != Some(new_layout) {
        let behind_start = dock_behind_start(app, new_layout, app.state::<StartMenu>().panel());
        position_dock_window(hwnd, &mut dock_placement, new_layout, behind_start)?;
        if repositioning || !has_content || dock_placement.suppressed {
            hide_dock_now(app, hwnd, &mut dock_placement);
        }
    }
    if has_content && !settings.auto_hide {
        set_revealed(app, hwnd, &mut dock_placement, true, settings.reveal_duration);
    }
    drop(dock_placement);
    replacement.update(settings.replace_taskbar && has_content, settings.auto_hide)
}

fn position_dock_window(
    hwnd: HWND,
    state: &mut DockPlacement,
    layout: DockLayout,
    behind_start: bool,
) -> Result<(), String> {
    let repositioning = state.needs_reposition;
    let flags = SWP_NOACTIVATE | if repositioning { SWP_FRAMECHANGED } else { 0 };
    let success = unsafe {
        SetWindowPos(
            hwnd,
            if behind_start {
                HWND_NOTOPMOST
            } else {
                HWND_TOPMOST
            },
            layout.window.left,
            layout.window.top,
            layout.window.width,
            layout.window.height,
            flags,
        )
    };
    if success == 0 {
        return Err("Windows couldn’t position the dock.".into());
    }
    let expanded = state.expanded && !repositioning;
    apply_dock_region(hwnd, layout, expanded)?;
    state.layout = Some(layout);
    state.expanded = expanded;
    state.needs_reposition = false;
    state.behind_start = behind_start;
    state.effects_position = None;
    Ok(())
}

fn apply_dock_region(hwnd: HWND, layout: DockLayout, expanded: bool) -> Result<(), String> {
    // Keep an explicit region even when expanded so DWM never restores a rectangular frame.
    unsafe {
        let region = if expanded {
            CreateRectRgn(0, 0, layout.window.width, layout.window.height)
        } else {
            let x = layout.body.left - layout.window.left;
            let y = layout.body.top - layout.window.top;
            let (left, top, right, bottom) = match layout.edge {
                DockEdge::Bottom => (layout.margin, layout.top_margin, layout.margin, 0),
                DockEdge::Top => (layout.margin, 0, layout.margin, layout.top_margin),
                DockEdge::Left => (0, layout.margin, layout.top_margin, layout.margin),
                DockEdge::Right => (layout.top_margin, layout.margin, 0, layout.margin),
            };
            CreateRoundRectRgn(
                (x - left).max(0),
                (y - top.max(layout.snow_headroom)).max(0),
                (x + layout.body.width + right).min(layout.window.width),
                (y + layout.body.height + bottom).min(layout.window.height),
                layout.corner,
                layout.corner,
            )
        };
        if region.is_null() {
            return Err("Windows couldn’t create the dock input area.".into());
        }
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
            return Err("Windows couldn’t update the dock input area.".into());
        }
    }
    Ok(())
}

fn dock_effects_bounds(layout: DockLayout) -> Bounds {
    let frame = layout.window;
    let monitor = layout.monitor;
    let reach = (72.0 * layout.scale).round() as i32;
    let left = (frame.left - reach).max(monitor.left);
    let right = (frame.left + frame.width + reach).min(monitor.left + monitor.width);
    let top = (frame.top - reach).max(monitor.top);
    let bottom = (frame.top + frame.height + reach).min(monitor.top + monitor.height);
    Bounds {
        left,
        top,
        width: (right - left).max(1),
        height: (bottom - top).max(1),
    }
}

#[tauri::command]
async fn prepare_dock_effects(app: AppHandle, source: WebviewWindow) -> Result<(), String> {
    if source.label() != "dock" {
        return Err("Only the dock can prepare its effects.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let effects = app.state::<DockEffectsWindow>();
        let _guard = effects.0.lock().map_err(|error| error.to_string())?;
        let surface = match app.get_webview_window("dock-effects") {
            Some(surface) => surface,
            None => {
                let config = app
                    .config()
                    .app
                    .windows
                    .iter()
                    .find(|window| window.label == "dock-effects")
                    .ok_or("The dock effects window is unavailable.")?;
                WebviewWindowBuilder::from_config(&app, config)
                    .and_then(|builder| builder.build())
                    .map_err(|error| error.to_string())?
            }
        };
        let hwnd = handle(&surface)? as usize;
        app.run_on_main_thread(move || suppress_frame(hwnd as HWND, FramelessWindow::NoActivate))
            .map_err(|error| error.to_string())?;
        surface
            .set_ignore_cursor_events(true)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn hide_dock_effects(app: &AppHandle, state: &mut DockPlacement) {
    if state.effects.take().is_some() {
        if let Ok(hwnd) = window(app, "dock-effects").and_then(|surface| handle(&surface)) {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        let _ = app.emit_to(
            "dock-effects",
            "dock-effects-changed",
            Option::<DockEffectScene>::None,
        );
    }
    state.effects_position = None;
}

#[tauri::command]
fn read_dock_effects(placement: State<'_, Placement>) -> Option<DockEffectScene> {
    placement.0.lock().ok()?.effects.clone()
}

#[tauri::command]
fn update_dock_effects(
    app: AppHandle,
    source: WebviewWindow,
    placement: State<'_, Placement>,
    opacity: Option<f64>,
) -> Result<(), String> {
    if source.label() != "dock" {
        return Err("Only the dock can update its effects.".into());
    }
    let settings = app.state::<DockStore>().current();
    let dock_hwnd = handle(&source)?;
    let mut state = placement.0.lock().map_err(|error| error.to_string())?;
    let Some((layout, opacity)) = state.layout.zip(opacity).filter(|(layout, _)| {
        layout.has_content
            && !state.suppressed
            && settings.dock_snow
            && unsafe { IsWindowVisible(dock_hwnd) } != 0
    }) else {
        hide_dock_effects(&app, &mut state);
        return Ok(());
    };
    let bounds = dock_effects_bounds(layout);
    let position = (bounds, state.behind_start);
    if state.effects_position != Some(position) {
        let effects = handle(&window(&app, "dock-effects")?)?;
        let band = if state.behind_start {
            HWND_NOTOPMOST
        } else {
            HWND_TOPMOST
        };
        let preposition = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        let ready = unsafe {
            if SetWindowPos(effects, band, 0, 0, 0, 0, preposition) == 0 {
                false
            } else {
                // Insert immediately above the dock, below any open preview windows.
                let above = GetWindow(dock_hwnd, GW_HWNDPREV);
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                let (after, flags) = if above == effects {
                    (effects, flags | SWP_NOZORDER)
                } else if above.is_null() {
                    (band, flags)
                } else {
                    (above, flags)
                };
                SetWindowPos(
                    effects,
                    after,
                    bounds.left,
                    bounds.top,
                    bounds.width,
                    bounds.height,
                    flags,
                ) != 0
            }
        };
        if !ready {
            return Err("Windows couldn’t position the dock effects.".into());
        }
        state.effects_position = Some(position);
    }
    let scene = DockEffectScene {
        opacity: opacity.clamp(0.0, 1.0),
        offset_x: f64::from(layout.window.left - bounds.left) / layout.scale,
        offset_y: f64::from(layout.window.top - bounds.top) / layout.scale,
    };
    if state.effects.as_ref() == Some(&scene) {
        return Ok(());
    }
    state.effects = Some(scene.clone());
    drop(state);
    app.emit_to("dock-effects", "dock-effects-changed", scene)
        .map_err(|error| error.to_string())
}

fn set_revealed(
    app: &AppHandle,
    hwnd: HWND,
    state: &mut DockPlacement,
    reveal: bool,
    duration: u32,
) {
    let changed = state.revealed != reveal;
    if reveal && state.suppressed {
        return;
    }
    if !changed && (!reveal || unsafe { IsWindowVisible(hwnd) } != 0) {
        return;
    }
    if reveal {
        state.hide_at = None;
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    } else {
        state.hide_at = Some(
            Instant::now()
                + Duration::from_millis(if animations_enabled() {
                    u64::from(duration)
                } else {
                    0
                }),
        );
    }
    state.revealed = reveal;
    if changed {
        let _ = app.emit_to("dock", "dock-revealed", reveal);
    }
}

fn hide_dock_now(app: &AppHandle, hwnd: HWND, state: &mut DockPlacement) {
    unsafe { ShowWindow(hwnd, SW_HIDE) };
    state.start_revealed = false;
    state.notification_until = None;
    dismiss_dock_gesture(app, state);
    state.idle_since = None;
    state.hide_at = None;
    hide_dock_effects(app, state);
    if std::mem::take(&mut state.revealed) {
        let _ = app.emit_to("dock", "dock-revealed", false);
    }
}

#[tauri::command]
fn read_dock_revealed(placement: State<'_, Placement>) -> bool {
    placement.0.lock().is_ok_and(|state| state.revealed)
}

#[tauri::command]
fn reveal_dock_for_notification(
    app: AppHandle,
    source: WebviewWindow,
    placement: State<'_, Placement>,
    store: State<'_, DockStore>,
) -> Result<bool, String> {
    let settings = store.current();
    if source.label() != "dock"
        || !settings.notification_bounce
        || dock_session::SESSION.paused()
        || !animations_enabled()
    {
        return Ok(false);
    }
    let mut state = placement.0.lock().map_err(|error| error.to_string())?;
    if state.suppressed || !state.layout.is_some_and(|layout| layout.has_content) {
        return Ok(false);
    }
    if settings.auto_hide {
        let hwnd = handle(&source)?;
        let entering = !state.revealed;
        let reveal = if entering { u64::from(settings.reveal_duration) } else { 0 };
        state.notification_until = Some(Instant::now() + Duration::from_millis(1250 + reveal));
        state.idle_since = None;
        set_revealed(&app, hwnd, &mut state, true, settings.reveal_duration);
    }
    Ok(state.revealed)
}

fn gesture_dock_available(app: &AppHandle, state: &DockPlacement) -> bool {
    let popups = app.state::<PopupState>();
    !dock_session::SESSION.paused()
        && app.state::<Gestures>().active()
        && !state.suppressed
        && state.layout.is_some_and(|layout| layout.has_content)
        && !popups.editing()
        && !popups.menu_open()
        && !app.state::<WidgetDrag>().active()
        && !app.state::<OpenFolder>().active()
        && !app.state::<WidgetPopup>().active()
        && !app.state::<SystemPanel>().active()
}

pub(crate) fn prepare_gesture_cursor(app: &AppHandle) {
    let cursor = app.state::<GestureCursorWindow>();
    let Ok(mut scene) = cursor.0.lock() else {
        return;
    };
    if scene.preparing || scene.hwnd.is_some() {
        return;
    }
    scene.preparing = true;
    drop(scene);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let configure = || -> Result<usize, String> {
            let config = app
                .config()
                .app
                .windows
                .iter()
                .find(|window| window.label == "gesture-cursor")
                .ok_or("The gesture cursor window is unavailable.")?;
            let surface = WebviewWindowBuilder::from_config(&app, config)
                .and_then(|builder| builder.build())
                .map_err(|error| error.to_string())?;
            let click_through = surface
                .set_ignore_cursor_events(true)
                .map_err(|error| error.to_string())
                .and_then(|_| handle(&surface));
            if click_through.is_err() {
                let _ = surface.close();
            }
            click_through.map(|hwnd| hwnd as usize)
        };
        let result = configure();
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let cursor = handle.state::<GestureCursorWindow>();
            let Ok(mut scene) = cursor.0.lock() else {
                return;
            };
            scene.preparing = false;
            match result {
                Ok(hwnd) => {
                    suppress_frame(hwnd as HWND, FramelessWindow::NoActivate);
                    scene.hwnd = Some(hwnd);
                    scene.show(&handle);
                }
                Err(error) => eprintln!("Could not prepare the gesture cursor. {error}"),
            }
        });
    });
}

fn gesture_cursor_target(monitor: RECT, point: POINT) -> Option<(Bounds, GestureCursorPoint)> {
    let width = monitor.right.checked_sub(monitor.left)?;
    let height = monitor.bottom.checked_sub(monitor.top)?;
    if !(monitor.left..monitor.right).contains(&point.x)
        || !(monitor.top..monitor.bottom).contains(&point.y)
    {
        return None;
    }
    Some((
        Bounds {
            left: monitor.left,
            top: monitor.top,
            width,
            height,
        },
        GestureCursorPoint {
            x: f64::from(point.x - monitor.left) / f64::from(width),
            y: f64::from(point.y - monitor.top) / f64::from(height),
        },
    ))
}

pub(crate) fn show_gesture_cursor(app: &AppHandle, monitor: RECT, point: POINT) {
    let Some(target) = gesture_cursor_target(monitor, point) else {
        hide_gesture_cursor(app);
        return;
    };
    let cursor = app.state::<GestureCursorWindow>();
    let Ok(mut scene) = cursor.0.lock() else {
        return;
    };
    if scene.target != Some(target) || scene.visible_bounds.is_none() {
        scene.target = Some(target);
        scene.show(app);
    }
}

pub(crate) fn hide_gesture_cursor(app: &AppHandle) {
    let cursor = app.state::<GestureCursorWindow>();
    let Ok(mut scene) = cursor.0.lock() else {
        return;
    };
    scene.target = None;
    if scene.visible_bounds.take().is_some() {
        let _ = app.emit_to(
            "gesture-cursor",
            "gesture-cursor-changed",
            Option::<GestureCursorPoint>::None,
        );
        if let Some(hwnd) = scene.hwnd {
            unsafe { ShowWindow(hwnd as HWND, SW_HIDE) };
        }
    }
}

#[tauri::command]
fn read_gesture_cursor(
    source: WebviewWindow,
    cursor: State<'_, GestureCursorWindow>,
) -> Option<GestureCursorPoint> {
    if source.label() != "gesture-cursor" {
        return None;
    }
    let scene = cursor.0.lock().ok()?;
    scene.visible_bounds?;
    scene.target.map(|(_, point)| point)
}

pub(crate) fn gesture_preview_available(app: &AppHandle) -> bool {
    app.state::<Placement>().0.lock().is_ok_and(|state| {
        state.revealed
            && state.gesture.previewing
            && state.gesture.armed(Instant::now())
            && gesture_dock_available(app, &state)
    })
}

fn dismiss_dock_gesture(app: &AppHandle, state: &mut DockPlacement) {
    if state.gesture.previewing {
        previews::close_gesture_preview(app);
    }
    if state.gesture.clear() {
        let _ = app.emit_to("dock", "gesture-action", GestureAction::Dismiss);
    }
}

pub(crate) fn handle_dock_gesture(app: &AppHandle, action: GestureAction) {
    let placement = app.state::<Placement>();
    let Ok(mut state) = placement.0.lock() else {
        return;
    };
    if matches!(action, GestureAction::Dismiss) || !gesture_dock_available(app, &state) {
        dismiss_dock_gesture(app, &mut state);
        return;
    }
    let previewing = state.gesture.previewing;
    if !state.gesture.accept(&action, Instant::now()) {
        return;
    }
    if previewing && !state.gesture.previewing {
        previews::close_gesture_preview(app);
    }
    if matches!(action, GestureAction::WindowPreview { .. })
        && previewing == state.gesture.previewing
    {
        return;
    }
    if matches!(action, GestureAction::Reveal) {
        let Ok(hwnd) = window(app, "dock").and_then(|dock| handle(&dock)) else {
            state.gesture.clear();
            return;
        };
        let duration = app.state::<DockStore>().current().reveal_duration;
        state.idle_since = None;
        set_revealed(app, hwnd, &mut state, true, duration);
        drop(state);
        let calibration = app.state::<Gestures>().calibration();
        let _ = app.emit_to(
            "dock",
            "gesture-action",
            serde_json::json!({ "type": "reveal", "calibration": calibration }),
        );
        return;
    }
    drop(state);
    let _ = app.emit_to("dock", "gesture-action", action);
}

#[tauri::command]
fn activate_gesture_app(
    app: AppHandle,
    source: WebviewWindow,
    placement: State<'_, Placement>,
    catalog: State<'_, AppCatalog>,
    id: String,
) -> Result<(), String> {
    if source.label() != "dock" {
        return Err("Gestures can open apps from the dock.".into());
    }
    let authorized = {
        let mut state = placement.0.lock().map_err(|error| error.to_string())?;
        state.gesture.take_activation(Instant::now())
            && state.revealed
            && gesture_dock_available(&app, &state)
    };
    if authorized {
        apps::activate_app(app, catalog, id, None)?;
    }
    Ok(())
}

pub(crate) fn dock_suppressed(app: &AppHandle) -> bool {
    app.state::<Placement>()
        .0
        .lock()
        .is_ok_and(|state| state.suppressed)
}

#[tauri::command]
fn read_dock_suppressed(app: AppHandle) -> bool {
    dock_suppressed(&app)
}

fn set_dock_suppression(app: &AppHandle, suppress: bool) -> bool {
    let placement = app.state::<Placement>();
    let Ok(mut state) = placement.0.lock() else {
        return false;
    };
    if state.suppressed == suppress {
        return false;
    }
    state.suppressed = suppress;
    if suppress {
        if let Ok(hwnd) = window(app, "dock").and_then(|dock| handle(&dock)) {
            hide_dock_now(app, hwnd, &mut state);
            if state.expanded
                && state.layout.is_some_and(|layout| apply_dock_region(hwnd, layout, false).is_ok())
            {
                state.expanded = false;
            }
        }
    }
    drop(state);
    let _ = app.emit_to("dock", "dock-suppression-changed", suppress);
    suppress
}

fn dismiss_dock_surfaces(app: &AppHandle, entering: bool) {
    if app.state::<Previews>().active() {
        previews::close_all(app);
    }
    app.state::<WidgetPopup>().close_now(app);
    if app.state::<PopupState>().menu_open() {
        popups::close_context_menu(app.clone(), app.state());
    }
    let system = app.state::<SystemPanel>();
    if entering || !system.start_active() {
        system_panel::hide_system_panel(app.clone(), system);
    }
    let folder = app.state::<OpenFolder>();
    if folder.active() {
        let _ = widgets::close_folder(app.clone(), folder);
    }
    app.state::<WidgetDrag>()
        .track(app, POINT::default(), 0.0, 0.0, false, true);
}

fn recover_dock(app: &AppHandle) {
    dismiss_dock_surfaces(app, true);
    if let Ok(mut state) = app.state::<Placement>().0.lock() {
        state.needs_reposition = true;
    }
    if let Err(error) = update_dock_placement(app) {
        eprintln!("Couldn’t restore the dock after resuming. {error}");
    }
    let _ = app.emit("dock-apps-changed", ());
}

fn track_dock(app: &AppHandle, cursor: POINT, popup_open: bool) {
    let placement = app.state::<Placement>();
    let Ok(mut state) = placement.0.lock() else {
        return;
    };
    let Some(layout) = state.layout else {
        return;
    };
    let Some(hwnd) = window(app, "dock").and_then(|dock| handle(&dock)).ok() else {
        return;
    };
    let panel = app.state::<StartMenu>().panel();
    let system = app.state::<SystemPanel>();
    let behind_start = dock_behind_start(app, layout, panel);
    if state.behind_start != behind_start
        && unsafe {
            SetWindowPos(
                hwnd,
                if behind_start {
                    HWND_NOTOPMOST
                } else {
                    HWND_TOPMOST
                },
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE,
            )
        } != 0
    {
        state.behind_start = behind_start;
    }
    let settings = app.state::<DockStore>().current();
    let start_open = system.start_active();
    let drag = app.state::<WidgetDrag>();
    let dragging = drag.active();
    if dragging {
        let bounds = layout.body;
        let inside = cursor.x >= bounds.left - 18
            && cursor.x < bounds.left + bounds.width + 18
            && cursor.y >= bounds.top - 16
            && cursor.y < bounds.top + bounds.height + 16;
        drag.track(
            app,
            cursor,
            (cursor.x - layout.window.left) as f64 / layout.scale,
            (cursor.y - layout.window.top) as f64 / layout.scale,
            inside,
            false,
        );
    }
    if !layout.has_content && !dragging {
        hide_dock_now(app, hwnd, &mut state);
        return;
    }
    let now = Instant::now();
    let gesture_active = state.gesture.armed(now) && gesture_dock_available(app, &state);
    if state.gesture.armed_until.is_some() && !gesture_active {
        dismiss_dock_gesture(app, &mut state);
    }
    if !settings.auto_hide {
        state.start_revealed = false;
        state.notification_until = None;
        set_revealed(app, hwnd, &mut state, true, settings.reveal_duration);
        state.idle_since = None;
        return;
    }
    let monitor = layout.monitor;
    let right = monitor.left + monitor.width;
    let bottom = monitor.top + monitor.height;
    let on_monitor = cursor.x >= monitor.left
        && cursor.x < right
        && cursor.y >= monitor.top
        && cursor.y < bottom;
    let edge = on_monitor
        && match layout.edge {
            DockEdge::Bottom => cursor.y >= bottom - 3,
            DockEdge::Top => cursor.y < monitor.top + 3,
            DockEdge::Left => cursor.x < monitor.left + 3,
            DockEdge::Right => cursor.x >= right - 3,
        };
    let mut hit = if state.expanded {
        layout.window
    } else {
        layout.body
    };
    match layout.edge {
        DockEdge::Bottom => hit.height = bottom - hit.top,
        DockEdge::Top => {
            hit.height += hit.top - monitor.top;
            hit.top = monitor.top;
        }
        DockEdge::Left => {
            hit.width += hit.left - monitor.left;
            hit.left = monitor.left;
        }
        DockEdge::Right => hit.width = right - hit.left,
    }
    let in_dock_path = on_monitor
        && cursor.x >= hit.left - layout.margin
        && cursor.x < hit.left + hit.width + layout.margin
        && cursor.y >= hit.top - layout.margin
        && cursor.y < hit.top + hit.height + layout.margin;
    let notification_active = settings.notification_bounce
        && state.notification_until.is_some_and(|until| now < until);
    if !notification_active {
        state.notification_until = None;
    }
    if std::mem::replace(&mut state.start_revealed, panel.is_some()) && panel.is_none() {
        state.idle_since = Some(now - Duration::from_millis(450));
    }
    if edge
        || dragging
        || notification_active
        || gesture_active
        || panel.is_some()
        || start_open
        || app.state::<PopupState>().editing()
        || (state.revealed && (in_dock_path || popup_open))
    {
        state.idle_since = None;
        set_revealed(app, hwnd, &mut state, true, settings.reveal_duration);
    } else if state.revealed
        && now.duration_since(*state.idle_since.get_or_insert(now)) >= Duration::from_millis(450)
    {
        set_revealed(app, hwnd, &mut state, false, settings.reveal_duration);
    }
    if state.hide_at.is_some_and(|at| now >= at) {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
        state.hide_at = None;
        hide_dock_effects(app, &mut state);
    }
}

fn track_popup_focus(app: &AppHandle, cursor: POINT, focus_changed: bool) {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.is_null() {
        return;
    }
    let focused = |name| {
        window(app, name)
            .and_then(|surface| handle(&surface))
            .is_ok_and(|hwnd| hwnd == foreground)
    };
    let folder = app.state::<OpenFolder>();
    let system = app.state::<SystemPanel>();
    let folder_focused = folder.active() && focused("folder");
    // The color and date pickers can give focus to a dialog owned by the panel.
    let owner = unsafe { GetAncestor(foreground, GA_ROOTOWNER) };
    let system_focused = system.active()
        && window(app, "system")
            .and_then(|surface| handle(&surface))
            .is_ok_and(|hwnd| hwnd == foreground || hwnd == owner);
    let context_focused = popups::track_menu_focus(app, foreground);
    let root = unsafe { GetAncestor(WindowFromPoint(cursor), GA_ROOT) };
    // A press can switch focus before the widget receives its click. Keep its toggle alive until then.
    if system.active()
        && !(system_focused
            || (system.from_folder() && folder_focused)
            || (system.start_active()
                && app.state::<StartMenu>().dismissing_native_focus(foreground))
            || (!context_focused && system.points_at_trigger(cursor, root)))
    {
        if system.start_active() {
            let start = app.state::<StartMenu>();
            if focus_changed
                && foreground == unsafe { GetShellWindow() }
                && start.native_start_transition()
            {
                // Explorer can take focus as the dismissed shell panel finishes closing.
                let _ = system_panel::set_start_visible(app, true);
                return;
            }
            start.note_spacebar_focus_loss();
        }
        system_panel::hide_system_panel(app.clone(), app.state());
    }
    if folder.active()
        && !(folder_focused
            || (system_focused && system.from_folder())
            || (app.state::<WidgetPopup>().from_folder() && focused("widget-popup"))
            || context_focused
            || folder.points_at_trigger(cursor, root))
    {
        let _ = widgets::close_folder(app.clone(), folder);
    }
}

fn watch_pointer(app: AppHandle) {
    thread::spawn(move || {
        app.state::<Previews>().attach_watcher();
        let dock = window(&app, "dock").and_then(|dock| handle(&dock)).ok();
        let previous = app.state::<PreviousForeground>();
        let queued = Arc::new(AtomicBool::new(false));
        let mut sampled_foreground = None;
        let mut sampled_suppression = false;
        let mut sampled_pause = false;
        let mut camera_paused = false;
        let mut visibility = ForegroundVisibility::default();
        let store = app.state::<DockStore>();
        loop {
            let paused = dock_session::SESSION.paused();
            if paused != camera_paused {
                camera_paused = paused;
                if paused {
                    app.state::<Gestures>().suspend(&app);
                } else {
                    app.state::<Gestures>().resume(&app);
                }
            }
            let recovering = !paused && dock_session::SESSION.recovery_pending();
            if recovering {
                visibility = ForegroundVisibility::default();
                sampled_foreground = None;
            }
            let foreground = if paused {
                std::ptr::null_mut()
            } else {
                unsafe { GetForegroundWindow() }
            };
            if !foreground.is_null() && Some(foreground) != dock {
                previous.0.store(foreground as usize, Ordering::Relaxed);
            }
            let preview_active = app.state::<Previews>().active();
            let widget_popup_active = app.state::<WidgetPopup>().active();
            let popup_active = app.state::<SystemPanel>().active()
                || app.state::<OpenFolder>().active()
                || app.state::<PopupState>().menu_open();
            let dragging = app.state::<WidgetDrag>().active();
            let focus_changed = sampled_foreground != Some(foreground);
            if !paused && focus_changed {
                start_menu::sample_input_target(foreground);
            }
            let settings = store.current();
            let suppressed =
                paused || visibility.sample(foreground, &store, settings.hide_in_fullscreen);
            let tracking = !paused
                && (focus_changed
                    || popup_active
                    || (!suppressed && settings.auto_hide)
                    || app.state::<StartMenu>().tracking()
                    || preview_active
                    || widget_popup_active
                    || dragging
                    || app.state::<Placement>().0.lock().is_ok_and(|state| {
                        !state.suppressed
                            && (state.behind_start
                                || state.start_revealed
                                || state.gesture.armed_until.is_some()
                                || state.hide_at.is_some()
                                || state.layout.is_some_and(|layout| layout.has_content != state.revealed))
                    }));
            let cursor_targeted = !paused && app.state::<GestureCursorWindow>().0.lock()
                .is_ok_and(|scene| scene.target.is_some());
            let cursor_expired = cursor_targeted && !app.state::<Gestures>().owns_visual_cursor();
            let active = recovering || sampled_pause != paused || sampled_suppression != suppressed || tracking || cursor_expired;
            if active && !queued.swap(true, Ordering::AcqRel) {
                let entering_pause = paused && !sampled_pause;
                sampled_pause = paused;
                sampled_foreground = Some(foreground);
                sampled_suppression = suppressed;
                let handle = app.clone();
                let outstanding = queued.clone();
                if app
                    .run_on_main_thread(move || {
                        if dock_session::SESSION.paused() != paused {
                            outstanding.store(false, Ordering::Release);
                            return;
                        }
                        let entering = set_dock_suppression(&handle, suppressed);
                        if recovering && dock_session::SESSION.take_recovery() {
                            recover_dock(&handle);
                        } else if entering_pause
                            || (suppressed && (entering || popup_active || preview_active || widget_popup_active || dragging))
                        {
                            dismiss_dock_surfaces(&handle, entering || entering_pause);
                        }
                        if paused {
                            outstanding.store(false, Ordering::Release);
                            return;
                        }
                        // Recheck on the UI thread after any newer gesture point has applied.
                        if cursor_expired {
                            handle.state::<Gestures>().dismiss_unowned_mouse_cursor(&handle);
                        }
                        let start_action = handle.state::<StartMenu>().next_spacebar_action();
                        if let Some(action) = start_action {
                            let show = action == start_menu::ShortcutAction::Open;
                            if let Err(error) = system_panel::set_start_visible(&handle, show) {
                                eprintln!("Couldn’t update Spacebar Start. {error}");
                            }
                        }
                        let mut cursor = POINT::default();
                        if !suppressed && unsafe { GetCursorPos(&mut cursor) } != 0 {
                            // Give a newly opened Start window time to take foreground focus.
                            if (focus_changed || popup_active)
                                && start_action != Some(start_menu::ShortcutAction::Open)
                            {
                                track_popup_focus(&handle, cursor, focus_changed);
                            }
                            let preview_open = handle.state::<Previews>().track(&handle, cursor);
                            let widget_popup_open =
                                handle.state::<WidgetPopup>().track(&handle, cursor);
                            track_dock(
                                &handle,
                                cursor,
                                preview_open
                                    || widget_popup_open
                                    || handle.state::<OpenFolder>().active()
                                    || handle.state::<PopupState>().menu_open()
                                    || handle.state::<SystemPanel>().active(),
                            );
                        }
                        outstanding.store(false, Ordering::Release);
                        if handle.state::<StartMenu>().input_pending() {
                            handle.state::<Previews>().wake_watcher();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
            thread::park_timeout(Duration::from_millis(
                if preview_active || widget_popup_active || dragging {
                    16
                } else if active {
                    30
                } else {
                    80
                },
            ));
        }
    });
}

#[tauri::command]
fn set_dock_expanded(
    app: AppHandle,
    placement: State<'_, Placement>,
    expanded: bool,
) -> Result<(), String> {
    let mut state = placement.0.lock().map_err(|error| error.to_string())?;
    if !state.suppressed && state.expanded != expanded {
        if let Some(layout) = state.layout {
            apply_dock_region(handle(&window(&app, "dock")?)?, layout, expanded)?;
        }
        state.expanded = expanded;
    }
    Ok(())
}

pub fn run(dock_only: bool) {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args
                .get(1)
                .is_some_and(|arg| arg == startup::DOCK_ONLY_ARGUMENT)
            {
                return;
            }

            // Queue the request on the event loop after Windows finishes delivering the launch message.
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Err(error) = show_or_create_settings(handle) {
                        eprintln!("Couldn’t reopen Spacebar Settings. {error}");
                    }
                });
            });
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(crate::updates::Updates::default())
        .manage(TaskbarOrder::default())
        .manage(Replacement::default())
        .manage(StartMenu::default())
        .manage(StartApps::default())
        .manage(SystemPanel::default())
        .manage(PopupState::default())
        .manage(Previews::default())
        .manage(MediaState::default())
        .manage(connectivity::BluetoothConnections::default())
        .manage(WidgetPopup::default())
        .manage(Telemetry::default())
        .manage(system_widgets::audio_spectrum::AudioSpectrum::default())
        .manage(system_widgets::spotify_meter::SpotifyMeter::default())
        .manage(WidgetDrag::default())
        .manage(OpenFolder::default())
        .manage(Placement::default())
        .manage(GestureCursorWindow::default())
        .manage(DockEffectsWindow::default())
        .manage(PreviousForeground::default())
        .manage(SettingsWindow::default())
        .manage(ImageEditorWindow::default())
        .setup(move |app| {
            app.manage(DockStore::load(app.handle())?);
            app.manage(AppCatalog::load(app.handle())?);
            let config_directory = app.path().app_config_dir()?;
            app.manage(Gestures::load(&config_directory));
            app.manage(WidgetContentStore::new(config_directory.clone()));
            app.manage(CountdownStore::new(config_directory)?);
            for config in &app.config().app.windows {
                if matches!(
                    config.label.as_str(),
                    "dock-effects" | "gesture-cursor" | "image-editor"
                ) || (dock_only && config.label == "settings")
                {
                    continue;
                }
                let surface = WebviewWindowBuilder::from_config(app, config)?.build()?;
                if matches!(
                    surface.label(),
                    "dock" | "preview" | "peek" | "drag" | "widget-popup" | "system"
                ) {
                    if let Ok(hwnd) = surface.hwnd() {
                        let mode = if surface.label() == "system" {
                            FramelessWindow::Interactive
                        } else {
                            FramelessWindow::NoActivate
                        };
                        suppress_frame(hwnd.0 as HWND, mode);
                        if surface.label() == "dock" {
                            if let Err(error) = dock_session::attach(hwnd.0 as HWND) {
                                eprintln!("Couldn’t watch Windows session changes. {error}");
                            }
                        }
                    }
                }
            }
            let open = MenuItem::with_id(app, "settings", "Open settings", true, None::<&str>)?;
            let stop_gestures =
                MenuItem::with_id(app, "stop-gestures", "Stop gesture camera", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Spacebar", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &stop_gestures, &quit])?;
            let mut tray = TrayIconBuilder::with_id("spacebar")
                .tooltip("Spacebar")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "settings" => {
                        let _ = open_settings(app.clone(), None);
                    }
                    "stop-gestures" => {
                        let _ = app.state::<Gestures>().stop(app);
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        let _ = open_settings(tray.app_handle().clone(), None);
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            for label in ["peek", "drag"] {
                if let Some(surface) = app.get_webview_window(label) {
                    surface.set_ignore_cursor_events(true)?;
                }
            }
            watch_pointer(app.handle().clone());
            start_menu::watch_keyboard(app.handle().clone());
            start_launcher::warm_start_apps(app.handle().clone());
            taskbar::watch(app.handle().clone());
            crate::updates::check_on_startup(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "image-editor"
                && matches!(event, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. })
            {
                if let Ok(hwnd) = window.hwnd() {
                    let hwnd = hwnd.0 as HWND;
                    if image_editor_backdrop::update_frame(hwnd).is_err() {
                        image_editor_backdrop::detach(hwnd);
                        set_image_editor_backdrop(window.app_handle(), false);
                    }
                }
            }
            if window.label() == "context" && matches!(event, WindowEvent::Focused(true)) {
                let state = window.app_handle().state::<PopupState>();
                if state.menu_open() {
                    state.note_menu_focus();
                }
            }
            if window.label() == "settings"
                && (matches!(event, WindowEvent::Destroyed)
                    || (matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(false))
                        && window.is_minimized().unwrap_or(false)))
            {
                let app = window.app_handle();
                app.state::<Gestures>().hide_preview(app);
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "settings" {
                    api.prevent_close();
                    let app = window.app_handle();
                    app.state::<PopupState>().set_editing(app, false);
                    if window.hide().is_ok() {
                        app.state::<Gestures>().hide_preview(app);
                        let _ = app.emit_to("settings", "settings-visibility-changed", false);
                    }
                    let _ = app.emit("dock-apps-changed", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            crate::updates::read_update,
            crate::updates::download_update,
            crate::updates::install_update,
            crate::updates::read_whats_new,
            crate::updates::dismiss_whats_new,
            crate::updates::open_release_notes_link,
            dock_config::read_settings,
            dock_config::write_settings,
            dock_visibility::read_dock_exclusions,
            dock_visibility::add_dock_exclusion,
            dock_visibility::remove_dock_exclusion,
            dock_config::read_app_appearance,
            dock_config::write_app_appearance,
            dock_config::read_saved_docks,
            dock_config::edit_saved_docks,
            dock_config::share::export_saved_dock,
            dock_config::share::import_saved_dock,
            apps::list_dock_apps,
            apps::refresh_dock_app_icon,
            apps::activate_app,
            apps::launch_app,
            apps::set_app_pinned,
            apps::move_dock_app,
            open_settings,
            read_settings_page,
            startup::read_startup,
            startup::set_startup,
            quit_spacebar,
            place_dock,
            read_dock_revealed,
            reveal_dock_for_notification,
            gestures::read_gesture_status,
            gestures::set_gestures_enabled,
            gestures::set_gesture_cursor,
            gestures::set_gesture_control_mode,
            gestures::list_gesture_cameras,
            gestures::set_gesture_camera,
            gestures::set_gesture_preview,
            gestures::read_gesture_preview,
            gestures::set_gesture_calibration_mode,
            gestures::save_gesture_calibration,
            gestures::clear_gesture_calibration,
            read_gesture_cursor,
            activate_gesture_app,
            read_dock_suppressed,
            set_dock_expanded,
            prepare_dock_effects,
            read_dock_effects,
            update_dock_effects,
            crate::surface_snow::set_surface_snow,
            previews::show_window_previews,
            previews::move_window_previews,
            previews::hide_window_previews,
            previews::read_preview_layout,
            previews::preview_media,
            previews::activate_preview_window,
            previews::close_preview_window,
            dock_config::read_widgets,
            open_image_editor,
            read_image_editor_backdrop,
            start_image_editor_move,
            widget_image::read_widget_image,
            widget_image::save_widget_image,
            dock_config::save_widgets,
            widget_content::read_widget_content,
            widget_content::write_widget_content,
            crate::calendar_feeds::fetch_outlook_calendar,
            crate::calendar_feeds::fetch_google_calendar,
            widget_content::list_drawings,
            widget_content::create_drawing,
            widget_content::read_drawing,
            widget_content::save_drawing,
            widget_content::delete_drawing,
            widget_content::export_drawing,
            widget_content::read_agenda,
            widget_content::read_quick_tasks,
            countdown_timer::read_countdown_timer,
            countdown_timer::edit_countdown_timer,
            countdown_timer::preview_countdown_chime,
            widget_content::read_weather_preferences,
            widget_content::open_weather_source,
            screen_color::pick_screen_color,
            screen_color::copy_screen_color,
            widget_content::open_agenda_link,
            widgets::begin_widget_drag,
            widgets::read_drag_preview,
            widgets::read_open_folder,
            widgets::open_folder,
            widgets::close_folder,
            widgets::launch_folder_app,
            start_menu::toggle_start_menu,
            start_launcher::read_start_apps,
            start_launcher::read_start_icons,
            start_launcher::refresh_start_app_icon,
            start_launcher::read_start_preferences,
            start_launcher::save_start_preferences,
            start_launcher::set_start_favorite,
            start_launcher::edit_start_layout,
            start_launcher::set_start_folder_app,
            start_launcher::launch_start_app,
            start_launcher::open_start_app_menu,
            start_launcher::read_start_app_menu,
            start_launcher::invoke_start_app_menu,
            start_launcher::start_action,
            media::spotify_snapshot,
            media::spotify_control,
            media::open_spotify,
            widget_popup::read_widget_popup,
            widget_popup::read_widget_popup_anchor,
            widget_popup::show_widget_popup,
            widget_popup::move_widget_popup,
            widget_popup::close_widget_popup,
            widget_popup::finish_widget_popup_exit,
            telemetry::system_snapshot,
            system_widgets::audio_snapshot,
            system_widgets::audio_spectrum::audio_output_spectrum,
            system_widgets::spotify_meter::spotify_output_peak,
            system_widgets::spotify_meter::spotify_volume,
            system_widgets::audio_devices,
            system_widgets::select_audio_device,
            connectivity::wifi_networks,
            connectivity::wifi_connect,
            connectivity::bluetooth_devices,
            connectivity::bluetooth_connect,
            system_widgets::audio_control,
            system_widgets::system_action,
            system_panel::open_system_panel,
            system_panel::close_system_panel,
            system_panel::read_system_panel,
            system_panel::read_start_backdrop,
            system_panel::read_start_closing,
            system_panel::set_start_widget_picker,
            system_panel::read_tray_icons,
            system_panel::activate_tray_icon,
            system_panel::reveal_tray_app,
            system_panel::read_tray_usb_drives,
            system_panel::eject_tray_usb_drive,
            popups::read_widget_editing,
            popups::set_widget_editing,
            popups::read_context_menu,
            popups::open_context_menu,
            popups::close_context_menu,
            popups::execute_app_menu_action,
        ])
        .build(tauri::generate_context!())
        .expect("failed to run Spacebar")
        .run(|app, event| {
            if matches!(event, RunEvent::Exit) {
                app.state::<Gestures>().shutdown(app);
                let _ = app.state::<Replacement>().update(false, false);
            }
        });
}
