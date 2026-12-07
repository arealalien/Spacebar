use super::{dock_name, DockStore, SavedDock, SavedDocks};
use crate::{
    desktop::handle,
    settings::Settings,
    system_widgets::shell_worker,
    widget_image::{image_directory, ImportedImages},
    widgets::{migrate_widget_items, valid_layout, Item},
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    convert::Infallible,
    ffi::OsString,
    fs::File,
    io::{self, Read},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Manager, WebviewWindow};
use uuid::Uuid;
use windows::{
    core::{w, HRESULT, HSTRING},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FileOpenDialog, FileSaveDialog, IFileDialog,
            FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, SIGDN_FILESYSPATH,
        },
    },
};

const FORMAT: &str = "spacebar-dock";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGES: usize = 64;
const FILE_TOO_LARGE: &str =
    "This dock file is larger than 64 MB. Try sharing fewer or smaller widget images.";
const INVALID_FILE: &str = "Choose a valid Spacebar dock file.";

#[derive(Deserialize, Serialize)]
struct Header {
    format: String,
    version: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SharedDock {
    #[serde(flatten)]
    header: Header,
    name: String,
    settings: Settings,
    items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    app_order: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    images: BTreeMap<Uuid, String>,
}

impl SharedDock {
    fn from_saved(mut dock: SavedDock, directory: &Path) -> Result<Self, String> {
        prepare_items(&mut dock.settings, &mut dock.items, false)?;
        let mut images = BTreeMap::new();
        let mut encoded_bytes = 0;
        Item::visit_mut(&mut dock.items, &mut |item| {
            if let Some(image) = item.image_mut() {
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    images.entry(image.source_id())
                {
                    let bytes = image
                        .read_source(directory)
                        .map_err(|error| format!("Couldn’t share a widget image. {error}"))?;
                    encoded_bytes += bytes.len().div_ceil(3) * 4;
                    if encoded_bytes > MAX_FILE_BYTES {
                        return Err(FILE_TOO_LARGE.to_owned());
                    }
                    entry.insert(STANDARD.encode(bytes));
                }
            }
            Ok(())
        })?;
        Ok(Self {
            header: Header {
                format: FORMAT.into(),
                version: VERSION,
            },
            name: dock.name,
            settings: dock.settings.normalized(),
            items: dock.items,
            app_order: portable_order(dock.app_order),
            images,
        })
    }

    fn read(path: &Path) -> Result<Self, String> {
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|error| format!("Couldn’t open the dock file. {error}"))?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(FILE_TOO_LARGE.into());
        }
        // Read the version before decoding any settings introduced by newer versions.
        let header: Header = serde_json::from_slice(&bytes).map_err(|_| INVALID_FILE)?;
        if header.format != FORMAT {
            return Err(INVALID_FILE.into());
        }
        if header.version != VERSION {
            return Err(
                "This dock file uses a different format version. Check for a Spacebar update."
                    .into(),
            );
        }
        serde_json::from_slice(&bytes).map_err(|_| INVALID_FILE.into())
    }

    fn write(&self, path: &Path) -> Result<(), String> {
        let directory = path.parent().ok_or("Choose a folder for the dock file.")?;
        let file_error = |error: io::Error| format!("Couldn’t save the dock file. {error}");
        let mut temporary = tempfile::NamedTempFile::new_in(directory).map_err(file_error)?;
        let mut writer = io::BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer(&mut writer, self)
            .map_err(|error| format!("Couldn’t save the dock file. {error}"))?;
        use io::Write as _;
        writer.flush().map_err(file_error)?;
        drop(writer);
        if temporary.as_file().metadata().map_err(file_error)?.len() > MAX_FILE_BYTES as u64 {
            return Err(FILE_TOO_LARGE.into());
        }
        temporary
            .persist(path)
            .map_err(|error| file_error(error.error))?;
        Ok(())
    }

    fn import(mut self, store: &DockStore, directory: PathBuf) -> Result<SavedDocks, String> {
        let name = dock_name(&self.name)?;
        prepare_items(&mut self.settings, &mut self.items, true)?;
        let mut imported = ImportedImages::new(directory);
        Item::visit_mut(&mut self.items, &mut |item| {
            if let Some(image) = item.image_mut() {
                let payload = self
                    .images
                    .get(&image.source_id())
                    .ok_or("A widget image is missing from this dock file.")?;
                let bytes = STANDARD
                    .decode(payload)
                    .map_err(|_| "A widget image in this dock file is invalid.")?;
                imported.add(image, &bytes)?;
            }
            Ok::<_, String>(())
        })?;
        let dock = SavedDock {
            id: Uuid::new_v4().to_string(),
            name,
            settings: self.settings.normalized(),
            items: self.items,
            app_order: portable_order(self.app_order),
        };
        let mut current = store.lock()?;
        let mut next = current.clone();
        next.saved_docks.insert(0, dock);
        store.commit(&mut current, next)?;
        imported.keep();
        Ok(current.summaries())
    }
}

fn portable_app_id(id: &str) -> Option<String> {
    if id.is_empty()
        || id.starts_with("frame:")
        || id.starts_with("process:")
        || id.starts_with("unavailable:")
    {
        return None;
    }
    let file_name = id.rsplit(['\\', '/']).next()?;
    if file_name.is_empty() {
        return None;
    }
    Some(if file_name == id {
        id.to_owned()
    } else {
        format!("file:{}", file_name.to_lowercase())
    })
}

fn portable_order(order: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    order
        .iter()
        .filter_map(|id| portable_app_id(id))
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn prepare_items(settings: &mut Settings, items: &mut Vec<Item>, new_ids: bool) -> Result<(), String> {
    settings.migrate_start_menu(migrate_widget_items(items));
    if !valid_layout(items) {
        return Err("This dock file contains an invalid widget layout.".into());
    }
    let mut app_ids = HashSet::new();
    let mut images = 0;
    Item::visit_mut(items, &mut |item| {
        item.prepare_for_sharing(new_ids);
        item.map_app_id(|id| portable_app_id(id).filter(|id| app_ids.insert(id.clone())));
        if item.image_mut().is_some() {
            images += 1;
            if images > MAX_IMAGES {
                return Err("This dock has more than 64 image widgets.".into());
            }
        }
        Ok(())
    })
}

fn local_app_ids<'a>(ids: impl Iterator<Item = &'a str>) -> HashMap<String, Option<&'a str>> {
    let mut matches = HashMap::new();
    for id in ids {
        if let Some(reference) = portable_app_id(id).filter(|key| key != id) {
            matches
                .entry(reference)
                .and_modify(|existing| {
                    if *existing != Some(id) {
                        *existing = None;
                    }
                })
                .or_insert(Some(id));
        }
    }
    matches
}

pub(super) fn resolve_app_references(
    items: &mut [Item],
    order: &mut Vec<String>,
    apps: Vec<(String, String)>,
) {
    let widget_ids = local_app_ids(apps.iter().map(|(id, _)| id.as_str()));
    let mut used = HashSet::new();
    Item::visit_mut(items, &mut |item| {
        if let Some(id) = item.app_id().filter(|id| !id.starts_with("file:")) {
            used.insert(id.to_owned());
        }
        Ok::<_, Infallible>(())
    })
    .unwrap();
    Item::visit_mut(items, &mut |item| {
        let local = item
            .app_id()
            .and_then(|id| widget_ids.get(id).copied().flatten());
        if let Some(local) = local.filter(|id| used.insert((*id).to_owned())) {
            item.map_app_id(|_| Some(local.to_owned()));
        }
        Ok::<_, Infallible>(())
    })
    .unwrap();
    let order_ids = local_app_ids(apps.iter().map(|(_, id)| id.as_str()));
    for id in order {
        if let Some(Some(local)) = order_ids.get(id) {
            *id = (*local).to_owned();
        }
    }
}

fn choose_dock_file(owner: usize, name: Option<&str>) -> windows::core::Result<Option<PathBuf>> {
    unsafe {
        let class = if name.is_some() {
            &FileSaveDialog
        } else {
            &FileOpenDialog
        };
        let dialog: IFileDialog = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("Spacebar dock (*.spacebar-dock)"),
            pszSpec: w!("*.spacebar-dock"),
        }])?;
        dialog.SetDefaultExtension(w!("spacebar-dock"))?;
        if let Some(name) = name {
            dialog.SetTitle(w!("Save a shareable dock file"))?;
            dialog.SetOptions(options | FOS_OVERWRITEPROMPT)?;
            let name = name
                .replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "-")
                .replace(char::is_control, "");
            let name = name.trim_end_matches([' ', '.']);
            dialog.SetFileName(&HSTRING::from(format!("Spacebar - {name}.spacebar-dock")))?;
        } else {
            dialog.SetTitle(w!("Import a shared dock"))?;
            dialog.SetOptions(options | FOS_FILEMUSTEXIST)?;
        }
        match dialog.Show(Some(HWND(owner as *mut _))) {
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                return Ok(None)
            }
            result => result?,
        }
        let display_name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(display_name.as_wide());
        CoTaskMemFree(Some(display_name.0.cast()));
        Ok(Some(path.into()))
    }
}

fn settings_owner(source: &WebviewWindow) -> Result<usize, String> {
    if source.label() != "settings" {
        return Err("Open Saved docks in Spacebar Settings to share or import a dock.".into());
    }
    Ok(handle(source)? as usize)
}

#[tauri::command]
pub(crate) async fn export_saved_dock(
    app: AppHandle,
    source: WebviewWindow,
    id: String,
) -> Result<bool, String> {
    let owner = settings_owner(&source)?;
    let directory = image_directory(&app)?;
    let dock = {
        let current = app.state::<DockStore>();
        let current = current.lock()?;
        current.saved_docks[current.saved_index(&id)?].clone()
    };
    shell_worker(move || {
        let Some(path) =
            choose_dock_file(owner, Some(&dock.name)).map_err(|error| error.to_string())?
        else {
            return Ok(false);
        };
        SharedDock::from_saved(dock, &directory)?.write(&path)?;
        Ok(true)
    })
    .await
}

#[tauri::command]
pub(crate) async fn import_saved_dock(
    app: AppHandle,
    source: WebviewWindow,
) -> Result<Option<SavedDocks>, String> {
    let owner = settings_owner(&source)?;
    let directory = image_directory(&app)?;
    shell_worker(move || {
        let Some(path) = choose_dock_file(owner, None).map_err(|error| error.to_string())? else {
            return Ok(None);
        };
        let dock = SharedDock::read(&path)?;
        let saved = dock.import(&app.state::<DockStore>(), directory)?;
        Ok(Some(saved))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock_config::{DockData, SavedDockEdit};
    use serde_json::json;
    use std::{fs, sync::Mutex};

    const PICTURE: &[u8] = include_bytes!("../../icons/icon.png");

    fn picture(id: &str, source: Uuid) -> serde_json::Value {
        json!({
            "id": id, "kind": "image", "image": {
                "asset": Uuid::new_v4(), "source": source, "name": "Artwork.png",
                "crop": { "x": 0.25, "y": 0.25, "width": 0.5, "height": 0.5, "ratio": 1 }
            }
        })
    }

    #[test]
    fn shares_widget_images_and_app_order_without_changing_the_active_dock() {
        let temp = tempfile::tempdir().unwrap();
        let source = Uuid::new_v4();
        fs::write(temp.path().join(format!("{source}.source")), PICTURE).unwrap();
        let saved: SavedDock = serde_json::from_value(json!({
            "id": "sender-id", "name": "Arctic ☃", "settings": { "edge": "left", "material": "spotify", "offset": 24 },
            "items": [{ "id": "group", "kind": "widget-group", "childSpacing": 4, "children": [
                picture("sender-picture", source),
                { "id": "folder", "kind": "folder", "name": "Studio", "children": [
                    { "id": "editor", "kind": "app", "name": "Editor", "appId": r"c:\users\sender\code.exe",
                      "launchPath": r"c:\users\sender\code.exe" }
                ] }
            ] }],
            "appOrder": [r"c:\users\sender\taskbar\code.lnk", "Contoso.Editor"]
        })).unwrap();
        let path = temp.path().join("test.spacebar-dock");
        SharedDock::from_saved(saved, temp.path())
            .unwrap()
            .write(&path)
            .unwrap();
        let file = fs::read_to_string(&path).unwrap();
        assert!(!file.contains("sender\\\\"));
        assert!(!file.contains("launchPath"));
        let file = SharedDock::read(&path).unwrap();
        assert_eq!(file.app_order, ["file:code.lnk", "Contoso.Editor"]);
        assert_eq!(file.images.len(), 1);

        let mut data = DockData::default();
        data.edit_saved(SavedDockEdit::Save {
            id: "active".into(),
            name: "My dock".into(),
        })
        .unwrap();
        let store = DockStore {
            data: Mutex::new(data),
            path: temp.path().join("dock.json"),
            load_error: None,
        };
        let assets = temp.path().join("recipient-images");
        let list = file.import(&store, assets.clone()).unwrap();
        assert_eq!(list.active_id.as_deref(), Some("active"));
        assert_eq!(list.docks[0].name, "Arctic ☃");
        assert_eq!(list.docks.len(), 2);
        let mut data = store.lock().unwrap();
        assert_eq!(data.widgets.revision, 0);
        let id = data.saved_docks[0].id.clone();
        assert_ne!(id, "sender-id");
        data.edit_saved(SavedDockEdit::Load { id }).unwrap();
        assert_eq!(data.settings.offset, 24);
        let DockData {
            widgets, app_order, ..
        } = &mut *data;
        let local = (
            r"d:\programs\code.exe".to_owned(),
            r"d:\taskbar\code.lnk".to_owned(),
        );
        resolve_app_references(&mut widgets.items, app_order, vec![local.clone()]);
        assert_eq!(app_order, &[local.1, "Contoso.Editor".to_owned()]);
        let layout = serde_json::to_value(&widgets.items).unwrap();
        let children = &layout[0]["children"];
        assert_eq!(children[1]["children"][0]["appId"], local.0);
        let image = &children[0]["image"];
        assert_ne!(image["source"], source.to_string());
        assert_eq!(image["crop"]["x"], 0.25);
        assert_eq!(
            fs::read(assets.join(format!("{}.source", image["source"].as_str().unwrap()))).unwrap(),
            PICTURE
        );
        assert!(assets
            .join(format!("{}.png", image["asset"].as_str().unwrap()))
            .is_file());
    }

    #[test]
    fn rolls_back_assets_when_a_shared_image_is_missing() {
        let temp = tempfile::tempdir().unwrap();
        let first = Uuid::new_v4();
        let file: SharedDock = serde_json::from_value(json!({
            "format": FORMAT, "version": VERSION, "name": "Incomplete", "settings": {},
            "items": [picture("first", first), picture("second", Uuid::new_v4())],
            "images": { (first.to_string()): STANDARD.encode(PICTURE) }
        }))
        .unwrap();
        let store = DockStore {
            data: Mutex::new(DockData::default()),
            path: temp.path().join("dock.json"),
            load_error: None,
        };
        let assets = temp.path().join("images");
        assert!(file.import(&store, assets.clone()).is_err());
        assert!(store.lock().unwrap().saved_docks.is_empty());
        assert!(!store.path.exists());
        assert_eq!(fs::read_dir(assets).unwrap().count(), 0);
    }

    #[test]
    fn reports_an_unsupported_version_before_reading_the_payload() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("future.spacebar-dock");
        fs::write(
            &path,
            br#"{"format":"spacebar-dock","version":2,"newDock":{"future":true}}"#,
        )
        .unwrap();
        assert!(SharedDock::read(&path)
            .err()
            .unwrap()
            .contains("different format version"));
    }
}
