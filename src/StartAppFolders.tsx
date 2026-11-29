import { Check, Folder, LayoutGrid, Palette, Pencil, Plus, Trash2, X } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { AppIcon } from './AppIcon';
import { useStartIcons, type StartApp } from './startAppCatalog';
import type { EditStartLayout, StartAppFolder, StartFolderColor, StartFolderDesign } from './startLayout';

const colors = ['blue', 'mint', 'violet', 'rose', 'amber', 'slate'] as const;
const designs = { folder: Folder, grid: LayoutGrid } as const;

type FolderWithApps = StartAppFolder & { apps: StartApp[] };

function appCount(count: number) { return count === 1 ? '1 app' : `${count} apps`; }

export function StartFolderArtwork({ apps, icons, design = 'folder', color = 'blue' }: {
  apps: { id: string; icon?: string }[];
  icons?: ReadonlyMap<string, string | null>;
  design?: StartFolderDesign;
  color?: StartFolderColor;
}) {
  const limit = design === 'folder' ? 3 : 6;
  const shown = apps.slice(0, limit);
  return <span aria-hidden="true" className="start-folder-art" data-folder-design={design} data-folder-color={color}>
    <span className="start-folder-preview-icons">
      {shown.map((app) =>
        <span className="start-folder-preview-icon" data-start-app={app.id} key={app.id}>
          <AppIcon app={{ id: app.id, icon: icons?.get(app.id) ?? app.icon }} loading={!!icons && !icons.has(app.id)} />
        </span>)}
      {!shown.length && design === 'grid' && <Folder className="start-folder-empty-icon" size={21} />}
    </span>
  </span>;
}

type FolderActions = {
  editing: boolean;
  saving: boolean;
  busy: boolean;
  onLaunch: (id: string) => void;
  onEdit: EditStartLayout;
  onMembership: (folderId: string, id: string, included: boolean) => void;
};

function StartFolderPopup({ folder, anchor, editing, saving, busy, onClose, onDeleted, onLaunch, onEdit, onMembership }: FolderActions & {
  folder: FolderWithApps;
  anchor: HTMLButtonElement;
  onClose: (restoreFocus: boolean) => void;
  onDeleted: () => void;
}) {
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [renameDraft, setRenameDraft] = useState<string>();
  const popup = useRef<HTMLElement>(null);
  const appList = useRef<HTMLDivElement>(null);
  const deleteButton = useRef<HTMLButtonElement>(null);
  const renameButton = useRef<HTMLButtonElement>(null);
  const frame = anchor.closest<HTMLElement>('.start-frame');
  const icons = useStartIcons(appList, folder.apps);

  useEffect(() => {
    if (!editing) {
      setRenameDraft(undefined);
      setConfirmDelete(false);
    }
  }, [editing]);

  useLayoutEffect(() => {
    const element = popup.current;
    if (!element || !frame) return;
    const scroller = anchor.closest('.start-widgets-scroll');
    const margin = 12;
    const gap = 7;

    const position = () => {
      const bounds = frame.getBoundingClientRect();
      const tile = anchor.getBoundingClientRect();
      const visibleArea = scroller?.getBoundingClientRect();
      if (!tile.width || !bounds.width || !bounds.height
        || (visibleArea && (tile.bottom <= visibleArea.top || tile.top >= visibleArea.bottom))) {
        onClose(false);
        return false;
      }

      const scaleX = frame.clientWidth / bounds.width;
      const scaleY = frame.clientHeight / bounds.height;
      const center = (tile.left + tile.width / 2 - bounds.left) * scaleX;
      const tileTop = (tile.top - bounds.top) * scaleY;
      const tileBottom = (tile.bottom - bounds.top) * scaleY;
      const spaceBelow = frame.clientHeight - tileBottom;
      const above = spaceBelow < element.offsetHeight + gap + margin && tileTop > spaceBelow;
      const desiredTop = above ? tileTop - element.offsetHeight - gap : tileBottom + gap;
      element.style.left = Math.max(margin, Math.min(center - element.offsetWidth / 2, frame.clientWidth - element.offsetWidth - margin)) + 'px';
      element.style.top = Math.max(margin, Math.min(desiredTop, frame.clientHeight - element.offsetHeight - margin)) + 'px';
      element.dataset.placement = above ? 'above' : 'below';
      return true;
    };

    const dismissOutside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!element.contains(target) && !anchor.contains(target)) onClose(false);
    };

    const dismissForDrag = () => onClose(false);
    if (!position()) return;
    element.focus({ preventScroll: true });
    const observer = new ResizeObserver(position);
    observer.observe(frame);
    observer.observe(element);
    observer.observe(anchor);
    window.addEventListener('pointerdown', dismissOutside, true);
    window.addEventListener('dragstart', dismissForDrag);
    scroller?.addEventListener('scroll', position, true);
    return () => {
      observer.disconnect();
      window.removeEventListener('pointerdown', dismissOutside, true);
      window.removeEventListener('dragstart', dismissForDrag);
      scroller?.removeEventListener('scroll', position, true);
    };
  }, [anchor, frame, onClose]);

  if (!frame) return null;

  function stopRenaming() {
    setRenameDraft(undefined);
    window.requestAnimationFrame(() => renameButton.current?.focus({ preventScroll: true }));
  }

  return createPortal(<section ref={popup} role="dialog" tabIndex={-1} id="start-open-folder" className="start-open-folder"
    aria-label={folder.name} data-folder-color={folder.color ?? 'blue'} data-editing={editing || undefined}
    onBlur={(event) => {
      const next = event.relatedTarget;
      if (next && next !== anchor && !event.currentTarget.contains(next)) onClose(false);
    }}
    onKeyDown={(event) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      if (renameDraft !== undefined) {
        stopRenaming();
      } else if (confirmDelete) {
        setConfirmDelete(false);
        deleteButton.current?.focus();
      } else {
        onClose(true);
      }
    }}>
    <div className="start-folder-heading">
      {editing && renameDraft !== undefined ? <form className="start-folder-form start-folder-rename" onSubmit={async (event) => {
        event.preventDefault();
        const name = renameDraft.trim();
        if (!saving && name && (name === folder.name || await onEdit({ type: 'rename-folder', folderId: folder.id, name }))) stopRenaming();
      }}>
        <input autoFocus aria-label="Folder name" value={renameDraft} maxLength={48}
          onFocus={(event) => event.currentTarget.select()} onChange={(event) => setRenameDraft(event.currentTarget.value)} />
        <button type="submit" className="start-icon-button" aria-label="Save folder name" title="Save name"
          disabled={saving || !renameDraft.trim()}><Check size={16} /></button>
        <button type="button" className="start-icon-button" aria-label="Cancel rename" title="Cancel rename" onClick={stopRenaming}><X size={16} /></button>
      </form> : <>
        <h4 title={folder.name}>{folder.name}</h4>
        {editing && <>
          <button ref={renameButton} type="button" className="start-icon-button" aria-label={`Rename ${folder.name} folder`}
            title="Rename folder" disabled={saving} onClick={() => {
              setConfirmDelete(false);
              setRenameDraft(folder.name);
            }}><Pencil size={15} /></button>
          <button ref={deleteButton} type="button" className="start-icon-button" aria-label={`Delete ${folder.name} folder`}
            title="Delete folder" disabled={saving} onClick={() => setConfirmDelete(!confirmDelete)}><Trash2 size={15} /></button>
        </>}
      </>}
      {(!editing || renameDraft === undefined) && <button type="button" className="start-icon-button"
        aria-label="Close folder" title="Close folder" onClick={() => onClose(true)}><X size={16} /></button>}
    </div>
    {editing && <div className="start-folder-appearance">
      <div className="start-folder-design" role="group" aria-label="Folder design">
        {(Object.keys(designs) as StartFolderDesign[]).map((design) => {
          const Icon = designs[design];
          const label = design === 'folder' ? 'Folder' : 'Grid';
          return <button type="button" key={design} disabled={saving} aria-pressed={(folder.design ?? 'folder') === design}
            onClick={() => void onEdit({ type: 'style-folder', folderId: folder.id, design })}><Icon size={14} />{label}</button>;
        })}
      </div>
      <div className="start-folder-colors" role="group" aria-label="Folder color">
        {colors.map((color) => <button key={color} type="button" className="start-folder-color" data-folder-color={color}
          aria-pressed={(folder.color ?? 'blue') === color} aria-label={`${color[0].toUpperCase()}${color.slice(1)} folder color`}
          title={`${color[0].toUpperCase()}${color.slice(1)}`} disabled={saving}
          onClick={() => void onEdit({ type: 'style-folder', folderId: folder.id, color })}><Check size={12} /></button>)}
      </div>
    </div>}
    {editing && confirmDelete && <div className="start-folder-confirm">
      <span>Delete this folder?</span>
      <button type="button" disabled={saving} onClick={async () => {
        if (await onEdit({ type: 'delete-folder', folderId: folder.id }) && popup.current) onDeleted();
      }}>Delete</button>
      <button type="button" onClick={() => {
        setConfirmDelete(false);
        deleteButton.current?.focus();
      }}>Cancel</button>
    </div>}
    <div ref={appList} className="start-folder-app-scroll">
      {folder.apps.length ? <ul className="start-folder-apps">
        {folder.apps.map((app) => <li key={app.id}>
          <button type="button" className="start-folder-app" data-start-app={app.id} disabled={busy || editing}
            title={app.name} onClick={() => onLaunch(app.id)}>
            <span className="start-folder-app-icon" aria-hidden="true">
              <AppIcon app={{ id: app.id, icon: icons.get(app.id) ?? undefined }} loading={!icons.has(app.id)} />
            </span>
            <span>{app.name}</span>
          </button>
          {editing && <button type="button" className="start-folder-remove-app" aria-label={`Remove ${app.name} from ${folder.name}`}
            title={`Remove ${app.name} from ${folder.name}`} disabled={saving} onClick={() => onMembership(folder.id, app.id, false)}><X size={12} /></button>}
        </li>)}
      </ul> : <p className="start-widget-note">Right-click an app and choose Add to folder.</p>}
    </div>
  </section>, frame);
}

export function StartAppFolders({ folders, apps, ...actions }: FolderActions & {
  folders: StartAppFolder[];
  apps?: StartApp[];
}) {
  const { editing, saving, onEdit } = actions;
  const [name, setName] = useState<string>();
  const [selected, setSelected] = useState<{ id: string; anchor: HTMLButtonElement }>();
  const addButton = useRef<HTMLButtonElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const withApps = useMemo(() => {
    const byKey = new Map(apps?.map((app) => [app.favoriteKey, app]));
    return folders.map((folder) => ({ ...folder, apps: folder.appKeys.flatMap((key) => byKey.get(key) ?? []) }));
  }, [apps, folders]);
  const active = withApps.find((folder) => folder.id === selected?.id);
  const previewed = useMemo(() => withApps.flatMap((folder) =>
    folder.apps.slice(0, folder.design === 'grid' ? 6 : 3)), [withApps]);
  const icons = useStartIcons(body, previewed, true);

  useEffect(() => {
    if (!editing) setName(undefined);
  }, [editing]);

  function stopCreating() {
    setName(undefined);
    window.requestAnimationFrame(() => addButton.current?.focus());
  }

  const closeFolder = useCallback((restoreFocus: boolean) => {
    setSelected(undefined);
    if (restoreFocus) selected?.anchor.focus({ preventScroll: true });
  }, [selected]);

  return <div ref={body} className={`start-folders${editing ? ' start-widget-surface' : ''}`} onKeyDown={(event) => {
    if (event.key !== 'Escape' || !editing || name === undefined) return;
    stopCreating();
    event.stopPropagation();
  }}>
    {editing && <>
      <div className="start-folder-heading">
        <h3>App folders</h3>
        <button ref={addButton} type="button" className="start-icon-button" aria-label="New folder" title="New folder" data-no-drag
          disabled={saving} aria-expanded={name !== undefined} onClick={() => setName(name === undefined ? '' : undefined)}><Plus size={17} /></button>
      </div>
      {name !== undefined && <form className="start-folder-form" data-no-drag onSubmit={async (event) => {
        event.preventDefault();
        if (name.trim() && await onEdit({ type: 'create-folder', name })) stopCreating();
      }}>
        <input autoFocus value={name} maxLength={48} aria-label="Folder name" placeholder="Folder name"
          onChange={(event) => setName(event.currentTarget.value)} />
        <button type="submit" className="start-icon-button" aria-label="Create folder" title="Create folder"
          disabled={saving || !name.trim()}><Check size={16} /></button>
        <button type="button" className="start-icon-button" aria-label="Cancel new folder" title="Cancel new folder"
          onClick={stopCreating}><X size={16} /></button>
      </form>}
      {!folders.length && name === undefined && <p className="start-widget-note">Create a folder to group your apps.</p>}
    </>}
    <div className="start-folder-grid">
      {withApps.map((folder) => <button type="button" key={folder.id} className="start-folder-tile"
        title={folder.name} aria-haspopup="dialog" aria-expanded={selected?.id === folder.id}
        aria-controls={selected?.id === folder.id ? 'start-open-folder' : undefined}
        onClick={(event) => {
          if (selected?.id === folder.id) closeFolder(true);
          else setSelected({ id: folder.id, anchor: event.currentTarget });
        }}>
        <StartFolderArtwork apps={folder.apps} icons={icons}
          design={folder.design} color={folder.color} />
        {editing && <Palette className="start-folder-tile-edit" size={13} aria-hidden="true" />}
        <span className="start-folder-tile-name">{folder.name}</span>
        <small>{appCount(folder.apps.length)}</small>
      </button>)}
    </div>
    {active && selected && <StartFolderPopup key={active.id} folder={active} anchor={selected.anchor}
      onClose={closeFolder} onDeleted={() => {
        closeFolder(false);
        addButton.current?.focus({ preventScroll: true });
      }} {...actions} />}
  </div>;
}
