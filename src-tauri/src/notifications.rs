use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::FILETIME, System::SystemInformation::GetSystemTimeAsFileTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AppNotification {
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    capped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BadgeSignal {
    Clear,
    Unread(AppNotification),
}

impl BadgeSignal {
    pub fn notification(self) -> Option<AppNotification> {
        match self {
            Self::Clear => None,
            Self::Unread(notification) => Some(notification),
        }
    }

    pub(crate) fn rank(self) -> (u8, u32, bool) {
        match self {
            Self::Clear => (0, 0, false),
            Self::Unread(AppNotification { count: None, .. }) => (1, 0, false),
            Self::Unread(AppNotification {
                count: Some(count),
                capped,
            }) => (2, count, capped),
        }
    }

    pub fn from_description(description: &str) -> Option<Self> {
        Self::from_description_with_activity(description, false)
    }

    pub(crate) fn from_teams_description(description: &str) -> Option<Self> {
        if let Some((label, count)) = description.split_once(':') {
            let label = label.trim().to_ascii_lowercase();
            if matches!(
                label.as_str(),
                "badge" | "badge count" | "unread" | "unread messages" | "new activity"
                    | "notifications" | "varsler" | "ny aktivitet"
            ) {
                if let Some(signal) = Self::from_count(count) {
                    return Some(signal);
                }
            }
        }
        Self::from_description_with_activity(description, true)
    }

    pub(crate) fn from_teams_overlay(description: &str) -> Option<Self> {
        Self::from_count(description).or_else(|| Self::from_teams_description(description))
    }

    fn from_count(count: &str) -> Option<Self> {
        let count = count.trim_matches(|character: char| {
            character.is_whitespace() || matches!(character, '\u{200e}' | '\u{200f}' | '\u{061c}')
        });
        let digits = count.strip_suffix('+').unwrap_or(count);
        if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
            return None;
        }
        Some(
            AppNotification::numbered(digits.parse().ok()?, digits != count)
                .map_or(Self::Clear, Self::Unread),
        )
    }

    fn from_description_with_activity(description: &str, teams: bool) -> Option<Self> {
        let words: Vec<_> = description
            .split(|c: char| !c.is_alphanumeric() && c != '+' && c != '-')
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect();
        let is_subject = |word: &str| {
            matches!(
                word,
                "notification"
                    | "notifications"
                    | "mention"
                    | "mentions"
                    | "message"
                    | "messages"
                    | "mail"
                    | "email"
                    | "emails"
                    | "e-mail"
                    | "e-mails"
                    | "varsel"
                    | "varsler"
                    | "melding"
                    | "meldinger"
                    | "e-post"
                    | "e-postmelding"
                    | "e-postmeldinger"
            ) || (teams && matches!(
                word,
                "activity" | "activities" | "chat" | "chats" | "unreads"
                    | "aktivitet" | "aktiviteter" | "samtale" | "samtaler"
            ))
        };
        for (index, word) in words.iter().enumerate() {
            if !is_subject(word) {
                continue;
            }
            let preceding = &words[..index];
            let modifier = preceding.last().map(String::as_str);
            let unread = matches!(
                modifier,
                Some("unread" | "new" | "ulest" | "uleste" | "ny" | "nye")
            ) || (teams && matches!(modifier, Some("unseen" | "usett" | "usette")));
            let count = if unread {
                preceding.iter().rev().nth(1)
            } else {
                preceding.last()
            };
            if let Some(count) = count {
                if matches!(count.as_str(), "no" | "ingen" | "intet") {
                    return Some(Self::Clear);
                }
                if let Some(signal) = Self::from_count(count) {
                    return Some(signal);
                }
            }
            if unread {
                return Some(Self::Unread(AppNotification::dot()));
            }
        }
        None
    }

    pub(crate) fn from_discord_overlay(description: &str) -> Option<Self> {
        let description = description.trim();
        if description.eq_ignore_ascii_case("No Notifications") {
            return Some(Self::Clear);
        }
        if description.eq_ignore_ascii_case("Unread messages") {
            return Some(Self::Unread(AppNotification::dot()));
        }

        // Discord describes the zero-based index into its badge icons. The last icon is 9+.
        let (index, label) = description.split_once(' ')?;
        if !label.eq_ignore_ascii_case("notifications") {
            return None;
        }
        match index.parse::<u32>().ok()? {
            9 => AppNotification::numbered(9, true).map(Self::Unread),
            index @ 0..=8 => AppNotification::numbered(index + 1, false).map(Self::Unread),
            _ => None,
        }
    }

    fn from_badge(payload: &str) -> Option<Self> {
        let badge = payload.split_once("<badge")?.1.split_once('>')?.0;
        let value = badge
            .split_once("value")?
            .1
            .trim_start()
            .strip_prefix('=')?
            .trim_start();
        let quote = value
            .chars()
            .next()
            .filter(|quote| matches!(quote, '"' | '\''))?;
        let value = value.get(1..)?.split_once(quote)?.0;
        if let Ok(count) = value.parse::<u32>() {
            return Some(AppNotification::numbered(count, false).map_or(Self::Clear, Self::Unread));
        }
        match value {
            "none" => Some(Self::Clear),
            "newMessage" | "alert" | "attention" | "activity" | "alarm" => {
                Some(Self::Unread(AppNotification::dot()))
            }
            _ => None,
        }
    }
}

impl AppNotification {
    pub(crate) fn has_count(self) -> bool {
        self.count.is_some()
    }

    fn dot() -> Self {
        Self {
            count: None,
            capped: false,
        }
    }

    fn numbered(count: u32, capped: bool) -> Option<Self> {
        (count > 0).then_some(Self {
            count: Some(count),
            capped,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MessagingApp {
    Teams,
    PersonalTeams,
    ClassicTeams,
    Discord,
    DiscordPtb,
    DiscordCanary,
    Outlook,
    ClassicOutlook,
}

impl MessagingApp {
    pub(crate) fn is_teams(self) -> bool {
        matches!(self, Self::Teams | Self::PersonalTeams | Self::ClassicTeams)
    }

    pub(crate) fn is_discord(self) -> bool {
        matches!(self, Self::Discord | Self::DiscordPtb | Self::DiscordCanary)
    }

    pub fn from_identity(identity: &str) -> Option<Self> {
        let identity = identity.split('!').next()?.trim();
        let normalized;
        let identity = if identity.bytes().any(|byte| byte.is_ascii_uppercase()) {
            normalized = identity.to_ascii_lowercase();
            &normalized
        } else {
            identity
        };
        let identity = identity.strip_prefix("shell:appsfolder\\").unwrap_or(identity);
        match identity {
            "msteams" | "msteams_8wekyb3d8bbwe" => Some(Self::Teams),
            "microsoftteams" | "microsoftteams_8wekyb3d8bbwe" => Some(Self::PersonalTeams),
            "com.squirrel.teams.teams" => Some(Self::ClassicTeams),
            "com.squirrel.discord.discord" => Some(Self::Discord),
            "com.squirrel.discordptb.discordptb" => Some(Self::DiscordPtb),
            "com.squirrel.discordcanary.discordcanary" => Some(Self::DiscordCanary),
            "microsoft.outlookforwindows_8wekyb3d8bbwe" => Some(Self::Outlook),
            "microsoft.office.outlook.exe.15" => Some(Self::ClassicOutlook),
            _ => {
                if let Some(package) = identity.strip_suffix("_8wekyb3d8bbwe") {
                    // Some shell entries expose the installed package's full name.
                    if package.starts_with("msteams_") {
                        return Some(Self::Teams);
                    }
                    if package.starts_with("microsoftteams_") {
                        return Some(Self::PersonalTeams);
                    }
                }
                if identity.ends_with(".exe") {
                    return Self::from_executable(Path::new(identity).file_name()?.to_str()?);
                }
                None
            }
        }
    }

    pub fn from_executable(exe: &str) -> Option<Self> {
        match exe.to_ascii_lowercase().as_str() {
            "ms-teams.exe" => Some(Self::Teams),
            "msteams.exe" => Some(Self::PersonalTeams),
            "teams.exe" => Some(Self::ClassicTeams),
            "discord.exe" => Some(Self::Discord),
            "discordptb.exe" => Some(Self::DiscordPtb),
            "discordcanary.exe" => Some(Self::DiscordCanary),
            "olk.exe" => Some(Self::Outlook),
            "outlook.exe" => Some(Self::ClassicOutlook),
            _ => None,
        }
    }
}

#[derive(Default, PartialEq, Eq)]
pub struct Notifications {
    pub(crate) badges: HashMap<String, BadgeSignal>,
    app_badges: HashMap<MessagingApp, BadgeSignal>,
    toasts: HashMap<String, i64>,
    app_toasts: HashMap<MessagingApp, i64>,
}

impl Notifications {
    pub(crate) fn messaging_badge(&self, app: MessagingApp) -> Option<BadgeSignal> {
        self.app_badges.get(&app).copied()
    }

    pub(crate) fn toast_activity<'a>(
        &self,
        identities: impl Iterator<Item = &'a str>,
        app: Option<MessagingApp>,
    ) -> Option<i64> {
        identities
            .filter_map(|identity| self.toasts.get(identity))
            .chain(app.and_then(|app| self.app_toasts.get(&app)))
            .copied()
            .max()
    }

    pub(crate) fn toast_badge<'a>(
        &self,
        identities: impl Iterator<Item = &'a str>,
        app: Option<MessagingApp>,
        seen_through: i64,
    ) -> Option<AppNotification> {
        // Discord reports its live unread state through the taskbar overlay.
        // A retained Windows toast may outlast the message's unread state.
        if app.is_some_and(MessagingApp::is_discord) {
            return None;
        }
        self.toast_activity(identities, app)
            .is_some_and(|arrival| arrival > seen_through)
            .then(AppNotification::dot)
    }
}

// Toasts have a separate lifetime from app unread counts. Read their metadata
// for recent activity and reserve badge payloads for app-provided counts.
#[link(name = "winsqlite3")]
extern "C" {
    fn sqlite3_open_v2(
        path: *const c_char,
        db: *mut *mut c_void,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        len: c_int,
        stmt: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_finalize(stmt: *mut c_void) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut c_void, index: c_int, value: i64) -> c_int;
    fn sqlite3_step(stmt: *mut c_void) -> c_int;
    fn sqlite3_column_int(stmt: *mut c_void, column: c_int) -> c_int;
    fn sqlite3_column_int64(stmt: *mut c_void, column: c_int) -> i64;
    fn sqlite3_column_text(stmt: *mut c_void, column: c_int) -> *const c_char;
}

struct Database(*mut c_void);

impl Drop for Database {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.0) };
    }
}

struct Statement(*mut c_void);

impl Drop for Statement {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.0) };
    }
}

impl Statement {
    fn text(&self, column: c_int) -> Option<&str> {
        let value = unsafe { sqlite3_column_text(self.0, column) };
        if value.is_null() {
            return None;
        }
        unsafe { CStr::from_ptr(value) }.to_str().ok()
    }
}

const READ_ONLY: c_int = 1;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const NOTIFICATIONS_SQL: &CStr = c"
    SELECT h.PrimaryId,
           CASE WHEN n.Type = 'badge' COLLATE NOCASE THEN CAST(n.Payload AS TEXT) END,
           (n.ExpiryTime = 0 OR n.ExpiryTime > ?1), n.ArrivalTime,
           n.Type = 'badge' COLLATE NOCASE
    FROM Notification n JOIN NotificationHandler h ON h.RecordId = n.HandlerId
    WHERE n.Type = 'badge' COLLATE NOCASE
       OR (n.Type = 'toast' COLLATE NOCASE AND (n.ExpiryTime = 0 OR n.ExpiryTime > ?1))
    ORDER BY n.ArrivalTime DESC, n.Id DESC
";

pub(crate) fn current_filetime() -> i64 {
    let mut time = FILETIME::default();
    unsafe { GetSystemTimeAsFileTime(&mut time) };
    (i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime)
}

pub(crate) fn filetime_to_unix_millis(filetime: i64) -> i64 {
    const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;
    (filetime - UNIX_EPOCH_FILETIME) / 10_000
}

pub fn read() -> Option<Notifications> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let path = Path::new(&local).join(r"Microsoft\Windows\Notifications\wpndatabase.db");
    let filename = CString::new(path.to_str()?).ok()?;
    read_database(&filename, current_filetime())
}

fn read_database(filename: &CStr, filetime: i64) -> Option<Notifications> {
    let mut db = Database(null_mut());
    if unsafe { sqlite3_open_v2(filename.as_ptr(), &mut db.0, READ_ONLY, null()) } != 0 {
        return None;
    }
    read_notifications(&db, filetime)
}

fn read_notifications(db: &Database, filetime: i64) -> Option<Notifications> {
    let mut stmt = Statement(null_mut());
    unsafe {
        if sqlite3_prepare_v2(
            db.0,
            NOTIFICATIONS_SQL.as_ptr(),
            -1,
            &mut stmt.0,
            null_mut(),
        ) != 0
            || sqlite3_bind_int64(stmt.0, 1, filetime) != 0
        {
            return None;
        }
        let mut entries = Notifications::default();
        let mut seen_badges = std::collections::HashSet::new();
        let mut seen_app_badges = std::collections::HashSet::new();
        loop {
            match sqlite3_step(stmt.0) {
                SQLITE_ROW => {
                    let Some(identity) = stmt.text(0).filter(|value| !value.is_empty()) else {
                        continue;
                    };
                    let identity = identity.to_lowercase();
                    let app = MessagingApp::from_identity(&identity);
                    let active = sqlite3_column_int(stmt.0, 2) == 1;
                    if sqlite3_column_int(stmt.0, 4) == 1 {
                        if !seen_badges.insert(identity.clone()) {
                            continue;
                        }
                        let newest_for_app = app.filter(|app| seen_app_badges.insert(*app));
                        if active {
                            if let Some(notification) =
                                stmt.text(1).and_then(BadgeSignal::from_badge)
                            {
                                entries.badges.insert(identity, notification);
                                if let Some(app) = newest_for_app {
                                    entries.app_badges.insert(app, notification);
                                }
                            }
                        }
                    } else if active {
                        let arrival = sqlite3_column_int64(stmt.0, 3);
                        entries.toasts.entry(identity).or_insert(arrival);
                        if let Some(app) = app {
                            entries.app_toasts.entry(app).or_insert(arrival);
                        }
                    }
                }
                SQLITE_DONE => return Some(entries),
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_unread_counts_from_running_window_counts() {
        assert_eq!(
            BadgeSignal::from_description("Discord, 1 running window, 99+ unread mentions"),
            AppNotification::numbered(99, true).map(BadgeSignal::Unread)
        );
        assert_eq!(
            BadgeSignal::from_description("Unread messages"),
            Some(BadgeSignal::Unread(AppNotification::dot()))
        );
        assert_eq!(
            BadgeSignal::from_description("No new notifications"),
            Some(BadgeSignal::Clear)
        );
        assert_eq!(BadgeSignal::from_description("2 running windows"), None);
        assert_eq!(
            BadgeSignal::from_description("Notifications settings"),
            None
        );
        assert_eq!(
            BadgeSignal::from_description("0 notifications"),
            Some(BadgeSignal::Clear)
        );
        assert_eq!(
            BadgeSignal::from_description("Outlook, New mail"),
            Some(BadgeSignal::Unread(AppNotification::dot()))
        );
        assert_eq!(
            BadgeSignal::from_description("Teams, 3 uleste meldinger"),
            AppNotification::numbered(3, false).map(BadgeSignal::Unread)
        );
        assert_eq!(
            BadgeSignal::from_description("Ingen nye varsler"),
            Some(BadgeSignal::Clear)
        );
        assert_eq!(BadgeSignal::from_description("Teams, Available"), None);
    }

    #[test]
    fn decodes_discord_overlay_indices_and_clear_state() {
        for (description, expected) in [
            ("No Notifications", Some(BadgeSignal::Clear)),
            ("0 notifications", AppNotification::numbered(1, false).map(BadgeSignal::Unread)),
            ("8 notifications", AppNotification::numbered(9, false).map(BadgeSignal::Unread)),
            ("9 notifications", AppNotification::numbered(9, true).map(BadgeSignal::Unread)),
            ("Unread messages", Some(BadgeSignal::Unread(AppNotification::dot()))),
            ("", None),
            ("2 running windows", None),
        ] {
            assert_eq!(BadgeSignal::from_discord_overlay(description), expected);
        }
    }

    #[test]
    fn decodes_teams_activity_counts_without_using_presence_status() {
        let count = |count, capped| AppNotification::numbered(count, capped).map(BadgeSignal::Unread);
        for (description, expected) in [
            ("1 notification", count(1, false)),
            ("\u{200e}9+", count(9, true)),
            ("3 unseen activities", count(3, false)),
            ("Badge count: 4", count(4, false)),
            ("Varsler: 8", count(8, false)),
            ("2 nye aktiviteter", count(2, false)),
            ("No new activity", Some(BadgeSignal::Clear)),
            ("0", Some(BadgeSignal::Clear)),
            ("New activity", Some(BadgeSignal::Unread(AppNotification::dot()))),
            ("Available", None),
            ("Status: Do not disturb", None),
            ("2 running windows", None),
        ] {
            assert_eq!(BadgeSignal::from_teams_overlay(description), expected, "{description}");
        }
    }

    #[test]
    fn identifies_teams_package_and_executable_aliases() {
        assert_eq!(MessagingApp::from_identity("MSTeams_8wekyb3d8bbwe!MSTeams"), Some(MessagingApp::Teams));
        assert_eq!(MessagingApp::from_identity("MSTeams_23247.1112.2396.409_x64__8wekyb3d8bbwe!MSTeams"), Some(MessagingApp::Teams));
        assert_eq!(MessagingApp::from_identity(r"C:\Program Files\WindowsApps\MSTeams_23247.1112.2396.409_x64__8wekyb3d8bbwe\ms-teams.exe"), Some(MessagingApp::Teams));
        assert_eq!(MessagingApp::from_identity("MicrosoftTeams_8wekyb3d8bbwe!MicrosoftTeams"), Some(MessagingApp::PersonalTeams));
        assert_eq!(MessagingApp::from_identity(r"shell:AppsFolder\MSTeams_8wekyb3d8bbwe!MSTeams"), Some(MessagingApp::Teams));
        assert_eq!(MessagingApp::from_identity("com.squirrel.teams.Teams"), Some(MessagingApp::ClassicTeams));
        assert_eq!(MessagingApp::from_identity("TeamsMeetingAddin.exe"), None);
    }

    #[test]
    fn reads_current_alerts_for_matching_apps_and_preserves_explicit_badge_clears() {
        let mut db = Database(null_mut());
        assert_eq!(
            unsafe { sqlite3_open_v2(c":memory:".as_ptr(), &mut db.0, 6, null()) },
            0
        );
        let run = |sql: &CStr| {
            let mut stmt = Statement(null_mut());
            assert_eq!(
                unsafe { sqlite3_prepare_v2(db.0, sql.as_ptr(), -1, &mut stmt.0, null_mut()) },
                0
            );
            assert_eq!(unsafe { sqlite3_step(stmt.0) }, SQLITE_DONE);
        };
        run(c"CREATE TABLE NotificationHandler (RecordId INTEGER, PrimaryId TEXT)");
        run(c"CREATE TABLE Notification (Id INTEGER, HandlerId INTEGER, Type TEXT, Payload BLOB, ArrivalTime INTEGER, ExpiryTime INTEGER)");
        run(c"INSERT INTO NotificationHandler VALUES (1, 'com.squirrel.Discord.Discord'), (2, 'App.B'), (3, 'MSTeams_8wekyb3d8bbwe!MSTeams'), (4, 'com.squirrel.DiscordCanary.DiscordCanary'), (5, 'Microsoft.Office.OUTLOOK.EXE.15'), (6, 'MSTeams')");
        run(c"INSERT INTO Notification VALUES
            (1, 1, 'toast', '<toast>Message</toast>', 9, 16),
            (2, 1, 'toast', '<toast>Message</toast>', 8, 15),
            (3, 1, 'toast', NULL, 1, 10),
            (4, 2, 'toast', NULL, 8, 0),
            (5, 2, 'badge', '<badge value=\"8\" />', 9, 0),
            (6, 2, 'badge', '<badge value=\"4\" />', 10, 0),
            (7, 3, 'toast', NULL, 7, 0),
            (8, 4, 'toast', NULL, 9, 10),
            (9, 5, 'toast', NULL, 10, 15),
            (10, 6, 'toast', NULL, 8, 15)");
        let snapshot = read_notifications(&db, 10).unwrap();
        assert!(!snapshot.badges.contains_key("com.squirrel.discord.discord"));
        assert_eq!(
            snapshot.badges["app.b"],
            BadgeSignal::Unread(AppNotification::numbered(4, false).unwrap())
        );
        assert_eq!(
            snapshot.toast_badge(
                std::iter::once("com.squirrel.discord.discord"),
                Some(MessagingApp::Discord),
                0,
            ),
            None
        );
        assert_eq!(
            snapshot.toast_badge(std::iter::empty(), Some(MessagingApp::Teams), 8),
            None
        );
        assert_eq!(
            snapshot.toast_badge(std::iter::empty(), Some(MessagingApp::Teams), 7),
            Some(AppNotification::dot())
        );
        assert_eq!(
            snapshot.toast_activity(std::iter::once("msteams_8wekyb3d8bbwe!msteams"), Some(MessagingApp::Teams)),
            Some(8)
        );
        assert_eq!(
            snapshot.toast_activity(std::iter::empty(), Some(MessagingApp::Discord)),
            Some(9)
        );
        assert_eq!(
            snapshot.toast_badge(std::iter::empty(), Some(MessagingApp::DiscordCanary), 0),
            None
        );
        assert_eq!(
            snapshot.toast_badge(std::iter::once("app.b"), None, 0),
            Some(AppNotification::dot())
        );
        assert_eq!(
            snapshot.toast_badge(
                std::iter::empty(),
                MessagingApp::from_executable("OUTLOOK.EXE"),
                0
            ),
            Some(AppNotification::dot())
        );
        run(c"DELETE FROM Notification WHERE Id = 9");
        assert_eq!(
            read_notifications(&db, 10).unwrap().toast_badge(
                std::iter::empty(),
                Some(MessagingApp::ClassicOutlook),
                0
            ),
            None
        );
        run(c"UPDATE Notification SET ExpiryTime = 10 WHERE Id = 6");
        assert!(read_notifications(&db, 10).unwrap().badges.is_empty());
        run(c"UPDATE Notification SET ExpiryTime = 0, Payload = '<badge value=\"0\" />' WHERE Id = 6");
        assert_eq!(
            read_notifications(&db, 10).unwrap().badges["app.b"],
            BadgeSignal::Clear
        );
        run(c"DELETE FROM Notification WHERE Type = 'badge'");
        assert!(read_notifications(&db, 10).unwrap().badges.is_empty());
    }
}
