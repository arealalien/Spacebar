use super::{GestureAction, GestureCalibration};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT, VK_LBUTTON,
            VK_MBUTTON, VK_RBUTTON,
        },
        WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SetCursorPos, SM_SWAPBUTTON},
    },
};

const INACTIVITY_TIMEOUT: Duration = Duration::from_secs(3);
const CLICK_TARGET_MAX_AGE: Duration = Duration::from_millis(2300);

#[derive(Default)]
pub(super) struct MouseGesture(Option<Aim>);

struct Aim {
    bounds: RECT,
    active_at: Instant,
    last_position: POINT,
    click_target: Option<Instant>,
}

impl MouseGesture {
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }

    pub(super) fn handle(
        &mut self,
        action: GestureAction,
        calibration: GestureCalibration,
        now: Instant,
    ) -> Option<(RECT, POINT)> {
        match action {
            GestureAction::Reveal => {
                self.0 = cursor_position().and_then(|point| {
                    let monitor = crate::desktop::monitor_info(point).ok()?;
                    Some(Aim {
                        bounds: monitor.rcMonitor,
                        active_at: now,
                        last_position: point,
                        click_target: None,
                    })
                });
            }
            GestureAction::Point { x, y, .. } => {
                if let Some(aim) = self.0.as_mut().filter(|aim| aim.active(now)) {
                    let Some(current) = aim.owned_cursor() else {
                        self.clear();
                        return None;
                    };
                    let (x, y) = calibration.project_mouse(x, y);
                    let Some(point) = screen_point(aim.bounds, x, y) else {
                        self.clear();
                        return None;
                    };
                    if (current.x != point.x || current.y != point.y)
                        && (unsafe { SetCursorPos(point.x, point.y) } == 0
                            || !cursor_position()
                                .is_some_and(|actual| actual.x == point.x && actual.y == point.y))
                    {
                        self.clear();
                        return None;
                    }
                    aim.pointed(point, now);
                }
            }
            GestureAction::Activate => {
                if let Some(aim) = self.0.as_mut().filter(|aim| aim.active(now)) {
                    match aim.owned_cursor() {
                        None => self.clear(),
                        Some(_) if aim.take_click(now) => click_primary(),
                        _ => {}
                    }
                }
            }
            GestureAction::WindowPreview { .. } => {}
            GestureAction::Dismiss => self.clear(),
        }
        self.0
            .as_ref()
            .filter(|aim| aim.active(now))
            .map(|aim| (aim.bounds, aim.last_position))
    }

    pub(super) fn owns_cursor(&self, now: Instant) -> bool {
        self.0
            .as_ref()
            .is_some_and(|aim| aim.active(now) && aim.owned_cursor().is_some())
    }
}

impl Aim {
    fn active(&self, now: Instant) -> bool {
        now.duration_since(self.active_at) < INACTIVITY_TIMEOUT
    }

    fn owned_cursor(&self) -> Option<POINT> {
        let point = cursor_position()?;
        self.matches_position(point).then_some(point)
    }

    fn matches_position(&self, point: POINT) -> bool {
        self.last_position.x == point.x && self.last_position.y == point.y
    }

    fn pointed(&mut self, point: POINT, now: Instant) {
        self.active_at = now;
        self.last_position = point;
        self.click_target = Some(now);
    }

    fn take_click(&mut self, now: Instant) -> bool {
        if !self
            .click_target
            .take()
            .is_some_and(|at| now.duration_since(at) <= CLICK_TARGET_MAX_AGE)
        {
            return false;
        }
        self.active_at = now;
        true
    }
}

fn screen_point(bounds: RECT, x: f64, y: f64) -> Option<POINT> {
    let width = f64::from(bounds.right) - f64::from(bounds.left);
    let height = f64::from(bounds.bottom) - f64::from(bounds.top);
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(POINT {
        x: (f64::from(bounds.left) + x * (width - 1.0)).round() as i32,
        y: (f64::from(bounds.top) + y * (height - 1.0)).round() as i32,
    })
}

fn cursor_position() -> Option<POINT> {
    let mut point = POINT::default();
    unsafe {
        if GetAsyncKeyState(i32::from(VK_LBUTTON)) < 0
            || GetAsyncKeyState(i32::from(VK_RBUTTON)) < 0
            || GetAsyncKeyState(i32::from(VK_MBUTTON)) < 0
            || GetCursorPos(&mut point) == 0
        {
            return None;
        }
    }
    Some(point)
}

fn click_primary() {
    let (down, up) = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
    } else {
        (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
    };
    let inputs = [down, up].map(|flags| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..MOUSEINPUT::default()
            },
        },
    });
    let input_size = std::mem::size_of::<INPUT>() as i32;
    if unsafe { SendInput(2, inputs.as_ptr(), input_size) } == 1 {
        // Recover the release if Windows inserted only the first input.
        unsafe { SendInput(1, inputs[1..].as_ptr(), input_size) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_both_axes_to_inclusive_monitor_pixels_including_negative_offsets() {
        let bounds = RECT {
            left: -1920,
            top: -1080,
            right: 0,
            bottom: 0,
        };
        let point = |x, y| {
            let point = screen_point(bounds, x, y).unwrap();
            (point.x, point.y)
        };
        assert_eq!(point(0.0, 0.0), (-1920, -1080));
        assert_eq!(point(1.0, 1.0), (-1, -1));
        assert_eq!(point(0.5, 0.5), (-961, -541));
        assert_eq!(point(0.5, 0.0).0, point(0.5, 1.0).0);
        assert_eq!(point(0.0, 0.5).1, point(1.0, 0.5).1);
        assert!(screen_point(RECT::default(), 0.5, 0.5).is_none());
    }

    #[test]
    fn clicks_once_per_fresh_point_and_obeys_the_hand_inactivity_timeout() {
        let now = Instant::now();
        let mut aim = Aim {
            bounds: RECT::default(),
            active_at: now,
            last_position: POINT::default(),
            click_target: None,
        };
        assert!(!aim.take_click(now));
        aim.pointed(POINT { x: 10, y: 20 }, now);
        assert!(aim.matches_position(POINT { x: 10, y: 20 }));
        assert!(!aim.matches_position(POINT { x: 10, y: 21 }));
        assert!(!aim.matches_position(POINT { x: 11, y: 20 }));
        assert!(aim.take_click(now + Duration::from_millis(800)));
        assert!(!aim.take_click(now + Duration::from_secs(1)));
        aim.pointed(POINT { x: 50, y: 85 }, now + Duration::from_secs(2));
        assert!(!aim.take_click(now + Duration::from_millis(4400)));
        assert!(aim.active(now + Duration::from_millis(4999)));
        assert!(!aim.active(now + Duration::from_secs(5)));
    }
}
