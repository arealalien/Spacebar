import { isTauri } from '@tauri-apps/api/core';
import type { ComponentType } from 'react';

const params = new URLSearchParams(location.search);
const surface = params.get('surface');
const gestureCursor = isTauri() && surface === 'gesture-cursor';
document.documentElement.dataset.surface = surface ?? 'settings';

async function loadSurface(): Promise<ComponentType<{ widgetId: string | null }>> {
  if (surface === 'preview') return (await import('./WindowPreview')).WindowPreview;
  if (surface === 'image-editor') return (await import('./ImageWidget')).ImageEditorWindow;

  if (isTauri()) {
    switch (surface) {
      case 'dock': return (await import('./Dock')).DesktopDock;
      case 'dock-effects': return (await import('./DockEffects')).DesktopDockEffects;
      case 'folder': return (await import('./FolderPanel')).FolderPanel;
      case 'context': return (await import('./DockOverlays')).DockContextMenu;
      case 'system': return (await import('./SystemPanel')).SystemPanel;
      case 'widget-popup': return (await import('./SpotifyWidgets')).WidgetPopup;
      case 'drag': return (await import('./DragPreview')).DragPreview;
      case 'gesture-cursor': return (await import('./GestureCursor')).GestureCursor;
    }
  }

  return (await import('./SettingsApp')).SettingsApp;
}

async function mountSurface() {
  const [Surface, { createRoot }, { createElement }] = await Promise.all([
    loadSurface(), import('react-dom/client'), import('react'), gestureCursor ? undefined : import('./surfaceStyles'),
  ]);
  createRoot(document.getElementById('root')!).render(createElement(Surface, { widgetId: params.get('widget') }));
}

async function mountWhenVisible() {
  let started = false;
  let unlisten: (() => void) | undefined;
  function reveal() {
    if (started) return;
    started = true;
    unlisten?.();
    void mountSurface();
  }

  try {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    const surfaceWindow = getCurrentWindow();
    unlisten = await surfaceWindow.listen('surface-revealed', reveal);
    if (started) unlisten();
    else if (await surfaceWindow.isVisible()) reveal();
  } catch (error) {
    console.error(error);
    reveal();
  }
}

if (surface === 'peek') {
  // Windows draws the thumbnail directly into this window.
  document.documentElement.style.backgroundColor = '#101018';
} else if (isTauri() && (surface === 'context' || surface === 'folder')) {
  void mountWhenVisible();
} else {
  void mountSurface();
}
