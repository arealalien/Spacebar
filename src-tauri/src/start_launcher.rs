use crate::{
    apps::{launch_file, shell_item_icon},
    desktop,
    dock_config::DockStore,
    settings::StartMenuLayout,
    system_panel::{close_spacebar_start, SystemPanel},
    system_widgets::{press_keys, shell_worker, Com},
};
use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine};
use serde::{de::IntoDeserializer, Deserialize, Deserializer, Serialize};
use std::{
    cell::RefCell,
    collections::{hash_map::Entry, BTreeMap, HashMap, HashSet},
    ffi::OsString,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::PathBuf,
    process::Command,
    ptr::copy_nonoverlapping,
    slice,
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{
    async_runtime::Mutex as AsyncMutex, AppHandle, Emitter, Manager, State, WebviewWindow,
};
use windows::{
    core::{Interface, GUID, PCSTR, PWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, PROPERTYKEY, WPARAM},
        System::Com::{CoTaskMemAlloc, CoTaskMemFree, COINIT_APARTMENTTHREADED},
        UI::Shell::{
            BHID_EnumItems, BHID_SFUIObject, DefSubclassProc, FOLDERID_AppsFolder,
            FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures, GetWindowSubclass,
            IContextMenu, IContextMenu2, IContextMenu3, IEnumShellItems, ILGetSize, IShellItem,
            IShellItem2, RemoveWindowSubclass, SHCreateItemFromIDList, SHGetIDListFromObject,
            SHGetKnownFolderItem, SHGetKnownFolderPath, SetWindowSubclass, CMF_NORMAL,
            CMINVOKECOMMANDINFO, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
        },
        UI::WindowsAndMessaging::{
            CreatePopupMenu, DestroyMenu, GetMenuItemCount, TrackPopupMenuEx, HMENU, MFS_CHECKED,
            MFS_DISABLED, MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING,
            MIIM_SUBMENU, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DRAWITEM, WM_INITMENUPOPUP,
            WM_MEASUREITEM, WM_MENUCHAR,
        },
    },
};
use windows_sys::Win32::{
    System::{SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW},
    UI::{
        Input::KeyboardAndMouse::VK_LWIN,
        Shell::{
            ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_NOASYNC,
            SHELLEXECUTEINFOW,
        },
        WindowsAndMessaging::{GetMenuItemInfoW, MENUITEMINFOW, SW_SHOWNORMAL},
    },
};

#[derive(Clone, Serialize)]
pub(crate) struct StartApp {
    id: String,
    name: String,
    #[serde(rename = "favoriteKey")]
    favorite_key: String,
    #[serde(skip)]
    target: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct StartApps {
    catalog: Mutex<StartCatalog>,
    refresh: AsyncMutex<()>,
}

#[derive(Default)]
struct StartCatalog {
    apps: Option<(Instant, Vec<StartApp>)>,
    icons: HashMap<String, String>,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StartAppLayout {
    #[default]
    List,
    Grid,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct StartPreferences {
    pub(crate) app_layout: StartAppLayout,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    favorites: Vec<String>,
    #[serde(deserialize_with = "deserialize_widget_stack", skip_serializing_if = "Option::is_none")]
    widget_stack: Option<Vec<StartWidget>>,
    #[serde(deserialize_with = "deserialize_widget_stack", skip_serializing_if = "Option::is_none")]
    widget_grid: Option<Vec<StartWidget>>,
    #[serde(deserialize_with = "deserialize_widget_sizes", skip_serializing_if = "BTreeMap::is_empty")]
    widget_sizes: BTreeMap<StartWidget, StartWidgetSize>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    widget_slots: BTreeMap<u8, StartWidgetSlots>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spotify_artwork_style: Option<StartSpotifyArtworkStyle>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    clock_styles: BTreeMap<StartWidget, StartClockStyle>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    app_folders: Vec<StartAppFolder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shortcuts: Option<Vec<StartShortcut>>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StartWidget {
    Calendar,
    CalendarCompact,
    Spotify,
    SpotifyArtwork,
    QuickTasks,
    CountdownTimer,
    AppFolders,
    Clock,
    ClockHybrid,
    ClockSegment,
    ClockRoman,
}

impl StartWidget {
    fn is_clock(self) -> bool {
        matches!(self, Self::Clock | Self::ClockHybrid | Self::ClockSegment | Self::ClockRoman)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartClockStyle {
    finish: StartClockFinish,
    format: crate::widgets::ClockFormat,
    show_date: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum StartClockFinish {
    Glass,
    Spotify,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct StartSpotifyArtworkStyle {
    shape: SpotifyArtworkShape,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<SpotifyArtworkProgress>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum SpotifyArtworkShape {
    Square,
    Round,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum SpotifyArtworkProgress {
    Straight,
    Curved,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct StartWidgetSize {
    columns: u8,
    rows: u8,
}

const START_GRID_MAX_ROWS: u8 = 192;
const START_SLOTS_PER_COLUMN: u8 = 2;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct StartWidgetSlot {
    column: u8,
    row: u8,
}

type StartWidgetSlots = BTreeMap<StartWidget, StartWidgetSlot>;

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct StartGridResize {
    widget: StartWidget,
    size: StartWidgetSize,
}

impl StartWidgetSize {
    fn rows_per_column(widget: StartWidget) -> Option<u8> {
        match widget {
            StartWidget::CountdownTimer | StartWidget::Clock => Some(1),
            _ if widget.is_clock() => Some(2),
            _ => None,
        }
    }

    fn valid_for(self, widget: StartWidget) -> bool {
        if let Some(ratio) = Self::rows_per_column(widget) {
            return (1..=4).contains(&self.columns) && self.rows == ratio * self.columns;
        }
        let minimum_columns = if matches!(widget, StartWidget::Calendar | StartWidget::Spotify) { 2 } else { 1 };
        let minimum_rows = if widget == StartWidget::Calendar { 3 } else { 2 };
        (minimum_columns..=4).contains(&self.columns)
            && (minimum_rows..=8).contains(&self.rows)
    }

    fn footprint(widget: StartWidget, grid_columns: u8, saved: Option<Self>) -> Self {
        let ratio = Self::rows_per_column(widget);
        let single = ratio.is_some() || matches!(widget, StartWidget::QuickTasks | StartWidget::SpotifyArtwork);
        let default_rows = if widget == StartWidget::Calendar {
            if grid_columns == 8 { 4 } else { 3 }
        } else {
            2
        };
        let size = saved.unwrap_or(Self { columns: if single { 1 } else { 2 }, rows: default_rows });
        let columns = size.columns.min(grid_columns / START_SLOTS_PER_COLUMN);
        Self {
            columns: columns * START_SLOTS_PER_COLUMN,
            rows: ratio.map_or(size.rows, |ratio| columns * ratio),
        }
    }
}

fn deserialize_widget_sizes<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<StartWidget, StartWidgetSize>, D::Error> {
    let mut sizes = BTreeMap::<StartWidget, StartWidgetSize>::deserialize(deserializer)?;
    if let Some(timer) = sizes.get_mut(&StartWidget::CountdownTimer) {
        // Keep the saved width when upgrading a square timer to the horizontal tile.
        timer.rows = timer.columns;
    }
    Ok(sizes)
}

fn deserialize_widget_stack<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<StartWidget>>, D::Error> {
    Option::<Vec<String>>::deserialize(deserializer)?
        .map(|widgets| {
            widgets
                .into_iter()
                .filter(|widget| widget != "volume")
                .map(|widget| StartWidget::deserialize(widget.into_deserializer()))
                .collect()
        })
        .transpose()
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StartAppFolder {
    id: uuid::Uuid,
    name: String,
    app_keys: Vec<String>,
    #[serde(default)]
    design: StartFolderDesign,
    #[serde(default)]
    color: StartFolderColor,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StartFolderDesign {
    #[default]
    Folder,
    Grid,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StartFolderColor {
    #[default]
    Blue,
    Mint,
    Violet,
    Rose,
    Amber,
    Slate,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StartShortcut {
    WindowsSettings,
    SpacebarSettings,
    WidgetSettings,
    Files,
    Downloads,
    Documents,
    Pictures,
    TaskManager,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub(crate) enum StartLayoutEdit {
    MoveFavorite {
        key: String,
        anchor: String,
        before: bool,
    },
    AddWidget {
        widget: StartWidget,
        anchor: Option<StartWidget>,
        #[serde(default)]
        before: bool,
    },
    RemoveWidget {
        widget: StartWidget,
    },
    MoveWidget {
        widget: StartWidget,
        anchor: StartWidget,
        before: bool,
    },
    ResizeWidget {
        widget: StartWidget,
        size: StartWidgetSize,
    },
    ArrangeWidgetGrid {
        columns: u8,
        slots: StartWidgetSlots,
        resize: Option<StartGridResize>,
    },
    StyleSpotifyArtwork {
        style: StartSpotifyArtworkStyle,
    },
    StyleClock {
        widget: StartWidget,
        style: StartClockStyle,
    },
    CreateFolder {
        name: String,
    },
    RenameFolder {
        folder_id: uuid::Uuid,
        name: String,
    },
    StyleFolder {
        folder_id: uuid::Uuid,
        design: Option<StartFolderDesign>,
        color: Option<StartFolderColor>,
    },
    DeleteFolder {
        folder_id: uuid::Uuid,
    },
    AddShortcut {
        shortcut: StartShortcut,
    },
    RemoveShortcut {
        shortcut: StartShortcut,
    },
    MoveShortcut {
        shortcut: StartShortcut,
        anchor: StartShortcut,
        before: bool,
    },
}

fn move_relative<T: PartialEq>(entries: &mut Vec<T>, item: &T, anchor: &T, before: bool) {
    if item == anchor {
        return;
    }
    let Some(from) = entries.iter().position(|entry| entry == item) else {
        return;
    };
    let Some(to) = entries.iter().position(|entry| entry == anchor) else {
        return;
    };
    let destination = to + usize::from(!before) - usize::from(from < to);
    let item = entries.remove(from);
    entries.insert(destination, item);
}

impl StartPreferences {
    fn widgets(&mut self, layout: StartMenuLayout) -> &mut Vec<StartWidget> {
        match layout {
            StartMenuLayout::Compact => self
                .widget_stack
                .get_or_insert_with(|| vec![StartWidget::Calendar, StartWidget::Spotify]),
            StartMenuLayout::FullScreen => self.widget_grid.get_or_insert_with(|| {
                vec![
                    StartWidget::Calendar,
                    StartWidget::Spotify,
                    StartWidget::CountdownTimer,
                    StartWidget::QuickTasks,
                ]
            }),
        }
    }

    fn shortcuts(&mut self) -> &mut Vec<StartShortcut> {
        self.shortcuts.get_or_insert_with(|| {
            vec![StartShortcut::WindowsSettings, StartShortcut::SpacebarSettings, StartShortcut::Files]
        })
    }

    fn arrange_widget_grid(
        &mut self,
        columns: u8,
        slots: StartWidgetSlots,
        resize: Option<StartGridResize>,
    ) -> Result<(), String> {
        if !matches!(columns, 2 | 4 | 8) {
            return Err("That widget grid width is unavailable.".into());
        }
        if let Some(resize) = resize {
            if !slots.contains_key(&resize.widget) || !resize.size.valid_for(resize.widget) {
                return Err("That size doesn’t fit this widget.".into());
            }
        }
        let mut occupied = HashSet::new();
        for (&widget, &StartWidgetSlot { column, row }) in &slots {
            let size = resize.filter(|edit| edit.widget == widget).map(|edit| edit.size)
                .or_else(|| self.widget_sizes.get(&widget).copied());
            let span = StartWidgetSize::footprint(widget, columns, size);
            let right = column.saturating_add(span.columns);
            let bottom = row.saturating_add(span.rows);
            if span.columns == 0 || span.rows == 0 || right > columns || bottom > START_GRID_MAX_ROWS {
                return Err("Choose slots inside the widget grid.".into());
            }
            for y in row..bottom {
                for x in column..right {
                    if !occupied.insert((x, y)) {
                        return Err("Choose open slots for the widget.".into());
                    }
                }
            }
        }

        let widgets = self.widgets(StartMenuLayout::FullScreen);
        widgets.retain(|widget| slots.contains_key(widget));
        for &widget in slots.keys() {
            if !widgets.contains(&widget) {
                widgets.push(widget);
            }
        }
        self.widget_sizes.retain(|widget, _| slots.contains_key(widget));
        if let Some(resize) = resize {
            self.widget_sizes.insert(resize.widget, resize.size);
        }
        for layout in self.widget_slots.values_mut() {
            layout.retain(|widget, _| slots.contains_key(widget));
        }
        self.widget_slots.insert(columns, slots);
        Ok(())
    }

    fn folder_mut(&mut self, id: uuid::Uuid) -> Result<&mut StartAppFolder, String> {
        self.app_folders
            .iter_mut()
            .find(|folder| folder.id == id)
            .ok_or_else(|| "That folder no longer exists.".into())
    }

    fn validate_folder_name<'a>(
        &self,
        name: &'a str,
        renamed_folder: Option<uuid::Uuid>,
    ) -> Result<&'a str, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 48 {
            return Err("Enter a folder name between 1 and 48 characters.".into());
        }
        let folded = name.to_lowercase();
        if self
            .app_folders
            .iter()
            .any(|folder| Some(folder.id) != renamed_folder && folder.name.to_lowercase() == folded)
        {
            return Err("A folder with that name already exists.".into());
        }
        Ok(name)
    }

    fn apply(&mut self, edit: StartLayoutEdit, layout: StartMenuLayout) -> Result<(), String> {
        match edit {
            StartLayoutEdit::MoveFavorite { key, anchor, before } => {
                move_relative(&mut self.favorites, &key, &anchor, before);
            }
            StartLayoutEdit::AddWidget { widget, anchor, before } => {
                if widget == StartWidget::CalendarCompact && layout != StartMenuLayout::FullScreen {
                    return Err("Compact Calendar is available in full-screen Start.".into());
                }
                let widgets = self.widgets(layout);
                if !widgets.contains(&widget) {
                    let index = anchor
                        .and_then(|anchor| widgets.iter().position(|entry| *entry == anchor))
                        .map_or(widgets.len(), |index| index + usize::from(!before));
                    widgets.insert(index, widget);
                }
            }
            StartLayoutEdit::RemoveWidget { widget } => {
                self.widgets(layout).retain(|entry| *entry != widget);
                if layout == StartMenuLayout::FullScreen {
                    self.widget_sizes.remove(&widget);
                    for slots in self.widget_slots.values_mut() {
                        slots.remove(&widget);
                    }
                }
            }
            StartLayoutEdit::MoveWidget { widget, anchor, before } => {
                move_relative(self.widgets(layout), &widget, &anchor, before);
            }
            StartLayoutEdit::ResizeWidget { widget, size } => {
                if layout != StartMenuLayout::FullScreen || !self.widgets(layout).contains(&widget) {
                    return Err("Open the widget in full-screen Start to resize it.".into());
                }
                if !size.valid_for(widget) {
                    return Err("That size doesn’t fit this widget.".into());
                }
                self.widget_sizes.insert(widget, size);
            }
            StartLayoutEdit::ArrangeWidgetGrid { columns, slots, resize } => {
                if layout != StartMenuLayout::FullScreen {
                    return Err("Open full-screen Start to arrange widgets in the grid.".into());
                }
                self.arrange_widget_grid(columns, slots, resize)?;
            }
            StartLayoutEdit::StyleSpotifyArtwork { style } => {
                if !self.widgets(layout).contains(&StartWidget::SpotifyArtwork) {
                    return Err("Add Spotify Artwork to Start before changing its style.".into());
                }
                self.spotify_artwork_style = Some(style);
            }
            StartLayoutEdit::StyleClock { widget, style } => {
                if !widget.is_clock() || !self.widgets(layout).contains(&widget) {
                    return Err("Add the clock to Start before changing its options.".into());
                }
                self.clock_styles.insert(widget, style);
            }
            StartLayoutEdit::CreateFolder { name } => {
                let name = self.validate_folder_name(&name, None)?;
                self.app_folders.push(StartAppFolder {
                    id: uuid::Uuid::new_v4(),
                    name: name.into(),
                    app_keys: Vec::new(),
                    design: StartFolderDesign::default(),
                    color: StartFolderColor::default(),
                });
            }
            StartLayoutEdit::RenameFolder { folder_id, name } => {
                let name = self.validate_folder_name(&name, Some(folder_id))?;
                self.folder_mut(folder_id)?.name = name.into();
            }
            StartLayoutEdit::StyleFolder { folder_id, design, color } => {
                let folder = self.folder_mut(folder_id)?;
                if let Some(design) = design {
                    folder.design = design;
                }
                if let Some(color) = color {
                    folder.color = color;
                }
            }
            StartLayoutEdit::DeleteFolder { folder_id } => {
                self.app_folders.retain(|folder| folder.id != folder_id);
            }
            StartLayoutEdit::AddShortcut { shortcut } => {
                let shortcuts = self.shortcuts();
                if !shortcuts.contains(&shortcut) {
                    shortcuts.push(shortcut);
                }
            }
            StartLayoutEdit::RemoveShortcut { shortcut } => {
                self.shortcuts().retain(|entry| *entry != shortcut);
            }
            StartLayoutEdit::MoveShortcut { shortcut, anchor, before } => {
                move_relative(self.shortcuts(), &shortcut, &anchor, before);
            }
        }
        Ok(())
    }
}

fn start_is_open(source: &WebviewWindow) -> Result<(), String> {
    if source.label() == "system" && source.state::<SystemPanel>().start_active() {
        Ok(())
    } else {
        Err("Open Spacebar Start to use this action.".into())
    }
}

#[tauri::command]
pub fn read_start_preferences(
    source: WebviewWindow,
    store: State<'_, DockStore>,
) -> Result<StartPreferences, String> {
    start_is_open(&source)?;
    store.start_preferences()
}

#[tauri::command]
pub fn save_start_preferences(
    source: WebviewWindow,
    store: State<'_, DockStore>,
    preferences: StartPreferences,
) -> Result<StartPreferences, String> {
    start_is_open(&source)?;
    store.edit_start_preferences(|current| {
        current.app_layout = preferences.app_layout;
        Ok(())
    })
}

#[tauri::command]
pub fn set_start_favorite(
    source: WebviewWindow,
    store: State<'_, DockStore>,
    state: State<'_, StartApps>,
    id: String,
    favorite: bool,
) -> Result<StartPreferences, String> {
    start_is_open(&source)?;
    let key = start_app(&state, &id, |app| app.favorite_key.clone())?;
    store.edit_start_preferences(|preferences| {
        if favorite {
            if !preferences.favorites.contains(&key) {
                preferences.favorites.push(key);
            }
        } else {
            preferences.favorites.retain(|entry| entry != &key);
        }
        Ok(())
    })
}

#[tauri::command]
pub fn edit_start_layout(
    source: WebviewWindow,
    store: State<'_, DockStore>,
    edit: StartLayoutEdit,
) -> Result<StartPreferences, String> {
    start_is_open(&source)?;
    let layout = source
        .state::<SystemPanel>()
        .start_layout()
        .ok_or("Open Spacebar Start to edit its layout.")?;
    store.edit_start_preferences(|preferences| preferences.apply(edit, layout))
}

#[tauri::command]
pub fn set_start_folder_app(
    source: WebviewWindow,
    store: State<'_, DockStore>,
    state: State<'_, StartApps>,
    folder_id: uuid::Uuid,
    id: String,
    included: bool,
) -> Result<StartPreferences, String> {
    start_is_open(&source)?;
    let key = start_app(&state, &id, |app| app.favorite_key.clone())?;
    store.edit_start_preferences(|preferences| {
        let folder = preferences.folder_mut(folder_id)?;
        if included {
            if !folder.app_keys.contains(&key) {
                folder.app_keys.push(key);
            }
        } else {
            folder.app_keys.retain(|entry| entry != &key);
        }
        Ok(())
    })
}

#[test]
fn start_layout_edits_preserve_order_and_an_empty_widget_stack() {
    use serde_json::{from_value, json, to_value};

    let mut preferences: StartPreferences = from_value(json!({
        "favorites": ["a", "hidden", "c"]
    })).unwrap();

    for edit in [
        json!({"type": "move-favorite", "key": "c", "anchor": "a", "before": true}),
        json!({"type": "move-favorite", "key": "a", "anchor": "hidden", "before": false}),
        json!({"type": "remove-widget", "widget": "calendar"}),
        json!({"type": "remove-widget", "widget": "spotify"}),
    ] {
        preferences.apply(from_value(edit).unwrap(), StartMenuLayout::Compact).unwrap();
    }
    let saved = to_value(&preferences).unwrap();
    assert_eq!(saved["favorites"], json!(["c", "hidden", "a"]));
    assert_eq!(saved["widgetStack"], json!([]));

    let mut preferences: StartPreferences = from_value(saved).unwrap();
    for edit in [
        json!({"type": "add-widget", "widget": "app-folders"}),
        json!({"type": "add-widget", "widget": "spotify"}),
        json!({"type": "move-widget", "widget": "spotify", "anchor": "app-folders", "before": true}),
        json!({"type": "create-folder", "name": " Work "}),
        json!({"type": "remove-widget", "widget": "app-folders"}),
        json!({"type": "add-widget", "widget": "app-folders"}),
    ] {
        preferences.apply(from_value(edit).unwrap(), StartMenuLayout::Compact).unwrap();
    }
    let saved = to_value(&preferences).unwrap();
    assert_eq!(saved["widgetStack"], json!(["spotify", "app-folders"]));
    assert_eq!(saved["appFolders"][0]["name"], "Work");
    assert!(preferences.apply(from_value(json!({"type": "create-folder", "name": "work"})).unwrap(), StartMenuLayout::Compact).is_err());
    preferences.apply(from_value(json!({"type": "delete-folder", "folderId": saved["appFolders"][0]["id"]})).unwrap(), StartMenuLayout::Compact).unwrap();
    assert!(preferences.app_folders.is_empty());
}

#[test]
fn persists_full_screen_widget_sizes_and_upgrades_square_timers() {
    use serde_json::{from_value, json, to_value};

    let mut preferences = StartPreferences::default();
    let resize = |widget, columns, rows| from_value(json!({
        "type": "resize-widget", "widget": widget, "size": { "columns": columns, "rows": rows }
    })).unwrap();
    assert!(preferences.apply(resize("countdown-timer", 2, 4), StartMenuLayout::FullScreen).is_err());
    assert!(preferences.apply(resize("calendar", 2, 5), StartMenuLayout::Compact).is_err());
    assert!(preferences.apply(resize("spotify", 1, 2), StartMenuLayout::FullScreen).is_err());
    preferences.apply(resize("countdown-timer", 1, 1), StartMenuLayout::FullScreen).unwrap();
    preferences.apply(resize("countdown-timer", 2, 2), StartMenuLayout::FullScreen).unwrap();
    preferences.apply(resize("spotify", 3, 2), StartMenuLayout::FullScreen).unwrap();
    let saved = to_value(&preferences).unwrap();
    assert_eq!(saved["widgetSizes"]["countdown-timer"], json!({ "columns": 2, "rows": 2 }));
    assert_eq!(saved["widgetSizes"]["spotify"], json!({ "columns": 3, "rows": 2 }));
    let mut old = saved.clone();
    old["widgetSizes"]["countdown-timer"]["rows"] = json!(4);
    let loaded: StartPreferences = from_value(old).unwrap();
    assert_eq!(to_value(loaded).unwrap(), saved);
}

#[test]
fn start_clocks_keep_independent_styles_and_proportional_sizes() {
    use serde_json::{from_value, json, to_value};

    let mut preferences = StartPreferences::default();
    let style = json!({"finish": "spotify", "format": "12h", "showDate": false});
    let edit = |widget| from_value(json!({"type": "style-clock", "widget": widget, "style": style})).unwrap();
    assert!(preferences.apply(edit("calendar"), StartMenuLayout::FullScreen).is_err());
    assert!(preferences.apply(edit("clock-hybrid"), StartMenuLayout::FullScreen).is_err());
    for (widget, layout) in [("clock-hybrid", StartMenuLayout::FullScreen), ("clock-roman", StartMenuLayout::Compact)] {
        preferences.apply(from_value(json!({"type": "add-widget", "widget": widget})).unwrap(), layout).unwrap();
        preferences.apply(edit(widget), layout).unwrap();
    }
    let plain_style = json!({"finish": "glass", "format": "24h", "showDate": true});
    for layout in [StartMenuLayout::FullScreen, StartMenuLayout::Compact] {
        preferences.apply(from_value(json!({"type": "add-widget", "widget": "clock"})).unwrap(), layout).unwrap();
        preferences.apply(from_value(json!({"type": "style-clock", "widget": "clock", "style": plain_style})).unwrap(), layout).unwrap();
    }
    let resize = |widget, rows| from_value(json!({"type": "resize-widget", "widget": widget, "size": {"columns": 2, "rows": rows}})).unwrap();
    assert!(preferences.apply(resize("clock-hybrid", 3), StartMenuLayout::FullScreen).is_err());
    assert!(preferences.apply(resize("clock", 4), StartMenuLayout::FullScreen).is_err());
    preferences.apply(resize("clock-hybrid", 4), StartMenuLayout::FullScreen).unwrap();
    preferences.apply(resize("clock", 2), StartMenuLayout::FullScreen).unwrap();
    let saved = to_value(&preferences).unwrap();
    assert_eq!(saved["clockStyles"], json!({"clock": plain_style, "clock-hybrid": style, "clock-roman": style}));
    assert_eq!(saved["widgetSizes"]["clock"], json!({"columns": 2, "rows": 2}));
    assert_eq!(saved["widgetSizes"]["clock-hybrid"], json!({"columns": 2, "rows": 4}));
    let reloaded: StartPreferences = from_value(saved.clone()).unwrap();
    assert_eq!(to_value(reloaded).unwrap(), saved);
}

#[test]
fn saves_spotify_artwork_style_and_sizes_alongside_the_original_player() {
    use serde_json::{from_value, json, to_value};

    let mut preferences = StartPreferences::default();
    for edit in [
        json!({"type": "add-widget", "widget": "spotify-artwork"}),
        json!({"type": "resize-widget", "widget": "spotify-artwork", "size": {"columns": 1, "rows": 4}}),
        json!({"type": "style-spotify-artwork", "style": {"shape": "round", "progress": "straight"}}),
    ] {
        preferences.apply(from_value(edit).unwrap(), StartMenuLayout::FullScreen).unwrap();
    }
    let saved = to_value(&preferences).unwrap();
    assert_eq!(saved["widgetGrid"], json!(["calendar", "spotify", "countdown-timer", "quick-tasks", "spotify-artwork"]));
    assert_eq!(saved["widgetSizes"]["spotify-artwork"], json!({"columns": 1, "rows": 4}));
    assert_eq!(saved["spotifyArtworkStyle"], json!({"shape": "round", "progress": "straight"}));
    let loaded: StartPreferences = from_value(saved.clone()).unwrap();
    assert_eq!(to_value(loaded).unwrap(), saved);
}

#[test]
fn editing_the_full_screen_widget_grid_preserves_the_compact_stack() {
    use serde_json::{from_value, json, to_value};

    let mut preferences: StartPreferences = from_value(json!({
        "widgetStack": ["spotify", "app-folders"],
        "favorites": ["app:editor"],
    })).unwrap();
    let compact_calendar = json!({"type": "add-widget", "widget": "calendar-compact", "anchor": "calendar", "before": false});
    assert!(preferences.apply(from_value(compact_calendar.clone()).unwrap(), StartMenuLayout::Compact).is_err());
    for edit in [
        json!({"type": "remove-widget", "widget": "spotify"}),
        json!({"type": "move-widget", "widget": "quick-tasks", "anchor": "calendar", "before": true}),
        json!({"type": "add-widget", "widget": "app-folders", "anchor": "calendar", "before": false}),
        compact_calendar,
        json!({"type": "resize-widget", "widget": "calendar-compact", "size": {"columns": 1, "rows": 2}}),
    ] {
        preferences.apply(from_value(edit).unwrap(), StartMenuLayout::FullScreen).unwrap();
    }
    let saved = to_value(&preferences).unwrap();
    let loaded: StartPreferences = from_value(saved.clone()).unwrap();
    assert_eq!(to_value(&loaded).unwrap(), saved);
    assert_eq!(saved["widgetStack"], json!(["spotify", "app-folders"]));
    assert_eq!(saved["widgetGrid"], json!(["quick-tasks", "calendar", "calendar-compact", "app-folders", "countdown-timer"]));
    assert_eq!(saved["widgetSizes"]["calendar-compact"], json!({"columns": 1, "rows": 2}));
    assert_eq!(saved["favorites"], json!(["app:editor"]));
}

#[test]
fn saves_open_slots_and_resizes_without_overlapping_other_widgets() {
    use serde_json::{from_value, json, to_value};

    let mut preferences: StartPreferences = from_value(json!({
        "widgetStack": ["spotify", "app-folders"],
        "widgetGrid": ["calendar", "countdown-timer"]
    })).unwrap();
    let arrange = |columns, slots, resize| from_value(json!({
        "type": "arrange-widget-grid", "columns": columns, "slots": slots, "resize": resize
    })).unwrap();
    let mut wide = json!({
        "calendar": { "column": 0, "row": 1 },
        "countdown-timer": { "column": 6, "row": 0 },
        "clock-hybrid": { "column": 5, "row": 3 }
    });
    assert!(preferences.apply(arrange(8, wide.clone(), None), StartMenuLayout::Compact).is_err());
    preferences.apply(arrange(8, wide.clone(), None), StartMenuLayout::FullScreen).unwrap();
    let original = to_value(&preferences).unwrap();
    let mut collision = wide.clone();
    collision["clock-hybrid"] = json!({ "column": 3, "row": 2 });
    assert!(preferences.apply(arrange(8, collision, None), StartMenuLayout::FullScreen).is_err());
    let resize = json!({ "widget": "countdown-timer", "size": { "columns": 2, "rows": 2 } });
    assert!(preferences.apply(arrange(8, wide.clone(), Some(resize.clone())), StartMenuLayout::FullScreen).is_err());
    assert_eq!(to_value(&preferences).unwrap(), original);

    wide["countdown-timer"] = json!({ "column": 4, "row": 0 });
    preferences.apply(arrange(8, wide.clone(), Some(resize)), StartMenuLayout::FullScreen).unwrap();
    let narrow = json!({
        "calendar": { "column": 0, "row": 0 },
        "countdown-timer": { "column": 0, "row": 5 },
        "clock-hybrid": { "column": 2, "row": 8 }
    });
    preferences.apply(arrange(4, narrow.clone(), None), StartMenuLayout::FullScreen).unwrap();
    let saved = to_value(&preferences).unwrap();
    assert_eq!(saved["widgetSlots"]["8"], wide);
    assert_eq!(saved["widgetSlots"]["4"], narrow);
    assert_eq!(saved["widgetGrid"], json!(["calendar", "countdown-timer", "clock-hybrid"]));
    assert_eq!(saved["widgetStack"], json!(["spotify", "app-folders"]));
    assert_eq!(saved["widgetSizes"]["countdown-timer"], json!({ "columns": 2, "rows": 2 }));

    let mut reloaded: StartPreferences = from_value(saved.clone()).unwrap();
    assert_eq!(to_value(&reloaded).unwrap(), saved);
    wide.as_object_mut().unwrap().remove("countdown-timer");
    reloaded.apply(arrange(8, wide.clone(), None), StartMenuLayout::FullScreen).unwrap();
    let removed = to_value(&reloaded).unwrap();
    assert_eq!(removed["widgetSlots"]["8"], wide);
    assert!(removed["widgetSlots"]["4"].get("countdown-timer").is_none());
    assert!(removed.get("widgetSizes").is_none());
}

#[test]
fn removes_audio_output_from_saved_start_widget_stacks() {
    use serde_json::{from_value, json, to_value};

    for (before, after) in [
        (json!(["spotify", "volume", "calendar"]), json!(["spotify", "calendar"])),
        (json!(["volume"]), json!([])),
    ] {
        let preferences: StartPreferences = from_value(json!({"widgetStack": before})).unwrap();
        assert_eq!(to_value(preferences).unwrap()["widgetStack"], after);
    }
}

#[test]
fn start_layout_saves_widget_insertion_folder_styles_and_shortcut_order() {
    use serde_json::{from_value, json, to_value};

    let folder_id = uuid::Uuid::new_v4();
    let mut preferences: StartPreferences = from_value(json!({
        "appFolders": [{"id": folder_id, "name": "Work", "appKeys": ["app:editor"]}],
    }))
    .unwrap();

    for edit in [
        json!({"type": "add-widget", "widget": "app-folders", "anchor": "spotify", "before": true}),
        json!({"type": "add-widget", "widget": "quick-tasks", "anchor": "spotify", "before": false}),
        json!({"type": "add-widget", "widget": "countdown-timer", "anchor": "calendar", "before": true}),
        json!({"type": "style-folder", "folderId": folder_id, "color": "mint"}),
        json!({"type": "style-folder", "folderId": folder_id, "design": "grid"}),
        json!({"type": "rename-folder", "folderId": folder_id, "name": " Office "}),
        json!({"type": "rename-folder", "folderId": folder_id, "name": "office"}),
        json!({"type": "create-folder", "name": "Personal"}),
        json!({"type": "remove-shortcut", "shortcut": "windows-settings"}),
        json!({"type": "add-shortcut", "shortcut": "widget-settings"}),
        json!({"type": "move-shortcut", "shortcut": "widget-settings", "anchor": "spacebar-settings", "before": true}),
    ] {
        preferences.apply(from_value(edit).unwrap(), StartMenuLayout::Compact).unwrap();
    }
    for name in [" PERSONAL ", "  "] {
        let edit = from_value(json!({"type": "rename-folder", "folderId": folder_id, "name": name})).unwrap();
        assert!(preferences.apply(edit, StartMenuLayout::Compact).is_err());
    }
    let saved = to_value(&preferences).unwrap();
    assert_eq!(saved["widgetStack"], json!(["countdown-timer", "calendar", "app-folders", "spotify", "quick-tasks"]));
    assert_eq!(saved["shortcuts"], json!(["widget-settings", "spacebar-settings", "files"]));
    assert_eq!(saved["appFolders"][0], json!({
        "id": folder_id, "name": "office", "appKeys": ["app:editor"], "design": "grid", "color": "mint",
    }));

    let mut preferences: StartPreferences = from_value(saved).unwrap();
    for shortcut in ["widget-settings", "spacebar-settings", "files"] {
        let edit = from_value(json!({"type": "remove-shortcut", "shortcut": shortcut})).unwrap();
        preferences.apply(edit, StartMenuLayout::Compact).unwrap();
    }
    assert_eq!(to_value(preferences).unwrap()["shortcuts"], json!([]));
}

fn shell_text(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    let value = unsafe { text.to_string() };
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    value.ok().filter(|text| !text.trim().is_empty())
}

fn favorite_key(item: &IShellItem, id: &str) -> String {
    const APP_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid: 5,
    };
    unsafe {
        item.cast::<IShellItem2>()
            .and_then(|item| item.GetString(&APP_ID))
            .ok()
            .and_then(shell_text)
            .map(|key| format!("app:{}", key.to_lowercase()))
            .or_else(|| {
                item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)
                    .ok()
                    .and_then(shell_text)
                    .map(|key| format!("shell:{}", key.to_lowercase()))
            })
            .unwrap_or_else(|| format!("item:{id}"))
    }
}

fn shell_app(item: &IShellItem, name: String) -> Option<StartApp> {
    unsafe {
        let pidl = SHGetIDListFromObject(item).ok()?;
        if pidl.is_null() {
            return None;
        }
        let size = ILGetSize(Some(pidl)) as usize;
        let app = (size > 2).then(|| {
            let target = slice::from_raw_parts(pidl.cast(), size).to_vec();
            let id = STANDARD_NO_PAD.encode(&target);
            StartApp {
                favorite_key: favorite_key(item, &id),
                id,
                name,
                target,
            }
        });
        CoTaskMemFree(Some(pidl.cast()));
        app
    }
}

fn installed_apps() -> Result<Vec<StartApp>, String> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
            .map_err(|error| error.to_string())?;
        let entries: IEnumShellItems = folder
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|error| error.to_string())?;
        let mut apps = Vec::new();
        let mut seen = HashSet::new();
        loop {
            let mut next = [None];
            entries
                .Next(&mut next, None)
                .map_err(|error| error.to_string())?;
            let [Some(item)] = next else { break };
            if let Some(app) = item
                .GetDisplayName(SIGDN_NORMALDISPLAY)
                .ok()
                .and_then(shell_text)
                .and_then(|name| shell_app(&item, name))
            {
                if seen.insert(app.id.clone()) {
                    apps.push(app);
                }
            }
        }
        Ok(apps)
    }
}

#[tauri::command]
pub async fn read_start_apps(
    app: AppHandle,
    source: WebviewWindow,
    state: State<'_, StartApps>,
) -> Result<Vec<StartApp>, String> {
    start_is_open(&source)?;
    let cached = state
        .catalog
        .lock()
        .map_err(|error| error.to_string())?
        .apps
        .clone();
    if let Some((read, apps)) = cached {
        if read.elapsed() >= Duration::from_secs(30) {
            warm_start_apps(app);
        }
        return Ok(apps);
    }
    refresh_start_apps(&app).await
}

pub(crate) fn warm_start_apps(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let _ = refresh_start_apps(&app).await;
    });
}

async fn refresh_start_apps(app: &AppHandle) -> Result<Vec<StartApp>, String> {
    let state = app.state::<StartApps>();
    let _refresh = state.refresh.lock().await;
    if let Some((_, apps)) = state
        .catalog
        .lock()
        .map_err(|error| error.to_string())?
        .apps
        .as_ref()
        .filter(|(read, _)| read.elapsed() < Duration::from_secs(30))
    {
        return Ok(apps.clone());
    }
    let apps = shell_worker(installed_apps).await?;
    {
        let mut catalog = state.catalog.lock().map_err(|error| error.to_string())?;
        let ids: HashSet<_> = apps.iter().map(|app| app.id.as_str()).collect();
        catalog.icons.retain(|id, _| ids.contains(id.as_str()));
        catalog.apps = Some((Instant::now(), apps.clone()));
    }
    let _ = app.emit_to("system", "start-apps-changed", &apps);
    Ok(apps)
}

#[tauri::command]
pub async fn read_start_icons(
    source: WebviewWindow,
    state: State<'_, StartApps>,
    ids: Vec<String>,
) -> Result<HashMap<String, Option<String>>, String> {
    start_is_open(&source)?;
    let mut cached = HashMap::new();
    let mut missing = Vec::new();
    {
        let catalog = state.catalog.lock().map_err(|error| error.to_string())?;
        for id in ids.into_iter().take(24) {
            if let Some(icon) = catalog.icons.get(&id) {
                cached.insert(id, Some(icon.clone()));
            } else if let Some(app) = catalog
                .apps
                .as_ref()
                .and_then(|(_, apps)| apps.iter().find(|app| app.id == id))
            {
                missing.push((id, app.target.clone()));
            }
        }
    }
    if !missing.is_empty() {
        let loaded = shell_worker(move || {
            Ok(missing
                .into_iter()
                .map(|(id, target)| {
                    let icon = unsafe { shell_item_icon(target.as_ptr().cast()) };
                    (id, icon)
                })
                .collect::<HashMap<_, _>>())
        })
        .await?;
        let mut catalog = state.catalog.lock().map_err(|error| error.to_string())?;
        for (id, icon) in loaded {
            let icon = match catalog.icons.entry(id.clone()) {
                Entry::Occupied(entry) => Some(entry.get().clone()),
                Entry::Vacant(entry) => icon.map(|icon| entry.insert(icon).clone()),
            };
            cached.insert(id, icon);
        }
    }
    Ok(cached)
}

#[tauri::command]
pub async fn refresh_start_app_icon(
    source: WebviewWindow,
    state: State<'_, StartApps>,
    id: String,
) -> Result<String, String> {
    start_is_open(&source)?;
    let target = start_target(&state, &id)?;
    let icon = shell_worker(move || {
        unsafe { shell_item_icon(target.as_ptr().cast()) }
            .ok_or_else(|| "Windows couldn’t load this app’s icon.".into())
    })
    .await?;
    state
        .catalog
        .lock()
        .map_err(|error| error.to_string())?
        .icons
        .insert(id, icon.clone());
    Ok(icon)
}

fn launch_shell_app(target: &[u8]) -> Result<(), String> {
    unsafe {
        let item = CoTaskMemAlloc(target.len());
        if item.is_null() {
            return Err("Couldn’t allocate the Windows app identifier.".into());
        }
        copy_nonoverlapping(target.as_ptr(), item.cast(), target.len());
        let mut command = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_IDLIST | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            lpIDList: item,
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        let launched = ShellExecuteExW(&mut command) != 0;
        CoTaskMemFree(Some(item));
        launched
            .then_some(())
            .ok_or_else(|| "Windows couldn’t open this app.".into())
    }
}

#[tauri::command]
pub async fn launch_start_app(
    app: AppHandle,
    source: WebviewWindow,
    state: State<'_, StartApps>,
    id: String,
) -> Result<(), String> {
    start_is_open(&source)?;
    let target = start_target(&state, &id)?;
    shell_worker(move || launch_shell_app(&target)).await?;
    close_spacebar_start(&app);
    Ok(())
}

fn start_target(state: &StartApps, id: &str) -> Result<Vec<u8>, String> {
    start_app(state, id, |app| app.target.clone())
}

fn start_app<T>(
    state: &StartApps,
    id: &str,
    value: impl FnOnce(&StartApp) -> T,
) -> Result<T, String> {
    state
        .catalog
        .lock()
        .map_err(|error| error.to_string())?
        .apps
        .as_ref()
        .and_then(|(_, apps)| apps.iter().find(|app| app.id == id))
        .map(value)
        .ok_or_else(|| "This app is no longer in the Start menu.".into())
}

struct ShellMenu(HMENU);

impl Drop for ShellMenu {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

const MENU_SUBCLASS: usize = 0x53424150;
const FIRST_SHELL_COMMAND: u32 = 1;
const LAST_SHELL_COMMAND: u32 = 0x7fff;

struct ShellMenuMessages {
    extended: Option<IContextMenu3>,
    legacy: Option<IContextMenu2>,
}

impl ShellMenuMessages {
    fn new(commands: &IContextMenu) -> Self {
        Self {
            extended: commands.cast().ok(),
            legacy: commands.cast().ok(),
        }
    }

    unsafe fn forward(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let mut result = LRESULT(isize::from(matches!(message, WM_DRAWITEM | WM_MEASUREITEM)));
        if let Some(menu) = &self.extended {
            menu.HandleMenuMsg2(message, wparam, lparam, Some(&mut result))
                .ok()?;
        } else if message != WM_MENUCHAR {
            self.legacy
                .as_ref()?
                .HandleMenuMsg(message, wparam, lparam)
                .ok()?;
        } else {
            return None;
        }
        Some(result)
    }
}

unsafe extern "system" fn forward_shell_menu(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    if matches!(
        message,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) {
        let handler = &*(data as *const ShellMenuMessages);
        if let Some(result) = handler.forward(message, wparam, lparam) {
            return result;
        }
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}

fn query_shell_menu(target: &[u8]) -> windows::core::Result<(IContextMenu, ShellMenu)> {
    unsafe {
        let commands = shell_commands(target)?;
        let menu = ShellMenu(CreatePopupMenu()?);
        commands
            .QueryContextMenu(
                menu.0,
                0,
                FIRST_SHELL_COMMAND,
                LAST_SHELL_COMMAND,
                CMF_NORMAL,
            )
            .ok()?;
        Ok((commands, menu))
    }
}

fn invoke_shell_command(
    commands: &IContextMenu,
    owner: HWND,
    choice: u32,
) -> windows::core::Result<()> {
    unsafe {
        commands.InvokeCommand(&CMINVOKECOMMANDINFO {
            cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
            hwnd: owner,
            lpVerb: PCSTR((choice - FIRST_SHELL_COMMAND) as usize as *const u8),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        })
    }
}

fn show_shell_menu(target: &[u8], owner: HWND, x: i32, y: i32) -> windows::core::Result<bool> {
    let _com = Com::enter(COINIT_APARTMENTTHREADED)?;
    unsafe {
        let mut existing = 0;
        if GetWindowSubclass(
            owner,
            Some(forward_shell_menu),
            MENU_SUBCLASS,
            Some(&mut existing),
        )
        .as_bool()
        {
            return Ok(false);
        }
        let (commands, menu) = query_shell_menu(target)?;
        if GetMenuItemCount(Some(menu.0)) <= 0 {
            return Ok(false);
        }
        let messages = ShellMenuMessages::new(&commands);
        if !SetWindowSubclass(
            owner,
            Some(forward_shell_menu),
            MENU_SUBCLASS,
            (&messages as *const ShellMenuMessages) as usize,
        )
        .as_bool()
        {
            return Err(windows::core::Error::from_win32());
        }
        let choice = TrackPopupMenuEx(
            menu.0,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            x,
            y,
            owner,
            None,
        )
        .0 as u32;
        let _ = RemoveWindowSubclass(owner, Some(forward_shell_menu), MENU_SUBCLASS);
        if choice < FIRST_SHELL_COMMAND {
            return Ok(false);
        }
        invoke_shell_command(&commands, owner, choice)?;
        Ok(true)
    }
}

fn shell_commands(target: &[u8]) -> windows::core::Result<IContextMenu> {
    unsafe {
        let item: IShellItem = SHCreateItemFromIDList(target.as_ptr().cast())?;
        item.BindToHandler(None, &BHID_SFUIObject)
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum StartMenuItem {
    Separator,
    Command {
        label: String,
        id: u32,
        disabled: bool,
        checked: bool,
    },
    Submenu {
        label: String,
        items: Vec<StartMenuItem>,
        disabled: bool,
    },
}

#[derive(Serialize)]
pub(crate) struct StartAppMenu {
    session: u32,
    items: Vec<StartMenuItem>,
}

struct StartMenuSession {
    session: u32,
    ids: HashSet<u32>,
    _menu: ShellMenu,
    commands: IContextMenu,
    _com: Com,
}

static NEXT_MENU_SESSION: AtomicU32 = AtomicU32::new(1);
thread_local! {
    static START_MENU_SESSION: RefCell<Option<StartMenuSession>> = const { RefCell::new(None) };
}

fn menu_label(raw: &str) -> String {
    let mut chars = raw
        .split('\t')
        .next()
        .unwrap_or_default()
        .chars()
        .peekable();
    let mut label = String::new();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            label.push(ch);
        } else if chars.next_if_eq(&'&').is_some() {
            label.push('&');
        }
    }
    label.trim().to_owned()
}

fn read_shell_menu(
    menu: HMENU,
    messages: &ShellMenuMessages,
    ids: &mut HashSet<u32>,
    depth: u8,
) -> Vec<StartMenuItem> {
    let mut entries = Vec::new();
    for position in 0..unsafe { GetMenuItemCount(Some(menu)) }.clamp(0, 96) as u32 {
        let mut text = [0_u16; 512];
        let mut info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: (MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU).0,
            dwTypeData: text.as_mut_ptr(),
            cch: text.len() as u32,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(menu.0, position, 1, &mut info) } == 0 {
            continue;
        }
        if info.fType & MFT_SEPARATOR.0 != 0 {
            if matches!(
                entries.last(),
                Some(StartMenuItem::Command { .. } | StartMenuItem::Submenu { .. })
            ) {
                entries.push(StartMenuItem::Separator);
            }
            continue;
        }
        let label = menu_label(&String::from_utf16_lossy(
            &text[..(info.cch as usize).min(text.len())],
        ));
        if label.is_empty() {
            continue;
        }
        let disabled = info.fState & MFS_DISABLED.0 != 0;
        if !info.hSubMenu.is_null() {
            if depth < 3 && !disabled {
                unsafe {
                    messages.forward(
                        WM_INITMENUPOPUP,
                        WPARAM(info.hSubMenu as usize),
                        LPARAM(position as isize),
                    )
                };
                let items = read_shell_menu(HMENU(info.hSubMenu), messages, ids, depth + 1);
                if !items.is_empty() {
                    entries.push(StartMenuItem::Submenu {
                        label,
                        items,
                        disabled: false,
                    });
                }
            } else if disabled {
                entries.push(StartMenuItem::Submenu {
                    label,
                    items: Vec::new(),
                    disabled: true,
                });
            }
        } else if (FIRST_SHELL_COMMAND..LAST_SHELL_COMMAND).contains(&info.wID) {
            if !disabled {
                ids.insert(info.wID);
            }
            entries.push(StartMenuItem::Command {
                label,
                id: info.wID,
                disabled,
                checked: info.fState & MFS_CHECKED.0 != 0,
            });
        }
    }
    if matches!(entries.last(), Some(StartMenuItem::Separator)) {
        entries.pop();
    }
    entries
}

async fn on_start_thread<T: Send + 'static>(
    app: &AppHandle,
    source: WebviewWindow,
    work: impl FnOnce(&WebviewWindow) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (send, mut result) = tauri::async_runtime::channel(1);
    app.run_on_main_thread(move || {
        let _ = send.try_send(start_is_open(&source).and_then(|()| work(&source)));
    })
    .map_err(|error| error.to_string())?;
    result
        .recv()
        .await
        .ok_or_else(|| "Windows closed the app menu.".to_string())?
}

#[tauri::command]
pub async fn read_start_app_menu(
    app: AppHandle,
    source: WebviewWindow,
    state: State<'_, StartApps>,
    id: String,
) -> Result<StartAppMenu, String> {
    start_is_open(&source)?;
    let target = start_target(&state, &id)?;
    on_start_thread(&app, source, move |_| {
        let com = Com::enter(COINIT_APARTMENTTHREADED).map_err(|error| error.to_string())?;
        let (commands, menu) = query_shell_menu(&target).map_err(|error| error.to_string())?;
        let mut ids = HashSet::new();
        let items = read_shell_menu(menu.0, &ShellMenuMessages::new(&commands), &mut ids, 0);
        let session = NEXT_MENU_SESSION.fetch_add(1, Ordering::Relaxed);
        START_MENU_SESSION.replace(Some(StartMenuSession {
            session,
            ids,
            commands,
            _menu: menu,
            _com: com,
        }));
        Ok(StartAppMenu { session, items })
    })
    .await
}

pub(crate) fn discard_start_menu() {
    START_MENU_SESSION.replace(None);
}

#[tauri::command]
pub async fn invoke_start_app_menu(
    app: AppHandle,
    source: WebviewWindow,
    session: u32,
    command: u32,
) -> Result<(), String> {
    on_start_thread(&app, source, move |source| {
        let owner = HWND(desktop::handle(source)?);
        let selected = START_MENU_SESSION
            .with_borrow_mut(|current| {
                current.take_if(|active| active.session == session && active.ids.contains(&command))
            })
            .ok_or("This app menu has expired. Open it again.")?;
        invoke_shell_command(&selected.commands, owner, command)
            .map_err(|error| format!("Windows couldn't run that action. {error}"))
    })
    .await?;
    close_spacebar_start(&app);
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires Windows Explorer and a populated AppsFolder"]
fn windows_provides_context_commands_for_start_apps() -> Result<(), String> {
    let _com = Com::enter(COINIT_APARTMENTTHREADED).map_err(|error| error.to_string())?;
    let apps = installed_apps()?;
    let with_commands = apps
        .iter()
        .filter(|app| {
            let Ok((commands, menu)) = query_shell_menu(&app.target) else {
                return false;
            };
            let mut ids = HashSet::new();
            let items = read_shell_menu(menu.0, &ShellMenuMessages::new(&commands), &mut ids, 0);
            !items.is_empty() && !ids.is_empty()
        })
        .count();
    assert!(
        with_commands > 0,
        "Windows supplied no app menus for {} Start apps",
        apps.len()
    );
    println!(
        "Windows supplied context commands for {with_commands} of {} Start apps",
        apps.len()
    );
    Ok(())
}

#[test]
fn windows_menu_labels_keep_literal_ampersands_and_strip_shortcuts() {
    assert_eq!(
        menu_label("Run as &administrator\tCtrl+Shift+Enter"),
        "Run as administrator"
    );
    assert_eq!(menu_label("Photos && Video"), "Photos & Video");
}

#[tauri::command]
pub async fn open_start_app_menu(
    app: AppHandle,
    source: WebviewWindow,
    state: State<'_, StartApps>,
    id: String,
    anchor: desktop::PopupAnchor,
) -> Result<(), String> {
    start_is_open(&source)?;
    let target = start_target(&state, &id)?;
    let selected = on_start_thread(&app, source, move |source| {
        discard_start_menu();
        let scale = source.scale_factor().map_err(|error| error.to_string())?;
        let bounds = desktop::screen_anchor(source, anchor, scale)?;
        let hwnd = HWND(desktop::handle(source)?);
        show_shell_menu(&target, hwnd, bounds.left, bounds.bottom)
            .map_err(|error| format!("Couldn't open the Windows app menu. {error}"))
    })
    .await?;
    if selected {
        close_spacebar_start(&app);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum StartAction {
    Shortcut(StartShortcut),
    Power(StartPowerAction),
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StartPowerAction {
    Lock,
    Shutdown,
    Restart,
}

fn system_executable(file: &str) -> Result<PathBuf, String> {
    let mut system = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if len == 0 || len >= system.len() {
        return Err("Windows couldn’t locate the system directory.".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&system[..len])).join(file))
}

fn power_action(restart: bool) -> Result<(), String> {
    let status = Command::new(system_executable("shutdown.exe")?)
        .args([if restart { "/r" } else { "/s" }, "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|error| error.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| "Windows couldn’t run this power action.".into())
}

fn launch_start_shortcut(shortcut: StartShortcut) -> Result<(), String> {
    let path = match shortcut {
        StartShortcut::WindowsSettings => PathBuf::from("ms-settings:"),
        StartShortcut::Files => PathBuf::from("explorer.exe"),
        StartShortcut::TaskManager => system_executable("taskmgr.exe")?,
        StartShortcut::Downloads | StartShortcut::Documents | StartShortcut::Pictures => {
            let folder = match shortcut {
                StartShortcut::Downloads => FOLDERID_Downloads,
                StartShortcut::Documents => FOLDERID_Documents,
                _ => FOLDERID_Pictures,
            };
            let path = unsafe { SHGetKnownFolderPath(&folder, KF_FLAG_DEFAULT, None) }
                .map_err(|error| format!("Windows couldn’t locate this folder. {error}"))?;
            PathBuf::from(shell_text(path).ok_or("Windows couldn’t locate this folder.")?)
        }
        _ => return Err("This shortcut is unavailable.".into()),
    };
    launch_file(&path, None)
        .then_some(())
        .ok_or_else(|| "Windows couldn’t open this shortcut.".into())
}

#[tauri::command]
pub async fn start_action(
    app: AppHandle,
    source: WebviewWindow,
    action: StartAction,
    confirmed: bool,
) -> Result<(), String> {
    start_is_open(&source)?;
    match action {
        StartAction::Shortcut(StartShortcut::SpacebarSettings) => {
            desktop::open_settings(app.clone(), None)?;
        }
        StartAction::Shortcut(StartShortcut::WidgetSettings) => {
            desktop::open_settings(app.clone(), Some(true))?;
        }
        StartAction::Shortcut(shortcut) => shell_worker(move || launch_start_shortcut(shortcut)).await?,
        StartAction::Power(StartPowerAction::Lock) => press_keys(&[VK_LWIN, b'L' as u16])?,
        StartAction::Power(action) => {
            if !confirmed {
                return Err("Confirm this power action first.".into());
            }
            tauri::async_runtime::spawn_blocking(move || {
                power_action(matches!(action, StartPowerAction::Restart))
            })
            .await
            .map_err(|error| error.to_string())??;
        }
    }
    close_spacebar_start(&app);
    Ok(())
}
