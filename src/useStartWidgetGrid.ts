import { useEffect, useLayoutEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent, type PointerEvent } from 'react';
import { firstOpenStartSlot, fitsStartGrid, layoutStartGrid, startGridMaxRows, startWidgetFootprint, type StartGridRect, type StartGridLayout } from './startWidgetGrid';
import type { EditStartLayout, StartGridColumns, StartPreferences, StartWidgetKind, StartWidgetSize, StartWidgetSlot, StartWidgetSlots } from './startLayout';

export interface StartGridMetrics {
  columns: StartGridColumns;
  cell: number;
  gap: number;
  visibleRows: number;
  inset: { left: number; top: number };
}

interface GridDrag {
  widget: StartWidgetKind;
  offset: StartWidgetSlot;
  installed: boolean;
}

export interface StartGridPreview {
  tile: StartGridRect;
  valid: boolean;
}

const initialMetrics: StartGridMetrics = { columns: 8, cell: 0, gap: 0, visibleRows: 0, inset: { left: 0, top: 0 } };
const moveKeys = 'Alt+ArrowLeft Alt+ArrowRight Alt+ArrowUp Alt+ArrowDown';
const arrowSteps = new Map<string, StartWidgetSlot>([
  ['ArrowLeft', { column: -1, row: 0 }],
  ['ArrowRight', { column: 1, row: 0 }],
  ['ArrowUp', { column: 0, row: -1 }],
  ['ArrowDown', { column: 0, row: 1 }],
]);

export function useStartWidgetGrid({ fullScreen, editing, saving, widgets, sizes, slots, onEdit }: {
  fullScreen: boolean;
  editing: boolean;
  saving: boolean;
  widgets: StartWidgetKind[];
  sizes?: StartPreferences['widgetSizes'];
  slots?: StartPreferences['widgetSlots'];
  onEdit: EditStartLayout;
}) {
  const board = useRef<HTMLDivElement>(null);
  const [metrics, setMetrics] = useState(initialMetrics);
  const enabled = fullScreen && editing && !saving;
  const { columns, cell, gap, inset } = metrics;
  const step = cell + gap;
  const layout = useMemo(() => layoutStartGrid(fullScreen ? widgets : [], columns, sizes, slots), [fullScreen, widgets, columns, sizes, slots]);
  const source = useRef<GridDrag>(undefined);
  const startedOnControl = useRef(false);
  const [dragging, setDragging] = useState<StartWidgetKind>();
  const [preview, setPreview] = useState<StartGridPreview>();

  useLayoutEffect(() => {
    const element = board.current;
    if (!fullScreen || !element) return;
    function measure(grid: HTMLDivElement) {
      if (!grid.clientWidth || !grid.clientHeight) return;
      const style = getComputedStyle(grid);
      const columns = Number(style.getPropertyValue('--start-grid-columns'));
      if (columns !== 8 && columns !== 4 && columns !== 2) return;
      const gap = parseFloat(style.columnGap);
      const left = parseFloat(style.paddingLeft);
      const top = parseFloat(style.paddingTop);
      const width = grid.clientWidth - left - parseFloat(style.paddingRight);
      const height = grid.clientHeight - top - parseFloat(style.paddingBottom);
      const cell = (width - (columns - 1) * gap) / columns;
      if (cell <= 0) return;
      const visibleRows = Math.floor((height + gap) / (cell + gap));
      setMetrics((current) => current.columns === columns && current.cell === cell && current.gap === gap
        && current.visibleRows === visibleRows && current.inset.left === left && current.inset.top === top
        ? current : { columns, cell, gap, visibleRows, inset: { left, top } });
    }
    measure(element);
    const observer = new ResizeObserver(() => measure(element));
    observer.observe(element);
    return () => observer.disconnect();
  }, [fullScreen]);

  function finish() {
    source.current = undefined;
    setDragging(undefined);
    setPreview(undefined);
  }

  useEffect(() => { finish(); }, [fullScreen, editing, columns]);

  function footprint(widget: StartWidgetKind, size = sizes?.[widget]) {
    return startWidgetFootprint(widget, columns, size);
  }

  function save(next: StartGridLayout, resize?: { widget: StartWidgetKind; size: StartWidgetSize }) {
    const slots: StartWidgetSlots = Object.fromEntries([...next].map(([widget, { row, column }]) => [widget, { row, column }]));
    return onEdit({ type: 'arrange-widget-grid', columns, slots, resize });
  }

  function place(widget: StartWidgetKind, tile: StartGridRect) {
    return save(new Map(layout).set(widget, tile));
  }

  function candidate(event: DragEvent<HTMLElement>, drag: GridDrag) {
    const grid = event.currentTarget;
    const bounds = grid.getBoundingClientRect();
    const size = footprint(drag.widget);
    const nearestColumn = Math.floor((event.clientX - bounds.left - inset.left + grid.scrollLeft + gap / 2) / step);
    const nearestRow = Math.floor((event.clientY - bounds.top - inset.top + grid.scrollTop + gap / 2) / step);
    const tile = {
      ...size,
      column: Math.max(0, Math.min(columns - size.columns, nearestColumn - drag.offset.column)),
      row: Math.max(0, Math.min(startGridMaxRows - size.rows, nearestRow - drag.offset.row)),
    };
    return { tile, valid: fitsStartGrid(layout, columns, tile, drag.widget) };
  }

  return {
    board, layout, metrics, dragging, preview,
    onDragOver(event: DragEvent<HTMLDivElement>) {
      const drag = source.current;
      if (!enabled || !cell || !drag) return;
      event.preventDefault();
      const next = candidate(event, drag);
      event.dataTransfer.dropEffect = next.valid ? (drag.installed ? 'move' : 'copy') : 'none';
      setPreview((previous) => previous?.tile.row === next.tile.row && previous.tile.column === next.tile.column
        && previous.valid === next.valid ? previous : next);
    },
    onDragLeave(event: DragEvent<HTMLDivElement>) {
      if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setPreview(undefined);
    },
    onDrop(event: DragEvent<HTMLDivElement>) {
      const drag = source.current;
      if (!enabled || !cell || !drag) return;
      event.preventDefault();
      const { tile, valid } = candidate(event, drag);
      const original = layout.get(drag.widget);
      if (valid && (!original || tile.column !== original.column || tile.row !== original.row)) void place(drag.widget, tile);
      finish();
    },
    handle(widget: StartWidgetKind) {
      return {
        draggable: enabled,
        'aria-keyshortcuts': enabled && layout.has(widget) ? moveKeys : undefined,
        onPointerDownCapture(event: PointerEvent<HTMLElement>) {
          startedOnControl.current = (event.target as Element).closest('[data-no-drag]') !== null;
        },
        onDragStart(event: DragEvent<HTMLElement>) {
          if (!enabled || !cell || startedOnControl.current) { event.preventDefault(); return; }
          const installed = layout.has(widget);
          const bounds = event.currentTarget.getBoundingClientRect();
          const offset = installed ? {
            column: Math.max(0, Math.floor((event.clientX - bounds.left + gap / 2) / step)),
            row: Math.max(0, Math.floor((event.clientY - bounds.top + gap / 2) / step)),
          } : { column: 0, row: 0 };
          event.dataTransfer.effectAllowed = installed ? 'move' : 'copy';
          event.dataTransfer.setData('application/x-spacebar-widget', widget);
          source.current = { widget, offset, installed };
          setDragging(widget);
        },
        onDragEnd: finish,
      };
    },
    moveWithKeys(event: KeyboardEvent<HTMLElement>, widget: StartWidgetKind) {
      const tile = layout.get(widget);
      const delta = arrowSteps.get(event.key);
      if (!enabled || !event.altKey || !tile || !delta) return;
      event.preventDefault();
      event.stopPropagation();
      const element = event.currentTarget;
      const next = { ...tile };
      do {
        next.column += delta.column;
        next.row += delta.row;
        if (next.column < 0 || next.column + next.columns > columns || next.row < 0 || next.row + next.rows > startGridMaxRows) return;
      } while (!fitsStartGrid(layout, columns, next, widget));
      void place(widget, next).then((saved) => {
        if (saved) requestAnimationFrame(() => {
          if (document.activeElement === element) element.scrollIntoView({ block: 'nearest', inline: 'nearest' });
        });
      });
    },
    async add(widget: StartWidgetKind) {
      if (!enabled || layout.has(widget)) return false;
      const tile = firstOpenStartSlot(layout, columns, footprint(widget));
      return tile ? place(widget, tile) : false;
    },
    remove(widget: StartWidgetKind) {
      const next = new Map(layout);
      next.delete(widget);
      return save(next);
    },
    resize(widget: StartWidgetKind, tile: StartGridRect, size: StartWidgetSize) {
      return save(new Map(layout).set(widget, tile), { widget, size });
    },
  };
}

export type StartWidgetGrid = ReturnType<typeof useStartWidgetGrid>;
