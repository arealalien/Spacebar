import { getCurrentWindow } from '@tauri-apps/api/window';
import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { verticalDock, type DockApp, type DockEdge } from './model';

export type GestureRange = { min: number; max: number };
export type GestureCalibrationAxis = 'horizontal' | 'vertical';
export type GestureCalibration = Partial<Record<GestureCalibrationAxis, GestureRange>>;
export const MIN_GESTURE_CALIBRATION_SPAN = .08;

type Action = { type: 'reveal'; calibration?: GestureCalibration | null }
  | { type: 'activate' | 'dismiss' }
  | { type: 'point'; x: number; y: number; reanchor?: boolean }
  | { type: 'window-preview'; open: boolean };
type Aim = { id: string; axis: number; vertical: boolean; offset: number };
type Selection = Aim & { at: number };
export type DockGestureFocus = { id: string; offset: number; preview: boolean };

const maxPointAge = 2400;

function pointedApp(apps: DockApp[], axis: number, vertical: boolean, previous: Aim | undefined, range: GestureRange | undefined,
  reanchor: boolean): Aim | undefined {
  if (!apps.length || !Number.isFinite(axis)) return;
  const last = apps.length - 1;
  const clamp = (position: number) => Math.max(0, Math.min(last, position));
  const current = apps.findIndex(({ id }) => id === previous?.id);

  if (!previous || current < 0) {
    const initial = Math.round(clamp((axis - .15) / .7 * apps.length - .5));
    return { id: apps[initial].id, axis, vertical, offset: 0 };
  }
  if (reanchor || previous.vertical !== vertical) return { id: previous.id, axis, vertical, offset: 0 };

  // Calibration guides sensitivity. A single camera update can only advance one icon.
  const sweep = range ? Math.max(.28, range.max - range.min) : .36;
  const travel = Math.min(.06, Math.max(.022, sweep / Math.max(1, last)));
  const delta = Math.max(-1, Math.min(1, (axis - previous.axis) / travel));
  const position = clamp(current + previous.offset + delta);
  const index = Math.abs(position - current) < .62 ? current : current + Math.sign(position - current);
  return { id: apps[index].id, axis, vertical, offset: position - index };
}

export function useDockGestures({ apps, edge, interactive, revealed, activate }: {
  apps: DockApp[]; edge: DockEdge; interactive: boolean; revealed: boolean; activate: (id: string) => void;
}) {
  const session = useRef<{ selection?: Selection; calibration?: GestureCalibration | null }>(undefined);
  const [focus, setFocus] = useState<DockGestureFocus>();

  function dismiss() {
    session.current = undefined;
    setFocus(undefined);
  }

  const handle = useEffectEvent((action: Action) => {
    if (!interactive || action.type === 'dismiss') { dismiss(); return; }
    if (action.type === 'reveal') {
      session.current = { calibration: action.calibration };
      setFocus(undefined);
      return;
    }
    if (!session.current) return;
    if (action.type === 'point') {
      const vertical = verticalDock(edge);
      const range = session.current.calibration?.[vertical ? 'vertical' : 'horizontal'];
      const calibrated = range && range.min >= 0 && range.max <= 1 && range.max >= range.min + MIN_GESTURE_CALIBRATION_SPAN;
      const selection = pointedApp(apps, vertical ? action.y : action.x, vertical,
        session.current.selection, calibrated ? range : undefined, action.reanchor === true);
      if (!selection) return;
      session.current.selection = { ...selection, at: performance.now() };
      const offset = Math.round(selection.offset * 24) / 24;
      setFocus((current) => current?.id === selection.id && current.offset === offset && !current.preview
        ? current : { id: selection.id, offset, preview: false });
    } else if (action.type === 'window-preview') {
      const target = session.current.selection;
      const open = action.open && !!target && performance.now() - target.at <= maxPointAge;
      setFocus((current) => current && current.preview !== open ? { ...current, preview: open } : current);
    } else if (action.type === 'activate') {
      const target = session.current.selection;
      dismiss();
      if (revealed && target && performance.now() - target.at <= maxPointAge && apps.some(({ id }) => id === target.id)) {
        activate(target.id);
      }
    }
  });

  useEffect(() => {
    let alive = true;
    const listener = getCurrentWindow().listen<Action>('gesture-action', ({ payload }) => { if (alive) handle(payload); });
    void listener.catch(console.error);
    return () => {
      alive = false;
      void listener.then((unlisten) => unlisten(), () => {}).catch(console.error);
    };
  }, []);

  useEffect(() => {
    if (!interactive || !revealed) dismiss();
  }, [interactive, revealed]);

  return interactive && revealed ? focus : undefined;
}
