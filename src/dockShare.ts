import { readBrowserDock, writeBrowserDock, type StoredDock } from './dockStorage';
import { discardBrowserImage, readImageWidget, saveImageWidget, type ImageWidgetOptions } from './imageWidgetStorage';
import { defaults, normalizeSettings } from './model';
import { isWidgetContainer, widgetCatalog } from './widgetCatalog';
import { allWidgets, migrateWidgetItems, type StoredWidgetItem, type WidgetItem } from './widgets';

export const dockFileExtension = '.spacebar-dock';
const format = 'spacebar-dock';
const version = 1;
const maxFileBytes = 64 * 1024 * 1024;
const maxImageBytes = 24 * 1024 * 1024;
const fileTooLarge = 'This dock file is larger than 64 MB. Try sharing fewer or smaller widget images.';
const invalidFile = 'Choose a valid Spacebar dock file.';
const invalidLayout = 'This dock file contains an invalid widget layout.';

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function portableAppId(id: string) {
  if (!id || /^(frame|process|unavailable):/.test(id)) return;
  const fileName = id.split(/[\\/]/).at(-1);
  if (fileName) return fileName === id ? id : `file:${fileName.toLowerCase()}`;
}

function portableAppOrder(order: string[] = []) {
  return [...new Set(order.map(portableAppId).filter((id) => id !== undefined))];
}

function portableItems(items: WidgetItem[], newIds: boolean) {
  const apps = new Set<string>();
  function prepare({ launchPath: _launchPath, children, ...item }: WidgetItem): WidgetItem {
    const id = newIds ? crypto.randomUUID() : item.id;
    const app = item.kind === 'app';
    const reference = app && item.appId ? portableAppId(item.appId) : undefined;
    const appId = reference && !apps.has(reference) ? reference : undefined;
    if (appId) apps.add(appId);
    return {
      ...item, id,
      appId: app ? appId ?? `unavailable:${id}` : undefined,
      icon: app ? item.icon : undefined,
      children: children?.map(prepare),
    };
  }
  return items.map(prepare);
}

function imagesIn(items: WidgetItem[]) {
  const images = allWidgets(items).flatMap((item) => item.image ? [item.image] : []);
  if (images.length > 64) throw new Error('This dock has more than 64 image widgets.');
  return images;
}

function encodeImage(blob: Blob) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).split(',', 2)[1]);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

export async function downloadDockFile(dock: StoredDock) {
  const items = portableItems(migrateWidgetItems(dock.items), false);
  const images: Record<string, string> = {};
  let imageBytes = 0;
  for (const image of imagesIn(items)) {
    if (Object.hasOwn(images, image.source)) continue;
    const blob = await readImageWidget(image.source, true);
    imageBytes += Math.ceil(blob.size / 3) * 4;
    if (imageBytes > maxFileBytes) throw new Error(fileTooLarge);
    images[image.source] = await encodeImage(blob);
  }
  const blob = new Blob([JSON.stringify({
    format, version, name: dock.name, settings: normalizeSettings(dock.settings, dock.items), items,
    appOrder: portableAppOrder(dock.appOrder), images,
  })], { type: 'application/json' });
  if (blob.size > maxFileBytes) throw new Error(fileTooLarge);
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = `Spacebar - ${dock.name.replace(/[<>:"/\\|?*\u0000-\u001f]/g, '-')}${dockFileExtension}`;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function isImage(value: unknown): value is ImageWidgetOptions {
  if (!isRecord(value) || !isRecord(value.crop)) return false;
  const { asset, source, name, crop } = value;
  const { x, y, width, height, ratio } = crop;
  return typeof asset === 'string' && typeof source === 'string'
    && typeof name === 'string' && name.length > 0 && Array.from(name).length <= 255
    && typeof x === 'number' && typeof y === 'number' && x >= 0 && y >= 0
    && typeof width === 'number' && typeof height === 'number' && width > 0 && height > 0
    && x + width <= 1 + 1e-9 && y + height <= 1 + 1e-9 && (ratio === 1 || ratio === 2 || ratio === 3);
}

function readLayout(value: unknown, parent?: string, ids = new Set<string>()): StoredWidgetItem[] {
  if (!Array.isArray(value) || value.length > (parent === 'folder' ? 128 : 64)) throw new Error(invalidLayout);
  return value.map((item: unknown) => {
    if (!isRecord(item) || typeof item.id !== 'string' || !item.id || item.id.length > 80 || ids.has(item.id)
      || typeof item.kind !== 'string' || (item.kind !== 'app' && item.kind !== 'spacebar-start' && !Object.hasOwn(widgetCatalog, item.kind))) {
      throw new Error(invalidLayout);
    }
    const { kind } = item;
    if ((kind === 'app' && (parent !== 'folder' || typeof item.appId !== 'string'))
      || (kind === 'folder' && parent && !isWidgetContainer(parent)) || (isWidgetContainer(kind) && parent)
      || (item.image != null && (kind !== 'image' || !isImage(item.image)))
      || (item.name != null && typeof item.name !== 'string')
      || (item.icon != null && (typeof item.icon !== 'string' || item.icon.length > 512 * 1024 || !item.icon.startsWith('data:image/png;base64,')))) {
      throw new Error(invalidLayout);
    }
    ids.add(item.id);
    const entries = item.children;
    if (entries != null && (!Array.isArray(entries) || (entries.length > 0 && kind !== 'folder' && !isWidgetContainer(kind)))) {
      throw new Error(invalidLayout);
    }
    const children = entries == null ? undefined : readLayout(entries, kind, ids);
    return { ...item, children } as StoredWidgetItem;
  });
}

function decodeImage(value: string) {
  if (value.length > Math.ceil(maxImageBytes / 3) * 4) throw new Error('A shared widget image is larger than 24 MB.');
  let decoded: string;
  try { decoded = atob(value); }
  catch { throw new Error('A widget image in this dock file is invalid.'); }
  const bytes = Uint8Array.from(decoded, (char) => char.charCodeAt(0));
  const header = String.fromCharCode(...bytes.subarray(0, 12));
  const raster = header.startsWith('\x89PNG\r\n\x1a\n') || header.startsWith('\xff\xd8\xff') || header.startsWith('GIF87a')
    || header.startsWith('GIF89a') || (header.startsWith('RIFF') && header.endsWith('WEBP'));
  if (!raster || bytes.length > maxImageBytes) throw new Error('A widget image in this dock file is invalid.');
  return new Blob([bytes]);
}

export async function saveImportedDockFile(file: File) {
  if (file.size > maxFileBytes) throw new Error(fileTooLarge);
  let payload: unknown;
  try { payload = JSON.parse(await file.text()); }
  catch { throw new Error(invalidFile); }
  if (!isRecord(payload) || payload.format !== format) throw new Error(invalidFile);
  if (payload.version !== version) throw new Error('This dock file uses a different format version. Check for a Spacebar update.');
  if (typeof payload.name !== 'string' || !isRecord(payload.settings)) throw new Error(invalidFile);
  const name = payload.name.trim();
  if (!name || Array.from(name).length > 64) throw new Error('Enter a dock name between 1 and 64 characters.');
  const preferences = payload.settings;
  const originalItems = readLayout(payload.items);
  const settings = normalizeSettings(Object.fromEntries(Object.entries(defaults).flatMap(([key, fallback]) =>
    typeof preferences[key] === typeof fallback && (typeof fallback !== 'number' || Number.isFinite(preferences[key]))
      ? [[key, preferences[key]]] : [],
  )), originalItems);
  const items = portableItems(migrateWidgetItems(originalItems), true);
  const installed = new Map<string, string>();
  try {
    for (const image of imagesIn(items)) {
      // A shared original can be reused by several widgets with different crops.
      const existing = installed.get(image.source);
      if (existing) { image.source = image.asset = existing; continue; }
      const images = payload.images;
      const original = isRecord(images) && Object.hasOwn(images, image.source) ? images[image.source] : undefined;
      if (typeof original !== 'string') throw new Error('A widget image is missing from this dock file.');
      const imageFile = await saveImageWidget(decodeImage(original), image.name, image.crop);
      installed.set(image.source, imageFile.source);
      image.source = imageFile.source;
      image.asset = imageFile.asset;
    }
    const appOrder = Array.isArray(payload.appOrder) ? portableAppOrder(payload.appOrder.filter((id) => typeof id === 'string')) : undefined;
    const dock = { id: crypto.randomUUID(), name, settings, items, appOrder };
    writeBrowserDock({ savedDocks: [dock, ...(readBrowserDock().savedDocks ?? [])] });
  } catch (error) {
    await Promise.allSettled([...installed.values()].map(discardBrowserImage));
    throw error;
  }
}
