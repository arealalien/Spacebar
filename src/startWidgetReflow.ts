import { useLayoutEffect, useRef, type RefObject } from 'react';

export function useStartWidgetReflow(expanded: boolean, board: RefObject<HTMLDivElement | null>) {
  const previous = useRef<Map<HTMLElement, DOMRect>>(undefined);

  function capture() {
    const bounds = new Map<HTMLElement, DOMRect>();
    if (!window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      for (const tile of board.current?.querySelectorAll<HTMLElement>(':scope > .start-widget') ?? []) {
        bounds.set(tile, tile.getBoundingClientRect());
      }
    }
    previous.current = bounds;
  }

  useLayoutEffect(() => {
    const from = previous.current;
    previous.current = undefined;
    const grid = board.current;
    const calendar = grid?.querySelector<HTMLElement>(':scope > [data-start-widget="calendar-compact"]');
    if (!from || !grid || !calendar) return;

    const viewport = grid.getBoundingClientRect();
    const tile = calendar.getBoundingClientRect();
    const upper = viewport.top + grid.clientTop;
    const lower = upper + grid.clientHeight;
    if (tile.top < upper || (tile.bottom > lower && tile.height > grid.clientHeight)) {
      grid.scrollTop += tile.top - upper;
    } else if (tile.bottom > lower) {
      grid.scrollTop += tile.bottom - lower;
    }
    calendar.querySelector<HTMLButtonElement>('[data-calendar-size-toggle]')?.focus({ preventScroll: true });

    const moves = [...from].map(([node, first]) => ({ node, first, last: node.getBoundingClientRect() }));
    const duration = expanded ? 310 : 250;
    const animations: Animation[] = [];
    for (const { node, first, last } of moves) {
      if (!first.width || !first.height || !last.width || !last.height || typeof node.animate !== 'function') continue;
      const dx = first.left - last.left;
      const dy = first.top - last.top;
      const sx = first.width / last.width;
      const sy = first.height / last.height;
      if (Math.abs(dx) < .5 && Math.abs(dy) < .5 && Math.abs(sx - 1) < .005 && Math.abs(sy - 1) < .005) continue;
      const motion = node.animate([
        { transformOrigin: '0 0', transform: `translate(${dx}px, ${dy}px) scale(${sx}, ${sy})` },
        { transformOrigin: '0 0', transform: 'none' },
      ], { duration, easing: 'cubic-bezier(.22, .8, .28, 1)' });
      animations.push(motion);
      if (node === calendar) {
        calendar.dataset.calendarMoving = 'true';
        motion.onfinish = () => { delete calendar.dataset.calendarMoving; };
      }
    }

    if (calendar.dataset.calendarMoving) {
      for (const face of calendar.querySelectorAll<HTMLElement>('.calendar-compact-layout, .calendar-header, .calendar-page')) {
        animations.push(face.animate([{ opacity: .12 }, { opacity: 1 }], { duration, easing: 'ease-out' }));
      }
    }
    return () => {
      for (const motion of animations) { motion.onfinish = null; motion.cancel(); }
      delete calendar.dataset.calendarMoving;
    };
  }, [expanded, board]);

  return capture;
}
