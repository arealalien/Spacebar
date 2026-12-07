use std::{
    collections::HashMap,
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    ptr::null,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0},
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject, CREATE_NO_WINDOW},
    UI::{
        Shell::{SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA},
        WindowsAndMessaging::{
            EnumWindows, FindWindowW, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
            ShowWindowAsync, SW_HIDE, SW_SHOWNOACTIVATE,
        },
    },
};

pub const GUARD_ARGUMENT: &str = "--taskbar-guardian";
const RESTORE_GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Replacement(Mutex<Option<Guardian>>);

struct Guardian {
    process: Child,
    auto_hide: Option<bool>,
    stop_requested_at: Option<Instant>,
}

impl Replacement {
    pub fn update(&self, enabled: bool, auto_hide: bool) -> Result<(), String> {
        let mut child = self.0.lock().map_err(|error| error.to_string())?;
        if !enabled {
            if let Some(guard) = child.as_mut() {
                guard.request_stop();
            }
        }
        if let Some(guard) = child.as_mut() {
            match guard.process.try_wait() {
                Ok(Some(_)) => *child = None,
                Err(error) if enabled => {
                    return Err(format!("Couldn’t check the taskbar guardian. {error}"));
                }
                _ => {}
            }
        }
        if !enabled {
            return Ok(());
        }
        if let Some(stopping) = child.as_ref().and_then(|guard| guard.stop_requested_at) {
            // Let the old guardian finish restoring Explorer before starting another one.
            return if stopping.elapsed() >= RESTORE_GRACE {
                Err("Windows is taking longer than expected to restore the taskbar.".into())
            } else {
                Ok(())
            };
        }
        if child.is_none() {
            let exe = std::env::current_exe().map_err(|error| error.to_string())?;
            *child = Some(Guardian {
                process: Command::new(exe)
                    .arg(GUARD_ARGUMENT)
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|error| format!("Couldn't replace the Windows taskbar. {error}"))?,
                auto_hide: None,
                stop_requested_at: None,
            });
        }
        if let Some(guard) = child
            .as_mut()
            .filter(|guard| guard.auto_hide != Some(auto_hide))
        {
            guard
                .process
                .stdin
                .as_mut()
                .ok_or("Taskbar guardian is unavailable.")?
                .write_all(&[u8::from(auto_hide)])
                .map_err(|error| format!("Couldn't sync Windows taskbar auto-hide. {error}"))?;
            guard.auto_hide = Some(auto_hide);
        }
        Ok(())
    }
}

impl Guardian {
    fn request_stop(&mut self) {
        // EOF also reaches the guardian if Windows terminates the dock process.
        self.stop_requested_at.get_or_insert_with(Instant::now);
        drop(self.process.stdin.take());
    }
}

struct GuardLock(HANDLE);

impl GuardLock {
    fn acquire() -> Option<Self> {
        let name: Vec<u16> = "Local\\Spacebar.TaskbarGuardian\0".encode_utf16().collect();
        let lock = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if lock.is_null() {
            return None;
        }
        if matches!(
            unsafe { WaitForSingleObject(lock, 0) },
            WAIT_OBJECT_0 | WAIT_ABANDONED
        ) {
            Some(Self(lock))
        } else {
            unsafe { CloseHandle(lock) };
            None
        }
    }
}

impl Drop for GuardLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

fn shell_bar(hwnd: HWND) -> Option<(u32, bool)> {
    let mut class = [0_u16; 32];
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    let name = String::from_utf16_lossy(&class[..length.max(0) as usize]);
    if name != "Shell_TrayWnd" && name != "Shell_SecondaryTrayWnd" {
        return None;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    Some((pid, unsafe { IsWindowVisible(hwnd) != 0 }))
}

#[derive(Default)]
struct TaskbarVisibility {
    originals: HashMap<usize, (u32, bool)>,
    stopping: bool,
}

impl TaskbarVisibility {
    fn hide(&mut self) -> bool {
        if self.stopping {
            return false;
        }
        unsafe {
            EnumWindows(Some(hide_taskbar), (self as *mut Self) as LPARAM);
        }
        true
    }

    fn restore(&self) {
        for (&hwnd, &(pid, visible)) in &self.originals {
            let hwnd = hwnd as HWND;
            if shell_bar(hwnd).is_some_and(|(current, _)| current == pid) {
                unsafe {
                    ShowWindowAsync(hwnd, show_mode(visible));
                }
            }
        }
    }
}

#[derive(Default)]
struct TaskbarAutoHide {
    original: Option<bool>,
    synced: Option<(HWND, u32, bool)>,
}

impl TaskbarAutoHide {
    fn sync(&mut self, auto_hide: bool) {
        if let Some((hwnd, pid)) = primary_taskbar() {
            if self.synced != Some((hwnd, pid, auto_hide)) {
                let original = sync_auto_hide(hwnd, auto_hide);
                self.original.get_or_insert(original);
                self.synced = Some((hwnd, pid, auto_hide));
            }
        } else {
            self.synced = None;
        }
    }

    fn restore(&self) {
        if let (Some(auto_hide), Some((hwnd, _))) = (self.original, primary_taskbar()) {
            sync_auto_hide(hwnd, auto_hide);
        }
    }
}

fn primary_taskbar() -> Option<(HWND, u32)> {
    let hwnd = unsafe { FindWindowW(windows::core::w!("Shell_TrayWnd").0, null()) };
    let mut pid = 0;
    if !hwnd.is_null() {
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    }
    (pid != 0).then_some((hwnd, pid))
}

fn sync_auto_hide(hwnd: HWND, enabled: bool) -> bool {
    let mut data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) } as isize;
    let flag = ABS_AUTOHIDE as isize;
    let previous = state & flag != 0;
    if previous != enabled {
        data.lParam = if enabled { state | flag } else { state & !flag };
        unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
    }
    previous
}

fn show_mode(visible: bool) -> i32 {
    if visible {
        SW_SHOWNOACTIVATE
    } else {
        SW_HIDE
    }
}

unsafe extern "system" fn hide_taskbar(hwnd: HWND, data: LPARAM) -> i32 {
    let bars = &mut *(data as *mut TaskbarVisibility);
    if let Some((pid, visible)) = shell_bar(hwnd) {
        let original = bars
            .originals
            .entry(hwnd as usize)
            .or_insert((pid, visible));
        if original.0 != pid {
            *original = (pid, visible);
        }
        if visible {
            ShowWindowAsync(hwnd, SW_HIDE);
        }
    }
    1
}

pub fn guard() {
    let Some(_lock) = GuardLock::acquire() else {
        return;
    };
    let bars = Arc::new(Mutex::new(TaskbarVisibility::default()));
    let restore_bars = Arc::clone(&bars);
    let (writer, pipe) = mpsc::channel();
    thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut buffer = [0u8];
        while matches!(input.read(&mut buffer), Ok(1)) {
            if writer.send(buffer[0] != 0).is_err() {
                break;
            }
        }
        // Queue visibility restoration even if the guardian is waiting on Explorer's auto-hide call.
        let mut restore_bars = restore_bars
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        restore_bars.stopping = true;
        restore_bars.restore();
    });
    let mut auto_hide_state = TaskbarAutoHide::default();
    let mut auto_hide = None;
    loop {
        match pipe.recv_timeout(Duration::from_millis(100)) {
            Ok(value) => auto_hide = Some(value),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if let Some(enabled) = auto_hide {
            let still_running = bars.lock().is_ok_and(|mut bars| bars.hide());
            if still_running {
                auto_hide_state.sync(enabled);
            }
        }
    }
    auto_hide_state.restore();
    bars.lock()
        .unwrap_or_else(|error| error.into_inner())
        .restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retiring_guardian_does_not_block_replacement_updates() {
        const STALLED_GUARDIAN: &str = "SPACEBAR_TEST_STALLED_TASKBAR_GUARDIAN";
        if std::env::var_os(STALLED_GUARDIAN).is_some() {
            // Simulate Explorer withholding a response after the input pipe closes.
            thread::sleep(Duration::from_secs(10));
            return;
        }
        let process = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "replacement::tests::retiring_guardian_does_not_block_replacement_updates",
            ])
            .env(STALLED_GUARDIAN, "1")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = process.id();
        let replacement = Replacement(Mutex::new(Some(Guardian {
            process,
            auto_hide: Some(false),
            stop_requested_at: None,
        })));

        let stop = replacement.update(false, false);
        let restart_while_restoring = replacement.update(true, true);
        {
            let mut slot = replacement.0.lock().unwrap();
            let guardian = slot
                .as_mut()
                .expect("the old guardian should still be tracked");
            guardian.stop_requested_at = Some(Instant::now() - RESTORE_GRACE);
        }
        let restart_after_deadline = replacement.update(true, true);
        let mut guardian = replacement.0.into_inner().unwrap().unwrap();
        let tracked_pid = guardian.process.id();
        let pipe_closed = guardian.process.stdin.is_none();
        let still_restoring = guardian.process.try_wait().unwrap().is_none();
        let _ = guardian.process.kill();
        let _ = guardian.process.wait();

        assert!(stop.is_ok());
        assert!(restart_while_restoring.is_ok());
        assert!(restart_after_deadline.is_err());
        assert_eq!(tracked_pid, pid);
        assert!(pipe_closed && still_restoring);
    }
}
