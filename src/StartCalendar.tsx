import { CalendarSync, ChevronLeft, ChevronRight, Minimize2, Plus } from 'lucide-react';
import { useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { useCalendarData, useCalendarItems } from './startCalendar/CalendarData';
import { CalendarSources, CalendarSourceToggle, EventEditor, ImportedEventDialog } from './startCalendar/CalendarDialogs';
import { CalendarMonth, CalendarWeek, CalendarYear } from './startCalendar/CalendarViews';
import { addDays, calendarSourceInfo, calendarSources, dateAt, dateFromKey, dateKey, formatWeek, indexDays, monthLabel, monthName, stepPeriod,
  views, visibleDays, weekday, type CalendarEvent, type CalendarItem, type CalendarLabel,
  type CalendarView } from './startCalendar/model';
import './StartCalendar.css';

const viewKey = 'spacebar.start-calendar.view';
const yearLabel = new Intl.DateTimeFormat(undefined, { year: 'numeric' });
type Overlay = { type: 'sources' } | { type: 'event'; day: Date; hour: number; item?: CalendarItem };

function savedView(): CalendarView {
  try {
    const view = localStorage.getItem(viewKey);
    if (view === 'week' || view === 'year') return view;
  } catch { /* Storage can be disabled. */ }
  return 'month';
}

function previewItems(today: Date) {
  const notes = [
    [0, 'Design review', 'violet'],
    [2, 'Send the draft', 'mint'],
    [-4, 'Coffee', 'amber'],
  ] as const;
  return notes.map(([offset, title, color]) => {
    const date = dateKey(addDays(today, offset));
    return { id: date, source: 'local', title, label: '', details: '', color, start: date, end: date, allDay: true } satisfies CalendarItem;
  });
}

export function StartCalendar({ specimen = false, onCollapse }: { specimen?: boolean; onCollapse?: () => void }) {
  const { now, value, loading, readFailed, retry, feeds, storeSchedule } = useCalendarData();
  const today = new Date(now);
  const todayKey = dateKey(today);
  const [view, setView] = useState<CalendarView>(() => specimen ? 'month' : savedView());
  const [cursor, setCursor] = useState(() => addDays(today, 0));
  const [overlay, setOverlay] = useState<Overlay>();
  const [weekScroll, setWeekScroll] = useState(0);
  const cursorKey = dateKey(cursor);
  const page = useRef<HTMLDivElement>(null);
  const restoreDateFocus = useRef(false);
  const dates = useMemo(() => view === 'year' ? [] : visibleDays(cursor, view), [view, cursor]);
  const items = useCalendarItems(cursor.getFullYear());
  const displayed = useMemo(() => specimen ? previewItems(dateFromKey(todayKey)) : items, [specimen, todayKey, items]);
  const index = useMemo(() => indexDays(displayed, dates[0] ?? dateAt(cursor.getFullYear(), 0, 1),
    dates.at(-1) ?? dateAt(cursor.getFullYear(), 11, 31)), [displayed, dates, cursor]);
  const heading = view === 'year' ? yearLabel.format(cursor) : view === 'month' ? monthName.format(cursor) : formatWeek(dates);
  const period = view === 'month' ? monthLabel.format(cursor) : heading;
  const periodKey = view === 'week' ? dateKey(dates[0]) : cursorKey.slice(0, view === 'month' ? 7 : 4);
  const closeOverlay = () => setOverlay(undefined);

  useLayoutEffect(() => {
    if (!restoreDateFocus.current) return;
    restoreDateFocus.current = false;
    const button = page.current?.querySelector<HTMLButtonElement>(`[data-date="${cursorKey}"]`);
    button?.focus({ preventScroll: true });
    button?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }, [cursorKey, view]);

  function changeView(next: CalendarView) {
    setView(next);
    try { localStorage.setItem(viewKey, next); } catch { /* Keep the current session usable. */ }
  }

  function pickDay(date: Date) {
    if (view === 'month' && date.getMonth() !== cursor.getMonth()) restoreDateFocus.current = true;
    setCursor(date);
  }

  function useMonth(date: Date) {
    restoreDateFocus.current = true;
    setCursor(date);
    changeView('month');
  }

  function moveDate(event: KeyboardEvent<HTMLButtonElement>, day: Date) {
    const steps: Record<string, number> = {
      ArrowLeft: -1, ArrowRight: 1, ArrowUp: view === 'week' ? -1 : -7, ArrowDown: view === 'week' ? 1 : 7,
      Home: -weekday(day), End: 6 - weekday(day),
    };
    const amount = steps[event.key];
    if (amount === undefined || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    if (!amount) return;
    restoreDateFocus.current = true;
    setCursor(addDays(day, amount));
  }

  function openEvent(item: CalendarItem) {
    setOverlay({ type: 'event', item, day: dateFromKey(item.start), hour: 9 });
  }

  function createEvent(day: Date, hour: number) {
    if (value) setOverlay({ type: 'event', day, hour });
  }

  async function saveEvent(event: CalendarEvent) {
    await storeSchedule(schedule => ({
      ...schedule,
      events: schedule.events.some(item => item.id === event.id)
        ? schedule.events.map(item => item.id === event.id ? event : item) : [...schedule.events, event],
    }));
    setCursor(dateFromKey(event.start));
  }

  function saveLabel(label: CalendarLabel) {
    return storeSchedule(schedule => ({
      ...schedule,
      labels: schedule.labels.some(item => item.id === label.id)
        ? schedule.labels.map(item => item.id === label.id ? label : item) : [...schedule.labels, label],
    }));
  }

  const connected = calendarSources.filter(source => !!feeds[source].settings.url);
  const sourceError = calendarSources.some(source => feeds[source].settingsError || feeds[source].feedError);
  const dayNavigation = { dates, activeDay: cursorKey, today: todayKey, index, onDay: pickDay, onDayKey: moveDate };
  return <section className="start-calendar-widget" data-specimen={specimen || undefined}
    data-expandable={!!onCollapse || undefined} aria-label="Calendar">
    <header className="calendar-header">
      <div className="calendar-toolbar">
        <div className="calendar-views" role="group" aria-label="Calendar view">
          {(Object.keys(views) as CalendarView[]).map(mode => <button key={mode} type="button" aria-pressed={mode === view}
            onClick={() => changeView(mode)}>{views[mode]}</button>)}
        </div>
        <div className="calendar-toolbar-actions">
          {connected.length > 0 && <div className="calendar-source-toggles" role="group" aria-label="Imported calendars" data-count={connected.length}>
            {connected.map(source => <CalendarSourceToggle key={source} source={source} feed={feeds[source]} inline />)}
          </div>}
          <button type="button" className="calendar-icon-button calendar-source-button" title="Calendar sources" aria-label="Calendar sources" aria-haspopup="dialog"
            data-error={sourceError || undefined} onClick={() => setOverlay({ type: 'sources' })}><CalendarSync size={16} aria-hidden="true" /></button>
          <button type="button" className="calendar-primary calendar-add" disabled={!value} aria-label="New event" title="New event"
            onClick={() => createEvent(cursor, 9)}><Plus size={15} aria-hidden="true" /><span>New event</span></button>
          {onCollapse && <button type="button" className="calendar-icon-button" data-calendar-size-toggle
            aria-label="Collapse calendar" aria-expanded="true" title="Collapse calendar"
            onClick={onCollapse}><Minimize2 size={16} aria-hidden="true" /></button>}
        </div>
      </div>
      <div className="calendar-period-row">
        <h3 aria-live={specimen ? undefined : 'polite'} title={period} data-view={view}>
          <span>{heading}</span>{view !== 'year' && <small>{yearLabel.format(cursor)}</small>}
        </h3>
        <div className="calendar-navigation" role="group" aria-label="Calendar navigation">
          <button type="button" className="calendar-icon-button" aria-label={`Previous ${view}`} title={`Previous ${view}`}
            onClick={() => setCursor(date => stepPeriod(date, view, -1))}><ChevronLeft size={17} aria-hidden="true" /></button>
          <button type="button" className="calendar-today" onClick={() => {
            setCursor(addDays(today, 0));
            if (view === 'week') setWeekScroll(request => request + 1);
          }}>Today</button>
          <button type="button" className="calendar-icon-button" aria-label={`Next ${view}`} title={`Next ${view}`}
            onClick={() => setCursor(date => stepPeriod(date, view, 1))}><ChevronRight size={17} aria-hidden="true" /></button>
        </div>
      </div>
    </header>
    {readFailed && <div className="calendar-read-error" role="alert">Couldn’t load your events.
      <button type="button" onClick={retry}>Retry</button></div>}
    {calendarSources.map(source => feeds[source].visibilityError && <p key={source} className="calendar-read-error" role="alert">
      Couldn’t update visibility for {calendarSourceInfo[source].name}.
    </p>)}
    <div className="calendar-page" key={view + periodKey} data-view={view} ref={page}>
      {view === 'month' ? <CalendarMonth {...dayNavigation} cursor={cursor} onItem={openEvent} specimen={specimen} />
        : view === 'week' ? <CalendarWeek {...dayNavigation} now={today} scrollRequest={weekScroll} ready={!loading && !!value} onItem={openEvent}
          onCreate={createEvent} onShowDay={useMonth} />
        : <CalendarYear cursor={cursor} today={todayKey} index={index} onMonth={useMonth} />}
    </div>
    {overlay?.type === 'sources' && <CalendarSources feeds={feeds} onClose={closeOverlay} />}
    {overlay?.type === 'event' && (overlay.item && overlay.item.source !== 'local'
      ? <ImportedEventDialog event={overlay.item} onClose={closeOverlay} />
      : value && <EventEditor day={overlay.day} hour={overlay.hour} event={overlay.item} labels={value.labels}
        onSave={saveEvent} onSaveLabel={saveLabel} onClose={closeOverlay}
        onDelete={(id) => storeSchedule(schedule => ({ ...schedule, events: schedule.events.filter(item => item.id !== id) }))} />)}
  </section>;
}
