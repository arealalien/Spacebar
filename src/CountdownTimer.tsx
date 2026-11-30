import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Pause, Pencil, Play, RotateCcw, Volume2, X } from 'lucide-react';
import { Fragment, useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type FormEvent, type MouseEvent } from 'react';
import { FlipTile } from './FlipTile';
import { desktop } from './model';
import { dockPopupAnchor } from './widgets';

const chimes = { bell: 'Bell', glass: 'Glass', marimba: 'Marimba', pulse: 'Pulse', rise: 'Rise' } as const;
type Chime = keyof typeof chimes;
type Timer = { title: string; durationSeconds: number; chime: Chime; revision: number } & (
  { phase: 'ready' } | { phase: 'running'; endsAtMs: number } | { phase: 'paused'; remainingMs: number }
);
type Action = { type: 'start' | 'pause' | 'reset' } | { type: 'configure'; title: string; durationSeconds: number; chime: Chime };
type Surface = 'dock' | 'start' | 'panel';

const preview: Timer = { title: 'Espresso', durationSeconds: 30, chime: 'bell', revision: 0, phase: 'paused', remainingMs: 16000 };
const initial: Timer = { title: 'Timer', durationSeconds: 300, chime: 'bell', revision: 0, phase: 'ready' };
const durationFields = [
  { name: 'hours', label: 'Hours', max: 99, seconds: 3600 },
  { name: 'minutes', label: 'Minutes', max: 59, seconds: 60 },
  { name: 'seconds', label: 'Seconds', max: 59, seconds: 1 },
] as const;

function useTimer(live: boolean) {
  const [timer, setTimer] = useState<Timer>();
  const [error, setError] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const publish = useCallback((next: Timer) => {
    setTimer(current => !current || next.revision > current.revision ? next : current);
    setError(false);
  }, []);

  useEffect(() => {
    if (!live) return;
    let mounted = true;
    const subscription = listen<Timer>('countdown-timer-changed', ({ payload }) => {
      if (mounted) publish(payload);
    });
    void subscription.then(() => invoke<Timer>('read_countdown_timer')).then(next => {
      if (mounted) publish(next);
    }).catch(() => { if (mounted) setError(true); });
    return () => {
      mounted = false;
      void subscription.then(unlisten => unlisten()).catch(console.error);
    };
  }, [live, attempt, publish]);

  return { timer, error, publish, retry: () => { setError(false); setAttempt(current => current + 1); } };
}

function secondsAt(timer: Timer, now: number) {
  if (timer.phase === 'paused') return Math.ceil(timer.remainingMs / 1000);
  if (timer.phase === 'running') return Math.max(0, Math.min(timer.durationSeconds, Math.ceil((timer.endsAtMs - now) / 1000)));
  return timer.durationSeconds;
}

function useCountdownReading(timer: Timer, active: boolean) {
  const deadline = timer.phase === 'running' ? timer.endsAtMs : undefined;
  const [clock, setClock] = useState(() => {
    const now = Date.now();
    return { now, previous: now, deadline };
  });
  useLayoutEffect(() => {
    if (!deadline || !active) return;
    const endsAt = deadline;
    let timeout = 0;
    function tick(advance: boolean) {
      window.clearTimeout(timeout);
      const now = Date.now();
      setClock(last => ({ now, previous: advance ? last.now : now, deadline: endsAt }));
      const remaining = endsAt - now;
      if (!document.hidden && remaining > 0) timeout = window.setTimeout(() => tick(true), (remaining - 1) % 1000 + 1);
    }
    const sync = () => tick(false);
    sync();
    document.addEventListener('visibilitychange', sync);
    return () => { window.clearTimeout(timeout); document.removeEventListener('visibilitychange', sync); };
  }, [deadline, active]);

  const seconds = secondsAt(timer, clock.now);
  const previous = secondsAt(timer, clock.previous);
  return { seconds, previous: active && clock.deadline === deadline && previous === seconds + 1 ? previous : seconds };
}

function timeParts(seconds: number, hours: boolean) {
  const minutes = Math.floor(seconds / 60);
  const groups = hours ? [Math.floor(minutes / 60), minutes % 60, seconds % 60] : [minutes, seconds % 60];
  return groups.map(value => String(value).padStart(2, '0'));
}

function CountdownReadout({ seconds, previous, hours, waiting }: {
  seconds: number; previous: number; hours: boolean; waiting: boolean;
}) {
  const parts = timeParts(seconds, hours);
  const before = timeParts(previous, hours);
  return <div className="countdown-display">
    <time className="countdown-readout" role="timer" data-hours={hours || undefined}
      dateTime={waiting ? undefined : 'PT' + seconds + 'S'}
      aria-label={waiting ? 'Loading timer' : 'Time remaining, ' + parts.join(':')}>
      {parts.map((value, index) => <Fragment key={index}>
        {index > 0 && <span className="countdown-colon" aria-hidden="true" />}
        <FlipTile value={waiting ? '––' : value} previous={waiting ? '––' : before[index]} />
      </Fragment>)}
    </time>
  </div>;
}

function TimerEditor({ id, timer, busy, autoFocus, onAction, onError, onClose }: {
  id: string; timer: Timer; busy: boolean; autoFocus: boolean;
  onAction: (action: Action) => Promise<boolean>;
  onError?: (error: unknown) => void;
  onClose?: () => void;
}) {
  const [chime, setChime] = useState(timer.chime);
  const [previewing, setPreviewing] = useState(false);

  async function playPreview() {
    setPreviewing(true);
    onError?.('');
    try { await invoke('preview_countdown_chime', { chime }); }
    catch (error) { onError?.(error); }
    finally { setPreviewing(false); }
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const durationSeconds = durationFields.reduce((total, { name, seconds }) => total + Number(fields.get(name)) * seconds, 0);
    if (await onAction({ type: 'configure', title: String(fields.get('title')).trim(), durationSeconds, chime })) onClose?.();
  }

  return <form className="countdown-editor" id={id} onSubmit={event => void save(event)} onKeyDown={event => {
    if (event.key === 'Escape' && onClose) { event.stopPropagation(); onClose(); }
  }}>
    <label className="countdown-field"><span>Timer title</span>
      <input type="text" name="title" defaultValue={timer.title} required maxLength={64} autoFocus={autoFocus} />
    </label>
    <fieldset>
      <legend>Duration</legend>
      <div className="countdown-duration">
        {durationFields.map(({ name, label, max, seconds }) => <label className="countdown-field" key={name}>
          <span>{label}</span>
          <input type="number" name={name} min={0} max={max} step={1} inputMode="numeric"
            defaultValue={Math.floor(timer.durationSeconds / seconds) % (max + 1)} />
        </label>)}
      </div>
    </fieldset>
    <div className="countdown-chime">
      <label className="countdown-field"><span>Chime</span>
        <select value={chime} onChange={event => setChime(event.currentTarget.value as Chime)}>
          {Object.entries(chimes).map(([value, name]) => <option key={value} value={value}>{name}</option>)}
        </select>
      </label>
      <button type="button" className="countdown-preview" aria-label="Preview chime" title="Preview chime"
        disabled={previewing} onClick={() => void playPreview()}><Volume2 size={17} aria-hidden="true" /></button>
    </div>
    <div className="countdown-editor-actions">
      <button type="button" className="countdown-reset" disabled={busy || timer.phase === 'ready'}
        onClick={() => void onAction({ type: 'reset' })}><RotateCcw size={14} aria-hidden="true" />Reset</button>
      {onClose && <button type="button" aria-label="Close timer settings" title="Close timer settings" onClick={onClose}><X size={16} /></button>}
      <button type="submit" className="countdown-save" disabled={busy}>Save</button>
    </div>
  </form>;
}

export function CountdownWidget({ surface, specimen = false, active = true, onError, editorOpen, onEditorChange }: {
  surface: Surface; specimen?: boolean; active?: boolean; onError?: (error: unknown) => void;
  editorOpen?: boolean; onEditorChange?: (open: boolean) => void;
}) {
  const dock = surface === 'dock';
  const demo = specimen || !desktop;
  const state = useTimer(!demo);
  const timer = demo ? preview : state.timer ?? initial;
  const { seconds, previous } = useCountdownReading(timer, active);
  const running = timer.phase === 'running' && seconds > 0;
  const done = timer.phase === 'running' && seconds === 0;
  const waiting = !demo && !state.timer;
  const [localEditing, setLocalEditing] = useState(false);
  const editing = editorOpen ?? localEditing;
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const titleButton = useRef<HTMLButtonElement>(null);
  const editorId = useId();

  function setEditing(next: boolean) {
    if (editorOpen === undefined) setLocalEditing(next);
    onEditorChange?.(next);
  }

  async function act(action: Action) {
    if (pending.current) return false;
    pending.current = true;
    setBusy(true);
    onError?.('');
    try {
      const next = await invoke<Timer>('edit_countdown_timer', { action });
      state.publish(next);
      return true;
    } catch (error) {
      onError?.(error);
      return false;
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  function closeEditor() {
    setEditing(false);
    titleButton.current?.focus({ preventScroll: true });
  }

  function openEditor(event: MouseEvent<HTMLButtonElement>) {
    if (dock) {
      const face = event.currentTarget.closest<HTMLElement>('.countdown-widget') ?? event.currentTarget;
      void invoke('open_system_panel', { panel: 'countdown-timer', anchor: dockPopupAnchor(face) }).catch(onError);
    } else if (editing) closeEditor();
    else setEditing(true);
  }

  const label = running ? 'Pause timer' : done ? 'Restart timer' : timer.phase === 'paused' ? 'Resume timer' : 'Start timer';
  const Control = running ? Pause : done ? RotateCcw : Play;
  const canEdit = surface !== 'panel' && !demo;
  const overlay = surface !== 'panel' && !editing;
  return <div className={'countdown-widget' + (dock ? ' widget-face' : surface === 'start' ? ' start-widget-surface' : '')}
    data-countdown-surface={surface} data-countdown-overlay={overlay || undefined} data-countdown-done={done || undefined}
    tabIndex={overlay && !demo ? -1 : undefined}>
    <div className="countdown-face">
      <CountdownReadout seconds={seconds} previous={previous} hours={timer.durationSeconds >= 3600} waiting={waiting} />
      {(!overlay || !demo) && <div className="countdown-caption">
        {canEdit ? <button ref={titleButton} type="button" className="countdown-title" data-no-drag title="Edit timer"
          aria-label={'Edit timer, ' + timer.title}
          aria-haspopup={dock ? 'dialog' : undefined}
          aria-expanded={surface === 'start' ? editing : undefined}
          aria-controls={surface === 'start' && editing ? editorId : undefined}
          disabled={waiting} onClick={openEditor}>
          <span>{timer.title}</span><Pencil aria-hidden="true" />
        </button> : <span className="countdown-title"><span>{timer.title}</span></span>}
        {demo ? <span className="countdown-toggle"><Control aria-hidden="true" /></span>
          : <button type="button" data-no-drag className="countdown-toggle" aria-label={label} title={label} disabled={waiting || busy}
              onClick={() => void act({ type: running ? 'pause' : 'start' })}><Control aria-hidden="true" /></button>}
      </div>}
      {!demo && <span className="countdown-status" role="status">{done ? timer.title + ' is finished.' : ''}</span>}
    </div>
    {state.error && waiting && <button type="button" className="countdown-retry" data-no-drag title="Couldn’t load the timer. Try again."
      onClick={state.retry}>Retry timer</button>}
    {(editing || surface === 'panel') && state.timer &&
      <TimerEditor key={timer.title + ':' + timer.durationSeconds + ':' + timer.chime} id={editorId} timer={timer} busy={busy}
        autoFocus={surface === 'start'} onAction={act} onError={onError} onClose={surface === 'start' ? closeEditor : undefined} />}
  </div>;
}
