import { Activity, Download, FileText, FolderOpen, Image, LayoutGrid, Minus, Orbit, Plus, Settings2 } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useStartReorder, type EditStartLayout, type StartShortcut } from './startLayout';

const shortcutOptions = {
  'windows-settings': { name: 'Windows settings', icon: Settings2 },
  'spacebar-settings': { name: 'Dock settings', icon: Orbit },
  'widget-settings': { name: 'Widget settings', icon: LayoutGrid },
  files: { name: 'Files', icon: FolderOpen },
  downloads: { name: 'Downloads', icon: Download },
  documents: { name: 'Documents', icon: FileText },
  pictures: { name: 'Pictures', icon: Image },
  'task-manager': { name: 'Task Manager', icon: Activity },
} as const;

const defaultShortcuts: StartShortcut[] = ['windows-settings', 'spacebar-settings', 'files'];
const allShortcuts = Object.keys(shortcutOptions) as StartShortcut[];

export function StartShortcuts({ shortcuts = defaultShortcuts, editing, saving, busy, onAction, onEdit, children }: {
  shortcuts?: StartShortcut[];
  editing: boolean;
  saving: boolean;
  busy: boolean;
  onAction: (shortcut: StartShortcut) => void;
  onEdit: EditStartLayout;
  children: ReactNode;
}) {
  const [adding, setAdding] = useState(false);
  const addButton = useRef<HTMLButtonElement>(null);
  const picker = useRef<HTMLDivElement>(null);
  const footer = useRef<HTMLElement>(null);
  const available = allShortcuts.filter((shortcut) => !shortcuts.includes(shortcut));
  const reorder = useStartReorder(shortcuts, editing && !saving && shortcuts.length > 1, true, (shortcut, anchor, before) => {
    if (anchor) void onEdit({ type: 'move-shortcut', shortcut, anchor, before });
  });

  useEffect(() => {
    if (!editing) setAdding(false);
  }, [editing]);

  useEffect(() => {
    if (!adding || !editing) return;
    picker.current?.querySelector<HTMLButtonElement>('button:enabled')?.focus();
    const dismiss = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!picker.current?.contains(target) && !addButton.current?.contains(target)) setAdding(false);
    };
    window.addEventListener('pointerdown', dismiss);
    return () => window.removeEventListener('pointerdown', dismiss);
  }, [adding, editing]);

  function closePicker() {
    setAdding(false);
    (addButton.current?.disabled ? footer.current : addButton.current)?.focus({ preventScroll: true });
  }

  return <footer ref={footer} className="start-shortcuts" data-editing={editing || undefined} tabIndex={-1}
    aria-label="Start shortcuts" onKeyDown={(event) => {
      if (!editing || !adding || event.key !== 'Escape') return;
      event.stopPropagation();
      closePicker();
    }}>
    {editing && <div className="start-shortcut-heading">
      <h2>Shortcuts</h2>
      <button ref={addButton} type="button" className="start-widget-action" disabled={saving || !available.length}
        aria-expanded={adding} aria-controls={adding ? 'start-shortcut-picker' : undefined} onClick={() => setAdding(!adding)}>
        <Plus size={14} />Add shortcut
      </button>
    </div>}
    <div className="start-shortcut-row">
      <ul className="start-shortcut-list">
        {shortcuts.map((shortcut) => {
          const { name, icon: Icon } = shortcutOptions[shortcut];
          return <li key={shortcut} className="start-shortcut" data-shortcut={shortcut} {...reorder.target(shortcut)}
            {...(editing ? reorder.handle(shortcut) : {})}
            tabIndex={editing ? 0 : undefined} aria-label={editing ? name : undefined}
            onKeyDown={(event) => { if (event.target === event.currentTarget) reorder.moveWithKeys(event, shortcut); }}>
            {editing ? <><span className="start-shortcut-label"><Icon size={15} />{name}</span>
              <button type="button" className="start-shortcut-remove" data-no-drag aria-label={`Remove ${name} shortcut`}
                title={`Remove ${name}`} disabled={saving} onClick={async () => {
                  if (await onEdit({ type: 'remove-shortcut', shortcut })) addButton.current?.focus();
                }}><Minus size={13} /></button>
            </> : <button type="button" title={name} disabled={busy} onClick={() => onAction(shortcut)}><Icon size={16} />{name}</button>}
          </li>;
        })}
        {editing && !shortcuts.length && <li className="start-widget-note">Add shortcuts to show them here.</li>}
      </ul>
      {!editing && children}
    </div>
    {editing && adding && !!available.length && <div ref={picker} className="start-shortcut-picker" id="start-shortcut-picker"
      role="group" aria-label="Available shortcuts">
      {available.map((shortcut) => {
        const { name, icon: Icon } = shortcutOptions[shortcut];
        return <button type="button" key={shortcut} disabled={saving} onClick={async () => {
          if (await onEdit({ type: 'add-shortcut', shortcut })) window.requestAnimationFrame(closePicker);
        }}><Icon size={15} />{name}<Plus size={14} /></button>;
      })}
    </div>}
  </footer>;
}
