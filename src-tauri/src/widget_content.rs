use crate::calendar_feeds::{CalendarFeedSettings, CalendarProvider};
use crate::widget_popup::WidgetPopup;
use crate::{apps::launch_file, settings::save_json, widgets::valid_color};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    fs,
    io::{self, Write},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Emitter, Manager, Url, WebviewWindow};
use windows::{
    core::{w, HRESULT, HSTRING},
    Win32::{
        Foundation::HWND,
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM,
            FOS_OVERWRITEPROMPT, SIGDN_FILESYSPATH,
        },
    },
};
use windows_sys::Win32::Foundation::ERROR_CANCELLED;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContentKind {
    QuickNote,
    Agenda,
    CalendarNotes,
    CalendarEvents,
    OutlookCalendar,
    GoogleCalendar,
    QuickTasks,
    ColorPicker,
    Weather,
}

impl ContentKind {
    fn file(self) -> &'static str {
        match self {
            Self::QuickNote => "quick-note.json",
            Self::Agenda => "agenda.json",
            Self::CalendarNotes => "calendar-notes.json",
            Self::CalendarEvents => "calendar-events.json",
            Self::OutlookCalendar => "outlook-calendar.json",
            Self::GoogleCalendar => "google-calendar.json",
            Self::QuickTasks => "quick-tasks.json",
            Self::ColorPicker => "color-picker.json",
            Self::Weather => "weather.json",
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct Drawing {
    color: String,
    image: Option<String>,
}

impl Default for Drawing {
    fn default() -> Self {
        Self {
            color: "#303246".into(),
            image: None,
        }
    }
}

const PNG_PREFIX: &str = "data:image/png;base64,";
const MAX_DRAWING_BYTES: usize = 4 * 1024 * 1024;

impl Drawing {
    fn valid(&self) -> bool {
        valid_color(&self.color)
            && self.image.as_ref().is_none_or(|image| {
                image.len() <= MAX_DRAWING_BYTES
                    && image.starts_with("data:image/png;base64,iVBORw0KGgo")
            })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgendaEvent {
    id: String,
    title: String,
    starts_at: i64,
    link: Option<String>,
}

impl AgendaEvent {
    fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 80
            && !self.title.trim().is_empty()
            && self.title.chars().count() <= 200
            && (0..=253_402_300_799_999).contains(&self.starts_at)
            && self
                .link
                .as_ref()
                .is_none_or(|link| link.len() <= 2048 && web_link(link).is_some())
    }
}

fn web_link(link: &str) -> Option<Url> {
    let url = Url::parse(link).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host().is_some()).then_some(url)
}

fn valid_calendar_date(date: &str) -> bool {
    let mut parts = date.split('-');
    let number = |part: Option<&str>, digits| {
        part.filter(|value| value.len() == digits && value.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse::<u32>().ok())
    };
    let (Some(year), Some(month), Some(day), None) = (
        number(parts.next(), 4),
        number(parts.next(), 2),
        number(parts.next(), 2),
        parts.next(),
    ) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&day)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    id: String,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label_id: Option<String>,
    #[serde(default)]
    details: String,
    start: String,
    end: String,
    all_day: bool,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum CalendarColor {
    #[default]
    Violet,
    Sky,
    Mint,
    Amber,
    Rose,
    Slate,
}

impl CalendarColor {
    fn label(self) -> &'static str {
        match self {
            Self::Violet => "Violet",
            Self::Sky => "Blue",
            Self::Mint => "Mint",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
            Self::Slate => "Slate",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct CalendarLabel {
    id: String,
    name: String,
    color: CalendarColor,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CalendarSchedule {
    events: Vec<CalendarEvent>,
    labels: Vec<CalendarLabel>,
}

impl Default for CalendarSchedule {
    fn default() -> Self {
        use CalendarColor::*;
        let labels = [
            ("work", "Work", Sky),
            ("personal", "Personal", Violet),
            ("focus", "Focus", Mint),
            ("appointments", "Appointments", Amber),
            ("reminders", "Reminders", Rose),
        ]
        .into_iter()
        .map(|(id, name, color)| CalendarLabel {
            id: format!("preset-{id}"),
            name: name.into(),
            color,
        })
        .collect();
        Self { events: Vec::new(), labels }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StoredCalendar {
    Schedule(CalendarSchedule),
    Legacy(Vec<LegacyCalendarEvent>),
}

#[derive(Deserialize)]
struct LegacyCalendarEvent {
    #[serde(flatten)]
    event: CalendarEvent,
    #[serde(default)]
    label: String,
    #[serde(default)]
    color: CalendarColor,
}

impl CalendarSchedule {
    fn from_legacy(legacy: Vec<LegacyCalendarEvent>) -> Self {
        let mut schedule = Self::default();
        for LegacyCalendarEvent { mut event, label, color } in legacy {
            let name = label.trim();
            if !name.is_empty() || color != CalendarColor::Slate {
                let name = if name.is_empty() { color.label() } else { name };
                let folded = name.to_lowercase();
                let existing = schedule.labels.iter().find(|entry| entry.color == color && entry.name.to_lowercase() == folded);
                let id = match existing {
                    Some(entry) => entry.id.clone(),
                    None => {
                        let id = format!("legacy-{}", schedule.labels.len());
                        schedule.labels.push(CalendarLabel { id: id.clone(), name: name.into(), color });
                        id
                    }
                };
                event.label_id = Some(id);
            }
            schedule.events.push(event);
        }
        schedule
    }

    fn valid(&self) -> bool {
        let mut labels = HashSet::new();
        if !self.labels.iter().all(|label| {
            !label.id.is_empty() && label.id.len() <= 128 && labels.insert(label.id.as_str())
                && !label.name.trim().is_empty() && label.name.chars().count() <= 40
        }) {
            return false;
        }
        let mut events = HashSet::new();
        self.events.iter().all(|event| {
            event.valid() && events.insert(&event.id)
                && event.label_id.as_deref().is_none_or(|id| labels.contains(id))
        })
    }
}

fn valid_calendar_timestamp(value: &str) -> bool {
    let Some((date, time)) = value.split_once('T') else { return false; };
    let Some((hour, minute)) = time.split_once(':') else { return false; };
    let valid = |value: &str, maximum| {
        value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_digit())
            && value.parse::<u8>().is_ok_and(|number| number <= maximum)
    };
    valid_calendar_date(date) && valid(hour, 23) && valid(minute, 59)
}

impl CalendarEvent {
    fn valid(&self) -> bool {
        let dates_valid = if self.all_day {
            valid_calendar_date(&self.start) && valid_calendar_date(&self.end) && self.end >= self.start
        } else {
            valid_calendar_timestamp(&self.start) && valid_calendar_timestamp(&self.end) && self.end > self.start
        };
        dates_valid && !self.id.is_empty() && self.id.len() <= 128
            && !self.title.trim().is_empty() && self.title.chars().count() <= 120
            && self.details.chars().count() <= 2000
    }
}

#[derive(Deserialize, Serialize)]
pub struct QuickTask {
    id: String,
    title: String,
    done: bool,
}

#[derive(Deserialize, Serialize)]
struct WeatherLocation {
    name: String,
    detail: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Default, Deserialize, Serialize)]
pub struct WeatherPreferences {
    location: Option<WeatherLocation>,
    fahrenheit: bool,
}

impl WeatherPreferences {
    fn valid(&self) -> bool {
        self.location.as_ref().is_none_or(|city| {
            !city.name.trim().is_empty()
                && city.name.chars().count() <= 160
                && city.detail.chars().count() <= 200
                && (-90.0..=90.0).contains(&city.latitude)
                && (-180.0..=180.0).contains(&city.longitude)
        })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "kebab-case")]
pub enum WidgetContent {
    QuickNote(String),
    Agenda(Vec<AgendaEvent>),
    CalendarNotes(BTreeMap<String, String>),
    CalendarEvents(CalendarSchedule),
    OutlookCalendar(CalendarFeedSettings),
    GoogleCalendar(CalendarFeedSettings),
    QuickTasks(Vec<QuickTask>),
    ColorPicker(Vec<String>),
    Weather(WeatherPreferences),
}

pub struct WidgetContentStore {
    directory: PathBuf,
    access: Mutex<()>,
}

impl WidgetContentStore {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory: directory.join("widget-content"),
            access: Mutex::new(()),
        }
    }

    fn drawing_path(&self, id: u32) -> PathBuf {
        self.directory.join("drawings").join(format!("{id}.json"))
    }

    fn drawing_sequence_path(&self) -> PathBuf {
        self.directory.join("drawings").join("last-id.json")
    }

    fn drawing_sequence(&self) -> Result<Option<u32>, String> {
        match fs::read(self.drawing_sequence_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| error.to_string()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    // Called with access held so importing the old pad and allocating IDs are atomic.
    fn drawing_ids(&self) -> Result<Vec<u32>, String> {
        let directory = self.directory.join("drawings");
        fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let mut ids = Vec::new();
        for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                if let Some(id) = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .and_then(|stem| stem.parse().ok())
                {
                    ids.push(id);
                }
            }
        }
        ids.sort_unstable();
        if ids.is_empty() && self.drawing_sequence()?.is_none() {
            let legacy = match fs::read(self.directory.join("drawing-pad.json")) {
                Ok(bytes) => serde_json::from_slice(&bytes)
                    .map_err(|error| format!("Couldn't import the previous drawing. {error}"))?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Drawing::default(),
                Err(error) => return Err(format!("Couldn't read the previous drawing. {error}")),
            };
            save_json(&self.drawing_path(1), &legacy)?;
            ids.push(1);
        }
        Ok(ids)
    }

    fn load_drawing(&self, id: u32) -> Result<Drawing, String> {
        let bytes = fs::read(self.drawing_path(id))
            .map_err(|error| format!("Couldn't open Drawing {id}. {error}"))?;
        serde_json::from_slice(&bytes)
            .map_err(|error| format!("Couldn't read Drawing {id}. {error}"))
    }

    fn create_drawing(&self) -> Result<u32, String> {
        let id = self
            .drawing_ids()?
            .last()
            .copied()
            .unwrap_or_default()
            .max(self.drawing_sequence()?.unwrap_or_default())
            .checked_add(1)
            .ok_or("No more drawing IDs are available.")?;
        save_json(&self.drawing_sequence_path(), &id)?;
        save_json(&self.drawing_path(id), &Drawing::default())?;
        Ok(id)
    }

    fn save_drawing(&self, id: u32, drawing: &Drawing) -> Result<(), String> {
        let path = self.drawing_path(id);
        if !path.is_file() || !drawing.valid() {
            return Err(format!("Couldn't save Drawing {id}."));
        }
        save_json(&path, drawing)
    }

    fn delete_drawing(&self, id: u32) -> Result<(), String> {
        let path = self.drawing_path(id);
        if !path.is_file() {
            return Err(format!("Drawing {id} no longer exists."));
        }
        // Older libraries may have no sequence file yet. Keep their highest ID
        // before removing anything, including the last imported drawing.
        let sequence = self.drawing_sequence()?.unwrap_or_default();
        let latest = self.drawing_ids()?.last().copied().unwrap_or_default();
        if latest > sequence {
            save_json(&self.drawing_sequence_path(), &latest)?;
        }
        fs::remove_file(path).map_err(|error| format!("Couldn't delete Drawing {id}. {error}"))
    }

    fn read<T: DeserializeOwned + Default>(&self, kind: ContentKind) -> Result<T, String> {
        let _access = self.access.lock().map_err(|error| error.to_string())?;
        Ok(self.read_saved(kind)?.unwrap_or_default())
    }

    fn read_saved<T: DeserializeOwned>(&self, kind: ContentKind) -> Result<Option<T>, String> {
        match fs::read(self.directory.join(kind.file())) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| format!("Couldn’t read the saved widget content. {error}")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("Couldn’t read the saved widget content. {error}")),
        }
    }

    fn read_calendar_events(&self) -> Result<CalendarSchedule, String> {
        let _access = self.access.lock().map_err(|error| error.to_string())?;
        match self.read_saved(ContentKind::CalendarEvents)? {
            Some(StoredCalendar::Schedule(schedule)) => return Ok(schedule),
            Some(StoredCalendar::Legacy(events)) => return Ok(CalendarSchedule::from_legacy(events)),
            None => {}
        }
        // Once the event document is saved, even an empty event list takes precedence over old notes.
        let notes: BTreeMap<String, String> = self.read_saved(ContentKind::CalendarNotes)?.unwrap_or_default();
        let legacy = notes.into_iter().map(|(day, details)| LegacyCalendarEvent {
            event: CalendarEvent {
                id: format!("note:{day}"),
                title: details.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("Calendar note")
                    .chars().take(120).collect(),
                label_id: None,
                details,
                start: day.clone(),
                end: day,
                all_day: true,
            },
            label: "Note".into(),
            color: CalendarColor::Violet,
        }).collect();
        Ok(CalendarSchedule::from_legacy(legacy))
    }

    fn write(&self, content: &WidgetContent) -> Result<(), String> {
        use ContentKind::*;
        let _access = self.access.lock().map_err(|error| error.to_string())?;
        let path = |kind: ContentKind| self.directory.join(kind.file());
        match content {
            WidgetContent::QuickNote(note) if note.len() <= 128 * 1024 => {
                save_json(&path(QuickNote), note)
            }
            WidgetContent::QuickNote(_) => Err("This note is too large to save.".into()),
            WidgetContent::Agenda(events) => {
                let mut ids = HashSet::new();
                if events.len() > 256 {
                    return Err("Agenda can hold up to 256 events.".into());
                }
                if !events
                    .iter()
                    .all(|entry| entry.valid() && ids.insert(&entry.id))
                {
                    return Err("Check the event’s title, time, and web link.".into());
                }
                save_json(&path(Agenda), events)
            }
            WidgetContent::CalendarNotes(notes) => {
                if !notes.iter().all(|(date, note)| {
                    valid_calendar_date(date) && !note.trim().is_empty() && note.chars().count() <= 2000
                }) {
                    return Err("Calendar notes need a valid date and up to 2,000 characters.".into());
                }
                save_json(&path(CalendarNotes), notes)
            }
            WidgetContent::CalendarEvents(schedule) if schedule.valid() => save_json(&path(CalendarEvents), schedule),
            WidgetContent::CalendarEvents(_) => Err("Check the event’s title, label, and start and end times.".into()),
            WidgetContent::OutlookCalendar(settings) if settings.valid_for(CalendarProvider::Outlook) => save_json(&path(OutlookCalendar), settings),
            WidgetContent::OutlookCalendar(_) => Err(CalendarProvider::Outlook.invalid_link().into()),
            WidgetContent::GoogleCalendar(settings) if settings.valid_for(CalendarProvider::Google) => save_json(&path(GoogleCalendar), settings),
            WidgetContent::GoogleCalendar(_) => Err(CalendarProvider::Google.invalid_link().into()),
            WidgetContent::QuickTasks(tasks) => {
                if tasks.len() > 128 {
                    return Err("Quick Tasks can hold up to 128 tasks.".into());
                }
                let mut ids = HashSet::new();
                if !tasks.iter().all(|task| {
                    !task.id.is_empty()
                        && task.id.len() <= 80
                        && ids.insert(&task.id)
                        && !task.title.trim().is_empty()
                        && task.title.chars().count() <= 160
                }) {
                    return Err("Check the task’s title.".into());
                }
                save_json(&path(QuickTasks), tasks)
            }
            WidgetContent::ColorPicker(colors)
                if colors.len() <= 32 && colors.iter().all(|color| valid_color(color)) =>
            {
                save_json(&path(ColorPicker), colors)
            }
            WidgetContent::ColorPicker(_) => Err("Couldn’t save the color history.".into()),
            WidgetContent::Weather(preferences) if preferences.valid() => {
                save_json(&path(Weather), preferences)
            }
            WidgetContent::Weather(_) => Err("Choose a valid weather location.".into()),
        }
    }
}

pub(crate) fn require_panel(source: &WebviewWindow) -> Result<(), String> {
    if source.label() != "system" {
        return Err("Open the widget’s panel first.".into());
    }
    Ok(())
}

fn require_weather_popup(source: &WebviewWindow) -> Result<(), String> {
    if source.label() == "widget-popup" && source.state::<WidgetPopup>().weather_open() {
        Ok(())
    } else {
        Err("Open the Weather widget first.".into())
    }
}

async fn drawing_worker<T: Send + 'static>(
    app: AppHandle,
    source: WebviewWindow,
    work: impl FnOnce(&WidgetContentStore) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    require_panel(&source)?;
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<WidgetContentStore>();
        let _access = store.access.lock().map_err(|error| error.to_string())?;
        work(&store)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn list_drawings(app: AppHandle, source: WebviewWindow) -> Result<Vec<u32>, String> {
    drawing_worker(app, source, WidgetContentStore::drawing_ids).await
}

#[tauri::command]
pub async fn create_drawing(app: AppHandle, source: WebviewWindow) -> Result<u32, String> {
    drawing_worker(app, source, WidgetContentStore::create_drawing).await
}

#[tauri::command]
pub async fn read_drawing(
    app: AppHandle,
    source: WebviewWindow,
    id: u32,
) -> Result<Drawing, String> {
    drawing_worker(app, source, move |store| store.load_drawing(id)).await
}

#[tauri::command]
pub async fn save_drawing(
    app: AppHandle,
    source: WebviewWindow,
    id: u32,
    drawing: Drawing,
) -> Result<(), String> {
    drawing_worker(app, source, move |store| store.save_drawing(id, &drawing)).await
}

#[tauri::command]
pub async fn delete_drawing(app: AppHandle, source: WebviewWindow, id: u32) -> Result<(), String> {
    drawing_worker(app, source, move |store| store.delete_drawing(id)).await
}

fn choose_drawing_export(owner: usize, id: u32) -> windows::core::Result<Option<PathBuf>> {
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(w!("Save drawing as PNG"))?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("PNG image (*.png)"),
            pszSpec: w!("*.png"),
        }])?;
        dialog.SetDefaultExtension(w!("png"))?;
        dialog.SetFileName(&HSTRING::from(format!("Drawing {id}.png")))?;
        match dialog.Show(Some(HWND(owner as *mut _))) {
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED) => return Ok(None),
            result => result?,
        }
        let display_name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let name = OsString::from_wide(display_name.as_wide());
        CoTaskMemFree(Some(display_name.0.cast()));
        Ok(Some(PathBuf::from(name)))
    }
}

#[tauri::command]
pub async fn export_drawing(source: WebviewWindow, id: u32, image: String) -> Result<bool, String> {
    require_panel(&source)?;
    let owner = crate::desktop::handle(&source)? as usize;
    crate::system_widgets::shell_worker(move || {
        let payload = image
            .strip_prefix(PNG_PREFIX)
            .filter(|value| value.len() <= MAX_DRAWING_BYTES)
            .ok_or("Couldn't export the drawing as PNG.")?;
        let png = STANDARD
            .decode(payload)
            .ok()
            .filter(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
            .ok_or("Couldn't export the drawing as PNG.")?;
        let Some(path) = choose_drawing_export(owner, id).map_err(|error| error.to_string())?
        else {
            return Ok(false);
        };
        save_export(&path, &png).map_err(|error| format!("Couldn't save the PNG. {error}"))?;
        Ok(true)
    })
    .await
}

fn save_export(path: &Path, png: &[u8]) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(png)?;
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod drawing_tests {
    use super::*;

    #[test]
    fn deleting_the_only_imported_drawing_keeps_the_library_empty() {
        let directory = tempfile::tempdir().unwrap();
        let store = WidgetContentStore::new(directory.path().to_owned());
        save_json(&store.directory.join("drawing-pad.json"), &Drawing::default()).unwrap();
        assert_eq!(store.drawing_ids().unwrap(), [1]);
        store.delete_drawing(1).unwrap();
        assert!(store.save_drawing(1, &Drawing::default()).is_err());

        let reopened = WidgetContentStore::new(directory.path().to_owned());
        assert!(reopened.drawing_ids().unwrap().is_empty());
        assert_eq!(reopened.create_drawing().unwrap(), 2);
        assert_eq!(reopened.create_drawing().unwrap(), 3);
        reopened.delete_drawing(3).unwrap();
        assert_eq!(reopened.drawing_ids().unwrap(), [2]);
        assert_eq!(reopened.create_drawing().unwrap(), 4);
    }

    #[test]
    fn writes_an_export_to_a_new_or_existing_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Drawing 1.png");
        save_export(&path, b"initial contents").unwrap();
        save_export(&path, b"updated PNG bytes").unwrap();
        assert_eq!(fs::read(path).unwrap(), b"updated PNG bytes");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn imports_the_old_pad_once_and_keeps_drawings_independent() {
        let directory = tempfile::tempdir().unwrap();
        let store = WidgetContentStore::new(directory.path().to_owned());
        let legacy = Drawing {
            color: "#123456".into(),
            image: Some("data:image/png;base64,iVBORw0KGgo=".into()),
        };
        save_json(&store.directory.join("drawing-pad.json"), &legacy).unwrap();
        assert_eq!(store.drawing_ids().unwrap(), [1]);
        assert_eq!(store.load_drawing(1).unwrap().image, legacy.image);
        assert_eq!(store.create_drawing().unwrap(), 2);
        assert!(store.load_drawing(2).unwrap().image.is_none());
        assert_eq!(store.load_drawing(1).unwrap().color, legacy.color);
        store.save_drawing(2, &legacy).unwrap();
        store.save_drawing(1, &Drawing::default()).unwrap();

        let reopened = WidgetContentStore::new(directory.path().to_owned());
        assert_eq!(reopened.drawing_ids().unwrap(), [1, 2]);
        assert!(reopened.load_drawing(1).unwrap().image.is_none());
        assert_eq!(reopened.load_drawing(2).unwrap().image, legacy.image);
    }
}

#[test]
fn calendar_notes_survive_reopening_and_keep_leap_day_keys() {
    let directory = tempfile::tempdir().unwrap();
    let store = WidgetContentStore::new(directory.path().to_owned());
    let first = BTreeMap::from([
        ("2028-02-29".into(), "Bring the folder\nCall at noon".into()),
        ("2028-03-01".into(), "Finish the draft".into()),
    ]);
    store.write(&WidgetContent::CalendarNotes(first.clone())).unwrap();
    let reopened = WidgetContentStore::new(directory.path().to_owned());
    let mut notes: BTreeMap<String, String> = reopened.read(ContentKind::CalendarNotes).unwrap();
    assert_eq!(notes, first);
    notes.insert("2029-02-29".into(), "Invalid leap date".into());
    assert!(reopened.write(&WidgetContent::CalendarNotes(notes)).is_err());
    let mut saved = first;
    saved.remove("2028-02-29");
    reopened.write(&WidgetContent::CalendarNotes(saved.clone())).unwrap();
    assert_eq!(store.read::<BTreeMap<String, String>>(ContentKind::CalendarNotes).unwrap(), saved);
}

#[test]
fn migrates_calendar_notes_and_saves_timed_events_without_reviving_deleted_notes() {
    let directory = tempfile::tempdir().unwrap();
    let store = WidgetContentStore::new(directory.path().to_owned());
    let details = "Pack the bag\nMeet at the station".to_string();
    store.write(&WidgetContent::CalendarNotes(BTreeMap::from([("2028-02-29".into(), details.clone())]))).unwrap();
    let mut schedule = store.read_calendar_events().unwrap();
    let event = &mut schedule.events[0];
    assert_eq!(event.title, "Pack the bag");
    assert_eq!(event.details, details);
    assert_eq!(event.start, "2028-02-29");
    assert!(event.all_day);
    assert!(schedule.labels.iter().any(|label| Some(&label.id) == event.label_id.as_ref() && label.name == "Note"));
    event.all_day = false;
    event.start = "2028-02-29T09:00".into();
    event.end = "2028-02-29T08:00".into();
    assert!(store.write(&WidgetContent::CalendarEvents(schedule.clone())).is_err());
    schedule.events[0].end = "2028-02-29T10:00".into();
    store.write(&WidgetContent::CalendarEvents(schedule)).unwrap();
    assert_eq!(store.read_calendar_events().unwrap().events[0].end, "2028-02-29T10:00");
    store.write(&WidgetContent::CalendarEvents(CalendarSchedule::default())).unwrap();
    assert!(WidgetContentStore::new(directory.path().to_owned()).read_calendar_events().unwrap().events.is_empty());
}

#[test]
fn calendar_migrates_existing_labels_and_keeps_event_links_after_customization() {
    use serde_json::json;

    let directory = tempfile::tempdir().unwrap();
    let store = WidgetContentStore::new(directory.path().to_owned());
    let old_events = [("a", "Work", "sky"), ("b", "work", "sky"), ("c", "Work", "rose")].map(|(id, label, color)| {
        json!({ "id": id, "title": id, "label": label, "color": color, "start": "2028-02-29", "end": "2028-02-29", "allDay": true })
    });
    save_json(&store.directory.join(ContentKind::CalendarEvents.file()), &old_events).unwrap();
    let mut schedule = store.read_calendar_events().unwrap();
    assert_eq!(schedule.events[0].label_id, schedule.events[1].label_id);
    assert_ne!(schedule.events[0].label_id, schedule.events[2].label_id);
    let work = schedule.labels.iter_mut().find(|label| label.id == "preset-work").unwrap();
    work.name = "Office".into();
    work.color = CalendarColor::Mint;
    store.write(&WidgetContent::CalendarEvents(schedule)).unwrap();
    let mut reopened = store.read_calendar_events().unwrap();
    let label = reopened.labels.iter().find(|label| Some(&label.id) == reopened.events[0].label_id.as_ref()).unwrap();
    assert_eq!(label.name, "Office");
    assert!(label.color == CalendarColor::Mint);
    reopened.events[0].label_id = Some("missing".into());
    assert!(store.write(&WidgetContent::CalendarEvents(reopened)).is_err());
}

#[test]
fn saves_google_visibility_independently_of_existing_outlook_settings() {
    use serde_json::{from_value, json, Value};

    let directory = tempfile::tempdir().unwrap();
    let store = WidgetContentStore::new(directory.path().to_owned());
    let outlook = json!({"url": "https://outlook.office.com/owa/calendar/example/calendar.ics", "visible": true});
    let google = json!({"url": "https://calendar.google.com/calendar/ical/example/private-sample/basic.ics", "visible": false});

    save_json(&store.directory.join(ContentKind::OutlookCalendar.file()), &outlook).unwrap();
    store.write(&WidgetContent::GoogleCalendar(from_value(google.clone()).unwrap())).unwrap();
    assert!(store.write(&WidgetContent::GoogleCalendar(from_value(outlook.clone()).unwrap())).is_err());

    let reopened = WidgetContentStore::new(directory.path().to_owned());
    assert_eq!(reopened.read::<Value>(ContentKind::OutlookCalendar).unwrap(), outlook);
    assert_eq!(reopened.read::<Value>(ContentKind::GoogleCalendar).unwrap(), google);
}

#[tauri::command]
pub async fn read_widget_content(
    app: AppHandle,
    source: WebviewWindow,
    kind: ContentKind,
) -> Result<WidgetContent, String> {
    if matches!(kind, ContentKind::Weather) {
        require_weather_popup(&source)?;
    } else {
        require_panel(&source)?;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<WidgetContentStore>();
        match kind {
            ContentKind::QuickNote => store.read(kind).map(WidgetContent::QuickNote),
            ContentKind::Agenda => store.read(kind).map(WidgetContent::Agenda),
            ContentKind::CalendarNotes => store.read(kind).map(WidgetContent::CalendarNotes),
            ContentKind::CalendarEvents => store.read_calendar_events().map(WidgetContent::CalendarEvents),
            ContentKind::OutlookCalendar => store.read(kind).map(WidgetContent::OutlookCalendar),
            ContentKind::GoogleCalendar => store.read(kind).map(WidgetContent::GoogleCalendar),
            ContentKind::QuickTasks => store.read(kind).map(WidgetContent::QuickTasks),
            ContentKind::ColorPicker => store.read(kind).map(WidgetContent::ColorPicker),
            ContentKind::Weather => store.read(kind).map(WidgetContent::Weather),
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn write_widget_content(
    app: AppHandle,
    source: WebviewWindow,
    content: WidgetContent,
) -> Result<(), String> {
    if matches!(&content, WidgetContent::Weather(_)) {
        require_weather_popup(&source)?;
    } else {
        require_panel(&source)?;
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<WidgetContentStore>().write(&content)?;
        match content {
            WidgetContent::Agenda(events) => {
                let _ = app.emit_to("dock", "agenda-changed", &events);
                let _ = app.emit_to("folder", "agenda-changed", &events);
            }
            WidgetContent::QuickTasks(tasks) => {
                let _ = app.emit_to("dock", "quick-tasks-changed", &tasks);
                let _ = app.emit_to("folder", "quick-tasks-changed", &tasks);
            }
            WidgetContent::Weather(preferences) => {
                let _ = app.emit("weather-preferences-changed", &preferences);
            }
            _ => {}
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn read_agenda(
    app: AppHandle,
    source: WebviewWindow,
) -> Result<Vec<AgendaEvent>, String> {
    if !matches!(source.label(), "dock" | "folder") {
        return Err("The agenda widget is unavailable here.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<WidgetContentStore>().read(ContentKind::Agenda)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn read_quick_tasks(
    app: AppHandle,
    source: WebviewWindow,
) -> Result<Vec<QuickTask>, String> {
    if !matches!(source.label(), "dock" | "folder") {
        return Err("Quick Tasks is unavailable here.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<WidgetContentStore>()
            .read(ContentKind::QuickTasks)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn read_weather_preferences(
    app: AppHandle,
    source: WebviewWindow,
) -> Result<WeatherPreferences, String> {
    if !matches!(source.label(), "dock" | "folder" | "widget-popup") {
        return Err("Weather is unavailable here.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<WidgetContentStore>().read(ContentKind::Weather)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn open_weather_source(source: WebviewWindow) -> Result<(), String> {
    require_weather_popup(&source)?;
    tauri::async_runtime::spawn_blocking(|| {
        launch_file(Path::new("https://open-meteo.com/"), None)
            .then_some(())
            .ok_or_else(|| "Couldn’t open the weather data source.".into())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn open_agenda_link(
    app: AppHandle,
    source: WebviewWindow,
    id: String,
) -> Result<(), String> {
    require_panel(&source)?;
    tauri::async_runtime::spawn_blocking(move || {
        let entries: Vec<AgendaEvent> = app
            .state::<WidgetContentStore>()
            .read(ContentKind::Agenda)?;
        let link = entries
            .into_iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.link)
            .and_then(|link| web_link(&link))
            .ok_or("This event doesn’t have a web link.")?;
        launch_file(Path::new(link.as_str()), None)
            .then_some(())
            .ok_or_else(|| "Couldn’t open the event link.".into())
    })
    .await
    .map_err(|error| error.to_string())?
}
