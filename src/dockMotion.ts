import type { DockApp, DockEdge } from './model';

export function magnification(count: number, position: number | undefined, size: number, zoom: number, falloff: number, room: number, inset: number, alignment: 'start' | 'center' | 'end' = 'center') {
  const gains = Array.from({ length: count }, (_, index) => {
    if (position === undefined) return 0;
    const distance = Math.abs(index - position) / (falloff + 0.5);
    const focus = Math.max(0, 1 - distance ** 2);
    return size * (zoom - 1) * focus ** 2;
  });
  const desired = gains.reduce((sum, width) => sum + width, 0);
  const fit = desired > 0 ? Math.min(1, Math.max(0, room) / desired) : 0;
  let spread = 0;
  const icons = gains.map((gain) => {
    const width = gain * fit;
    const shift = spread + width / 2;
    spread += width;
    return { scale: 1 + width / size, shift };
  });
  const center = Math.min(count - 1, Math.max(0, position ?? 0));
  const before = Math.floor(center);
  const left = icons[before]?.shift ?? 0;
  const right = icons[before + 1]?.shift ?? left;
  const anchor = left + (right - left) * (center - before);
  const start = alignment === 'start' ? 0 : alignment === 'end' ? spread : Math.max(spread - inset, Math.min(inset, anchor), 0);
  return { icons: icons.map((icon) => ({ ...icon, shift: icon.shift - start })), start, end: spread - start };
}

export function appsWithNewNotifications(previous: DockApp[], current: DockApp[]) {
  const prior = new Map(previous.map((app) => [app.id, app]));
  const ids = new Set<string>();
  for (const app of current) {
    const before = prior.get(app.id);
    if (!before) continue;
    const newToast = (app.notificationActivity ?? 0) > (before.notificationActivity ?? 0);
    const badge = app.notification;
    const oldBadge = before.notification;
    const newBadge = !!badge && (!oldBadge || (badge.count !== undefined && oldBadge.count !== undefined
      && (badge.count > oldBadge.count || (badge.count === oldBadge.count && badge.capped && !oldBadge.capped))));
    if (newToast || newBadge) ids.add(app.id);
  }
  return ids;
}

export const notificationMotionDuration = 840;

const inwardByEdge = { bottom: [0, -1], top: [0, 1], left: [1, 0], right: [-1, 0] } as const;

export function animateDockNotification(bar: HTMLElement, icons: HTMLElement[], edge: DockEdge, zoom: number, delay: number) {
  const [x, y] = inwardByEdge[edge];
  const travel = (distance: number) => `${x * distance}px ${y * distance}px`;
  const timing = { duration: notificationMotionDuration, delay };
  const animations = [bar.animate([
    { translate: travel(0), easing: 'cubic-bezier(.16,.68,.36,1)' },
    { translate: travel(9), offset: .34, easing: 'ease-in-out' },
    { translate: travel(5), offset: .62, easing: 'ease-out' },
    { translate: travel(0) },
  ], timing)];

  for (const icon of icons) {
    const lift = Math.min(24, Math.max(10, icon.offsetWidth * .31));
    const hover = Number(getComputedStyle(icon).getPropertyValue('--icon-scale')) || 1;
    const peak = Math.max(1.05, zoom / hover);
    const squash = (along: number, across: number) => x ? `${along} ${across}` : `${across} ${along}`;
    animations.push(icon.animate([
      { translate: travel(0), scale: '1', easing: 'ease-out' },
      { translate: travel(0), scale: squash(.85, 1.09), offset: .10, easing: 'cubic-bezier(.18,.68,.32,1)' },
      { translate: travel(lift), scale: String(peak), offset: .34, easing: 'cubic-bezier(.57,0,.9,.51)' },
      { translate: travel(0), scale: squash(.83, 1.13), offset: .53, easing: 'cubic-bezier(.19,.72,.36,1)' },
      { translate: travel(lift * .43), scale: '1.13', offset: .69, easing: 'cubic-bezier(.55,0,.9,.65)' },
      { translate: travel(0), scale: squash(.94, 1.04), offset: .85, easing: 'ease-out' },
      { translate: travel(0), scale: '1' },
    ], timing));
  }
  return () => animations.forEach((animation) => animation.cancel());
}

type PopupRect = Pick<DOMRect, 'left' | 'top' | 'right' | 'bottom'>;
interface PopupGeometry { anchor: PopupRect; perimeter?: PopupRect }

function samePixels(first?: PopupRect, second?: PopupRect) {
  if (!first || !second) return first === second;
  const pixel = (value: number) => Math.round(value * devicePixelRatio);
  return pixel(first.left) === pixel(second.left) && pixel(first.top) === pixel(second.top)
    && pixel(first.right) === pixel(second.right) && pixel(first.bottom) === pixel(second.bottom);
}

export function followPopupMotion<Geometry extends PopupGeometry>(
  measure: () => Geometry | undefined,
  move: (geometry: Geometry) => Promise<boolean>,
  initial?: Geometry,
) {
  let previous = initial;
  let active = true;
  let pending = false;
  const follow = () => {
    if (!active) return;
    const next = measure();
    if (!next) return;
    if (!pending && (!samePixels(previous?.anchor, next.anchor) || !samePixels(previous?.perimeter, next.perimeter))) {
      previous = next;
      pending = true;
      void move(next).then((open) => {
        if (!open) active = false;
      }, (error) => {
        if (active) console.error(error);
        active = false;
      }).finally(() => { pending = false; });
    }
    frame = requestAnimationFrame(follow);
  };
  let frame = requestAnimationFrame(follow);
  return () => { active = false; cancelAnimationFrame(frame); };
}
