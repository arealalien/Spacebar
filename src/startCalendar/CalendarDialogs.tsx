import { X } from 'lucide-react';
import { useId, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { EventLabelPicker } from './EventLabelPicker';
import { addDays, dateKey, itemDateRange, itemTime, type CalendarEvent, type CalendarItem, type CalendarLabel } from './model';
import type { useOutlookCalendar } from './useOutlookCalendar';

function CalendarDialog({ title, children, busy = false, eventEditor = false, onClose }: {
  title: string; children: ReactNode; busy?: boolean; eventEditor?: boolean; onClose: () => void;
}) {
  const titleId = useId();
  const editor = useRef<HTMLDialogElement>(null);

  useLayoutEffect(() => {
    const dialog = editor.current;
    if (!dialog) return;
    dialog.showModal();
    dialog.querySelector<HTMLElement>('[data-calendar-focus]')?.focus();
    return () => dialog.close();
  }, []);

  return <dialog ref={editor} className="calendar-dialog" data-event-editor={eventEditor || undefined} aria-labelledby={titleId}
    onCancel={(event) => { event.preventDefault(); if (!busy) onClose(); }}
    onKeyDown={(event) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      if (!busy) onClose();
    }}>
    <header className="calendar-dialog-heading">
      <h3 id={titleId}>{title}</h3>
      <button type="button" className="calendar-icon-button" aria-label="Close" title="Close"
        disabled={busy} onClick={onClose}><X size={17} aria-hidden="true" /></button>
    </header>
    {children}
  </dialog>;
}

const hourValue = (hour: number) => String(hour % 24).padStart(2, '0') + ':00';

export function EventEditor({ day, hour, event, labels, onSave, onSaveLabel, onDelete, onClose }: {
  day: Date; hour: number; event?: CalendarEvent; labels: CalendarLabel[]; onClose: () => void;
  onSave: (event: CalendarEvent) => Promise<void>; onSaveLabel: (label: CalendarLabel) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
}) {
  const [allDay, setAllDay] = useState(event?.allDay ?? false);
  const [labelId, setLabelId] = useState(event?.labelId);
  const [startDay, setStartDay] = useState(event?.start.slice(0, 10) ?? dateKey(day));
  const [endDay, setEndDay] = useState(event?.end.slice(0, 10) ?? dateKey(addDays(day, Number(hour === 23))));
  const [startTime, setStartTime] = useState(event?.start.slice(11) || hourValue(hour));
  const [endTime, setEndTime] = useState(event?.end.slice(11) || hourValue(hour + 1));
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);

  async function commit(operation: () => Promise<void>, closeOnSuccess = true) {
    if (pending.current) return false;
    pending.current = true;
    setBusy(true);
    setError('');
    try {
      await operation();
      if (closeOnSuccess) onClose();
      return true;
    } catch {
      if (closeOnSuccess) setError('Couldn’t save the change. Try again.');
      return false;
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  function save(form: FormEvent<HTMLFormElement>) {
    form.preventDefault();
    const fields = new FormData(form.currentTarget);
    const title = String(fields.get('title') ?? '').trim();
    const start = allDay ? startDay : startDay + 'T' + startTime;
    const end = allDay ? endDay : endDay + 'T' + endTime;
    if (!title) { setError('Enter a title for the event.'); return; }
    if (allDay ? end < start : end <= start) {
      setError(allDay ? 'The end date must be on or after the start date.' : 'The event must end after it starts.');
      return;
    }
    void commit(() => onSave({
      id: event?.id ?? crypto.randomUUID(), title, start, end, allDay, labelId,
      details: String(fields.get('details') ?? ''),
    }));
  }

  return <CalendarDialog title={event ? 'Edit event' : 'New event'} busy={busy} eventEditor onClose={onClose}>
    <form className="calendar-dialog-form" onSubmit={save} onInput={() => { if (error) setError(''); }}>
      <div className="calendar-event-fields">
        <label className="calendar-field">Title<input data-calendar-focus name="title" required maxLength={120}
          defaultValue={event?.title} placeholder="Event name" readOnly={busy} /></label>
        <EventLabelPicker labels={labels} selectedId={labelId} busy={busy} onSelect={setLabelId}
          onSave={(label) => commit(() => onSaveLabel(label), false)} />
        <section className="calendar-event-schedule" aria-label="Schedule">
          <header>
            <h4>Schedule</h4>
            <label className="calendar-checkbox calendar-event-all-day">All day
              <input type="checkbox" role="switch" checked={allDay} disabled={busy}
                onChange={(change) => setAllDay(change.currentTarget.checked)} />
            </label>
          </header>
          <div className="calendar-event-times" data-all-day={allDay || undefined}>
            <label className="calendar-field">Start date<input type="date" required value={startDay} min="0001-01-01" max="9999-12-31"
              readOnly={busy} onChange={(change) => {
                const next = change.currentTarget.value;
                setStartDay(next);
                if (next > endDay) setEndDay(next);
              }} /></label>
            {!allDay && <label className="calendar-field">Start time<input type="time" required value={startTime}
              readOnly={busy} onChange={(change) => setStartTime(change.currentTarget.value)} /></label>}
            <label className="calendar-field">End date<input type="date" required value={endDay} min={startDay} max="9999-12-31"
              readOnly={busy} onChange={(change) => setEndDay(change.currentTarget.value)} /></label>
            {!allDay && <label className="calendar-field">End time<input type="time" required value={endTime}
              readOnly={busy} onChange={(change) => setEndTime(change.currentTarget.value)} /></label>}
          </div>
        </section>
        <label className="calendar-field">Details<textarea name="details" rows={2} maxLength={2000}
          defaultValue={event?.details} placeholder="Add details" readOnly={busy} /></label>
      </div>
      {error && <p className="calendar-dialog-error" role="alert">{error}</p>}
      <footer className="calendar-dialog-actions">
        {event && <button type="button" className="calendar-remove" disabled={busy}
          onClick={() => void commit(() => onDelete(event.id))}>Delete event</button>}
        <div className="calendar-event-actions">
          <button type="button" className="calendar-secondary" disabled={busy} onClick={onClose}>Cancel</button>
          <button type="submit" className="calendar-primary" disabled={busy}>Save event</button>
        </div>
      </footer>
    </form>
  </CalendarDialog>;
}

export function OutlookEventDialog({ event, onClose }: { event: CalendarItem; onClose: () => void }) {
  return <CalendarDialog title={event.title} onClose={onClose}>
    <div className="calendar-event-details">
      <p>{itemDateRange(event)} · {itemTime(event)}</p>
      <div className="calendar-event-tags">
        <span>Outlook</span>{event.label && <span>{event.label}</span>}
      </div>
      {event.details && <p className="calendar-event-description">{event.details}</p>}
    </div>
  </CalendarDialog>;
}

export function CalendarSources({ outlook, onClose }: { outlook: ReturnType<typeof useOutlookCalendar>; onClose: () => void }) {
  const [draft, setDraft] = useState<string>();
  const [error, setError] = useState('');
  const { settings, saving } = outlook;
  const url = draft ?? settings.url;

  async function change(settings: typeof outlook.settings, connect = false) {
    setError('');
    try {
      await outlook.save(settings, connect);
      setDraft(undefined);
    } catch (reason) {
      setError(typeof reason === 'string' ? reason : 'Couldn’t connect this Outlook calendar.');
    }
  }

  return <CalendarDialog title="Outlook calendar" busy={saving} onClose={onClose}>
    {outlook.loading ? <p className="calendar-source-message" role="status">Loading Outlook settings…</p> : outlook.settingsError ?
      <div className="calendar-source-actions"><p role="alert">Couldn’t read Outlook settings.</p>
        <button type="button" onClick={outlook.retrySettings}>Retry</button></div> :
      <form className="calendar-dialog-form" onSubmit={(event) => {
        event.preventDefault();
        if (url.trim()) void change({ url: url.trim(), visible: true }, true);
      }}>
        <p className="calendar-source-message">In Outlook on the web, open <strong>Settings → Calendar → Shared calendars</strong> and copy the published ICS link. Anyone with that link can see the details Outlook publishes.</p>
        <label className="calendar-field">Outlook ICS link<input type="password" autoComplete="off" spellCheck={false} maxLength={4096}
          required data-calendar-focus value={url} placeholder="Paste the published ICS link" readOnly={saving}
          onChange={(event) => { setDraft(event.currentTarget.value); setError(''); }} /></label>
        {settings.url && <div className="calendar-source-actions">
          <label className="calendar-checkbox"><input type="checkbox" checked={settings.visible} disabled={saving}
            onChange={(event) => void change({ ...settings, visible: event.currentTarget.checked })} />Show Outlook events</label>
          <button type="button" disabled={saving || outlook.refreshing || !settings.visible} onClick={outlook.refresh}>Refresh</button>
        </div>}
        {outlook.refreshing && <p className="calendar-source-message" role="status">Refreshing Outlook…</p>}
        {error && <p className="calendar-dialog-error" role="alert">{error}</p>}
        {!error && outlook.feedError && settings.visible && <p className="calendar-dialog-error" role="alert">Couldn’t refresh Outlook. Try Refresh or update the link.</p>}
        <footer className="calendar-dialog-actions">
          {settings.url && <button type="button" className="calendar-remove" disabled={saving}
            onClick={() => void change({ url: '', visible: false })}>Disconnect</button>}
          <button type="submit" className="calendar-primary" disabled={saving || !url.trim() || url.trim() === settings.url}>
            {saving ? 'Saving…' : settings.url ? 'Update link' : 'Connect'}
          </button>
        </footer>
      </form>}
  </CalendarDialog>;
}
