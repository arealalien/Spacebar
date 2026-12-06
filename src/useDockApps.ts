import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useEffect, useState } from 'react';
import { desktop, type DockApp } from './model';

interface DockAppsSnapshot {
  revision: number;
  apps: DockApp[];
}

export function useDockApps(enabled = true) {
  const [apps, setApps] = useState<DockApp[]>([]);
  const [ready, setReady] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => {
    if (!enabled || !desktop) return;
    let disposed = false;
    let suppressed = false;
    let refreshing = false;
    let refreshPending = false;
    let timer: number | undefined;
    let knownRevision: number | undefined;

    async function refresh() {
      if (disposed || suppressed) return;
      window.clearTimeout(timer);
      if (refreshing) {
        refreshPending = true;
        return;
      }
      refreshing = true;
      refreshPending = false;
      try {
        const next = await invoke<DockAppsSnapshot | null>('list_dock_apps', { knownRevision });
        if (disposed || suppressed) return;
        if (next) {
          knownRevision = next.revision;
          setApps(next.apps);
          setReady(true);
        }
        setError('');
      } catch (error) {
        if (!disposed && !suppressed) { setError(String(error)); setReady(true); }
      } finally {
        refreshing = false;
        if (!disposed && !suppressed) {
          if (refreshPending) void refresh();
          else timer = window.setTimeout(refresh, 750);
        }
      }
    }

    const changes = listen('dock-apps-changed', () => void refresh());
    const subscriptions = [changes];
    if (getCurrentWindow().label === 'dock') {
      let suppressionChanged = false;
      const visibility = listen<boolean>('dock-suppression-changed', ({ payload }) => {
        suppressionChanged = true;
        suppressed = payload;
        if (suppressed) window.clearTimeout(timer);
        else void refresh();
      });
      subscriptions.push(visibility);
      void visibility.then(() => invoke<boolean>('read_dock_suppressed')).then((value) => {
        if (!suppressionChanged) suppressed = value;
      }).catch(console.error).then(() => {
        if (!suppressionChanged) void refresh();
      });
    } else {
      void refresh();
    }
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      for (const subscription of subscriptions) void subscription.then((unlisten) => unlisten()).catch(console.error);
    };
  }, [enabled]);
  return { apps, ready, error };
}
