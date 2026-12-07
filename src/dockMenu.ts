import { invoke } from '@tauri-apps/api/core';
import type { MouseEvent } from 'react';
import type { DockApp } from './model';
import { dockPopupAnchor, widgetNames, type WidgetItem, type WidgetKind } from './widgets';

export type MenuTarget = { type: 'dock' } | { type: 'app'; id: string; name: string; icon?: string; pinned: boolean; can_pin: boolean; folder_entry_id?: string; running?: boolean; can_end_task?: boolean }
  | { type: 'widget'; id: string; name: string; kind: WidgetItem['kind'] };

export function appMenuTarget(app: Pick<DockApp, 'id' | 'name' | 'icon' | 'pinned' | 'launchPath'>, folderEntryId?: string): MenuTarget {
  return { type: 'app', id: app.id, name: app.name, icon: app.icon, pinned: !!app.pinned, can_pin: !!app.launchPath, folder_entry_id: folderEntryId };
}

export function widgetMenuTarget(item: WidgetItem): MenuTarget {
  return { type: 'widget', id: item.id, name: item.name ?? widgetNames[item.kind as WidgetKind], kind: item.kind };
}

export function openDockMenu(event: MouseEvent<HTMLElement>, target: MenuTarget, onError: (error: unknown) => void) {
  event.preventDefault();
  event.stopPropagation();
  void invoke('open_context_menu', { target, anchor: dockPopupAnchor(event.currentTarget) }).catch(onError);
}
