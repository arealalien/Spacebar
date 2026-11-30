import { isStartClock, type StartGridColumns, type StartPreferences, type StartWidgetKind, type StartWidgetSize, type StartWidgetSlot } from './startLayout';

export const startGridMaxRows = 192;
export const startSlotsPerColumn = 2;

export interface StartGridRect extends StartWidgetSlot, StartWidgetSize {}
export type StartGridLayout = ReadonlyMap<StartWidgetKind, StartGridRect>;

export function startWidgetRowsPerColumn(widget: StartWidgetKind) {
  if (widget === 'countdown-timer' || widget === 'clock') return 1;
  return isStartClock(widget) ? 2 : undefined;
}

export function startWidgetMinimum(widget: StartWidgetKind): StartWidgetSize {
  return {
    columns: widget === 'calendar' || widget === 'spotify' ? 2 : 1,
    rows: widget === 'calendar' ? 3 : 2,
  };
}

export function startWidgetFootprint(widget: StartWidgetKind, boardColumns: StartGridColumns, saved?: StartWidgetSize): StartWidgetSize {
  const ratio = startWidgetRowsPerColumn(widget);
  const single = ratio || widget === 'quick-tasks' || widget === 'spotify-artwork';
  const columns = Math.min(saved?.columns ?? (single ? 1 : 2), boardColumns / startSlotsPerColumn);
  return {
    columns: columns * startSlotsPerColumn,
    rows: ratio ? columns * ratio : saved?.rows ?? (widget === 'calendar' ? (boardColumns === 8 ? 4 : 3) : 2),
  };
}

function overlaps(a: StartGridRect, b: StartGridRect) {
  return a.column < b.column + b.columns && b.column < a.column + a.columns
    && a.row < b.row + b.rows && b.row < a.row + a.rows;
}

export function fitsStartGrid(layout: StartGridLayout, columns: StartGridColumns, tile: StartGridRect, moving?: StartWidgetKind) {
  const { row, column } = tile;
  if (!Number.isInteger(row) || !Number.isInteger(column) || row < 0 || column < 0
    || row + tile.rows > startGridMaxRows || column + tile.columns > columns) return false;
  for (const [widget, placed] of layout) {
    if (widget !== moving && overlaps(placed, tile)) return false;
  }
  return true;
}

export function firstOpenStartSlot(layout: StartGridLayout, columns: StartGridColumns, size: StartWidgetSize, fromRow = 0, fromColumn = 0) {
  for (let row = fromRow; row <= startGridMaxRows - size.rows; row++) {
    for (let column = row === fromRow ? fromColumn : 0; column <= columns - size.columns; column++) {
      const tile = { row, column, ...size };
      if (fitsStartGrid(layout, columns, tile)) return tile;
    }
  }
}

function arrangeStartTiles(tiles: ReadonlyMap<StartWidgetKind, StartGridRect>, columns: StartGridColumns) {
  const layout = new Map<StartWidgetKind, StartGridRect>();
  for (const [widget, tile] of tiles) {
    if (fitsStartGrid(layout, columns, tile)) layout.set(widget, tile);
  }
  for (const [widget, tile] of tiles) {
    if (layout.has(widget)) continue;
    const below = Number.isInteger(tile.row) ? Math.max(0, tile.row) : 0;
    const size = { columns: tile.columns, rows: tile.rows };
    const open = firstOpenStartSlot(layout, columns, size, below) ?? firstOpenStartSlot(layout, columns, size);
    if (open) layout.set(widget, open);
  }
  return layout;
}

export function layoutStartGrid(widgets: StartWidgetKind[], columns: StartGridColumns, sizes: StartPreferences['widgetSizes'], slots: StartPreferences['widgetSlots']) {
  const saved = slots?.[columns] ?? slots?.[8] ?? slots?.[4] ?? slots?.[2];
  if (!saved) {
    // Match the row-by-row order of layouts saved before widgets had slots.
    const layout = new Map<StartWidgetKind, StartGridRect>();
    let row = 0;
    let column = 0;
    for (const widget of widgets) {
      const size = startWidgetFootprint(widget, columns, sizes?.[widget]);
      const tile = firstOpenStartSlot(layout, columns, size, row, column);
      if (!tile) continue;
      layout.set(widget, tile);
      row = tile.row;
      column = tile.column + tile.columns;
    }
    return layout;
  }
  const tiles = new Map<StartWidgetKind, StartGridRect>();
  for (const widget of widgets) {
    const size = startWidgetFootprint(widget, columns, sizes?.[widget]);
    const slot = saved[widget];
    // Give saved positions priority before looking for room for unplaced widgets.
    tiles.set(widget, { row: slot?.row ?? -1, column: Math.min(slot?.column ?? -1, columns - size.columns), ...size });
  }
  return arrangeStartTiles(tiles, columns);
}

export function expandedStartGrid(layout: StartGridLayout, columns: StartGridColumns, calendar: boolean, timer: boolean) {
  const tiles = new Map<StartWidgetKind, StartGridRect>();
  const compact = calendar && layout.get('calendar-compact');
  if (compact) tiles.set('calendar-compact', { ...compact, column: 0, columns, rows: Math.max(4, Math.min(8, compact.rows + 1)) });
  const countdown = timer && layout.get('countdown-timer');
  if (countdown) {
    const width = Math.min(columns, Math.max(4, countdown.columns));
    tiles.set('countdown-timer', { ...countdown, column: Math.min(countdown.column, columns - width), columns: width, rows: 4 });
  }
  if (!tiles.size) return layout;
  for (const [widget, tile] of layout) {
    if (!tiles.has(widget)) tiles.set(widget, tile);
  }
  return arrangeStartTiles(tiles, columns);
}

export function startGridArea({ column, row, columns, rows }: StartGridRect) {
  return { gridColumn: `${column + 1} / span ${columns}`, gridRow: `${row + 1} / span ${rows}` };
}
