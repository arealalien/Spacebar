use crate::{
    apps,
    desktop::PopupAnchor,
    dock_config::DockStore,
    previews::{self, Previews},
    settings::StartMenuKind,
    system_panel,
    system_widgets::{
        press_keys, release_windows_key_without_start, replay_windows_chord, SPACEBAR_KEY_INPUT,
        WINDOWS_MENU_MASK_KEY,
    },
};
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, MAX_PATH, RECT, WPARAM},
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetSystemWindowsDirectoryW,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::{
        Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
        Input::{
            GetRawInputData,
            KeyboardAndMouse::{
                GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
                VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
            },
            RegisterRawInputDevices, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
            RIM_TYPEKEYBOARD,
        },
        WindowsAndMessaging::{
            CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
            GetAncestor, GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowThreadProcessId,
            IsWindowVisible, RegisterClassW, SetWindowsHookExW, ShowWindowAsync,
            UnhookWindowsHookEx, CHILDID_SELF, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED,
            EVENT_SYSTEM_FOREGROUND, GA_ROOT, HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
            OBJID_WINDOW, SW_HIDE, WH_KEYBOARD_LL, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
            WM_INPUT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
        },
    },
};

const OPEN_TIMEOUT: Duration = Duration::from_millis(650);
const CLICK_DISMISS_TIME: Duration = Duration::from_millis(210);
const KEYBOARD_DISMISS_TIME: Duration = Duration::from_millis(300);
const NATIVE_DISMISS_RETRY: Duration = Duration::from_millis(80);
const MAX_REVEALED_WINDOWS: usize = 32;
static WINDOWS_TAP: AtomicBool = AtomicBool::new(false);
static SPACEBAR_START: AtomicBool = AtomicBool::new(false);
static REPLACE_WINDOWS_START: AtomicBool = AtomicBool::new(false);
static KEYBOARD_REQUEST: Mutex<Option<KeyboardRequest>> = Mutex::new(None);
static WINDOWS_CHORD: AtomicBool = AtomicBool::new(false);
static HOOK_WINDOWS_DOWN: AtomicBool = AtomicBool::new(false);
static SHELL_CHANGED: AtomicBool = AtomicBool::new(false);
static RESYNC_KEYBOARD: AtomicBool = AtomicBool::new(false);
static RESET_RAW_TAP: AtomicBool = AtomicBool::new(false);
static REVEALED_WINDOWS: Mutex<Vec<WindowIdentity>> = Mutex::new(Vec::new());
static INPUT_TARGET: Mutex<Option<(WindowIdentity, bool)>> = Mutex::new(None);

pub(crate) fn set_spacebar_start(enabled: bool, replace: bool) {
    SPACEBAR_START.store(enabled, Ordering::Release);
    REPLACE_WINDOWS_START.store(enabled && replace, Ordering::Release);
    if !enabled {
        take_keyboard_request();
    }
}

fn replacing_windows_start() -> bool {
    REPLACE_WINDOWS_START.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutAction {
    Open,
    Close,
}

impl ShortcutAction {
    fn for_visibility(visible: bool) -> Self {
        if visible {
            Self::Open
        } else {
            Self::Close
        }
    }
}

#[derive(Clone, Copy)]
struct KeyboardRequest {
    odd: bool,
    wait_for_native: bool,
}

impl KeyboardRequest {
    fn push(pending: &mut Option<Self>, wait_for_native: bool) {
        // Every tap counts, even when the window thread is still showing the previous one.
        let odd = !pending.is_some_and(|request| request.odd);
        *pending = Some(Self {
            odd,
            wait_for_native,
        });
    }

    fn action(self, current: ShortcutAction) -> ShortcutAction {
        ShortcutAction::for_visibility((current == ShortcutAction::Open) ^ self.odd)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WinTap {
    Native,
    Forwarded,
    Captured,
}

fn windows_tap(
    enabled: bool,
    replacing: bool,
    can_replay: impl FnOnce() -> Option<bool>,
) -> WinTap {
    if !enabled {
        WinTap::Native
    } else if replacing || can_replay() == Some(true) {
        // In replacement mode, keep both transitions of a bare tap away from Explorer.
        WinTap::Captured
    } else {
        // Keep physical Windows shortcuts in apps where input replay is blocked.
        WinTap::Forwarded
    }
}

#[derive(Debug, PartialEq, Eq)]
enum WinEvent {
    Pass,
    Consume,
    ReplayModifier(u16),
    Tap(WinTap),
}

#[derive(Clone, Copy, Default)]
struct WindowsKey {
    down: u8,
    tap: Option<WinTap>,
}

#[derive(Clone, Copy, Default)]
struct Modifiers(u8);

impl Modifiers {
    const CONTROLS: u8 = 0b11;

    fn observe(&mut self, key: u16, down: bool) {
        let bit = match key {
            VK_CONTROL | VK_LCONTROL => 1 << 0,
            VK_RCONTROL => 1 << 1,
            VK_SHIFT | VK_LSHIFT => 1 << 2,
            VK_RSHIFT => 1 << 3,
            VK_MENU | VK_LMENU => 1 << 4,
            VK_RMENU => 1 << 5,
            _ => return,
        };
        if down {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
    }

    fn only_control(self) -> bool {
        self.0 != 0 && self.0 & !Self::CONTROLS == 0
    }

    fn none(self) -> bool {
        self.0 == 0
    }
}

impl WindowsKey {
    fn observe(&mut self, key: u16, down: bool, tap: Option<WinTap>) -> WinEvent {
        let mask = match key {
            VK_LWIN => 1,
            VK_RWIN => 2,
            _ => 0,
        };
        if !down {
            if self.down & mask == 0 {
                return WinEvent::Pass;
            }
            self.down &= !mask;
            return self.tap.take().map_or(WinEvent::Pass, WinEvent::Tap);
        }

        let held = self.down;
        if held & mask == 0 {
            self.down |= mask;
            if held == 0 {
                self.tap = tap;
            } else if self.tap.take() == Some(WinTap::Captured) {
                // A second key turns a pending tap into a regular Windows shortcut.
                return WinEvent::ReplayModifier(if held == 1 { VK_LWIN } else { VK_RWIN });
            }
        }
        if self.tap == Some(WinTap::Captured) {
            WinEvent::Consume
        } else {
            WinEvent::Pass
        }
    }
}

thread_local! {
    static WINDOWS_KEY: Cell<WindowsKey> = const { Cell::new(WindowsKey { down: 0, tap: None }) };
    static CONTROL_ESCAPE: Cell<bool> = const { Cell::new(false) };
    static MODIFIERS: Cell<Modifiers> = const { Cell::new(Modifiers(0)) };
    static HOOK_APP: RefCell<Option<AppHandle>> = const { RefCell::new(None) };
    static RAW_WINDOWS_TAP: Cell<Option<(usize, u16)>> = const { Cell::new(None) };
}

pub(crate) fn resync_keyboard_after_resume() {
    RESYNC_KEYBOARD.store(true, Ordering::Release);
    RESET_RAW_TAP.store(true, Ordering::Release);
}

fn sync_held_keys(is_held: impl Fn(u16) -> bool) {
    let mut modifiers = Modifiers::default();
    for key in [
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LMENU,
        VK_RMENU,
    ] {
        modifiers.observe(key, is_held(key));
    }
    MODIFIERS.set(modifiers);
    let mut gesture = WindowsKey::default();
    for key in [VK_LWIN, VK_RWIN] {
        if is_held(key) {
            gesture.observe(key, true, None);
        }
    }
    HOOK_WINDOWS_DOWN.store(gesture.down != 0, Ordering::Release);
    WINDOWS_KEY.set(gesture);
    CONTROL_ESCAPE.set(false);
}

fn integrity_level(process: HANDLE) -> Option<u32> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut info = [0usize; 32];
        let mut returned = 0;
        let read = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            info.as_mut_ptr().cast(),
            std::mem::size_of_val(&info) as u32,
            &mut returned,
        );
        CloseHandle(token);
        if read == 0 {
            return None;
        }
        let sid = (*(info.as_ptr().cast::<TOKEN_MANDATORY_LABEL>())).Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        GetSidSubAuthority(sid, u32::from(last)).as_ref().copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowIdentity {
    hwnd: usize,
    pid: u32,
}

impl WindowIdentity {
    fn read(hwnd: HWND) -> Option<Self> {
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        (pid != 0).then_some(Self {
            hwnd: hwnd as usize,
            pid,
        })
    }

    fn handle(self) -> HWND {
        self.hwnd as HWND
    }

    fn is_current(self) -> bool {
        Self::read(self.handle()) == Some(self)
    }
}

fn can_replay_in_foreground() -> Option<bool> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return Some(true);
    }
    let window = WindowIdentity::read(hwnd)?;
    if window.pid == std::process::id() {
        return Some(true);
    }
    let target = *INPUT_TARGET.try_lock().ok()?;
    target
        .filter(|(sampled, _)| *sampled == window)
        .map(|(_, allowed)| allowed)
}

pub(crate) fn sample_input_target(hwnd: HWND) {
    if !SPACEBAR_START.load(Ordering::Acquire) {
        return;
    }
    let Some(window) = WindowIdentity::read(hwnd) else {
        return;
    };
    if window.pid == std::process::id() {
        return;
    }
    if INPUT_TARGET
        .lock()
        .is_ok_and(|target| target.is_some_and(|(sampled, _)| sampled == window))
    {
        return;
    }
    // Process and token queries stay on the desktop watcher, outside the keyboard hook.
    static OWN_LEVEL: OnceLock<Option<u32>> = OnceLock::new();
    let own = OWN_LEVEL.get_or_init(|| integrity_level(unsafe { GetCurrentProcess() }));
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, window.pid) };
    if process.is_null() {
        return;
    }
    let level = integrity_level(process);
    unsafe { CloseHandle(process) };
    if let (Some(level), Some(own), Ok(mut target)) = (level, *own, INPUT_TARGET.lock()) {
        *target = Some((window, level <= own));
    }
}

fn wake_watcher() {
    HOOK_APP.with(|handle| {
        if let Some(app) = handle.borrow().as_ref() {
            app.state::<Previews>().wake_watcher();
        }
    });
}

fn request_spacebar_start(wait_for_native: bool) {
    if let Ok(mut request) = KEYBOARD_REQUEST.lock() {
        KeyboardRequest::push(&mut request, wait_for_native);
    }
    wake_watcher();
}

fn take_keyboard_request() -> Option<KeyboardRequest> {
    KEYBOARD_REQUEST.lock().ok()?.take()
}

unsafe extern "system" fn receive_start_input(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_INPUT {
        let foreground = GetForegroundWindow();
        let owns_focus = WindowIdentity::read(foreground)
            .is_some_and(|window| window.pid == std::process::id());
        RAW_WINDOWS_TAP.with(|tap| {
            if RESET_RAW_TAP.swap(false, Ordering::AcqRel) {
                tap.set(None);
            }
            if !replacing_windows_start() || (!owns_focus && tap.get().is_none()) {
                tap.set(None);
                return;
            }
            let mut input = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            if GetRawInputData(
                lparam as _,
                RID_INPUT,
                (&mut input as *mut RAWINPUT).cast(),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            ) == u32::MAX
                || input.header.dwType != RIM_TYPEKEYBOARD
            {
                return;
            }
            let keyboard = input.data.keyboard;
            let key = keyboard.VKey;
            if key >= WINDOWS_MENU_MASK_KEY {
                return;
            }
            let down = matches!(keyboard.Message, WM_KEYDOWN | WM_SYSKEYDOWN);
            if let Some((target, held)) = tap.get() {
                if key == held && !down {
                    tap.set(None);
                    if owns_focus && foreground as usize == target {
                        request_spacebar_start(false);
                    }
                } else if key != held && down {
                    tap.set(None);
                    WINDOWS_CHORD.store(true, Ordering::Release);
                    wake_watcher();
                }
                return;
            }
            if !owns_focus || !down || !matches!(key, VK_LWIN | VK_RWIN) {
                return;
            }
            let held = GetAsyncKeyState(key as i32) < 0;
            let hooked = HOOK_WINDOWS_DOWN.load(Ordering::Acquire);
            let other_keys = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                .into_iter()
                .any(|other| other != key && GetAsyncKeyState(other as i32) < 0);
            // A spare key cancels the native Start tap while the physical modifier is down.
            // Leave the modifier held so shortcuts such as Win+E still work normally.
            if held && !hooked && !other_keys && press_keys(&[WINDOWS_MENU_MASK_KEY]).is_ok() {
                tap.set(Some((foreground as usize, key)));
            }
        });
    }
    DefWindowProcW(window, message, wparam, lparam)
}

unsafe fn register_start_input(module: HINSTANCE) -> HWND {
    let class: Vec<u16> = "Spacebar.StartKeyboard".encode_utf16().chain([0]).collect();
    if RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(receive_start_input),
        hInstance: module,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    }) == 0
    {
        return null_mut();
    }
    let window = CreateWindowExW(
        0,
        class.as_ptr(),
        null(),
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        null_mut(),
        module,
        null(),
    );
    if window.is_null() {
        return window;
    }
    let keyboard = RAWINPUTDEVICE {
        usUsagePage: 1, // Generic desktop controls
        usUsage: 6,     // Keyboard
        dwFlags: 0,     // Receive input only while Spacebar is in the foreground.
        hwndTarget: window,
    };
    if RegisterRawInputDevices(&keyboard, 1, size_of::<RAWINPUTDEVICE>() as u32) == 0 {
        DestroyWindow(window);
        return null_mut();
    }
    window
}

// Some(true) requests one toggle. Some(false) consumes a repeat or matching release.
fn control_escape(
    captured: &mut bool,
    down: bool,
    enabled: bool,
    only_control: bool,
) -> Option<bool> {
    if !down {
        return std::mem::take(captured).then_some(false);
    }
    if *captured {
        return Some(false);
    }
    if enabled && only_control {
        *captured = true;
        return Some(true);
    }
    None
}

unsafe extern "system" fn observe_windows_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && data != 0 {
        let event = &*(data as *const KBDLLHOOKSTRUCT);
        if event.flags & LLKHF_INJECTED != 0 && event.dwExtraInfo == SPACEBAR_KEY_INPUT {
            return CallNextHookEx(null_mut(), code, message, data);
        }
        let key = event.vkCode as u16;
        let down = matches!(message as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let up = matches!(message as u32, WM_KEYUP | WM_SYSKEYUP);
        if !down && !up {
            return CallNextHookEx(null_mut(), code, message, data);
        }
        if RESYNC_KEYBOARD.swap(false, Ordering::AcqRel) {
            // A release can occur on the lock screen without reaching the hook.
            sync_held_keys(|key| GetAsyncKeyState(i32::from(key)) < 0);
        }
        let windows_key = matches!(key, VK_LWIN | VK_RWIN);
        // Track the physical transitions here. Win32 updates its asynchronous key state after the hook.
        let modifiers = MODIFIERS.with(|state| {
            let mut modifiers = state.get();
            modifiers.observe(key, down);
            state.set(modifiers);
            modifiers
        });
        let enabled = SPACEBAR_START.load(Ordering::Acquire);
        if key == VK_ESCAPE {
            let only_control =
                modifiers.only_control() && WINDOWS_KEY.with(|state| state.get().down == 0);
            if let Some(toggle) = CONTROL_ESCAPE.with(|state| {
                let mut captured = state.get();
                let result = control_escape(&mut captured, down, enabled, only_control);
                state.set(captured);
                result
            }) {
                if toggle {
                    request_spacebar_start(false);
                }
                return 1;
            }
        }
        let result = WINDOWS_KEY.with(|state| {
            let mut gesture = state.get();
            if down
                && !windows_key
                && replacing_windows_start()
                && gesture.down != 0
            {
                WINDOWS_CHORD.store(true, Ordering::Release);
                wake_watcher();
            }
            let tap = if down && windows_key && gesture.down == 0 && modifiers.none() {
                Some(windows_tap(
                    enabled,
                    replacing_windows_start(),
                    can_replay_in_foreground,
                ))
            } else {
                None
            };
            let result = gesture.observe(key, down, tap);
            if windows_key {
                HOOK_WINDOWS_DOWN.store(gesture.down != 0, Ordering::Release);
            }
            state.set(gesture);
            result
        });
        match result {
            WinEvent::Pass => {}
            WinEvent::Consume => return 1,
            WinEvent::ReplayModifier(win) => {
                if replay_windows_chord(win, event) {
                    return 1;
                }
            }
            WinEvent::Tap(WinTap::Captured) => {
                if enabled {
                    request_spacebar_start(false);
                }
                return 1;
            }
            WinEvent::Tap(tap) => {
                if tap == WinTap::Forwarded {
                    if enabled {
                        let masked = release_windows_key_without_start(key);
                        request_spacebar_start(!masked);
                        if masked {
                            return 1;
                        }
                    }
                }
                WINDOWS_TAP.store(true, Ordering::Release);
                wake_watcher();
            }
        }
    }
    CallNextHookEx(null_mut(), code, message, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_integrity_level_used_to_check_shortcut_replay() {
        assert!(integrity_level(unsafe { GetCurrentProcess() }).is_some());
    }

    #[test]
    fn recognizes_a_single_windows_key_tap_and_leaves_shortcuts_alone() {
        let mut key = WindowsKey::default();
        let open = WinTap::Forwarded;
        assert_eq!(key.observe(VK_LWIN, true, Some(open)), WinEvent::Pass);
        assert_eq!(key.observe(VK_LWIN, true, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_LWIN, false, None), WinEvent::Tap(open));
        assert_eq!(key.observe(VK_RWIN, true, Some(open)), WinEvent::Pass);
        assert_eq!(key.observe(b'D' as u16, true, None), WinEvent::Pass);
        assert_eq!(key.observe(b'D' as u16, false, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_RWIN, false, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_LWIN, true, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_LWIN, false, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_LWIN, true, Some(open)), WinEvent::Pass);
        assert_eq!(key.observe(VK_RWIN, true, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_LWIN, false, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_RWIN, false, None), WinEvent::Pass);
    }

    #[test]
    fn rapid_start_taps_consume_repeats_and_matching_releases() {
        let mut key = WindowsKey::default();
        for win in [VK_LWIN, VK_RWIN, VK_LWIN, VK_RWIN] {
            assert_eq!(
                key.observe(win, true, Some(WinTap::Captured)),
                WinEvent::Consume
            );
            assert_eq!(key.observe(win, true, None), WinEvent::Consume);
            assert_eq!(
                key.observe(win, false, None),
                WinEvent::Tap(WinTap::Captured)
            );
        }
    }

    #[test]
    fn queued_taps_toggle_the_menu_seen_by_the_window_thread() {
        let now = Instant::now();
        let mut state = Tracking::default();
        let mut pending = None;
        KeyboardRequest::push(&mut pending, false);
        KeyboardRequest::push(&mut pending, false);
        assert_eq!(
            state.handle_request(pending.unwrap(), now, false),
            Some(ShortcutAction::Close)
        );
        assert_eq!(
            state.handle_request(pending.unwrap(), now, true),
            Some(ShortcutAction::Open)
        );
        KeyboardRequest::push(&mut pending, false);
        assert_eq!(
            state.handle_request(pending.unwrap(), now, false),
            Some(ShortcutAction::Open)
        );
    }

    #[test]
    fn a_second_tap_can_cancel_an_open_waiting_on_windows() {
        let now = Instant::now();
        let mut state = Tracking::default();
        let mut pending = None;
        KeyboardRequest::push(&mut pending, true);
        assert_eq!(
            state.handle_request(pending.take().unwrap(), now, false),
            None
        );
        assert_eq!(state.native_action(now, false), ShortcutAction::Open);
        KeyboardRequest::push(&mut pending, false);
        assert_eq!(
            state.handle_request(pending.take().unwrap(), now, false),
            Some(ShortcutAction::Close)
        );
        assert_eq!(state.native_action(now, false), ShortcutAction::Close);
    }

    #[test]
    fn a_button_press_during_shell_recovery_updates_the_pending_action() {
        let now = Instant::now();
        let mut state = Tracking {
            dismissing: Some(Dismissal {
                action: ShortcutAction::Close,
                at: now,
            }),
            ..Default::default()
        };
        state.note_intent(ShortcutAction::Open, false, now);
        assert_eq!(state.native_action(now, false), ShortcutAction::Open);
        assert!(state.expects_search_host(now, true, false));
        assert_eq!(
            state.finish_dismissal(now, true),
            Some(ShortcutAction::Open)
        );
        assert!(state.recent_native_dismissal(now));
        assert_eq!(state.native_action(now, true), ShortcutAction::Open);
        assert!(!state.expects_search_host(now + OPEN_TIMEOUT, true, false));
    }

    #[test]
    fn a_key_already_held_when_the_hook_starts_can_release_without_toggling_spacebar() {
        let mut key = WindowsKey::default();
        for _ in 0..2 {
            assert_eq!(key.observe(VK_LWIN, true, None), WinEvent::Pass);
        }
        assert_eq!(key.observe(VK_LWIN, false, None), WinEvent::Pass);
        assert_eq!(
            key.observe(VK_LWIN, true, Some(WinTap::Captured)),
            WinEvent::Consume
        );
        assert_eq!(
            key.observe(VK_LWIN, false, None),
            WinEvent::Tap(WinTap::Captured)
        );
    }

    #[test]
    fn replacement_captures_the_tap_even_when_replaying_input_is_unavailable() {
        let mut key = WindowsKey::default();
        let tap = windows_tap(true, true, || Some(false));
        assert_eq!(tap, WinTap::Captured);
        assert_eq!(key.observe(VK_LWIN, true, Some(tap)), WinEvent::Consume);
        assert_eq!(key.observe(VK_LWIN, false, None), WinEvent::Tap(tap));
        assert_eq!(
            windows_tap(true, false, || Some(false)),
            WinTap::Forwarded
        );
    }

    #[test]
    fn replacement_captures_taps_during_unresolved_foreground_changes() {
        assert_eq!(windows_tap(true, true, || None), WinTap::Captured);
        assert_eq!(windows_tap(true, false, || None), WinTap::Forwarded);
        assert_eq!(windows_tap(false, false, || None), WinTap::Native);
    }

    #[test]
    fn resuming_discards_windows_and_control_keys_released_while_locked() {
        sync_held_keys(|key| matches!(key, VK_LWIN | VK_LCONTROL));
        assert_ne!(WINDOWS_KEY.get().down, 0);
        assert!(MODIFIERS.get().only_control());

        sync_held_keys(|_| false);
        assert_eq!(WINDOWS_KEY.get().down, 0);
        assert!(MODIFIERS.get().none());
    }

    #[test]
    fn targeted_dismissal_requires_a_visible_start_window() {
        let mut panel = NativePanel {
            window: WindowIdentity { hwnd: 1, pid: 1 },
            host: Host::Start,
            visible: true,
        };
        assert!(panel.should_hide(true, false, false));
        assert!(panel.should_hide(true, true, true));
        assert!(!panel.should_hide(true, true, false));
        assert!(!panel.should_hide(false, false, true));
        panel.visible = false;
        assert!(!panel.should_hide(true, false, true));
        panel.visible = true;
        panel.host = Host::Search;
        assert!(!panel.should_hide(true, false, true));
    }

    #[test]
    fn identifies_start_only_in_the_windows_system_apps_directory() {
        let system_image = system_apps_directory()
            .unwrap()
            .join("Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy")
            .join("StartMenuExperienceHost.exe");
        assert_eq!(Host::from_image(&system_image), Host::Start);
        let other_image = Path::new(r"C:\Users\Example\StartMenuExperienceHost.exe");
        assert_eq!(Host::from_image(other_image), Host::Other);
    }

    #[test]
    fn a_chord_restores_the_deferred_windows_modifier_and_cancels_the_close() {
        let mut key = WindowsKey::default();
        assert_eq!(
            key.observe(VK_RWIN, true, Some(WinTap::Captured)),
            WinEvent::Consume
        );
        assert_eq!(
            key.observe(b'E' as u16, true, None),
            WinEvent::ReplayModifier(VK_RWIN)
        );
        assert_eq!(key.observe(b'E' as u16, true, None), WinEvent::Pass);
        assert_eq!(key.observe(b'E' as u16, false, None), WinEvent::Pass);
        assert_eq!(key.observe(VK_RWIN, false, None), WinEvent::Pass);
    }

    #[test]
    fn dismissing_a_native_start_leak_preserves_the_original_close() {
        let now = Instant::now();
        let mut state = Tracking {
            dismissing: Some(Dismissal {
                action: ShortcutAction::Close,
                at: now,
            }),
            shortcut: Some(RecentShortcut::new(ShortcutAction::Close, false, now)),
            ..Default::default()
        };
        assert_eq!(
            state.finish_dismissal(now, false),
            Some(ShortcutAction::Close)
        );
        assert!(state.shortcut.is_none());
        assert_eq!(state.finish_dismissal(now, false), None);
    }

    #[test]
    fn native_start_activation_after_focus_loss_keeps_the_menu_closed() {
        let now = Instant::now();
        let mut state = Tracking {
            spacebar_focus_lost_at: Some(now),
            ..Default::default()
        };
        assert_eq!(state.native_action(now, false), ShortcutAction::Close);
        assert_eq!(
            state.native_action(now + OPEN_TIMEOUT, false),
            ShortcutAction::Open
        );
        state.shortcut = Some(RecentShortcut::new(ShortcutAction::Open, false, now));
        assert_eq!(state.native_action(now, false), ShortcutAction::Open);
    }

    #[test]
    fn search_host_is_only_recovered_for_a_start_handoff() {
        let now = Instant::now();
        let mut state = Tracking::default();
        assert!(!state.expects_search_host(now, true, false));
        assert!(!state.expects_search_host(now, false, true));
        assert!(state.expects_search_host(now, true, true));
        state.note_intent(ShortcutAction::Open, false, now);
        assert!(state.expects_search_host(now, true, false));
        assert!(!state.expects_search_host(now, false, false));
        assert!(!state.expects_search_host(now + OPEN_TIMEOUT, true, false));
        state.spacebar_focus_lost_at = Some(now);
        assert!(state.expects_search_host(now, true, false));
        state.search_shortcut_until = Some(now + OPEN_TIMEOUT);
        assert!(!state.expects_search_host(now, true, false));
        assert!(!state.expects_search_host(now, true, true));
    }

    #[test]
    fn captures_control_escape_with_spacebar_start_and_releases_it_once() {
        let mut captured = false;
        assert_eq!(control_escape(&mut captured, true, false, true), None);
        assert_eq!(control_escape(&mut captured, true, true, false), None);
        assert_eq!(control_escape(&mut captured, true, true, true), Some(true));
        assert_eq!(control_escape(&mut captured, true, true, true), Some(false));
        assert_eq!(
            control_escape(&mut captured, false, false, false),
            Some(false)
        );
        assert_eq!(control_escape(&mut captured, false, true, false), None);
    }

    #[test]
    fn modifier_events_preserve_the_other_control_key_and_reject_alt_chords() {
        let mut keys = Modifiers::default();
        keys.observe(VK_LCONTROL, true);
        keys.observe(VK_RCONTROL, true);
        keys.observe(VK_LCONTROL, false);
        assert!(keys.only_control());
        keys.observe(VK_RMENU, true);
        assert!(!keys.only_control());
        keys.observe(VK_RMENU, false);
        keys.observe(VK_RCONTROL, false);
        assert!(keys.none());
    }
}

unsafe extern "system" fn start_window_changed(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    let activates = event == EVENT_SYSTEM_FOREGROUND;
    if activates {
        RAW_WINDOWS_TAP.with(|tap| {
            if let Some((target, key)) = tap.get() {
                if target != GetForegroundWindow() as usize {
                    tap.set(None);
                    if GetAsyncKeyState(key as i32) < 0 {
                        WINDOWS_CHORD.store(true, Ordering::Release);
                    }
                }
            }
        });
    }
    let replacing = replacing_windows_start();
    let reveals_window = object == OBJID_WINDOW
        && child == CHILDID_SELF as i32
        && !hwnd.is_null()
        && if replacing {
            GetAncestor(hwnd, GA_ROOT) == hwnd
        } else {
            hwnd == GetForegroundWindow()
        };
    if (activates || reveals_window) && (replacing || !system_panel::start_window().is_null()) {
        // The Start window can already be visible while the desktop or an app still owns focus.
        if replacing && reveals_window {
            if let (Some(window), Ok(mut windows)) =
                (WindowIdentity::read(hwnd), REVEALED_WINDOWS.lock())
            {
                if !windows.contains(&window) {
                    if windows.len() == MAX_REVEALED_WINDOWS {
                        windows.remove(0);
                    }
                    windows.push(window);
                }
            }
        }
        SHELL_CHANGED.store(true, Ordering::Release);
        wake_watcher();
    }
}

unsafe fn dispatch_input_messages() {
    let mut message = MSG::default();
    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
        DispatchMessageW(&message);
    }
}

pub fn watch_keyboard(app: AppHandle) {
    let keyboard_app = app.clone();
    thread::spawn(move || unsafe {
        HOOK_APP.with(|handle| *handle.borrow_mut() = Some(keyboard_app));
        sync_held_keys(|key| GetAsyncKeyState(i32::from(key)) < 0);
        let module = GetModuleHandleW(null());
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(observe_windows_key), module, 0);
        if hook.is_null() {
            eprintln!(
                "Couldn’t install the Start keyboard hook. {}",
                std::io::Error::last_os_error()
            );
            return;
        }
        dispatch_input_messages();
        UnhookWindowsHookEx(hook);
        HOOK_WINDOWS_DOWN.store(false, Ordering::Release);
    });

    // Raw input can inject a menu-masking key. Keep it off the hook's message pump.
    thread::spawn(move || unsafe {
        HOOK_APP.with(|handle| *handle.borrow_mut() = Some(app));
        let module = GetModuleHandleW(null());
        let input = register_start_input(module);
        let start_events = [
            EVENT_SYSTEM_FOREGROUND,
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_UNCLOAKED,
        ]
        .map(|event| {
            SetWinEventHook(
                event,
                event,
                null_mut(),
                Some(start_window_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        });
        if input.is_null() && start_events.iter().all(|event| event.is_null()) {
            return;
        }
        dispatch_input_messages();
        for event in start_events.into_iter().filter(|event| !event.is_null()) {
            UnhookWinEvent(event);
        }
        if !input.is_null() {
            DestroyWindow(input);
        }
    });
}

fn system_apps_directory() -> Option<&'static Path> {
    static DIRECTORY: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let mut directory = [0; MAX_PATH as usize];
            let length = unsafe {
                GetSystemWindowsDirectoryW(directory.as_mut_ptr(), directory.len() as u32)
            } as usize;
            (length != 0 && length < directory.len()).then(|| {
                PathBuf::from(OsString::from_wide(&directory[..length])).join("SystemApps")
            })
        })
        .as_deref()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Start,
    Search,
    Other,
}

impl Host {
    fn read(window: WindowIdentity) -> Option<Self> {
        Some(Self::from_image(&apps::process_path(window.pid)?))
    }

    fn from_image(image: &Path) -> Self {
        let name = image.file_name().and_then(|name| name.to_str());
        if name.is_some_and(|name| name.eq_ignore_ascii_case("SearchHost.exe")) {
            return Self::Search;
        }
        if name.is_some_and(|name| name.eq_ignore_ascii_case("StartMenuExperienceHost.exe")) {
            let package_parent = image.parent().and_then(Path::parent);
            if package_parent
                .zip(system_apps_directory())
                .is_some_and(|(parent, system)| {
                    parent
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&system.to_string_lossy())
                })
            {
                return Self::Start;
            }
        }
        Self::Other
    }
}

#[derive(Clone, Copy)]
pub struct Panel {
    pub bounds: RECT,
}

impl Panel {
    fn visible(hwnd: HWND) -> Option<Self> {
        let mut cloaked = 0u32;
        let mut bounds = RECT::default();
        let visible = unsafe {
            IsWindowVisible(hwnd) != 0
                && DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED as u32,
                    (&mut cloaked as *mut u32).cast(),
                    size_of::<u32>() as u32,
                ) >= 0
                && cloaked == 0
                && GetWindowRect(hwnd, &mut bounds) != 0
        };
        (visible && bounds.right > bounds.left && bounds.bottom > bounds.top)
            .then_some(Self { bounds })
    }
}

#[derive(Clone, Copy)]
struct NativePanel {
    window: WindowIdentity,
    host: Host,
    visible: bool,
}

impl NativePanel {
    fn should_hide(self, replacing: bool, focused: bool, retrying: bool) -> bool {
        replacing && self.host == Host::Start && self.visible && (!focused || retrying)
    }

    fn dismiss(self, replacing: bool, retrying: bool) -> bool {
        if !self.window.is_current() {
            return false;
        }
        let hwnd = self.window.handle();
        let focused = unsafe { GetForegroundWindow() } == hwnd;
        // Escape would go to whatever has focus. Target the verified Start window directly.
        if self.should_hide(replacing, focused, retrying)
            && unsafe { GetAncestor(hwnd, GA_ROOT) == hwnd && ShowWindowAsync(hwnd, SW_HIDE) != 0 }
        {
            return true;
        }
        if focused
            && [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                .iter()
                .all(|&key| unsafe { GetAsyncKeyState(key as i32) >= 0 })
            && unsafe { GetForegroundWindow() } == hwnd
        {
            let _ = press_keys(&[VK_ESCAPE]);
            return true;
        }
        false
    }
}

struct RecentShortcut {
    action: ShortcutAction,
    until: Instant,
    waiting: bool,
}

impl RecentShortcut {
    fn new(action: ShortcutAction, waiting: bool, now: Instant) -> Self {
        let timeout = if waiting || action == ShortcutAction::Close {
            OPEN_TIMEOUT
        } else {
            KEYBOARD_DISMISS_TIME
        };
        Self {
            action,
            until: now + timeout,
            waiting,
        }
    }
}

struct Dismissal {
    action: ShortcutAction,
    at: Instant,
}

#[derive(Default)]
struct Tracking {
    host: Option<(WindowIdentity, Host)>,
    revealed_start: Option<(WindowIdentity, Instant)>,
    requested_at: Option<Instant>,
    seen_at: Option<Instant>,
    last_panel: Option<Panel>,
    dismissing: Option<Dismissal>,
    shortcut: Option<RecentShortcut>,
    search_shortcut_until: Option<Instant>,
    spacebar_focus_lost_at: Option<Instant>,
    native_dismissed_at: Option<Instant>,
    cancel_on_open: bool,
}

impl Tracking {
    fn note_intent(&mut self, action: ShortcutAction, waiting: bool, now: Instant) {
        self.spacebar_focus_lost_at = None;
        self.search_shortcut_until = None;
        self.shortcut = Some(RecentShortcut::new(action, waiting, now));
        if let Some(dismissal) = &mut self.dismissing {
            dismissal.action = action;
        }
    }

    fn handle_request(
        &mut self,
        request: KeyboardRequest,
        now: Instant,
        spacebar_open: bool,
    ) -> Option<ShortcutAction> {
        let pending = self
            .dismissing
            .as_ref()
            .map(|dismissal| dismissal.action)
            .or_else(|| {
                self.shortcut
                    .as_ref()
                    .filter(|shortcut| shortcut.waiting && shortcut.until > now)
                    .map(|shortcut| shortcut.action)
            });
        let action =
            request.action(pending.unwrap_or(ShortcutAction::for_visibility(spacebar_open)));
        self.note_intent(action, request.wait_for_native, now);
        (self.dismissing.is_none() && !request.wait_for_native).then_some(action)
    }

    fn finish_dismissal(&mut self, now: Instant, replacing: bool) -> Option<ShortcutAction> {
        let dismissal = self.dismissing.take()?;
        self.requested_at = None;
        self.seen_at = None;
        self.last_panel = None;
        self.cancel_on_open = false;
        // A second shell notification can arrive as the native menu finishes closing.
        self.shortcut = replacing.then(|| RecentShortcut::new(dismissal.action, false, now));
        self.spacebar_focus_lost_at = None;
        self.native_dismissed_at = Some(now);
        Some(dismissal.action)
    }

    fn native_action(&self, now: Instant, spacebar_open: bool) -> ShortcutAction {
        if let Some(dismissal) = &self.dismissing {
            dismissal.action
        } else if let Some(shortcut) = &self.shortcut {
            shortcut.action
        } else if self.closing_spacebar(now, spacebar_open) {
            ShortcutAction::Close
        } else {
            ShortcutAction::Open
        }
    }

    fn closing_spacebar(&self, now: Instant, spacebar_open: bool) -> bool {
        spacebar_open
            || self
                .spacebar_focus_lost_at
                .is_some_and(|lost| now.duration_since(lost) < OPEN_TIMEOUT)
    }

    fn expects_search_host(&self, now: Instant, replacing: bool, spacebar_open: bool) -> bool {
        if self.search_shortcut_until.is_some_and(|until| now < until) {
            return false;
        }
        // Newer Windows builds can hand Start's foreground window to SearchHost.
        self.shortcut
            .as_ref()
            .is_some_and(|shortcut| shortcut.waiting || (replacing && shortcut.until > now))
            || self.dismissing.is_some()
            || (replacing
                && (self.recent_native_dismissal(now) || self.closing_spacebar(now, spacebar_open)))
    }

    fn recent_native_dismissal(&self, now: Instant) -> bool {
        self.native_dismissed_at
            .is_some_and(|at| now.duration_since(at) < CLICK_DISMISS_TIME)
    }

    fn native_panel(
        &mut self,
        now: Instant,
        replacing: bool,
        spacebar_open: bool,
        revealed: Vec<WindowIdentity>,
    ) -> Option<NativePanel> {
        let visible = self.panel(now).is_some();
        let foreground = self.host.and_then(|(window, host)| {
            (host == Host::Start
                || (host == Host::Search
                    && self.expects_search_host(now, replacing, spacebar_open)))
            .then_some(NativePanel {
                window,
                host,
                visible,
            })
        });
        if !replacing {
            self.revealed_start = None;
            return foreground;
        }
        if let Some(start) = foreground.filter(|panel| panel.host == Host::Start && panel.visible) {
            self.revealed_start = Some((start.window, now));
            return Some(start);
        }
        // A shell event can arrive before DWM finishes showing the window.
        if let Some(window) = revealed
            .into_iter()
            .rev()
            .find(|window| window.is_current() && Host::read(*window) == Some(Host::Start))
        {
            self.revealed_start = Some((window, now + OPEN_TIMEOUT));
        }
        if let Some((window, ready_by)) = self.revealed_start {
            let current = window.is_current();
            if current && Panel::visible(window.handle()).is_some() {
                self.revealed_start = Some((window, now));
                return Some(NativePanel {
                    window,
                    host: Host::Start,
                    visible: true,
                });
            }
            if !current || now >= ready_by {
                self.revealed_start = None;
            }
        }
        foreground
    }

    fn panel(&mut self, now: Instant) -> Option<Panel> {
        let owned = self
            .requested_at
            .is_some_and(|at| now.duration_since(at) < OPEN_TIMEOUT)
            || self
                .seen_at
                .is_some_and(|at| now.duration_since(at) < CLICK_DISMISS_TIME);
        let hwnd = unsafe { GetForegroundWindow() };
        let Some(window) = WindowIdentity::read(hwnd) else {
            self.host = None;
            return None;
        };
        let host = self
            .host
            .filter(|(cached, _)| *cached == window)
            .map(|(_, host)| host)
            .or_else(|| Host::read(window));
        // A shell process can temporarily be unavailable before its window is ready.
        self.host = host.map(|host| (window, host));
        let host = host?;
        if host == Host::Other
            || (host == Host::Search
                && !owned
                && !self.expects_search_host(
                    now,
                    replacing_windows_start(),
                    !system_panel::start_window().is_null(),
                ))
        {
            return None;
        }

        let panel = Panel::visible(hwnd)?;
        self.requested_at = None;
        self.seen_at = Some(now);
        self.last_panel = Some(panel);
        Some(panel)
    }
}

#[derive(Default)]
pub struct StartMenu(Mutex<Tracking>);

impl StartMenu {
    pub(crate) fn note_spacebar_toggle(&self, visible: bool) {
        if replacing_windows_start() {
            if let Ok(mut state) = self.0.lock() {
                state.note_intent(
                    ShortcutAction::for_visibility(visible),
                    false,
                    Instant::now(),
                );
            }
        }
    }

    pub(crate) fn native_start_transition(&self) -> bool {
        self.0.lock().is_ok_and(|state| {
            state.dismissing.is_some() || state.recent_native_dismissal(Instant::now())
        })
    }

    pub(crate) fn dismissing_native_focus(&self, foreground: HWND) -> bool {
        self.0.lock().is_ok_and(|state| {
            state.dismissing.is_some()
                && state.host.is_some_and(|(window, host)| {
                    window.handle() == foreground && matches!(host, Host::Start | Host::Search)
                })
        })
    }

    pub(crate) fn note_spacebar_focus_loss(&self) {
        if replacing_windows_start() {
            if let Ok(mut state) = self.0.lock() {
                state.spacebar_focus_lost_at = Some(Instant::now());
            }
        }
    }

    pub(crate) fn input_pending(&self) -> bool {
        SHELL_CHANGED.load(Ordering::Acquire)
            || WINDOWS_CHORD.load(Ordering::Acquire)
            || KEYBOARD_REQUEST
                .lock()
                .is_ok_and(|request| request.is_some())
    }

    pub fn tracking(&self) -> bool {
        WINDOWS_TAP.load(Ordering::Acquire)
            || self.input_pending()
            || self.0.lock().is_ok_and(|state| {
                state
                    .requested_at
                    .is_some_and(|at| at.elapsed() < OPEN_TIMEOUT)
                    || state
                        .seen_at
                        .is_some_and(|at| at.elapsed() < CLICK_DISMISS_TIME)
                    || state.dismissing.is_some()
                    || state.shortcut.is_some()
                    || state.revealed_start.is_some()
            })
    }

    pub fn panel(&self) -> Option<Panel> {
        let tapped = WINDOWS_TAP.swap(false, Ordering::AcqRel);
        if replacing_windows_start() {
            return None;
        }
        let mut state = self.0.lock().ok()?;
        let now = Instant::now();
        if tapped {
            state.requested_at = Some(now);
        }
        let panel = state.panel(now);
        let Some(panel) = panel else {
            return state
                .seen_at
                .filter(|at| at.elapsed() < CLICK_DISMISS_TIME)
                .and(state.last_panel);
        };
        if state.cancel_on_open {
            state.cancel_on_open = false;
            let _ = crate::system_widgets::press_keys(&[VK_ESCAPE]);
            return None;
        }
        Some(panel)
    }

    pub(crate) fn next_spacebar_action(&self) -> Option<ShortcutAction> {
        let revealed = if SHELL_CHANGED.swap(false, Ordering::AcqRel) {
            REVEALED_WINDOWS
                .lock()
                .map(|mut windows| std::mem::take(&mut *windows))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut state = self.0.lock().ok()?;
        let requested = take_keyboard_request();
        let chord = WINDOWS_CHORD.swap(false, Ordering::AcqRel);
        if !SPACEBAR_START.load(Ordering::Acquire) {
            state.shortcut = None;
            state.dismissing = None;
            state.spacebar_focus_lost_at = None;
            state.search_shortcut_until = None;
            state.native_dismissed_at = None;
            state.revealed_start = None;
            return None;
        }
        let now = Instant::now();
        if chord {
            state.search_shortcut_until = Some(now + OPEN_TIMEOUT);
            state.shortcut = None;
            state.dismissing = None;
        }
        let spacebar_open = !system_panel::start_window().is_null();
        let immediate =
            requested.and_then(|request| state.handle_request(request, now, spacebar_open));
        let replacing = replacing_windows_start();
        if !replacing && state.shortcut.is_none() && state.dismissing.is_none() {
            state.spacebar_focus_lost_at = None;
            state.search_shortcut_until = None;
            state.revealed_start = None;
            return None;
        }
        let native_start = state.native_panel(now, replacing, spacebar_open, revealed);
        let visible = native_start.is_some_and(|panel| panel.visible);
        if let Some(action) = immediate {
            // SearchHost can retain foreground focus with no visible panel to dismiss.
            if native_start.is_none_or(|panel| panel.host == Host::Search && !panel.visible) {
                return Some(action);
            }
            state.shortcut = Some(RecentShortcut::new(action, true, now));
        }
        if let Some(dismissal) = &state.dismissing {
            if native_start.is_none() {
                return state.finish_dismissal(now, replacing);
            }
            if now.duration_since(dismissal.at) < NATIVE_DISMISS_RETRY {
                return None;
            }
            if !visible {
                return state.finish_dismissal(now, replacing);
            }
        }
        if state
            .shortcut
            .as_ref()
            .is_some_and(|shortcut| shortcut.until <= now)
        {
            let expired = state.shortcut.as_ref()?;
            if expired.waiting {
                if native_start.is_none() || !visible {
                    let action = expired.action;
                    state.shortcut = replacing.then(|| RecentShortcut::new(action, false, now));
                    return Some(action);
                }
            } else {
                state.shortcut = None;
            }
        }
        let panel = native_start?;
        if !replacing && state.shortcut.is_none() {
            return None;
        }
        let action = state.native_action(now, spacebar_open);
        if !visible {
            // The confirmed Start host can receive Escape before the native animation starts.
            state.requested_at.get_or_insert(now);
            if state.shortcut.is_none() && action == ShortcutAction::Close {
                state.shortcut = Some(RecentShortcut::new(action, false, now));
            }
            if panel.host != Host::Start {
                return None;
            }
        }
        if panel.dismiss(replacing, state.dismissing.is_some()) {
            state.dismissing = Some(Dismissal { action, at: now });
        }
        None
    }
}

#[tauri::command]
pub fn toggle_start_menu(
    app: AppHandle,
    source: WebviewWindow,
    start: State<'_, StartMenu>,
    anchor: Option<PopupAnchor>,
) -> Result<(), String> {
    if app.state::<DockStore>().current().start_menu_kind() == StartMenuKind::Spacebar {
        return match anchor {
            Some(anchor) => system_panel::open_system_panel(
                app.clone(),
                source,
                app.state(),
                system_panel::Panel::SpacebarStart,
                anchor,
            ),
            None => system_panel::toggle_start_from_keyboard(&app),
        };
    }
    previews::close_all(&app);
    system_panel::close_spacebar_start(&app);
    let now = Instant::now();
    let mut state = start.0.lock().map_err(|error| error.to_string())?;
    // An explicit Windows Start click should own the next native menu.
    take_keyboard_request();
    state.shortcut = None;
    state.dismissing = None;
    state.search_shortcut_until = None;
    state.spacebar_focus_lost_at = None;
    state.native_dismissed_at = None;
    if state.panel(now).is_some() {
        state.cancel_on_open = false;
        crate::system_widgets::press_keys(&[VK_ESCAPE])?;
    } else if state
        .seen_at
        .take()
        .is_some_and(|at| now.duration_since(at) < CLICK_DISMISS_TIME)
    {
        // Windows can dismiss Start on mouse-down, before the widget's click fires.
        state.requested_at = None;
    } else if state
        .requested_at
        .is_some_and(|at| now.duration_since(at) < OPEN_TIMEOUT)
    {
        state.cancel_on_open = !state.cancel_on_open;
    } else {
        crate::system_widgets::press_keys(&[VK_LWIN])?;
        state.requested_at = Some(now);
        state.cancel_on_open = false;
    }
    drop(state);
    app.state::<Previews>().wake_watcher();
    Ok(())
}
