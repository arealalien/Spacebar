import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import type { StartPreferences, StartWidgetKind, StartWidgetSize } from './startLayout';
import { fitsStartGrid, startGridMaxRows, startSlotsPerColumn, startWidgetFootprint, startWidgetMinimum, startWidgetRowsPerColumn } from './startWidgetGrid';
import type { StartGridPreview, StartWidgetGrid } from './useStartWidgetGrid';

interface ResizeGrid {
  maxColumns: number;
  minColumns: number;
  minRows: number;
  maxRows: number;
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

const sameSize = (a: StartWidgetSize, b: StartWidgetSize) => a.columns === b.columns && a.rows === b.rows;
const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, Math.round(value)));

function readGrid(grid: StartWidgetGrid, widget: StartWidgetKind): ResizeGrid | undefined {
  const tile = grid.layout.get(widget);
  const { columns, cell, gap } = grid.metrics;
  if (!tile || !cell) return;
  const minimum = startWidgetMinimum(widget);
  const rowStep = cell + gap;
  return {
    maxColumns: Math.floor((columns - tile.column) / startSlotsPerColumn),
    maxRows: Math.min(8, startGridMaxRows - tile.row),
    columnStep: rowStep * startSlotsPerColumn, rowStep,
    minColumns: minimum.columns, minRows: minimum.rows,
    size: { columns: tile.columns / startSlotsPerColumn, rows: tile.rows },
  };
}

function resized(widget: StartWidgetKind, grid: ResizeGrid, columns: number, rows: number): StartWidgetSize {
  const minColumns = Math.min(grid.minColumns, grid.maxColumns);
  const ratio = startWidgetRowsPerColumn(widget);
  if (ratio) {
    const verticalShift = rows / ratio;
    const shift = Math.abs(columns) >= Math.abs(verticalShift) ? columns : verticalShift;
    const width = clamp(grid.size.columns + shift, minColumns, Math.min(grid.maxColumns, Math.floor(grid.maxRows / ratio)));
    return { columns: width, rows: width * ratio };
  }
  return {
    columns: clamp(grid.size.columns + columns, minColumns, grid.maxColumns),
    rows: clamp(grid.size.rows + rows, grid.minRows, grid.maxRows),
  };
}

function pointerSize(drag: ResizeDrag, event: globalThis.PointerEvent) {
  const { widget, grid, x, y } = drag;
  return resized(widget, grid, (event.clientX - x) / grid.columnStep, (event.clientY - y) / grid.rowStep);
}

export function useStartWidgetResize(enabled: boolean, sizes: StartPreferences['widgetSizes'], board: StartWidgetGrid) {
  const removeListeners = useRef<() => void>(undefined);
  const [draft, setDraft] = useState<{ widget: StartWidgetKind; preview: StartGridPreview }>();
  useEffect(() => {
    setDraft(undefined);
    return () => removeListeners.current?.();
  }, [enabled, board.metrics.columns]);

  function previewSize(widget: StartWidgetKind, size: StartWidgetSize): StartGridPreview | undefined {
    const origin = board.layout.get(widget);
    if (!origin) return;
    const { columns } = board.metrics;
    const tile = { ...origin, ...startWidgetFootprint(widget, columns, size) };
    return { tile, valid: fitsStartGrid(board.layout, columns, tile, widget) };
  }

  function save(widget: StartWidgetKind, grid: ResizeGrid, size: StartWidgetSize, button: HTMLButtonElement) {
    if (sameSize(grid.size, size)) { setDraft(undefined); return; }
    // Keep a saved width that is temporarily clamped by a narrower display.
    const columns = Math.max(grid.minColumns, size.columns === grid.size.columns ? sizes?.[widget]?.columns ?? size.columns : size.columns);
    const ratio = startWidgetRowsPerColumn(widget);
    const rows = ratio ? columns * ratio : size.rows;
    const savedSize = { columns, rows };
    const preview = previewSize(widget, savedSize);
    if (!preview?.valid) { setDraft(undefined); return; }
    setDraft({ widget, preview });
    void board.resize(widget, preview.tile, savedSize).then((saved) => {
      if (saved && document.activeElement === button) window.requestAnimationFrame(() => {
        if (document.activeElement === button) button.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      });
    }).finally(() => setDraft(undefined));
  }

  function begin(event: PointerEvent<HTMLButtonElement>, widget: StartWidgetKind) {
    const button = event.currentTarget;
    if (!enabled || event.button !== 0 || removeListeners.current || draft || button.getAttribute('aria-disabled') === 'true') return;
    const grid = readGrid(board, widget);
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
      const preview = previewSize(widget, pointerSize(drag, event));
      if (preview) {
        setDraft((current) => current && sameSize(current.preview.tile, preview.tile) ? current : { widget, preview });
      }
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
    const preview = previewSize(widget, grid.size);
    if (preview) setDraft({ widget, preview });
  }

  return {
    resizing: draft?.widget,
    preview: enabled ? draft?.preview : undefined,
    handle(widget: StartWidgetKind) {
      return {
        onPointerDown: (event: PointerEvent<HTMLButtonElement>) => begin(event, widget),
        onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
          const button = event.currentTarget;
          if (!enabled || draft || button.getAttribute('aria-disabled') === 'true' || !event.key.startsWith('Arrow')) return;
          const grid = readGrid(board, widget);
          if (!grid) return;
          const columns = Number(event.key === 'ArrowRight') - Number(event.key === 'ArrowLeft');
          const rows = Number(event.key === 'ArrowDown') - Number(event.key === 'ArrowUp');
          event.preventDefault();
          event.stopPropagation();
          save(widget, grid, resized(widget, grid, columns, rows * (startWidgetRowsPerColumn(widget) ?? 1)), button);
        },
      };
    },
  };
}
