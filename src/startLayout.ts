import { useRef, useState, type CSSProperties, type DragEvent, type KeyboardEvent, type PointerEvent } from 'react';
import type { ClockFormat } from './widgets';

const startClockNames = { clock: 'Clock', 'clock-hybrid': 'Hybrid Clock', 'clock-segment': 'Segment Clock', 'clock-roman': 'Roman Clock' } as const;
export type StartClockKind = keyof typeof startClockNames;
export const isStartClock = (widget: StartWidgetKind): widget is StartClockKind => Object.hasOwn(startClockNames, widget);
export interface StartClockStyle { finish: 'glass' | 'spotify'; format: ClockFormat; showDate: boolean }
export const defaultStartClockStyle: StartClockStyle = { finish: 'glass', format: 'system', showDate: true };

export const startWidgetNames = {
  calendar: 'Calendar',
  'calendar-compact': 'Compact Calendar',
  spotify: 'Spotify',
  'spotify-artwork': 'Spotify Artwork',
  'quick-tasks': 'Quick Tasks',
  'countdown-timer': 'Countdown Timer',
  'app-folders': 'App folders',
  ...startClockNames,
} as const;

export type StartWidgetKind = keyof typeof startWidgetNames;
export const defaultStartWidgets: StartWidgetKind[] = ['calendar', 'spotify'];
export const defaultFullScreenWidgets: StartWidgetKind[] = ['calendar', 'spotify', 'countdown-timer', 'quick-tasks'];

export type StartFolderDesign = 'folder' | 'grid';
export type StartFolderColor = 'blue' | 'mint' | 'violet' | 'rose' | 'amber' | 'slate';
export interface StartSpotifyArtworkStyle {
  shape: 'square' | 'round';
  progress?: 'straight' | 'curved';
}
export const defaultSpotifyArtworkStyle: StartSpotifyArtworkStyle = { shape: 'square' };
export function spotifyArtworkProgress(style: StartSpotifyArtworkStyle) {
  return style.progress ?? (style.shape === 'round' ? 'curved' : 'straight');
}
export type StartShortcut = 'windows-settings' | 'spacebar-settings' | 'widget-settings' | 'files'
  | 'downloads' | 'documents' | 'pictures' | 'task-manager';

export interface StartAppFolder {
  id: string;
  name: string;
  appKeys: string[];
  design?: StartFolderDesign;
  color?: StartFolderColor;
}

export interface StartPreferences {
  appLayout: 'list' | 'grid';
  favorites?: string[];
  widgetStack?: StartWidgetKind[];
  widgetGrid?: StartWidgetKind[];
  widgetSizes?: Partial<Record<StartWidgetKind, StartWidgetSize>>;
  widgetSlots?: Partial<Record<StartGridColumns, StartWidgetSlots>>;
  spotifyArtworkStyle?: StartSpotifyArtworkStyle;
  clockStyles?: Partial<Record<StartClockKind, StartClockStyle>>;
  appFolders?: StartAppFolder[];
  shortcuts?: StartShortcut[];
}

export interface StartWidgetSize {
  columns: number;
  rows: number;
}

export type StartGridColumns = 2 | 4 | 8;
export interface StartWidgetSlot { column: number; row: number }
export type StartWidgetSlots = Partial<Record<StartWidgetKind, StartWidgetSlot>>;

export interface StartPickerPlacement {
  side: 'right' | 'left' | 'top' | 'bottom';
  size: number;
  gap: number;
}

export type EditStartLayout = (edit: StartLayoutEdit) => Promise<boolean>;

export type StartLayoutEdit =
  | { type: 'move-favorite'; key: string; anchor: string; before: boolean }
  | { type: 'move-widget'; widget: StartWidgetKind; anchor: StartWidgetKind; before: boolean }
  | { type: 'add-widget'; widget: StartWidgetKind; anchor?: StartWidgetKind; before?: boolean }
  | { type: 'remove-widget'; widget: StartWidgetKind }
  | { type: 'arrange-widget-grid'; columns: StartGridColumns; slots: StartWidgetSlots; resize?: { widget: StartWidgetKind; size: StartWidgetSize } }
  | { type: 'style-spotify-artwork'; style: StartSpotifyArtworkStyle }
  | { type: 'style-clock'; widget: StartClockKind; style: StartClockStyle }
  | { type: 'create-folder'; name: string }
  | { type: 'rename-folder'; folderId: string; name: string }
  | { type: 'style-folder'; folderId: string; design?: StartFolderDesign; color?: StartFolderColor }
  | { type: 'delete-folder'; folderId: string }
  | { type: 'add-shortcut' | 'remove-shortcut'; shortcut: StartShortcut }
  | { type: 'move-shortcut'; shortcut: StartShortcut; anchor: StartShortcut; before: boolean };

export function useStartReorder<Key extends string>(
  items: Key[], enabled: boolean, horizontal: boolean,
  move: (key: Key, anchor: Key | undefined, before: boolean) => void,
) {
  const source = useRef<Key>(undefined);
  const startedOnControl = useRef(false);
  const [dragging, setDragging] = useState<Key>();
  const [marker, setMarker] = useState<{ key?: Key; before: boolean; offset: number }>();

  function finish() {
    source.current = undefined;
    setDragging(undefined);
    setMarker(undefined);
  }

  function insertion(event: DragEvent<HTMLElement>, key?: Key) {
    if (key === undefined) return { before: false, offset: 0 };
    const bounds = event.currentTarget.getBoundingClientRect();
    if (horizontal) return { before: event.clientX < bounds.left + bounds.width / 2, offset: 0 };
    const scroll = event.currentTarget.closest('[data-start-widget-drop-stack]')?.getBoundingClientRect();
    const top = Math.max(bounds.top, scroll?.top ?? bounds.top);
    const bottom = Math.min(bounds.bottom, scroll?.bottom ?? bounds.bottom);
    const before = event.clientY < (top + bottom) / 2;
    return { before, offset: before ? top - bounds.top : bounds.bottom - bottom };
  }

  function target(key?: Key) {
    const placement = marker?.key === key ? marker : undefined;
    return {
      'data-reordering': (dragging !== undefined && dragging === key) || undefined,
      'data-insertion': placement && (placement.before ? 'before' : 'after'),
      style: placement && { '--start-insertion-offset': `${placement.offset}px` } as CSSProperties,
      onDragOver(event: DragEvent<HTMLElement>) {
        if (!enabled || source.current === undefined || source.current === key) return;
        event.preventDefault();
        event.stopPropagation();
        event.dataTransfer.dropEffect = 'move';
        const position = insertion(event, key);
        setMarker((previous) => previous?.key === key && previous?.before === position.before && previous.offset === position.offset
          ? previous : { key, ...position });
      },
      onDragLeave(event: DragEvent<HTMLElement>) {
        if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
        setMarker((previous) => previous?.key === key ? undefined : previous);
      },
      onDrop(event: DragEvent<HTMLElement>) {
        if (!enabled || source.current === undefined || source.current === key) return;
        event.preventDefault();
        event.stopPropagation();
        move(source.current, key, insertion(event, key).before);
        finish();
      },
    };
  }

  return {
    target,
    dragging,
    handle(key: Key) {
      return {
        draggable: enabled,
        'aria-keyshortcuts': enabled ? (horizontal ? 'Alt+ArrowLeft Alt+ArrowRight Alt+ArrowUp Alt+ArrowDown' : 'Alt+ArrowUp Alt+ArrowDown') : undefined,
        onPointerDownCapture(event: PointerEvent<HTMLElement>) {
          startedOnControl.current = (event.target as Element).closest('[data-no-drag]') !== null;
        },
        onDragStart(event: DragEvent<HTMLElement>) {
          if (!enabled || startedOnControl.current) { event.preventDefault(); return; }
          event.dataTransfer.effectAllowed = 'move';
          event.dataTransfer.setData('application/x-spacebar-order', '');
          source.current = key;
          setDragging(key);
        },
        onDragEnd: finish,
      };
    },
    moveWithKeys(event: KeyboardEvent<HTMLElement>, key: Key) {
      const vertical = event.key === 'ArrowUp' || event.key === 'ArrowDown';
      const alongRow = horizontal && (event.key === 'ArrowLeft' || event.key === 'ArrowRight');
      if (!enabled || !event.altKey || !(vertical || alongRow)) return false;
      event.preventDefault();
      event.stopPropagation();
      const before = event.key === 'ArrowUp' || event.key === 'ArrowLeft';
      const anchor = items[items.indexOf(key) + (before ? -1 : 1)];
      if (anchor !== undefined) move(key, anchor, before);
      return true;
    },
  };
}
