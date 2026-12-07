import type { CSSProperties } from 'react';
import { appIconStyle, DockAppIcon } from './AppIcon';
import { useDockAppearance } from './dockAppearance';
import { defaults, type Settings } from './model';
import { useDockApps } from './useDockApps';
import { useSurfacePayload } from './useSurfacePayload';
import { WidgetSpecimen } from './WidgetFaces';
import { allWidgets, rowApps, useWidgets, widgetAppearance, widgetColorStyle, type WidgetDragSource } from './widgets';

export function DragPreview() {
  const source = useSurfacePayload<WidgetDragSource>('drag-preview', 'read_drag_preview');
  const settings = useSurfacePayload<Settings>('settings-changed', 'read_settings') ?? defaults;
  const { tint, material, ...appearance } = useDockAppearance(settings, !!source);
  const { items } = useWidgets();
  const item = source?.type === 'item' ? allWidgets(items).find((item) => item.id === source.id) : undefined;
  const kind = source?.type === 'new' ? source.kind : item?.kind;
  const { apps } = useDockApps(kind === 'apps');
  if (!source) return null;
  const app = source.type === 'app' ? source.app : item?.kind === 'app' ? { id: item.appId ?? '', icon: item.icon } : undefined;
  return <div className={`drag-preview${app ? ' drag-preview-app' : ''}`} data-material={material} {...appearance} aria-hidden="true"
    style={{ ...widgetColorStyle(item), ...appIconStyle(settings), '--dock-tint': tint } as CSSProperties} {...(item && widgetAppearance(item))}>
    {app ? <DockAppIcon app={app} /> : kind && kind !== 'app' && <WidgetSpecimen kind={kind} apps={kind === 'apps' ? rowApps(apps, items) : apps} item={item} live />}
  </div>;
}
