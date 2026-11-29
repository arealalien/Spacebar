import { Check, ChevronDown, Pencil, Plus } from 'lucide-react';
import { useId, useLayoutEffect, useRef, useState } from 'react';
import { calendarColors, type CalendarColor, type CalendarLabel } from './model';

type LabelDraft = { label: CalendarLabel; isNew: boolean };

export function EventLabelPicker({ labels, selectedId, busy, onSelect, onSave }: {
  labels: CalendarLabel[]; selectedId?: string; busy: boolean;
  onSelect: (id?: string) => void; onSave: (label: CalendarLabel) => Promise<boolean>;
}) {
  const [expanded, setExpanded] = useState(false);
  const [draft, setDraft] = useState<LabelDraft>();
  const [error, setError] = useState('');
  const trigger = useRef<HTMLButtonElement>(null);
  const nameInput = useRef<HTMLInputElement>(null);
  const field = useId();
  const selection = useId();
  const panel = useId();
  const selected = labels.find(label => label.id === selectedId);
  const editing = !!draft;

  useLayoutEffect(() => { if (editing) nameInput.current?.focus(); }, [editing]);

  function close() {
    setExpanded(false);
    setDraft(undefined);
    setError('');
    trigger.current?.focus({ preventScroll: true });
  }

  function choose(id?: string) {
    onSelect(id);
    close();
  }

  function edit(label?: CalendarLabel) {
    setError('');
    setDraft({ label: label ?? { id: crypto.randomUUID(), name: '', color: 'violet' }, isNew: !label });
  }

  async function saveLabel() {
    if (!draft || busy) return;
    const name = draft.label.name.trim();
    if (!name) { setError('Enter a label name.'); nameInput.current?.focus(); return; }
    const folded = name.toLowerCase();
    if (labels.some(label => label.id !== draft.label.id && label.color === draft.label.color && label.name.toLowerCase() === folded)) {
      setError('A label with that name and color already exists.');
      return;
    }
    setError('');
    if (await onSave({ ...draft.label, name })) {
      if (draft.isNew) onSelect(draft.label.id);
      close();
    } else {
      setError('Couldn’t save the label. Try again.');
    }
  }

  return <div className="calendar-label-picker" onKeyDown={(event) => {
    if (event.key !== 'Escape' || !expanded || busy) return;
    event.preventDefault();
    event.stopPropagation();
    close();
  }}>
    <span id={field} className="calendar-label-caption">Label</span>
    <button ref={trigger} type="button" className="calendar-label-trigger" aria-labelledby={`${field} ${selection}`}
      aria-expanded={expanded} aria-controls={expanded ? panel : undefined} aria-disabled={busy || undefined}
      onClick={() => {
        if (busy) return;
        if (expanded) close();
        else setExpanded(true);
      }}>
      <i className="calendar-label-dot" data-color={selected?.color} aria-hidden="true" />
      <span id={selection}>{selected?.name ?? 'No label'}</span><ChevronDown size={16} aria-hidden="true" />
    </button>
    {expanded && <div id={panel} className="calendar-label-panel">
      {draft ? <div className="calendar-label-editor" role="group" aria-label={draft.isNew ? 'New label' : 'Edit label'}>
        <label className="calendar-field">Label name<input ref={nameInput} value={draft.label.name} maxLength={40}
          placeholder="e.g. Travel" readOnly={busy} onChange={(event) => {
            setDraft({ ...draft, label: { ...draft.label, name: event.currentTarget.value } });
            setError('');
          }} onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); void saveLabel(); } }} /></label>
        <div className="calendar-label-colors">
          <span className="calendar-label-caption">Label color</span>
          <div className="calendar-palette" role="group" aria-label="Label color">
            {(Object.keys(calendarColors) as CalendarColor[]).map(color =>
              <button key={color} type="button" data-color={color} aria-label={calendarColors[color]}
                title={calendarColors[color]} aria-pressed={draft.label.color === color} disabled={busy}
                onClick={() => { setDraft({ ...draft, label: { ...draft.label, color } }); setError(''); }}>
                {draft.label.color === color && <Check size={15} aria-hidden="true" />}
              </button>)}
          </div>
        </div>
        {error && <p className="calendar-dialog-error" role="alert">{error}</p>}
        <div className="calendar-label-actions">
          <button type="button" className="calendar-secondary" disabled={busy} onClick={close}>Cancel label edit</button>
          <button type="button" className="calendar-primary" disabled={busy} onClick={() => void saveLabel()}>
            {busy ? 'Saving…' : 'Save label'}
          </button>
        </div>
      </div> : <>
        <div className="calendar-label-options" role="group" aria-label="Event labels">
          <button type="button" className="calendar-label-option" aria-pressed={!selected} onClick={() => choose()}>
            <i className="calendar-label-dot" aria-hidden="true" /><span>No label</span>{!selected && <Check size={15} aria-hidden="true" />}
          </button>
          {labels.map(label => <div className="calendar-label-row" key={label.id}>
            <button type="button" className="calendar-label-option" aria-pressed={label.id === selectedId} onClick={() => choose(label.id)}>
              <i className="calendar-label-dot" data-color={label.color} aria-hidden="true" />
              <span>{label.name}</span>{label.id === selectedId && <Check size={15} aria-hidden="true" />}
            </button>
            <button type="button" className="calendar-icon-button calendar-label-edit" aria-label={`Edit ${label.name} label`}
              title={`Edit ${label.name} label`} onClick={() => edit(label)}><Pencil size={14} aria-hidden="true" /></button>
          </div>)}
        </div>
        <button type="button" className="calendar-label-add" onClick={() => edit()}><Plus size={15} aria-hidden="true" />New label</button>
      </>}
    </div>}
  </div>;
}
