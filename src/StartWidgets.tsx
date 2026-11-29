import { Check, ListChecks, Minus, Plus, SlidersHorizontal, X } from 'lucide-react';
import { useId, useRef, useState, type CSSProperties } from 'react';
import { Calendar } from './Calendar';
import { CountdownWidget } from './CountdownTimer';
import { demoApps } from './model';
import { StartSpotify, StartSpotifyArtwork } from './SpotifyWidgets';
import { StartAppFolders, StartFolderArtwork } from './StartAppFolders';
import { StartCalendar } from './StartCalendar';
import { CalendarDataProvider } from './startCalendar/CalendarData';
import { CompactCalendar } from './startCalendar/CompactCalendar';
import { QuickTasks } from './UtilityPanels';
import type { StartApp } from './startAppCatalog';
import { defaultSpotifyArtworkStyle, spotifyArtworkProgress, startWidgetNames, type EditStartLayout, type StartAppFolder,
  type StartPreferences, type StartSpotifyArtworkStyle, type StartWidgetKind, type useStartReorder } from './startLayout';
import { useStartWidgetResize } from './startWidgetResize';
import { useStartWidgetReflow } from './startWidgetReflow';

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

function StartWidgetFace({ widget, onError, fullScreen, specimen, artworkStyle, calendarExpanded, onCalendarToggle }: {
  widget: Exclude<StartWidgetKind, 'app-folders'>;
  onError: (error: unknown) => void;
  fullScreen: boolean;
  specimen?: boolean;
  artworkStyle?: StartSpotifyArtworkStyle;
  calendarExpanded?: boolean;
  onCalendarToggle?: () => void;
}) {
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
    case 'countdown-timer': return <CountdownWidget surface="start" onError={onError} specimen={specimen} />;
    case 'quick-tasks': return <div className="start-widget-surface start-quick-tasks">
      {!specimen && <h3><ListChecks size={16} aria-hidden="true" />{startWidgetNames[widget]}</h3>}
      <QuickTasks onError={onError} autoFocus={false} specimen={specimen} />
    </div>;
  }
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
    <button ref={trigger} type="button" className="start-spotify-artwork-edit"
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

export function StartWidgetPicker({ widgets, fullScreen, reorder, saving, onAdd, onClose, onError }: {
  widgets: StartWidgetKind[];
  fullScreen: boolean;
  reorder: WidgetDrag;
  saving: boolean;
  onAdd: (widget: StartWidgetKind) => Promise<boolean>;
  onClose: () => void;
  onError: (error: unknown) => void;
}) {
  const close = useRef<HTMLButtonElement>(null);
  return <aside id="start-widget-picker" className="start-widget-gallery" aria-labelledby="start-widget-picker-title">
    <header className="start-widget-gallery-heading">
      <div><h2 id="start-widget-picker-title">Widget gallery</h2><p>Drag into Widgets</p></div>
      <button ref={close} type="button" className="start-icon-button" aria-label="Close widget picker" title="Close widget picker" onClick={onClose}><X size={17} /></button>
    </header>
    <div className="start-widget-gallery-list">
      {widgetKinds.filter(widget => fullScreen || widget !== 'calendar-compact').map((widget) => {
        const installed = widgets.includes(widget);
        const name = startWidgetNames[widget];
        return <article key={widget} className="start-widget-option" data-installed={installed}
          {...(!installed && !saving ? reorder.handle(widget) : {})} aria-keyshortcuts={undefined}>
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

export function StartWidgets({ widgets, fullScreen, sizes, artworkStyle, folders = noFolders, apps, editing, pickerOpen, pickerPending, saving, busy, reorder,
  onPicker, onLaunch, onEdit, onMembership, onError }: {
  widgets: StartWidgetKind[];
  fullScreen: boolean;
  sizes?: StartPreferences['widgetSizes'];
  artworkStyle?: StartSpotifyArtworkStyle;
  folders?: StartAppFolder[];
  apps?: StartApp[];
  editing: boolean;
  pickerOpen: boolean;
  pickerPending: boolean;
  saving: boolean;
  busy: boolean;
  reorder: WidgetDrag;
  onPicker: () => void;
  onLaunch: (id: string) => void;
  onEdit: EditStartLayout;
  onMembership: (folderId: string, id: string, included: boolean) => void;
  onError: (error: unknown) => void;
}) {
  const addButton = useRef<HTMLButtonElement>(null);
  const resize = useStartWidgetResize(fullScreen && editing, sizes, onEdit);
  const [calendarExpanded, setCalendarExpanded] = useState(savedCalendarExpanded);
  const expanded = fullScreen && calendarExpanded && !editing;
  const reflow = useStartWidgetReflow(expanded);
  const visibleWidgets = editing || folders.length ? widgets : widgets.filter((widget) => widget !== 'app-folders');
  const calendarLive = fullScreen && widgets.some(widget => widget === 'calendar' || widget === 'calendar-compact');

  function rememberCalendarExpansion(next: boolean) {
    setCalendarExpanded(next);
    lastCalendarExpanded = next;
    try { localStorage.setItem(calendarExpandedKey, String(next)); }
    catch { /* The current Start window still remembers the choice. */ }
  }

  function toggleCalendar() {
    reflow.capture();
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
    <div ref={reflow.board} className="start-widgets-scroll" data-start-widget-drop-stack data-grid={fullScreen || undefined}
      data-dragging={reorder.dragging !== undefined || undefined} aria-busy={saving}>
      {visibleWidgets.map((widget) => {
        const target = reorder.target(widget);
        const drag = reorder.handle(widget);
        const size = resize.sizeFor(widget);
        const style = size
          ? { ...target.style, '--start-size-columns': size.columns, '--start-size-rows': size.rows } as CSSProperties
          : target.style;
        return <section className="start-widget" key={widget} data-start-widget={widget} data-resizing={resize.resizing === widget || undefined}
          data-calendar-expanded={(widget === 'calendar-compact' && expanded) || undefined}
          data-default-size={(widget === 'spotify-artwork' && (!size || (size.columns === 1 && size.rows === 2))) || undefined}
          aria-label={editing ? startWidgetNames[widget] : undefined} tabIndex={editing ? 0 : undefined}
          title={editing ? 'Drag to reorder' : undefined}
          {...target} {...drag} style={style} draggable={drag.draggable && !resize.resizing}
          onKeyDown={(event) => { if (event.target === event.currentTarget) reorder.moveWithKeys(event, widget); }}>
          {editing && <button type="button" className="start-widget-remove" aria-label={`Remove ${startWidgetNames[widget]} widget`}
            title={`Remove ${startWidgetNames[widget]}`} data-no-drag disabled={saving} onClick={async () => {
              if (await onEdit({ type: 'remove-widget', widget })) {
                if (widget === 'calendar-compact') rememberCalendarExpansion(false);
                addButton.current?.focus({ preventScroll: true });
              }
            }}><Minus size={15} strokeWidth={2.5} /></button>}
          {widget === 'app-folders' ? <StartAppFolders folders={folders} apps={apps}
            editing={editing} saving={saving} busy={busy} onLaunch={onLaunch} onEdit={onEdit} onMembership={onMembership} />
            : <div className="start-widget-content" inert={editing}>
              <StartWidgetFace widget={widget} fullScreen={fullScreen} artworkStyle={artworkStyle} onError={onError}
                calendarExpanded={expanded} onCalendarToggle={toggleCalendar} />
            </div>}
          {editing && widget === 'spotify-artwork' && <SpotifyArtworkOptions style={artworkStyle} saving={saving} onEdit={onEdit} />}
          {editing && fullScreen && <button type="button" className="start-widget-resize" data-no-drag
            aria-label={`Resize ${startWidgetNames[widget]} widget`} aria-keyshortcuts="ArrowLeft ArrowRight ArrowUp ArrowDown"
            title="Drag to resize or use the arrow keys"
            aria-disabled={saving || (resize.resizing !== undefined && resize.resizing !== widget) || undefined}
            {...resize.handle(widget)} />}
        </section>;
      })}
      {editing && (reorder.dragging !== undefined || !widgets.length) && <div className="start-widget-drop-end" data-empty={!widgets.length}
        {...reorder.target()}>{!widgets.length && 'Drag a widget here'}</div>}
      {!editing && !widgets.length && <p className="start-widget-note">Use Edit Start to add widgets.</p>}
    </div>
  </section></CalendarDataProvider>;
}
