import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Check, Folder, Globe, Hand, Mail, MousePointer2, RotateCcw } from 'lucide-react';
import { useEffect, useId, useReducer, useRef, useState } from 'react';
import type { GesturePreviewFrame } from './GestureCameraPreview';
import { MIN_GESTURE_CALIBRATION_SPAN, type GestureCalibrationAxis, type GestureRange } from './dockGestures';
import './gestureCalibration.css';

const holdTime = 450;
const maxSampleGap = 500;
const maxPointerDrift = .025;

const steps = ['wake', 'lower', 'upper', 'pinch'] as const;
const practiceApps = [
  { name: 'Mail', icon: Mail },
  { name: 'Browser', icon: Globe },
  { name: 'Files', icon: Folder },
];
type Step = typeof steps[number] | 'ready';
type Sample = { min: number; max: number; total: number; count: number; since: number; at: number };
type Practice = {
  step: Step;
  min?: number;
  max?: number;
  selection?: number;
  sample?: Sample;
  waitingForWakeReset?: boolean;
};
type Pose = GesturePreviewFrame['pose'];
type Measurement = { type: 'observe'; pose?: Pose; pointer?: number; at: number } | { type: 'retry' };

function isArmed(pose?: Pose) {
  return pose === 'armed' || pose === 'pointing' || pose === 'previewing' || pose === 'pinching' || pose === 'release';
}

function measure(practice: Practice, measurement: Measurement): Practice {
  if (measurement.type === 'retry') return { step: 'wake', waitingForWakeReset: true };
  const { pose, pointer, at } = measurement;

  if (practice.step === 'wake') {
    if (!practice.waitingForWakeReset && isArmed(pose)) return { step: 'lower' };
    if (practice.waitingForWakeReset && (pose === 'palm' || pose === 'hand' || pose === 'searching')) {
      return { step: 'wake' };
    }
    return practice;
  }
  if (practice.step === 'ready') return practice;
  if (practice.step === 'pinch') {
    if (pose === 'activated') return { ...practice, step: 'ready' };
    if (pointer === undefined || practice.min === undefined || practice.max === undefined) return practice;
    const fraction = (pointer - practice.min) / (practice.max - practice.min);
    const position = Math.max(0, Math.min(1, fraction)) * (practiceApps.length - 1);
    if (practice.selection !== undefined && Math.abs(position - practice.selection) < .62) return practice;
    const selection = Math.round(position);
    return selection === practice.selection ? practice : { ...practice, selection };
  }

  if (pose !== 'pointing' || pointer === undefined ||
    (practice.min !== undefined && pointer < practice.min + MIN_GESTURE_CALIBRATION_SPAN)) {
    return practice.sample ? { ...practice, sample: undefined } : practice;
  }

  const previous = practice.sample;
  const sampleMin = Math.min(previous?.min ?? pointer, pointer);
  const sampleMax = Math.max(previous?.max ?? pointer, pointer);
  if (!previous || sampleMax - sampleMin > maxPointerDrift || at - previous.at > maxSampleGap) {
    return { ...practice, sample: { min: pointer, max: pointer, total: pointer, count: 1, since: at, at } };
  }

  const total = previous.total + pointer;
  const count = previous.count + 1;
  if (count >= 3 && at - previous.since >= holdTime) {
    const position = Math.max(sampleMin, Math.min(sampleMax, total / count));
    if (practice.step === 'lower') return { step: 'upper', min: position };
    return { ...practice, step: 'pinch', max: position, selection: practiceApps.length - 1, sample: undefined };
  }
  return { ...practice, sample: { min: sampleMin, max: sampleMax, total, count, since: previous.since, at } };
}

function practiceFeedback(practice: Practice, pose: Pose | undefined, pointer: number | undefined, vertical: boolean) {
  const { step, min, selection, sample, waitingForWakeReset } = practice;
  const app = selection === undefined ? undefined : practiceApps[selection].name;
  if (step === 'ready' || (step === 'pinch' && pose === 'activated')) {
    return app ? `Pinch and release confirmed for ${app}.` : 'Pinch and release confirmed.';
  }
  if (!pose) return 'Waiting for live camera tracking…';
  if (pose === 'searching') return 'Bring one hand into view.';
  if (waitingForWakeReset) return 'Lower your hand briefly, then try the peace sign again.';
  if (step !== 'wake' && !isArmed(pose)) return 'Hold a peace sign again to continue.';
  if (pose === 'pinching') return 'Pinch detected. Separate your fingers.';
  if (pose === 'release') return 'Keep your fingers apart.';
  if (step === 'upper' && pointer !== undefined && min !== undefined && pointer < min + MIN_GESTURE_CALIBRATION_SPAN) {
    return `Move a little farther ${vertical ? 'down' : 'right'}.`;
  }
  if (sample) return 'Stay steady…';
  if (step === 'wake' && pose === 'palm') return 'Peace sign detected. Keep holding…';
  if (step === 'pinch' && pose === 'pointing' && app) return `${app} highlighted. Pinch when ready.`;
  return 'Watching for this gesture…';
}

export function GestureCalibration({ frame, axis, mouse, onSave, onCancel }: {
  frame?: GesturePreviewFrame;
  axis: GestureCalibrationAxis;
  mouse: boolean;
  onSave: (range: GestureRange) => Promise<void>;
  onCancel: () => void;
}) {
  const [practice, dispatch] = useReducer(measure, { step: 'wake' });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const headingId = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const lastFrame = useRef<number | string>(undefined);
  const vertical = axis === 'vertical';
  const lower = vertical ? 'top' : 'left';
  const upper = vertical ? 'bottom' : 'right';
  const { step, min, max, sample, selection } = practice;
  const pose = frame?.pose;
  const pointer = isArmed(pose) ? frame?.pointer?.[vertical ? 1 : 0] : undefined;
  const frameId = frame?.sequence ?? frame?.jpeg;

  useEffect(() => { heading.current?.focus(); }, []);

  useEffect(() => {
    if (frameId !== undefined && frameId === lastFrame.current) return;
    lastFrame.current = frameId;
    dispatch({ type: 'observe', pose, pointer, at: performance.now() });
  }, [frameId, pose, pointer]);

  const plan = {
    wake: { marker: 'Wake', title: 'Hold a peace sign', detail: 'Raise your index and middle fingers in a V and hold steady.', icon: Hand },
    lower: {
      marker: lower, title: `Point ${vertical ? 'up' : 'left'}`,
      detail: `Move your pointing hand ${vertical ? 'up' : 'left'} as far as feels comfortable and hold steady.`,
      icon: vertical ? ArrowUp : ArrowLeft,
    },
    upper: {
      marker: upper, title: `Point ${vertical ? 'down' : 'right'}`,
      detail: `Move your pointing hand ${vertical ? 'down' : 'right'} as far as feels comfortable and hold steady.`,
      icon: vertical ? ArrowDown : ArrowRight,
    },
    pinch: { marker: 'Pinch', title: 'Pinch and release', detail: 'Point at a sample app, hold your thumb and index finger together for a moment, then separate them.', icon: MousePointer2 },
    ready: { title: 'Calibration ready', detail: `Save this range to move across the ${mouse ? 'screen' : 'dock'} by pointing ${vertical ? 'up and down' : 'left and right'}.`, icon: Check },
  };
  const currentIndex = step === 'ready' ? steps.length : steps.indexOf(step);
  const { title, detail, icon: Icon } = plan[step];
  const holdProgress = sample ? Math.min(1, (sample.at - sample.since) / holdTime) : undefined;
  const showPracticeDock = step === 'pinch' || step === 'ready';
  const feedback = practiceFeedback(practice, pose, pointer, vertical);

  async function save() {
    if (min === undefined || max === undefined || saving) return;
    setSaving(true);
    setError('');
    try {
      await onSave({ min, max });
    } catch (error) {
      setError(String(error));
    } finally {
      setSaving(false);
    }
  }

  return <section className="gesture-calibration" aria-labelledby={headingId}>
    <ol className="gesture-calibration__steps" aria-label="Calibration steps">
      {steps.map((name, index) => <li key={name} aria-current={index === currentIndex ? 'step' : undefined}
        data-complete={index < currentIndex || undefined}
        aria-label={`${plan[name].marker}${index < currentIndex ? ', completed' : ''}`}>
        {index < currentIndex && <Check size={12} aria-hidden="true" />}
        <span>{plan[name].marker}</span>
      </li>)}
    </ol>
    <div className="gesture-calibration__instruction">
      <span className="gesture-calibration__icon"><Icon size={19} strokeWidth={1.8} aria-hidden="true" /></span>
      <div aria-live="polite" aria-atomic="true">
        <h3 id={headingId} ref={heading} tabIndex={-1}>{title}</h3>
        <p>{detail}</p>
      </div>
    </div>
    {showPracticeDock && <ul className="gesture-calibration__practice-dock" aria-label="Practice dock" data-axis={axis}>
      {practiceApps.map(({ name, icon: App }, index) => <li key={name} data-selected={index === selection || undefined}
        aria-current={index === selection ? 'true' : undefined}>
        <App size={16} aria-hidden="true" /> {name}
        {step === 'ready' && index === selection && <Check className="gesture-calibration__confirmed" size={14} aria-hidden="true" />}
      </li>)}
    </ul>}
    {(step === 'lower' || step === 'upper') && <div className="gesture-calibration__range" aria-hidden="true">
      {min !== undefined && <span className="gesture-calibration__marker" style={{ left: `${min * 100}%` }} />}
      {pointer !== undefined && pose === 'pointing' && <span className="gesture-calibration__marker" data-live
        style={{ left: `${pointer * 100}%` }} />}
    </div>}
    <div className="gesture-calibration__footer">
      <div className="gesture-calibration__feedback">
        <p role="status">{feedback}</p>
        {holdProgress !== undefined && <progress value={holdProgress} max={1} aria-label="Steady pointing hold" />}
      </div>
      <div className="gesture-calibration__actions">
        {step !== 'wake' && <button type="button" className="gesture-calibration__secondary" disabled={saving}
          onClick={() => { dispatch({ type: 'retry' }); setError(''); }}>
          <RotateCcw size={13} aria-hidden="true" /> Start over
        </button>}
        <button type="button" className="gesture-calibration__secondary" disabled={saving} onClick={onCancel}>Cancel</button>
        {step === 'ready' && <button type="button" className="reset-button" disabled={saving} onClick={() => void save()}>
          <Check size={14} aria-hidden="true" /> {saving ? 'Saving…' : 'Save calibration'}
        </button>}
      </div>
    </div>
    {error && <p role="alert">{error}</p>}
  </section>;
}
