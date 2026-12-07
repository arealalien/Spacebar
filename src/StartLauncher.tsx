import { invoke } from '@tauri-apps/api/core';
import { Check, Heart, LayoutGrid, List, LoaderCircle, LockKeyhole, Power, RotateCw, Search, SlidersHorizontal, X } from 'lucide-react';
import { useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react';
import { AppIcon } from './AppIcon';
import { StartAppMenu, type StartAppMenuTarget } from './StartAppMenu';
import { StartShortcuts } from './StartShortcuts';
import { StartWidgetPicker, StartWidgets } from './StartWidgets';
import { refreshStartAppIcon, useStartApps, useStartIcons, type StartApp } from './startAppCatalog';
import { defaultFullScreenWidgets, defaultStartWidgets, useStartReorder, type StartLayoutEdit, type StartPickerPlacement, type StartPreferences, type StartShortcut } from './startLayout';
import { useStartWidgetGrid } from './useStartWidgetGrid';

const powerOptions = {
  lock: { label: 'Lock', icon: LockKeyhole },
  restart: { label: 'Restart', icon: RotateCw },
  shutdown: { label: 'Shut down', icon: Power },
};
type PowerAction = keyof typeof powerOptions;
type StartAction = PowerAction | StartShortcut;
const appNames = new Intl.Collator(undefined, { sensitivity: 'base', numeric: true });
const noFavorites: string[] = [];
const appBatchSize = 48;
let lastStartPreferences: StartPreferences | undefined;

function groupApps(apps: StartApp[]) {
  const groups = new Map<string, StartApp[]>();
  for (const app of apps) {
    const letter = app.name.trim().normalize().match(/^\p{L}/u)?.[0].toLocaleUpperCase() ?? '#';
    const group = groups.get(letter);
    if (group) group.push(app);
    else groups.set(letter, [app]);
  }
  return [...groups].sort(([a], [b]) => {
    if (a === '#') return -1;
    if (b === '#') return 1;
    return appNames.compare(a, b);
  });
}

function useStartPreferences() {
  const [state, setState] = useState<{ value?: StartPreferences; error?: string }>(() => ({ value: lastStartPreferences }));
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let active = true;
    const before = lastStartPreferences;
    void invoke<StartPreferences>('read_start_preferences').then((value) => {
      if (!active) return;
      if (lastStartPreferences === before) lastStartPreferences = value;
      setState({ value: lastStartPreferences });
    }, (error) => {
      if (active) setState({ value: lastStartPreferences, error: String(error) });
    });
    return () => { active = false; };
  }, [attempt]);
  return { ...state, retry: () => { setState({}); setAttempt((count) => count + 1); } };
}

function moveAppFocus(event: KeyboardEvent<HTMLDivElement>) {
  const { key, currentTarget } = event;
  const horizontal = key === 'ArrowLeft' || key === 'ArrowRight';
  const vertical = key === 'ArrowUp' || key === 'ArrowDown';
  const grid = currentTarget.dataset.layout === 'grid';
  if (!vertical && !(grid && horizontal)) return;
  const buttons = [...currentTarget.querySelectorAll<HTMLButtonElement>('button[data-start-app]:enabled')];
  const index = buttons.indexOf(event.target as HTMLButtonElement);
  if (index < 0) return;
  event.preventDefault();
  if (!grid || horizontal) {
    const direction = key === 'ArrowLeft' || key === 'ArrowUp' ? -1 : 1;
    buttons[index + direction]?.focus();
    return;
  }
  const from = buttons[index].getBoundingClientRect();
  const direction = key === 'ArrowUp' ? -1 : 1;
  const nearby = buttons.map((button) => {
    const box = button.getBoundingClientRect();
    return { button, row: (box.top - from.top) * direction, distance: Math.abs(box.left - from.left) };
  }).filter(({ row }) => row > 1);
  nearby.sort((a, b) => a.row - b.row || a.distance - b.distance);
  nearby[0]?.button.focus();
}

function AppsPane({ catalog, layout, layoutControl, favorites, menuTarget, busy, saving, launching, onLaunch, onAppMenu, onReorder }: {
  catalog: ReturnType<typeof useStartApps>;
  layout: StartPreferences['appLayout'];
  layoutControl: ReactNode;
  favorites: string[];
  menuTarget?: StartAppMenuTarget;
  busy: boolean;
  saving: boolean;
  launching?: string;
  onLaunch: (id: string) => void;
  onAppMenu: (target: StartAppMenuTarget) => void;
  onReorder: (key: string, anchor: string, before: boolean) => void;
}) {
  const { apps, error, retry } = catalog;
  const [query, setQuery] = useState('');
  const [appLimit, setAppLimit] = useState(appBatchSize);
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const moreApps = useRef<HTMLDivElement>(null);
  useEffect(() => { search.current?.focus(); }, []);

  const term = query.trim().toLocaleLowerCase();
  const sorted = useMemo(() => apps?.slice().sort((a, b) => appNames.compare(a.name, b.name)), [apps]);
  const visibleApps = useMemo(() => sorted?.filter((app) => app.name.toLocaleLowerCase().includes(term)), [sorted, term]);
  const pinned = useMemo(() => favorites.flatMap((key) => {
    const app = visibleApps?.find((app) => app.favoriteKey === key);
    return app ? [app] : [];
  }), [favorites, visibleApps]);
  const groups = useMemo(() => {
    const shown = new Set(pinned.map((app) => app.id));
    return visibleApps && groupApps(visibleApps.filter((app) => !shown.has(app.id)));
  }, [visibleApps, pinned]);
  const shown = useMemo(() => {
    const favorites = pinned.slice(0, appLimit);
    let remaining = appLimit - favorites.length;
    const sections = [];
    for (const [letter, entries] of groups ?? []) {
      if (!remaining) break;
      const rows = entries.slice(0, remaining);
      sections.push([letter, rows] as const);
      remaining -= rows.length;
    }
    return { favorites, sections, apps: [...favorites, ...sections.flatMap(([, entries]) => entries)] };
  }, [groups, pinned, appLimit]);
  const hasMoreApps = (visibleApps?.length ?? 0) > appLimit;
  useEffect(() => {
    if (!hasMoreApps || !moreApps.current || !list.current) return;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      setAppLimit((limit) => limit + appBatchSize);
    }, { root: list.current, rootMargin: '0px 0px 240px' });
    observer.observe(moreApps.current);
    return () => observer.disconnect();
  }, [appLimit, hasMoreApps]);
  const icons = useStartIcons(list, shown.apps);
  const firstApp = pinned[0] ?? groups?.[0]?.[1][0];
  const reorder = useStartReorder(pinned.map((app) => app.favoriteKey), pinned.length > 1 && !saving && !busy,
    layout === 'grid', (key, anchor, before) => { if (anchor) onReorder(key, anchor, before); });

  function renderApps(entries: StartApp[], favoriteGroup = false) {
    return <ul className="start-app-items">{entries.map((app) => {
      const opening = launching === app.id;
      return <li key={app.id} {...(favoriteGroup ? reorder.target(app.favoriteKey) : {})}>
        <button type="button" data-start-app={app.id} data-launching={opening || undefined}
        aria-busy={opening || undefined} aria-haspopup="menu" aria-expanded={menuTarget?.app.id === app.id}
        disabled={busy} title={app.name} onClick={() => onLaunch(app.id)}
        {...(favoriteGroup ? reorder.handle(app.favoriteKey) : {})}
        onContextMenu={(event) => {
          event.preventDefault();
          onAppMenu({ app, button: event.currentTarget, x: event.clientX, y: event.clientY });
        }}
        onKeyDown={(event) => {
          if (favoriteGroup && reorder.moveWithKeys(event, app.favoriteKey)) return;
          if (event.key !== 'ContextMenu' && !(event.shiftKey && event.key === 'F10')) return;
          event.preventDefault();
          const { left, bottom } = event.currentTarget.getBoundingClientRect();
          onAppMenu({ app, button: event.currentTarget, x: left, y: bottom });
        }}>
        <span className="start-app-icon" aria-hidden="true">
          <AppIcon app={{ id: app.id, icon: icons.get(app.id) ?? undefined }} loading={!icons.has(app.id)} />
        </span>
        <span className="start-app-name">{app.name}</span>
        {opening && <LoaderCircle className="start-app-spinner" size={15} aria-hidden="true" />}
      </button></li>;
    })}</ul>;
  }

  return <section className="start-apps-pane" aria-labelledby="start-apps-title">
    <div className="start-section-heading">
      <h2 id="start-apps-title">Apps</h2>
      {layoutControl}
    </div>
    <form className="start-search" onSubmit={(event) => {
      event.preventDefault();
      if (term && firstApp && !busy) onLaunch(firstApp.id);
    }}>
      <Search size={16} aria-hidden="true" />
      <input ref={search} aria-label="Search apps" placeholder="Search apps" aria-controls="start-app-results"
        value={query} autoComplete="off" onChange={(event) => {
          setQuery(event.currentTarget.value);
          setAppLimit(appBatchSize);
          if (list.current) list.current.scrollTop = 0;
        }} onKeyDown={(event) => {
          if (event.key !== 'ArrowDown') return;
          event.preventDefault();
          list.current?.querySelector<HTMLButtonElement>('button[data-start-app]:enabled')?.focus();
        }} />
      {query && <button type="button" aria-label="Clear search" title="Clear search" onClick={() => {
        setQuery('');
        setAppLimit(appBatchSize);
        search.current?.focus();
      }}><X size={15} /></button>}
    </form>
    <div ref={list} id="start-app-results" className="start-apps" data-layout={layout}
      aria-busy={!apps && !error} onKeyDown={moveAppFocus}>
      {error ? <div className="start-message">
        <p className="system-panel-note" role="status" title={error}>Couldn’t load apps.</p>
        <button type="button" onClick={retry}>Try again</button>
      </div> : !groups ? <>
        <p className="system-panel-note" role="status">Loading apps…</p>
        <div className="start-app-skeleton" aria-hidden="true">
          {Array.from({ length: layout === 'grid' ? 12 : 9 }, (_, index) =>
            <div key={index}><i /><span /></div>)}
        </div>
      </> : !firstApp ? <p className="system-panel-note" role="status">
        {term ? 'No apps match your search.' : 'No apps found.'}
      </p> : <>
        {!!shown.favorites.length && <section className="start-app-group start-favorites" aria-labelledby="start-favorites-title">
          <h3 id="start-favorites-title"><Heart size={14} aria-hidden="true" />Favorites</h3>
          {renderApps(shown.favorites, true)}
        </section>}
        {shown.sections.map(([letter, entries]) => <section key={letter} className="start-app-group">
          <h3>{letter}</h3>
          {renderApps(entries)}
        </section>)}
        {hasMoreApps && <div ref={moreApps} className="start-apps-more" aria-hidden="true" />}
      </>}
    </div>
  </section>;
}

function StartPower({ busy, onAction }: { busy: boolean; onAction: (action: PowerAction, confirmed?: boolean) => void }) {
  const [view, setView] = useState<'options' | Exclude<PowerAction, 'lock'>>();
  const anchor = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const popup = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!view) return;
    const focusTarget = view === 'options' ? popup.current : popup.current?.querySelector('button');
    focusTarget?.focus({ preventScroll: true });
    const dismissOutside = (event: PointerEvent) => {
      if (!anchor.current?.contains(event.target as Node)) setView(undefined);
    };
    window.addEventListener('pointerdown', dismissOutside, true);
    return () => window.removeEventListener('pointerdown', dismissOutside, true);
  }, [view]);

  return <div className="start-power-anchor" ref={anchor} onBlur={(event) => {
    if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setView(undefined);
  }} onKeyDown={(event) => {
    if (!view || event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    if (view === 'options') {
      setView(undefined);
      trigger.current?.focus({ preventScroll: true });
    } else {
      setView('options');
    }
  }}>
    <button ref={trigger} type="button" className="start-power" disabled={busy} aria-haspopup="dialog"
      aria-expanded={!!view} aria-controls={view ? 'start-power-popup' : undefined}
      onClick={() => setView(view ? undefined : 'options')}><Power size={16} />Power</button>
    {view && <div id="start-power-popup" className="start-power-popup" ref={popup} role="dialog" tabIndex={-1}
      aria-label={view === 'options' ? 'Power options' : `Confirm ${powerOptions[view].label.toLowerCase()}`}>
      {view === 'options' ? (Object.keys(powerOptions) as PowerAction[]).map((action) => {
        const { label, icon: Icon } = powerOptions[action];
        return <button key={action} type="button" disabled={busy}
          onClick={() => { if (action === 'lock') onAction(action); else setView(action); }}>
          <Icon size={15} />{label}
        </button>;
      }) : <>
        <p>{powerOptions[view].label} this PC?</p>
        <div className="start-power-confirmation">
          <button type="button" disabled={busy} onClick={() => setView('options')}>Cancel</button>
          <button type="button" className="start-power-confirm" disabled={busy}
            onClick={() => onAction(view, true)}>{powerOptions[view].label}</button>
        </div>
      </>}
    </div>}
  </div>;
}

export function StartLauncher({ fullScreen, onClose, onError, decoration, error }: {
  fullScreen: boolean;
  onClose: () => void;
  onError: (error: unknown) => void;
  decoration: (pickerOpen: boolean) => ReactNode;
  error: string;
}) {
  const catalog = useStartApps();
  const configuration = useStartPreferences();
  const [saved, setSaved] = useState<StartPreferences>();
  const preferences = saved ?? configuration.value;
  const [saving, setSaving] = useState(false);
  const writing = useRef(false);
  const [pane, setPane] = useState<'apps' | 'widgets'>('apps');
  const [editing, setEditing] = useState(false);
  const [picker, setPicker] = useState<StartPickerPlacement | 'inline'>();
  const [pickerPending, setPickerPending] = useState(false);
  const pickerRequest = useRef(false);
  const editButton = useRef<HTMLButtonElement>(null);
  const [pending, setPending] = useState<{ app?: string }>();
  const [menu, setMenu] = useState<StartAppMenuTarget>();
  const favorites = preferences?.favorites ?? noFavorites;
  const widgets = fullScreen ? preferences?.widgetGrid ?? defaultFullScreenWidgets : preferences?.widgetStack ?? defaultStartWidgets;
  const widgetReorder = useStartReorder(widgets, !fullScreen && editing && !saving, false, (widget, anchor, before) => {
    if (!widgets.includes(widget)) {
      void editLayout({ type: 'add-widget', widget, anchor, before });
    } else {
      const target = anchor ?? widgets.at(-1);
      if (target && target !== widget) void editLayout({ type: 'move-widget', widget, anchor: target, before });
    }
  });
  const widgetGrid = useStartWidgetGrid({ widgets, fullScreen, editing, saving, sizes: preferences?.widgetSizes,
    slots: preferences?.widgetSlots, onEdit: editLayout });

  async function setPickerVisible(visible: boolean) {
    if (fullScreen) {
      setPicker(visible ? 'inline' : undefined);
      return true;
    }
    if (pickerRequest.current) return false;
    pickerRequest.current = true;
    setPickerPending(true);
    try {
      const placement = await invoke<StartPickerPlacement | null>('set_start_widget_picker', { visible });
      setPicker(placement ?? undefined);
      return true;
    } catch (error) {
      onError(error);
      return false;
    } finally {
      pickerRequest.current = false;
      setPickerPending(false);
    }
  }

  async function closePicker() {
    if (await setPickerVisible(false)) {
      window.requestAnimationFrame(() => {
        document.querySelector<HTMLButtonElement>('.start-widgets-pane .start-widget-action')?.focus();
      });
    }
  }

  async function toggleEditing() {
    if (pickerRequest.current) return;
    if (editing) {
      if (picker && !await setPickerVisible(false)) return;
      setEditing(false);
      editButton.current?.focus();
    } else {
      setMenu(undefined);
      setPane('widgets');
      setEditing(true);
    }
  }

  async function run(command: string, args: Record<string, unknown>, app?: string) {
    if (pending) return;
    setPending({ app });
    try { await invoke(command, args); }
    catch (error) { onError(error); }
    finally { setPending(undefined); }
  }

  function launch(id: string) { if (!editing) void run('launch_start_app', { id }, id); }
  function dismissMenu(restoreFocus = false) {
    if (restoreFocus) menu?.button.focus({ preventScroll: true });
    setMenu(undefined);
  }

  async function save(command: string, args: Record<string, unknown>) {
    if (!preferences || writing.current) return false;
    writing.current = true;
    setSaving(true);
    try {
      const next = await invoke<StartPreferences>(command, args);
      lastStartPreferences = next;
      setSaved(next);
      return true;
    } catch (error) {
      onError(error);
      return false;
    } finally {
      writing.current = false;
      setSaving(false);
    }
  }

  async function toggleFavorite(target: StartAppMenuTarget) {
    const { id, favoriteKey } = target.app;
    dismissMenu(true);
    if (!await save('set_start_favorite', { id, favorite: !favorites.includes(favoriteKey) })) return;
    window.requestAnimationFrame(() => {
      [...document.querySelectorAll<HTMLButtonElement>('.start-apps button[data-start-app]')]
        .find((button) => button.dataset.startApp === id)?.focus();
    });
  }
  function action(action: StartAction, confirmed = false) { void run('start_action', { action, confirmed }); }
  function editLayout(edit: StartLayoutEdit) { return save('edit_start_layout', { edit }); }
  function setMembership(folderId: string, id: string, included: boolean) {
    void save('set_start_folder_app', { folderId, id, included });
  }
  function changeLayout(appLayout: StartPreferences['appLayout']) {
    if (preferences?.appLayout !== appLayout) void save('save_start_preferences', { preferences: { appLayout } });
  }

  const pickerPlacement = typeof picker === 'object' ? picker : undefined;
  return <div className="start-window" data-picker={picker === 'inline' ? 'bottom' : pickerPlacement?.side}
    style={pickerPlacement && { '--start-picker-size': `${pickerPlacement.size}px`, '--start-picker-gap': `${pickerPlacement.gap}px` } as CSSProperties}
    onClick={(event) => {
      if (fullScreen && !editing && !menu && event.target === event.currentTarget) onClose();
    }}
    onKeyDown={(event) => {
      if (event.key !== 'Escape' || !editing) return;
      event.stopPropagation();
      if (picker) void closePicker();
      else void toggleEditing();
    }}>
    {fullScreen && decoration(!!picker)}
    <div className="start-frame">
      <div className="start-surface start-launcher" data-editing={editing || undefined}>
        {!fullScreen && decoration(!!picker)}
        <header className="start-header">
          <h1 id="system-panel-title">Spacebar Start</h1>
          <div className="start-header-actions">
            <button ref={editButton} type="button" className="start-icon-button start-edit" aria-pressed={editing}
              aria-label={editing ? 'Done editing Start' : 'Edit Start'} title={editing ? 'Done editing Start' : 'Edit Start'}
              disabled={!preferences} aria-busy={pickerPending || undefined} onClick={() => void toggleEditing()}>
              {editing ? <Check size={20} /> : <SlidersHorizontal size={19} />}
            </button>
            <button type="button" className="start-close" aria-label="Close Start" title="Close Start" onClick={onClose}><X size={17} /></button>
          </div>
        </header>
        <div className="start-pane-switch" role="group" aria-label="Start menu panels">
          <button type="button" aria-pressed={pane === 'apps'} onClick={() => setPane('apps')}>Apps</button>
          <button type="button" aria-pressed={pane === 'widgets'} onClick={() => setPane('widgets')}>Widgets</button>
        </div>
        <div className="start-workspace" data-pane={pane}>
          <AppsPane catalog={catalog} layout={preferences?.appLayout ?? 'list'} favorites={favorites} menuTarget={menu}
            busy={!!pending} saving={saving} launching={pending?.app}
            onReorder={(key, anchor, before) => void editLayout({ type: 'move-favorite', key, anchor, before })}
            onLaunch={launch} onAppMenu={(target) => {
              if (pending) return;
              target.button.focus({ preventScroll: true });
              setMenu(target);
            }}
            layoutControl={configuration.error && !preferences
              ? <button type="button" className="start-layout-retry" title={configuration.error} onClick={configuration.retry}>Retry layout</button>
              : <div className="start-layout-switch" role="group" aria-label="App layout" aria-busy={saving}>
                <button type="button" aria-label="List view" title="List view" disabled={!preferences}
                  aria-pressed={(preferences?.appLayout ?? 'list') === 'list'} onClick={() => void changeLayout('list')}><List size={16} /></button>
                <button type="button" aria-label="Grid view" title="Grid view" disabled={!preferences}
                  aria-pressed={preferences?.appLayout === 'grid'} onClick={() => void changeLayout('grid')}><LayoutGrid size={15} /></button>
              </div>} />
          <StartWidgets widgets={widgets} fullScreen={fullScreen} sizes={fullScreen ? preferences?.widgetSizes : undefined}
            artworkStyle={preferences?.spotifyArtworkStyle} clockStyles={preferences?.clockStyles}
            folders={preferences?.appFolders} apps={catalog.apps} editing={editing} saving={saving} busy={!!pending}
            reorder={widgetReorder} grid={widgetGrid} pickerOpen={!!picker} pickerPending={pickerPending}
            onPicker={() => { if (picker) void closePicker(); else void setPickerVisible(true); }}
            onLaunch={launch} onEdit={editLayout} onMembership={setMembership} onError={onError} />
        </div>
        <StartShortcuts shortcuts={preferences?.shortcuts} editing={editing} saving={saving} busy={!!pending} onAction={action} onEdit={editLayout}>
          <StartPower busy={!!pending} onAction={action} />
        </StartShortcuts>
        {error && <p className="system-panel-error" role="alert">{error}</p>}
      </div>
    </div>
    {editing && picker && <StartWidgetPicker widgets={widgets} fullScreen={fullScreen} drag={fullScreen ? widgetGrid : widgetReorder} saving={saving}
      onError={onError} onClose={() => void closePicker()} onAdd={fullScreen ? widgetGrid.add : (widget) => editLayout({ type: 'add-widget', widget })} />}
    {menu && <StartAppMenu key={menu.app.id} target={menu} favorite={favorites.includes(menu.app.favoriteKey)}
      canFavorite={!!preferences && !saving} dismiss={dismissMenu} onFavorite={() => void toggleFavorite(menu)}
      folders={widgets.includes('app-folders') ? preferences?.appFolders : undefined}
      onAddToFolder={(folderId) => {
        dismissMenu(true);
        setMembership(folderId, menu.app.id, true);
      }}
      onRefreshIcon={() => {
        dismissMenu(true);
        void refreshStartAppIcon(menu.app.id).catch(onError);
      }}
      onCommand={(session, command) => {
        dismissMenu(true);
        void run('invoke_start_app_menu', { session, command });
      }}
      onWindowsMenu={() => {
        const { x, y } = menu;
        dismissMenu(true);
        void run('open_start_app_menu', { id: menu.app.id, anchor: { left: x, right: x, top: y, bottom: y } });
      }} />}
  </div>;
}
