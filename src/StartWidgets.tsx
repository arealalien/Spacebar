import { Check, ListChecks, Minus, Plus, SlidersHorizontal, X } from 'lucide-react';
import { useCallback, useEffect, useId, useMemo, useRef, useState, type CSSProperties } from 'react';
import { Calendar } from './Calendar';
import { CountdownWidget } from './CountdownTimer';
import { demoApps } from './model';
import { StartSpotify, StartSpotifyArtwork } from './SpotifyWidgets';
import { StartAppFolders, StartFolderArtwork } from './StartAppFolders';
import { StartCalendar } from './StartCalendar';
import { StartClock } from './StartClock';
import { CalendarDataProvider } from './startCalendar/CalendarData';
import { CompactCalendar } from './startCalendar/CompactCalendar';
import { QuickTasks } from './UtilityPanels';
import type { StartApp } from './startAppCatalog';
import { defaultSpotifyArtworkStyle, defaultStartClockStyle, isStartClock, spotifyArtworkProgress, startWidgetNames,
  type StartClockKind, type StartClockStyle, type EditStartLayout, type StartAppFolder,
  type StartPreferences, type StartSpotifyArtworkStyle, type StartWidgetKind, type useStartReorder } from './startLayout';
import { useStartWidgetResize } from './startWidgetResize';
import { useStartWidgetReflow } from './startWidgetReflow';
import { expandedStartGrid, startGridArea, startGridMaxRows } from './startWidgetGrid';
import type { StartGridPreview, StartWidgetGrid } from './useStartWidgetGrid';

type WidgetDrag = ReturnType<typeof useStartReorder<StartWidgetKind>>;
const widgetKinds = Object.keys(startWidgetNames) as StartWidgetKind[];
const noFolders: StartAppFolder[] = [];
const calendarExpandedKey = 'spacebar.start-calendar.expanded';
let lastCalendarExpanded: boolean | undefined;

function savedCalendarExpanded() {
  if (lastCalendarExpanded !== undefined) return lastCalendarExpanded;
  try { return localStorage.getItem(calendarExpandedKey) === 'true'; }
  catch { return false; }
}

function StartWidgetFace({ widget, onError, fullScreen, specimen, artworkStyle, clockStyle, calendarExpanded, onCalendarToggle, timerEditorOpen, onTimerEditorChange }: {
  widget: Exclude<StartWidgetKind, 'app-folders'>;
  onError: (error: unknown) => void;
  fullScreen: boolean;
  specimen?: boolean;
  artworkStyle?: StartSpotifyArtworkStyle;
  clockStyle?: StartClockStyle;
  calendarExpanded?: boolean;
  onCalendarToggle?: () => void;
  timerEditorOpen?: boolean;
  onTimerEditorChange?: (open: boolean) => void;
}) {
  if (isStartClock(widget)) {
    if (!specimen || widget === 'clock') return <StartClock widget={widget} style={clockStyle} specimen={specimen} />;
    return <div className="start-clock-previews">
      <StartClock widget={widget} specimen />
      <StartClock widget={widget} specimen style={{ ...defaultStartClockStyle, finish: 'spotify' }} />
    </div>;
  }
  switch (widget) {
    case 'calendar': return !fullScreen ? <div className="start-calendar"><Calendar /></div>
      : specimen ? <CalendarDataProvider enabled={false}><StartCalendar specimen /></CalendarDataProvider> : <StartCalendar />;
    case 'calendar-compact': return specimen ? <CalendarDataProvider enabled={false}><CompactCalendar specimen /></CalendarDataProvider>
      : calendarExpanded ? <StartCalendar onCollapse={onCalendarToggle} /> : <CompactCalendar onExpand={onCalendarToggle} />;
    case 'spotify': return <StartSpotify onError={onError} specimen={specimen} />;
    case 'spotify-artwork': return specimen ? <div className="start-spotify-artwork-previews">
      <StartSpotifyArtwork onError={onError} specimen />
      <StartSpotifyArtwork onError={onError} specimen style={{ shape: 'round' }} />
    </div> : <StartSpotifyArtwork onError={onError} style={artworkStyle} />;
    case 'countdown-timer': return <CountdownWidget surface="start" onError={onError} specimen={specimen}
      editorOpen={timerEditorOpen} onEditorChange={onTimerEditorChange} />;
    case 'quick-tasks': return <div className="start-widget-surface start-quick-tasks">
      {!specimen && <h3><ListChecks size={16} aria-hidden="true" />{startWidgetNames[widget]}</h3>}
      <QuickTasks onError={onError} autoFocus={false} specimen={specimen} />
    </div>;
  }
}

function StartClockOptions({ widget, style = defaultStartClockStyle, saving, onEdit }: {
  widget: StartClockKind; style?: StartClockStyle; saving: boolean; onEdit: EditStartLayout;
}) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const popup = useRef<HTMLDivElement>(null);

  const place = useCallback(() => {
    const panel = popup.current;
    const anchor = trigger.current?.getBoundingClientRect();
    if (!panel?.matches(':popover-open') || !anchor) return;
    panel.style.left = Math.max(8, Math.min(anchor.left, innerWidth - panel.offsetWidth - 8)) + 'px';
    panel.style.top = Math.max(8, Math.min(anchor.bottom + 6, innerHeight - panel.offsetHeight - 8)) + 'px';
  }, []);

  useEffect(() => {
    window.addEventListener('resize', place);
    document.addEventListener('scroll', place, true);
    return () => {
      window.removeEventListener('resize', place);
      document.removeEventListener('scroll', place, true);
    };
  }, [place]);

  function change(next: StartClockStyle) {
    if (!saving) void onEdit({ type: 'style-clock', widget, style: next });
  }

  return <>
    <button type="button" className="start-widget-options-button" ref={trigger} data-no-drag
      aria-label={`${startWidgetNames[widget]} options`} title="Clock options" popoverTarget={id}><SlidersHorizontal size={15} /></button>
    <div id={id} className="start-clock-options" role="group" aria-label={`${startWidgetNames[widget]} options`}
      ref={popup} popover="auto" data-no-drag aria-busy={saving} onToggle={place}
      onKeyDown={(event) => {
        if (event.key !== 'Escape') return;
        event.preventDefault();
        event.stopPropagation();
        popup.current?.hidePopover();
        trigger.current?.focus({ preventScroll: true });
      }}>
      {widget !== 'clock' && <div role="group" aria-label="Appearance">
        <button type="button" aria-pressed={style.finish === 'glass'} aria-disabled={saving || undefined}
          onClick={() => change({ ...style, finish: 'glass' })}>Glass</button>
        <button type="button" aria-pressed={style.finish === 'spotify'} aria-disabled={saving || undefined}
          onClick={() => change({ ...style, finish: 'spotify' })}>Spotify artwork</button>
      </div>}
      <div role="group" aria-label="Time format">
        {(['system', '12h', '24h'] as const).map((format, index) => <button type="button" key={format}
          aria-pressed={style.format === format} aria-disabled={saving || undefined}
          onClick={() => change({ ...style, format })}>{['System', 'AM/PM', '24-hour'][index]}</button>)}
      </div>
      <button type="button" className="start-clock-date-option" aria-pressed={style.showDate} aria-disabled={saving || undefined}
        onClick={() => change({ ...style, showDate: !style.showDate })}>
        Show date{style.showDate && <Check size={14} aria-hidden="true" />}
      </button>
    </div>
  </>;
}

function SpotifyArtworkOptions({ style = defaultSpotifyArtworkStyle, saving, onEdit }: {
  style?: StartSpotifyArtworkStyle; saving: boolean; onEdit: EditStartLayout;
}) {
  const [expanded, setExpanded] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const id = useId();
  const progress = spotifyArtworkProgress(style);

  function change(next: StartSpotifyArtworkStyle) {
    if (!saving) void onEdit({ type: 'style-spotify-artwork', style: next });
  }

  return <div className="start-spotify-artwork-options" data-no-drag
    onBlur={(event) => {
      if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setExpanded(false);
    }}
    onKeyDown={(event) => {
      if (event.key !== 'Escape' || !expanded) return;
      event.stopPropagation();
      setExpanded(false);
      trigger.current?.focus({ preventScroll: true });
    }}>
    <button ref={trigger} type="button" className="start-widget-options-button start-spotify-artwork-edit"
      aria-label="Spotify Artwork options" title="Spotify Artwork options" aria-expanded={expanded}
      aria-controls={expanded ? id : undefined} onClick={() => setExpanded(!expanded)}><SlidersHorizontal size={15} /></button>
    {expanded && <div className="start-spotify-artwork-choices" id={id} aria-busy={saving}>
      <div role="group" aria-label="Widget shape">
        <button type="button" aria-pressed={style.shape === 'square'} aria-disabled={saving || undefined}
          onClick={() => { if (style.shape !== 'square') change({ ...style, shape: 'square' }); }}>Square</button>
        <button type="button" aria-pressed={style.shape === 'round'} aria-disabled={saving || undefined}
          onClick={() => { if (style.shape !== 'round') change({ ...style, shape: 'round' }); }}>Round</button>
      </div>
      <div role="group" aria-label="Progress line">
        <button type="button" aria-pressed={progress === 'straight'} aria-disabled={saving || undefined}
          onClick={() => { if (progress !== 'straight') change({ ...style, progress: 'straight' }); }}>Straight</button>
        <button type="button" aria-pressed={progress === 'curved'} aria-disabled={saving || undefined}
          onClick={() => { if (progress !== 'curved') change({ ...style, progress: 'curved' }); }}>Curved</button>
      </div>
    </div>}
  </div>;
}

export function StartWidgetPicker({ widgets, fullScreen, drag, saving, onAdd, onClose, onError }: {
  widgets: StartWidgetKind[];
  fullScreen: boolean;
  drag: Pick<WidgetDrag, 'handle'>;
  saving: boolean;
  onAdd: (widget: StartWidgetKind) => Promise<boolean>;
  onClose: () => void;
  onError: (error: unknown) => void;
}) {
  const close = useRef<HTMLButtonElement>(null);
  return <aside id="start-widget-picker" className="start-widget-gallery" aria-labelledby="start-widget-picker-title">
    <header className="start-widget-gallery-heading">
      <div><h2 id="start-widget-picker-title">Widget gallery</h2><p>{fullScreen ? 'Drag into an open slot' : 'Drag into Widgets'}</p></div>
      <button ref={close} type="button" className="start-icon-button" aria-label="Close widget picker" title="Close widget picker" onClick={onClose}><X size={17} /></button>
    </header>
    <div className="start-widget-gallery-list">
      {widgetKinds.filter(widget => fullScreen || widget !== 'calendar-compact').map((widget) => {
        const installed = widgets.includes(widget);
        const name = startWidgetNames[widget];
        return <article key={widget} className="start-widget-option" data-installed={installed}
          {...(!installed && !saving ? drag.handle(widget) : {})} aria-keyshortcuts={undefined}>
          <div className="start-widget-specimen" data-kind={widget} inert aria-hidden="true">
            {widget === 'app-folders' ? <div className="start-folder-specimen">
              <StartFolderArtwork apps={demoApps} />
              <StartFolderArtwork apps={demoApps} design="grid" color="mint" />
            </div> : <StartWidgetFace widget={widget} fullScreen={fullScreen} onError={onError} specimen />}
          </div>
          <button type="button" className="start-widget-option-action" aria-label={installed ? `${name}, on Start` : `Add ${name}`}
            title={installed ? `${name} is on Start` : 'Drag to place or click to add'}
            disabled={installed || saving} onClick={async (event) => {
              const button = event.currentTarget;
              if (await onAdd(widget) && (document.activeElement === button || document.activeElement === document.body)) close.current?.focus();
            }}><span>{name}</span>{installed ? <Check size={14} /> : <Plus size={14} />}</button>
        </article>;
      })}
    </div>
  </aside>;
}

function StartSlotGuides({ grid, preview }: { grid: StartWidgetGrid; preview?: StartGridPreview }) {
  const { columns, visibleRows } = grid.metrics;
  const tiles = [...grid.layout];
  const occupied = tiles.filter(([widget]) => widget !== grid.dragging).map(([, tile]) => tile);
  const usedRows = Math.max(0, ...tiles.map(([, tile]) => tile.row + tile.rows));
  const previewEnd = preview ? preview.tile.row + preview.tile.rows : 0;
  const rows = Math.min(startGridMaxRows, Math.max(visibleRows, usedRows + 2, previewEnd));
  return <>
    {Array.from({ length: columns * rows }, (_, index) => {
      const row = Math.floor(index / columns);
      const column = index % columns;
      if (occupied.some(tile => row >= tile.row && row < tile.row + tile.rows && column >= tile.column && column < tile.column + tile.columns)) return null;
      return <i key={index} className="start-grid-slot" aria-hidden="true" style={startGridArea({ row, column, rows: 1, columns: 1 })} />;
    })}
    {preview && <div className="start-grid-preview" data-valid={preview.valid} aria-hidden="true" style={startGridArea(preview.tile)} />}
  </>;
}

export function StartWidgets({ widgets, fullScreen, sizes, artworkStyle, clockStyles, folders = noFolders, apps, editing, pickerOpen, pickerPending, saving, busy, reorder, grid,
  onPicker, onLaunch, onEdit, onMembership, onError }: {
  widgets: StartWidgetKind[];
  fullScreen: boolean;
  sizes?: StartPreferences['widgetSizes'];
  artworkStyle?: StartSpotifyArtworkStyle;
  clockStyles?: StartPreferences['clockStyles'];
  folders?: StartAppFolder[];
  apps?: StartApp[];
  editing: boolean;
  pickerOpen: boolean;
  pickerPending: boolean;
  saving: boolean;
  busy: boolean;
  reorder: WidgetDrag;
  grid: StartWidgetGrid;
  onPicker: () => void;
  onLaunch: (id: string) => void;
  onEdit: EditStartLayout;
  onMembership: (folderId: string, id: string, included: boolean) => void;
  onError: (error: unknown) => void;
}) {
  const addButton = useRef<HTMLButtonElement>(null);
  const resize = useStartWidgetResize(fullScreen && editing, sizes, grid);
  const [calendarExpanded, setCalendarExpanded] = useState(savedCalendarExpanded);
  const [timerEditorOpen, setTimerEditorOpen] = useState(false);
  const expanded = fullScreen && calendarExpanded && !editing;
  const timerExpanded = fullScreen && timerEditorOpen && !editing;
  const captureReflow = useStartWidgetReflow(expanded, grid.board);
  const layout = useMemo(() => expandedStartGrid(grid.layout, grid.metrics.columns, expanded, timerExpanded),
    [grid.layout, grid.metrics.columns, expanded, timerExpanded]);
  const visibleWidgets = (fullScreen
    ? [...layout].sort(([, a], [, b]) => a.row - b.row || a.column - b.column).map(([widget]) => widget)
    : widgets).filter((widget) => editing || folders.length || widget !== 'app-folders');
  const calendarLive = fullScreen && widgets.some(widget => widget === 'calendar' || widget === 'calendar-compact');

  function rememberCalendarExpansion(next: boolean) {
    setCalendarExpanded(next);
    lastCalendarExpanded = next;
    try { localStorage.setItem(calendarExpandedKey, String(next)); }
    catch { /* The current Start window still remembers the choice. */ }
  }

  function toggleCalendar() {
    captureReflow();
    rememberCalendarExpansion(!calendarExpanded);
  }

  return <CalendarDataProvider enabled={calendarLive}><section className="start-widgets-pane" aria-labelledby="start-widgets-title">
    <div className="start-section-heading">
      <h2 id="start-widgets-title">Widgets</h2>
      {editing && <button ref={addButton} type="button" className="start-widget-action"
        aria-expanded={pickerOpen} aria-controls={pickerOpen ? 'start-widget-picker' : undefined} disabled={pickerPending} onClick={onPicker}>
        <Plus size={15} />Add widgets
      </button>}
    </div>
    <div ref={grid.board} className="start-widgets-scroll" data-start-widget-drop-stack data-grid={fullScreen || undefined}
      data-dragging={(fullScreen ? grid.dragging : reorder.dragging) !== undefined || undefined} aria-busy={saving}
      style={fullScreen && grid.metrics.cell ? { '--start-grid-cell': `${grid.metrics.cell}px` } as CSSProperties : undefined}
      onDragOver={fullScreen ? grid.onDragOver : undefined} onDragLeave={fullScreen ? grid.onDragLeave : undefined}
      onDrop={fullScreen ? grid.onDrop : undefined}>
      {fullScreen && editing && <StartSlotGuides grid={grid} preview={resize.preview ?? grid.preview} />}
      {visibleWidgets.map((widget) => {
        const target = fullScreen ? undefined : reorder.target(widget);
        const drag = (fullScreen ? grid : reorder).handle(widget);
        const rect = resize.resizing === widget && resize.preview?.valid ? resize.preview.tile : layout.get(widget);
        const style = rect ? { ...startGridArea(rect), '--start-grid-tile-rows': rect.rows } as CSSProperties : target?.style;
        const clock = isStartClock(widget);
        return <section className="start-widget" key={widget} data-start-widget={widget} data-start-clock={clock || undefined}
          data-resizing={resize.resizing === widget || undefined}
          data-reordering={fullScreen ? grid.dragging === widget || undefined : target?.['data-reordering']}
          data-calendar-expanded={(widget === 'calendar-compact' && expanded) || undefined}
          data-timer-expanded={(widget === 'countdown-timer' && timerExpanded) || undefined}
          aria-label={editing ? startWidgetNames[widget] : undefined} tabIndex={editing ? 0 : undefined}
          title={editing ? (fullScreen ? 'Drag to move or use Alt + arrow keys' : 'Drag to reorder') : undefined}
          {...target} {...drag} style={style} draggable={drag.draggable && !resize.resizing}
          onKeyDown={(event) => { if (event.target === event.currentTarget) (fullScreen ? grid : reorder).moveWithKeys(event, widget); }}>
          {editing && <button type="button" className="start-widget-remove" aria-label={`Remove ${startWidgetNames[widget]} widget`}
            title={`Remove ${startWidgetNames[widget]}`} data-no-drag disabled={saving} onClick={async () => {
              if (await (fullScreen ? grid.remove(widget) : onEdit({ type: 'remove-widget', widget }))) {
                if (widget === 'calendar-compact') rememberCalendarExpansion(false);
                if (widget === 'countdown-timer') setTimerEditorOpen(false);
                addButton.current?.focus({ preventScroll: true });
              }
            }}><Minus size={15} strokeWidth={2.5} /></button>}
          {widget === 'app-folders' ? <StartAppFolders folders={folders} apps={apps}
            editing={editing} saving={saving} busy={busy} onLaunch={onLaunch} onEdit={onEdit} onMembership={onMembership} />
            : <div className="start-widget-content" inert={editing}>
              <StartWidgetFace widget={widget} fullScreen={fullScreen} artworkStyle={artworkStyle} onError={onError}
                clockStyle={clock ? clockStyles?.[widget] : undefined} calendarExpanded={expanded} onCalendarToggle={toggleCalendar}
                timerEditorOpen={fullScreen ? timerExpanded : undefined} onTimerEditorChange={fullScreen ? setTimerEditorOpen : undefined} />
            </div>}
          {editing && widget === 'spotify-artwork' && <SpotifyArtworkOptions style={artworkStyle} saving={saving} onEdit={onEdit} />}
          {editing && clock && <StartClockOptions widget={widget} style={clockStyles?.[widget]} saving={saving} onEdit={onEdit} />}
          {editing && fullScreen && <button type="button" className="start-widget-resize" data-no-drag
            aria-label={`Resize ${startWidgetNames[widget]} widget`} aria-keyshortcuts="ArrowLeft ArrowRight ArrowUp ArrowDown"
            title="Drag to resize or use the arrow keys"
            aria-disabled={saving || (resize.resizing !== undefined && resize.resizing !== widget) || undefined}
            {...resize.handle(widget)} />}
        </section>;
      })}
      {!fullScreen && editing && (reorder.dragging !== undefined || !widgets.length) && <div className="start-widget-drop-end" data-empty={!widgets.length}
        {...reorder.target()}>{!widgets.length && 'Drag a widget here'}</div>}
      {!editing && !widgets.length && <p className="start-widget-note">Use Edit Start to add widgets.</p>}
    </div>
  </section></CalendarDataProvider>;
}
