use crate::{
    dock_config::DockStore,
    notifications::{self, BadgeSignal, MessagingApp, Notifications},
    settings::NotificationBadges,
};
use std::{
    ffi::OsStr,
    os::windows::ffi::OsStrExt,
    ptr::null_mut,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use windows::{
    core::{w, Interface, BSTR, PCWSTR},
    Win32::{
        System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
        },
        UI::{
            Accessibility::{
                AutomationElementMode_None, CUIAutomation, CUIAutomation8, IUIAutomation,
                IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
                IUIAutomationElement6, IUIAutomationLegacyIAccessiblePattern,
                TreeScope_Descendants, UIA_AutomationIdPropertyId,
                UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_ClassNamePropertyId,
                UIA_ControlTypePropertyId, UIA_FullDescriptionPropertyId, UIA_HelpTextPropertyId,
                UIA_ItemStatusPropertyId, UIA_LegacyIAccessibleDescriptionPropertyId,
                UIA_LegacyIAccessiblePatternId,
                UIA_NamePropertyId,
            },
            WindowsAndMessaging::{FindWindowExW, FindWindowW},
        },
    },
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY},
    UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW},
};

#[derive(Clone, PartialEq, Eq)]
pub struct TaskbarButton {
    pub name: String,
    pub identity: String,
    pub notification: Option<BadgeSignal>,
}

#[derive(Clone, Default)]
pub struct TaskbarSnapshot {
    pub buttons: Vec<TaskbarButton>,
    pub notifications: Arc<Notifications>,
    favorites: Arc<[u8]>,
    last_live_buttons: Option<Instant>,
}

const BADGE_GRACE: Duration = Duration::from_secs(6);

pub struct TaskbarOrder(Mutex<TaskbarSnapshot>);

impl Default for TaskbarOrder {
    fn default() -> Self {
        Self(Mutex::new(TaskbarSnapshot {
            favorites: read_favorites().into(),
            ..Default::default()
        }))
    }
}

impl TaskbarOrder {
    pub fn snapshot(&self) -> TaskbarSnapshot {
        self.0
            .lock()
            .map(|buttons| buttons.clone())
            .unwrap_or_default()
    }
}

fn read_favorites() -> Vec<u8> {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    let value = w!("Favorites");
    let mut size = 0;
    unsafe {
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            key.0,
            value.0,
            RRF_RT_REG_BINARY,
            null_mut(),
            null_mut(),
            &mut size,
        );
        if status != 0 || size == 0 || size > 1024 * 1024 {
            return Vec::new();
        }
        let mut bytes = vec![0; size as usize];
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            key.0,
            value.0,
            RRF_RT_REG_BINARY,
            null_mut(),
            bytes.as_mut_ptr().cast(),
            &mut size,
        );
        if status != 0 {
            return Vec::new();
        }
        bytes.truncate(size as usize);
        bytes
    }
}

impl TaskbarSnapshot {
    fn update_buttons(&mut self, buttons: Vec<TaskbarButton>, badges: bool, now: Instant) -> bool {
        if !buttons.is_empty() {
            self.last_live_buttons = Some(now);
            if buttons == self.buttons {
                return false;
            }
            self.buttons = buttons;
            return true;
        }

        // A busy or restarting Explorer can temporarily return no buttons.
        if badges
            && self
                .last_live_buttons
                .is_some_and(|last| now.duration_since(last) < BADGE_GRACE)
        {
            return false;
        }
        let mut changed = false;
        for button in &mut self.buttons {
            changed |= button.notification.take().is_some();
        }
        changed
    }

    pub fn favorite_rank(&self, file_name: &OsStr) -> Option<usize> {
        if self.favorites.is_empty() {
            return None;
        }
        // Search the saved sequence for null-terminated filenames of pins we already know.
        // Taskband data may contain narrow strings or UTF-16 strings at either alignment.
        let wide: Vec<u8> = file_name
            .encode_wide()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let wide_rank = self
            .favorites
            .windows(wide.len())
            .position(|bytes| bytes.eq_ignore_ascii_case(&wide));
        let narrow_rank = file_name
            .to_str()
            .filter(|name| name.is_ascii())
            .and_then(|name| {
                self.favorites.windows(name.len() + 1).position(|bytes| {
                    bytes.last() == Some(&0)
                        && bytes[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                })
            });
        wide_rank.into_iter().chain(narrow_rank).min()
    }
}

fn read_buttons(
    automation: &IUIAutomation,
    badges: bool,
) -> windows::core::Result<Vec<TaskbarButton>> {
    // Explorer's live task buttons carry names, application IDs, and screen coordinates.
    // Read them on a dedicated COM worker to avoid blocking the dock while Explorer is busy.
    unsafe {
        let cache = automation.CreateCacheRequest()?;
        cache.SetAutomationElementMode(AutomationElementMode_None)?;
        for property in [
            UIA_AutomationIdPropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_ClassNamePropertyId,
            UIA_ControlTypePropertyId,
            UIA_NamePropertyId,
        ] {
            cache.AddProperty(property)?;
        }
        if badges {
            for property in [
                UIA_ItemStatusPropertyId,
                UIA_FullDescriptionPropertyId,
                UIA_HelpTextPropertyId,
                UIA_LegacyIAccessibleDescriptionPropertyId,
            ] {
                let _ = cache.AddProperty(property);
            }
            let _ = cache.AddPattern(UIA_LegacyIAccessiblePatternId);
        }
        let condition = automation.CreateTrueCondition()?;
        let mut taskbars = vec![FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())?];
        let mut previous = None;
        while let Ok(hwnd) =
            FindWindowExW(None, previous, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            taskbars.push(hwnd);
            previous = Some(hwnd);
        }
        let mut buttons = Vec::new();
        for taskbar in taskbars {
            let mut hosts: Vec<(HWND, bool)> = Vec::new();
            EnumChildWindows(
                taskbar.0,
                Some(collect_task_hosts),
                (&mut hosts as *mut Vec<(HWND, bool)>) as LPARAM,
            );
            // A hidden taskbar can have an empty root while its XAML host still exposes buttons.
            let surfaces = std::iter::once((taskbar.0, false)).chain(hosts);
            for (hwnd, legacy) in surfaces {
                if let Ok(entries) = read_surface(
                    automation,
                    windows::Win32::Foundation::HWND(hwnd),
                    legacy,
                    badges,
                    &condition,
                    &cache,
                ) {
                    let found = !entries.is_empty();
                    merge_buttons(&mut buttons, entries);
                    if found && !badges {
                        break;
                    }
                }
            }
        }
        Ok(buttons)
    }
}

fn merge_buttons(buttons: &mut Vec<TaskbarButton>, entries: Vec<TaskbarButton>) {
    for entry in entries {
        let matched = buttons.iter_mut().find(|button| {
            button.identity == entry.identity
                && (!entry.identity.is_empty() || button.name == entry.name)
        });
        if let Some(button) = matched {
            button.notification = button
                .notification
                .into_iter()
                .chain(entry.notification)
                .max_by_key(|signal| signal.rank());
        } else {
            buttons.push(entry);
        }
    }
}

unsafe extern "system" fn collect_task_hosts(hwnd: HWND, state: LPARAM) -> i32 {
    let mut buffer = [0_u16; 128];
    let length = GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32).max(0) as usize;
    let class = String::from_utf16_lossy(&buffer[..length]);
    let legacy = class == "MSTaskListWClass";
    if legacy
        || class == "Windows.UI.Composition.DesktopWindowContentBridge"
        || class == "XamlExplorerHostIslandWindow"
    {
        let hosts = &mut *(state as *mut Vec<(HWND, bool)>);
        hosts.push((hwnd, legacy));
    }
    1
}

fn read_surface(
    automation: &IUIAutomation,
    hwnd: windows::Win32::Foundation::HWND,
    legacy: bool,
    badges: bool,
    condition: &IUIAutomationCondition,
    cache: &IUIAutomationCacheRequest,
) -> windows::core::Result<Vec<TaskbarButton>> {
    unsafe {
        let root = automation.ElementFromHandle(hwnd)?;
        let elements = root.FindAllBuildCache(TreeScope_Descendants, condition, cache)?;
        let mut entries = Vec::new();
        for index in 0..elements.Length()?.min(2048) {
            let Ok(element) = elements.GetElement(index) else {
                continue;
            };
            let identity = element
                .CachedAutomationId()
                .map(|value| value.to_string())
                .unwrap_or_default();
            let class = element
                .CachedClassName()
                .map(|value| value.to_string())
                .unwrap_or_default();
            let identity = identity.trim();
            let app_id = identity
                .get(..6)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("appid:"));
            let legacy_button = legacy
                && element
                    .CachedControlType()
                    .is_ok_and(|kind| kind == UIA_ButtonControlTypeId);
            if !app_id && !legacy_button && !class.to_ascii_lowercase().contains("tasklistbutton") {
                continue;
            }
            let name = element
                .CachedName()
                .map(|value| value.to_string())
                .unwrap_or_default();
            if name.is_empty() && identity.is_empty() {
                continue;
            }
            let identity = if app_id {
                identity[6..].trim().to_lowercase()
            } else if identity.contains(['!', '\\'])
                || MessagingApp::from_identity(identity).is_some()
            {
                identity.to_lowercase()
            } else {
                String::new()
            };
            let bounds = element.CachedBoundingRectangle().unwrap_or_default();
            let notification = badges.then(|| {
                let descriptions = [
                    element.CachedHelpText(),
                    element.CachedItemStatus(),
                    element
                        .cast::<IUIAutomationElement6>()
                        .and_then(|element| element.CachedFullDescription()),
                    if is_teams_button(&identity, &name) {
                        element
                            .GetCachedPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                                UIA_LegacyIAccessiblePatternId,
                            )
                            .and_then(|pattern| pattern.CachedDescription())
                    } else {
                        Ok(BSTR::new())
                    },
                ];
                button_notification(&identity, &name, &descriptions.map(|value| {
                    value.unwrap_or_default().to_string()
                }))
            }).flatten();
            entries.push((
                (bounds.right > bounds.left).then_some(bounds.left),
                TaskbarButton {
                    name: name.to_lowercase(),
                    identity,
                    notification,
                },
            ));
        }
        if entries.iter().all(|(x, _)| x.is_some()) {
            entries.sort_by_key(|(x, _)| *x);
        }
        Ok(entries.into_iter().map(|(_, button)| button).collect())
    }
}

fn is_teams_button(identity: &str, name: &str) -> bool {
    match MessagingApp::from_identity(identity) {
        Some(app) => app.is_teams(),
        None if identity.is_empty() => {
            let name = name
                .split([',', '(', '–', '—'])
                .next()
                .unwrap_or_default()
                .trim();
            name.eq_ignore_ascii_case("Microsoft Teams") || name.eq_ignore_ascii_case("Teams")
        }
        None => false,
    }
}

fn button_notification(identity: &str, name: &str, descriptions: &[String]) -> Option<BadgeSignal> {
    let app = MessagingApp::from_identity(identity);
    if app.is_some_and(MessagingApp::is_discord) {
        // Explorer exposes Discord's overlay description in HelpText. Use it before
        // generic badge text, where a description such as "0 notifications" means clear.
        if let Some(overlay) = descriptions
            .iter()
            .find_map(|description| BadgeSignal::from_discord_overlay(description))
        {
            return Some(overlay);
        }
    }
    let name_status = name.split_once([',', '(', '–', '—']).map(|(_, status)| status);
    if is_teams_button(identity, name) {
        let overlay = descriptions
            .iter()
            .filter_map(|description| BadgeSignal::from_teams_overlay(description))
            .max_by_key(|signal| signal.rank());
        let title = name_status.and_then(BadgeSignal::from_teams_description);
        if overlay
            .and_then(BadgeSignal::notification)
            .is_some_and(|badge| !badge.has_count())
            && title
                .and_then(BadgeSignal::notification)
                .is_some_and(|badge| badge.has_count())
        {
            return title;
        }
        return overlay.or(title);
    }
    descriptions
        .iter()
        .map(String::as_str)
        // Some Explorer versions put the badge in the accessible button name.
        .chain(name_status)
        .filter_map(BadgeSignal::from_description)
        .max_by_key(|signal| signal.rank())
}

pub fn watch(app: AppHandle) {
    thread::spawn(move || unsafe {
        let automation = CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .ok()
            .and_then(|()| {
                CoCreateInstance::<_, IUIAutomation>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                    .ok()
            });
        if let Some(client) = automation
            .as_ref()
            .and_then(|automation| automation.cast::<IUIAutomation2>().ok())
        {
            let _ = client.SetConnectionTimeout(1000);
            let _ = client.SetTransactionTimeout(1500);
        }
        let order = app.state::<TaskbarOrder>();
        loop {
            let settings = app.state::<DockStore>().current();
            let badges = settings.notification_badges != NotificationBadges::None
                || settings.notification_bounce;
            let notifications = if badges {
                notifications::read()
            } else {
                Some(Notifications::default())
            };
            if let Some(notifications) = notifications {
                let mut changed = false;
                if let Ok(mut snapshot) = order.0.lock() {
                    if snapshot.notifications.as_ref() != &notifications {
                        snapshot.notifications = notifications.into();
                        changed = true;
                    }
                }
                if changed {
                    let _ = app.emit("dock-apps-changed", ());
                }
            }
            let buttons = automation
                .as_ref()
                .and_then(|automation| read_buttons(automation, badges).ok())
                .unwrap_or_default();
            let favorites = read_favorites();
            let mut changed = false;
            if let Ok(mut snapshot) = order.0.lock() {
                changed = snapshot.update_buttons(buttons, badges, Instant::now());
                if !favorites.is_empty() && snapshot.favorites.as_ref() != favorites.as_slice() {
                    changed = true;
                    snapshot.favorites = favorites.into();
                }
            }
            if changed {
                let _ = app.emit("dock-apps-changed", ());
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
}

fn label_score(label: &str, expected: &str) -> usize {
    if expected.is_empty() {
        return 0;
    }
    if label == expected {
        return 2000 + expected.len();
    }
    let boundary = |character: char| !character.is_alphanumeric();
    if label
        .strip_prefix(expected)
        .and_then(|suffix| suffix.chars().next())
        .is_some_and(boundary)
        || label
            .strip_suffix(expected)
            .and_then(|prefix| prefix.chars().next_back())
            .is_some_and(boundary)
    {
        return 1000 + expected.len();
    }
    0
}

impl TaskbarButton {
    pub fn score<'a>(&self, name: &str, id: &str, titles: impl Iterator<Item = &'a str>) -> usize {
        if !self.identity.is_empty() && self.identity == id {
            return 8000;
        }
        let stem = std::path::Path::new(id)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let identity_has_stem = stem.len() > 3
            && self
                .identity
                .split(|c: char| !c.is_alphanumeric())
                .any(|part| part == stem);
        let title_score = titles
            .map(|title| label_score(&self.name, &title.to_lowercase()))
            .max()
            .unwrap_or_default();
        let app_score = label_score(&self.name, &name.to_lowercase());
        if identity_has_stem {
            return 6000 + app_score;
        }
        app_score.max(title_score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_taskbar_samples_keep_badges_until_the_grace_period_expires() {
        let now = Instant::now();
        let mut snapshot = TaskbarSnapshot::default();
        let button = TaskbarButton {
            name: "Discord".into(),
            identity: "discord".into(),
            notification: BadgeSignal::from_discord_overlay("0 notifications"),
        };
        assert!(button.notification.is_some());
        assert!(snapshot.update_buttons(vec![button.clone()], true, now));
        assert!(!snapshot.update_buttons(Vec::new(), true, now + Duration::from_secs(2)));
        assert!(snapshot.buttons[0].notification.is_some());
        assert!(snapshot.update_buttons(Vec::new(), true, now + BADGE_GRACE));
        assert!(snapshot.buttons[0].notification.is_none());

        assert!(snapshot.update_buttons(vec![button], true, now + BADGE_GRACE));
        assert!(snapshot.update_buttons(Vec::new(), false, now + BADGE_GRACE));
        assert!(snapshot.buttons[0].notification.is_none());
    }

    #[test]
    fn prefers_discord_overlay_over_generic_taskbar_text() {
        let identity = "com.squirrel.discord.discord";
        let name = "Discord - 2 vinduer kjører festet";
        let descriptions = ["0 notifications".into()];
        assert_eq!(
            button_notification(identity, name, &descriptions),
            BadgeSignal::from_description("1 unread mention")
        );
        assert_eq!(
            button_notification("other.app", "Other app", &descriptions),
            Some(BadgeSignal::Clear)
        );
        assert_eq!(
            button_notification(
                identity,
                "Discord, 3 unread messages",
                &["No Notifications".into()],
            ),
            Some(BadgeSignal::Clear)
        );
    }

    #[test]
    fn reads_teams_overlay_counts_and_qualifies_taskbar_name_fallback() {
        let identity = "msteams_8wekyb3d8bbwe!msteams";
        let name = "Microsoft Teams, 2 running windows";
        assert_eq!(
            button_notification(identity, name, &["Available".into(), "3".into()]),
            BadgeSignal::from_description("3 notifications")
        );
        assert_eq!(
            button_notification("", "Microsoft Teams, 2 running windows, 9+ unseen activities", &[]),
            BadgeSignal::from_description("9+ notifications")
        );
        assert_eq!(
            button_notification(
                identity,
                "Microsoft Teams, 4 unseen activities",
                &["New activity".into()],
            ),
            BadgeSignal::from_description("4 notifications")
        );
        assert_eq!(button_notification(identity, name, &["Busy".into()]), None);
        assert_eq!(button_notification("other.app", name, &["3".into()]), None);
        assert_eq!(button_notification(identity, "Microsoft Teams - 2", &[]), None);
    }

    #[test]
    fn keeps_badge_information_from_a_duplicate_taskbar_host() {
        let mut buttons = vec![TaskbarButton {
            name: "discord".into(),
            identity: "com.squirrel.discord.discord".into(),
            notification: None,
        }];
        let count = BadgeSignal::from_description("4 unread mentions");
        let duplicate = TaskbarButton {
            notification: count,
            ..buttons[0].clone()
        };
        merge_buttons(&mut buttons, vec![duplicate]);
        let duplicate = TaskbarButton {
            notification: BadgeSignal::from_description("Unread messages"),
            ..buttons[0].clone()
        };
        merge_buttons(&mut buttons, vec![duplicate]);
        assert_eq!(buttons.len(), 1);
        assert_eq!(buttons[0].notification, count);
    }

    #[test]
    fn matches_application_identity_and_task_labels() {
        let button = TaskbarButton {
            name: "visual studio code (2 windows)".into(),
            identity: "microsoft.visualstudiocode.code".into(),
            notification: None,
        };
        let code = button.score(
            "Visual Studio Code",
            r"c:\apps\code.exe",
            std::iter::empty(),
        );
        let other = button.score("Visual Studio", r"c:\apps\devenv.exe", std::iter::empty());
        assert!(code > other);
        assert_eq!(
            button.score("Visual", r"c:\apps\other.exe", std::iter::empty()),
            1006
        );
        assert_eq!(
            button.score("Visualist", r"c:\apps\other.exe", std::iter::empty()),
            0
        );
    }

    #[test]
    #[ignore = "requires a Windows desktop with a configured Explorer taskbar"]
    fn reads_windows_taskbar_order() -> windows::core::Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let result = (|| {
                let automation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                read_buttons(&automation, true)
            })();
            windows::Win32::System::Com::CoUninitialize();
            let buttons = result.unwrap_or_default();
            let favorites = read_favorites();
            let snapshot = TaskbarSnapshot {
                buttons,
                favorites: favorites.into(),
                ..Default::default()
            };
            let appdata = std::env::var_os("APPDATA").unwrap();
            let folder = std::path::PathBuf::from(appdata)
                .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
            let matched = std::fs::read_dir(folder)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| snapshot.favorite_rank(&entry.file_name()).is_some())
                .count();
            assert!(!snapshot.buttons.is_empty() || matched > 0);
            println!(
                "Read {} live task buttons and recovered the order of {} classic pins",
                snapshot.buttons.len(),
                matched
            );
        }
        Ok(())
    }

    #[test]
    fn reads_narrow_and_unaligned_utf16_pin_names() {
        let mut favorites = b"\0Browser.lnk\0\xaa".to_vec();
        favorites.extend("Editor.lnk\0".encode_utf16().flat_map(u16::to_le_bytes));
        let order = TaskbarSnapshot {
            favorites: favorites.into(),
            ..Default::default()
        };
        assert_eq!(order.favorite_rank(OsStr::new("BROWSER.lnk")), Some(1));
        assert!(order.favorite_rank(OsStr::new("Editor.lnk")) > Some(1));
        assert_eq!(order.favorite_rank(OsStr::new("Missing.lnk")), None);
    }
}
