import { FileUp, Pencil, RotateCcw, Save, Share2, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { dockFileExtension } from './dockShare';
import { desktop } from './model';
import { exportSavedDock, importSavedDock, readSavedDocks, type SavedDockEdit, type SavedDockList } from './savedDocks';

export function SavedDocksPage({ title, description, ready, busy: saving, onEdit }: {
  title: string;
  description: string;
  ready: boolean;
  busy: boolean;
  onEdit: (edit: SavedDockEdit) => Promise<SavedDockList>;
}) {
  const [list, setList] = useState<SavedDockList>();
  const [name, setName] = useState('');
  const [renaming, setRenaming] = useState<{ id: string; name: string }>();
  const [deleting, setDeleting] = useState<string>();
  const [status, setStatus] = useState('');
  const [error, setError] = useState('');
  const [transfer, setTransfer] = useState<'share' | 'import'>();
  const fileInput = useRef<HTMLInputElement>(null);
  const busy = saving || transfer !== undefined;
  useEffect(() => {
    let alive = true;
    void readSavedDocks()
      .then((docks) => { if (alive) setList(docks); })
      .catch((error) => { if (alive) setError(String(error)); });
    return () => { alive = false; };
  }, []);

  function run(edit: SavedDockEdit, message: string, done?: () => void) {
    setError('');
    setStatus('');
    void onEdit(edit).then((next) => {
      setList(next);
      setStatus(message);
      done?.();
    }).catch((error) => setError(String(error)));
  }

  async function shareDock(id: string, name: string) {
    setTransfer('share');
    setError('');
    setStatus('');
    try {
      if (await exportSavedDock(id)) setStatus(`Saved a dock file for ${name}.`);
    } catch (error) { setError(String(error)); }
    finally { setTransfer(undefined); }
  }

  async function importDock(file?: File) {
    setTransfer('import');
    setError('');
    setStatus('');
    try {
      const next = await importSavedDock(file);
      if (next) {
        setList(next);
        setStatus(`Added ${next.docks[0].name} to your saved docks.`);
      }
    } catch (error) { setError(String(error)); }
    finally { setTransfer(undefined); }
  }

  return <section className="saved-docks-page" aria-label="Manage saved docks" aria-busy={busy}>
    <header className="page-heading saved-docks-heading">
      <div><h1>{title}</h1><p>{description}</p></div>
      <button className="preset-button saved-dock-import" type="button" disabled={busy || !list}
        onClick={() => { if (desktop) void importDock(); else fileInput.current?.click(); }}>
        <FileUp size={16} />Import dock
      </button>
      {!desktop && <input ref={fileInput} type="file" accept={dockFileExtension} hidden onChange={(event) => {
        const file = event.currentTarget.files?.[0];
        event.currentTarget.value = '';
        if (file) void importDock(file);
      }} />}
    </header>
    <div className="saved-docks-panel">
      <form className="save-dock-form" onSubmit={(event) => {
        event.preventDefault();
        const label = name.trim();
        if (label) run({ type: 'save', id: crypto.randomUUID(), name: label }, `Saved ${label}.`, () => setName(''));
      }}>
        <div><h2>Save current dock</h2><p>Save your layout, appearance, motion, widgets, and app order together.</p></div>
        <div className="saved-dock-actions">
          <input aria-label="Dock name" placeholder="Dock name" value={name} maxLength={64} required autoComplete="off"
            disabled={busy} onChange={(event) => setName(event.currentTarget.value)} />
          <button className="preset-button primary" type="submit" disabled={!ready || !list || busy || !name.trim()}><Save size={15} />Save dock</button>
        </div>
      </form>
      {list && list.docks.length > 0 && <ul className="saved-dock-list">
        {list.docks.map((dock) => {
          const current = list.activeId === dock.id;
          return <li key={dock.id} className="saved-dock-row" aria-current={current || undefined}>
            {renaming?.id === dock.id ? <form className="saved-dock-inline" onSubmit={(event) => {
              event.preventDefault();
              const label = renaming.name.trim();
              if (label) run({ type: 'rename', id: dock.id, name: label }, `Renamed to ${label}.`, () => setRenaming(undefined));
            }}>
              <input aria-label={`Rename ${dock.name}`} value={renaming.name} maxLength={64} autoFocus required disabled={busy}
                onChange={(event) => setRenaming({ ...renaming, name: event.currentTarget.value })} />
              <button className="preset-button primary" type="submit" disabled={busy || !renaming.name.trim()}>Rename</button>
              <button className="preset-button" type="button" disabled={busy} onClick={() => setRenaming(undefined)}>Cancel</button>
            </form> : deleting === dock.id ? <div className="saved-dock-inline">
              <span>Delete “{dock.name}”?</span>
              <button className="preset-button danger" disabled={busy} onClick={() => run({ type: 'delete', id: dock.id }, `Deleted ${dock.name}.`, () => setDeleting(undefined))}>Delete</button>
              <button className="preset-button" disabled={busy} onClick={() => setDeleting(undefined)}>Cancel</button>
            </div> : <>
              <div className="saved-dock-info">
                <div><strong>{dock.name}</strong>{current && <span className="saved-dock-current">Current</span>}</div>
                <small>{dock.edge} edge · {dock.material} · {dock.widgetCount} {dock.widgetCount === 1 ? 'widget' : 'widgets'}</small>
              </div>
              <div className="saved-dock-actions">
                {current && <button className="preset-button" disabled={busy} onClick={() => run({ type: 'update', id: dock.id }, `Saved changes to ${dock.name}.`)}>Save changes</button>}
                <button className="preset-button" disabled={busy} aria-label={current ? `Restore ${dock.name}` : `Use ${dock.name}`}
                  title={current ? 'Restore saved version' : undefined} onClick={() => run({ type: 'load', id: dock.id }, `Using ${dock.name}.`)}>
                  {current ? <RotateCcw size={15} /> : 'Use dock'}
                </button>
                <button className="preset-button" disabled={busy} aria-label={`Share ${dock.name}`} title="Save a dock file with its original widget images"
                  onClick={() => void shareDock(dock.id, dock.name)}><Share2 size={15} />Share</button>
                <button className="preset-button" disabled={busy} aria-label={`Rename ${dock.name}`} title="Rename saved dock"
                  onClick={() => { setDeleting(undefined); setRenaming({ id: dock.id, name: dock.name }); }}><Pencil size={15} /></button>
                <button className="preset-button" disabled={busy} aria-label={`Delete ${dock.name}`} title="Delete saved dock"
                  onClick={() => { setRenaming(undefined); setDeleting(dock.id); }}><Trash2 size={15} /></button>
              </div>
            </>}
          </li>;
        })}
      </ul>}
    </div>
    {error ? <p className="saved-dock-feedback" role="alert">{error}</p> : <p className="saved-dock-feedback" role="status">
      {transfer === 'share' ? 'Preparing dock file…' : transfer === 'import' ? 'Importing dock…' : saving ? 'Saving…'
        : status || (!list ? 'Loading saved docks…' : list.docks.length ? 'Use a saved dock to edit it. Save changes when you’re done.' : '')}
    </p>}
  </section>;
}
