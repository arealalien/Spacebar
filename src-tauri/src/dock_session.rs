use std::sync::atomic::{AtomicU8, Ordering};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{
        Power::{
            RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification, HPOWERNOTIFY,
        },
        RemoteDesktop::{
            WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
            NOTIFY_FOR_THIS_SESSION,
        },
    },
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DEVICE_NOTIFY_WINDOW_HANDLE, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
            PBT_APMSUSPEND, WM_NCDESTROY, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE,
            WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
        },
    },
};

const LOCKED: u8 = 1;
const SUSPENDED: u8 = 2;
const RECOVER: u8 = 4;
const PAUSED: u8 = LOCKED | SUSPENDED;

pub(crate) static SESSION: DockSession = DockSession(AtomicU8::new(0));

pub(crate) struct DockSession(AtomicU8);

impl DockSession {
    pub(crate) fn paused(&self) -> bool {
        self.0.load(Ordering::Acquire) & PAUSED != 0
    }

    pub(crate) fn recovery_pending(&self) -> bool {
        self.0.load(Ordering::Acquire) == RECOVER
    }

    pub(crate) fn take_recovery(&self) -> bool {
        self.0
            .compare_exchange(RECOVER, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn observe(&self, message: u32, event: u32) {
        match (message, event) {
            (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => {
                self.0.fetch_or(LOCKED, Ordering::Release);
            }
            (WM_POWERBROADCAST, PBT_APMSUSPEND) => {
                self.0.fetch_or(SUSPENDED, Ordering::Release);
            }
            (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => self.resume(PAUSED),
            (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC) => self.resume(SUSPENDED),
            (WM_POWERBROADCAST, PBT_APMRESUMESUSPEND)
                if self.0.load(Ordering::Acquire) & SUSPENDED != 0 =>
            {
                self.resume(SUSPENDED);
            }
            _ => {}
        }
    }

    fn resume(&self, reason: u8) {
        crate::start_menu::resync_keyboard_after_resume();
        self.0.fetch_or(RECOVER, Ordering::Release);
        self.0.fetch_and(!reason, Ordering::Release);
    }
}

pub(crate) fn attach(hwnd: HWND) -> std::io::Result<()> {
    unsafe {
        let power = RegisterSuspendResumeNotification(hwnd, DEVICE_NOTIFY_WINDOW_HANDLE);
        if power == 0 {
            eprintln!(
                "Couldn’t register for Windows power notifications. {}",
                std::io::Error::last_os_error()
            );
        }
        if SetWindowSubclass(hwnd, Some(session_proc), 1, power as usize) == 0 {
            let error = std::io::Error::last_os_error();
            if power != 0 {
                UnregisterSuspendResumeNotification(power);
            }
            return Err(error);
        }
        if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) == 0 {
            eprintln!(
                "Couldn’t register for Windows session notifications. {}",
                std::io::Error::last_os_error()
            );
        }
    }
    Ok(())
}

unsafe extern "system" fn session_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    power: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        WTSUnRegisterSessionNotification(hwnd);
        if power != 0 {
            UnregisterSuspendResumeNotification(power as HPOWERNOTIFY);
        }
        RemoveWindowSubclass(hwnd, Some(session_proc), subclass);
    } else {
        // Placement can send synchronous window messages. Leave recovery to the dock watcher.
        SESSION.observe(message, wparam as u32);
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_waits_for_unlock_and_recovers_once() {
        let session = DockSession(AtomicU8::new(0));
        session.observe(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK);
        session.observe(WM_POWERBROADCAST, PBT_APMSUSPEND);
        session.observe(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC);
        assert!(session.paused());
        assert!(!session.recovery_pending());
        assert!(!session.take_recovery());

        session.observe(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK);
        assert!(!session.paused());
        assert!(session.recovery_pending());
        assert!(session.take_recovery());
        assert!(!session.take_recovery());
    }

    #[test]
    fn unlock_alone_and_unlocked_wake_both_recover() {
        let session = DockSession(AtomicU8::new(0));
        session.observe(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK);
        assert!(session.paused());
        session.observe(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK);
        assert!(session.take_recovery());

        session.observe(WM_POWERBROADCAST, PBT_APMSUSPEND);
        assert!(session.paused());
        session.observe(WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC);
        assert!(session.take_recovery());
    }

    #[test]
    fn unlock_recovers_even_if_the_power_resume_notice_is_missing() {
        let session = DockSession(AtomicU8::new(0));
        session.observe(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK);
        session.observe(WM_POWERBROADCAST, PBT_APMSUSPEND);
        session.observe(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK);
        assert!(!session.paused());
        assert!(session.take_recovery());
    }
}
