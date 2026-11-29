import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import type { EditStartLayout, StartPreferences, StartWidgetKind, StartWidgetSize } from './startLayout';

interface ResizeGrid {
  maxColumns: number;
  minColumns: number;
  minRows: number;
  columnStep: number;
  rowStep: number;
  size: StartWidgetSize;
}

interface ResizeDrag {
  widget: StartWidgetKind;
  grid: ResizeGrid;
  pointerId: number;
  x: number;
  y: number;
}

const maximumRows = 8;
const sameSize = (a: StartWidgetSize, b: StartWidgetSize) => a.columns === b.columns && a.rows === b.rows;
const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, Math.round(value)));

function readGrid(button: HTMLButtonElement, widget: StartWidgetKind): ResizeGrid | undefined {
  const tile = button.closest<HTMLElement>('[data-start-widget]');
  const board = tile?.closest<HTMLElement>('[data-start-widget-drop-stack][data-grid]');
  if (!tile || !board) return;
  const grid = getComputedStyle(board);
  const maxColumns = Number(grid.getPropertyValue('--start-grid-columns'));
  const columnStep = parseFloat(grid.gridTemplateColumns) + parseFloat(grid.columnGap);
  const rowStep = parseFloat(grid.gridAutoRows) + parseFloat(grid.rowGap);
  if (!(maxColumns > 0 && columnStep > 0 && rowStep > 0)) return;
  const style = getComputedStyle(tile);
  const span = (value: string) => Number(value.match(/span (\d+)/)?.[1]) || 1;
  return {
    maxColumns, columnStep, rowStep,
    minColumns: widget === 'calendar' || widget === 'spotify' ? 2 : 1,
    minRows: widget === 'calendar' ? 3 : 2,
    size: { columns: span(style.gridColumnStart), rows: span(style.gridRowStart) },
  };
}

function resized(widget: StartWidgetKind, grid: ResizeGrid, columns: number, rows: number): StartWidgetSize {
  const minColumns = Math.min(grid.minColumns, grid.maxColumns);
  if (widget === 'countdown-timer') {
    const shift = Math.abs(columns) >= Math.abs(rows) ? columns : rows;
    const width = clamp(grid.size.columns + shift, minColumns, grid.maxColumns);
    return { columns: width, rows: width };
  }
  return {
    columns: clamp(grid.size.columns + columns, minColumns, grid.maxColumns),
    rows: clamp(grid.size.rows + rows, grid.minRows, maximumRows),
  };
}

function pointerSize(drag: ResizeDrag, event: globalThis.PointerEvent) {
  const { widget, grid, x, y } = drag;
  return resized(widget, grid, (event.clientX - x) / grid.columnStep, (event.clientY - y) / grid.rowStep);
}

export function useStartWidgetResize(enabled: boolean, sizes: StartPreferences['widgetSizes'], onEdit: EditStartLayout) {
  const removeListeners = useRef<() => void>(undefined);
  const [draft, setDraft] = useState<{ widget: StartWidgetKind; size: StartWidgetSize }>();
  useEffect(() => {
    if (!enabled) setDraft(undefined);
    return () => removeListeners.current?.();
  }, [enabled]);

  function save(widget: StartWidgetKind, grid: ResizeGrid, size: StartWidgetSize, button: HTMLButtonElement) {
    if (sameSize(grid.size, size)) { setDraft(undefined); return; }
    // Keep a saved width that is temporarily clamped by a narrower display.
    const columns = Math.max(grid.minColumns, size.columns === grid.size.columns ? sizes?.[widget]?.columns ?? size.columns : size.columns);
    const rows = widget === 'countdown-timer' ? columns : size.rows;
    setDraft({ widget, size });
    void onEdit({ type: 'resize-widget', widget, size: { columns, rows } }).then((saved) => {
      if (saved && document.activeElement === button) window.requestAnimationFrame(() => {
        if (document.activeElement === button) button.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      });
    }).finally(() => setDraft(undefined));
  }

  function begin(event: PointerEvent<HTMLButtonElement>, widget: StartWidgetKind) {
    const button = event.currentTarget;
    if (!enabled || event.button !== 0 || removeListeners.current || draft || button.getAttribute('aria-disabled') === 'true') return;
    const grid = readGrid(button, widget);
    if (!grid) return;
    const drag = { widget, grid, pointerId: event.pointerId, x: event.clientX, y: event.clientY };
    event.preventDefault();
    button.focus({ preventScroll: true });
    try { button.setPointerCapture(event.pointerId); } catch { /* Continue tracking inside the window. */ }

    function cleanup() {
      removeListeners.current = undefined;
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', cancelPointer);
      window.removeEventListener('blur', cancel);
    }
    function move(event: globalThis.PointerEvent) {
      if (event.pointerId !== drag.pointerId) return;
      const size = pointerSize(drag, event);
      setDraft((current) => current && sameSize(current.size, size) ? current : { widget, size });
    }
    function finish(event: globalThis.PointerEvent) {
      if (event.pointerId !== drag.pointerId) return;
      cleanup();
      save(widget, drag.grid, pointerSize(drag, event), button);
    }
    function cancel() { cleanup(); setDraft(undefined); }
    function cancelPointer(event: globalThis.PointerEvent) {
      if (event.pointerId === drag.pointerId) cancel();
    }
    removeListeners.current = cleanup;
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', cancelPointer);
    window.addEventListener('blur', cancel);
    setDraft({ widget, size: grid.size });
  }

  return {
    resizing: draft?.widget,
    sizeFor(widget: StartWidgetKind) {
      return enabled && draft?.widget === widget ? draft.size : sizes?.[widget];
    },
    handle(widget: StartWidgetKind) {
      return {
        onPointerDown: (event: PointerEvent<HTMLButtonElement>) => begin(event, widget),
        onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
          const button = event.currentTarget;
          if (!enabled || draft || button.getAttribute('aria-disabled') === 'true' || !event.key.startsWith('Arrow')) return;
          const grid = readGrid(button, widget);
          if (!grid) return;
          const columns = Number(event.key === 'ArrowRight') - Number(event.key === 'ArrowLeft');
          const rows = Number(event.key === 'ArrowDown') - Number(event.key === 'ArrowUp');
          event.preventDefault();
          event.stopPropagation();
          save(widget, grid, resized(widget, grid, columns, rows), button);
        },
      };
    },
  };
}
