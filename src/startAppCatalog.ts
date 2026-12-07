import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useEffect, useState, useSyncExternalStore, type RefObject } from 'react';

export interface StartApp {
  id: string;
  name: string;
  favoriteKey: string;
}

let lastApps: StartApp[] | undefined;
const loadedIcons = new Map<string, string | null>();
const loadingIcons = new Set<string>();
const failedIcons = new Set<string>();
const iconListeners = new Set<() => void>();
let iconRevision = 0;

function subscribeToIcons(listener: () => void) {
  iconListeners.add(listener);
  return () => { iconListeners.delete(listener); };
}

function publishIcons() {
  iconRevision++;
  for (const listener of iconListeners) listener();
}

function getIconRevision() { return iconRevision; }

export async function refreshStartAppIcon(id: string) {
  const icon = await invoke<string>('refresh_start_app_icon', { id });
  loadedIcons.set(id, icon);
  failedIcons.delete(id);
  publishIcons();
}

export function useStartApps() {
  const [apps, setApps] = useState(lastApps);
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let alive = true;
    let refreshed = false;
    const accept = (entries: StartApp[]) => {
      if (!alive) return;
      lastApps = entries;
      const ids = new Set(entries.map((app) => app.id));
      for (const id of loadedIcons.keys()) if (!ids.has(id) || failedIcons.has(id)) loadedIcons.delete(id);
      if (failedIcons.size) {
        failedIcons.clear();
        publishIcons();
      }
      setApps(entries);
      setError('');
    };
    const listener = listen<StartApp[]>('start-apps-changed', ({ payload }) => {
      refreshed = true;
      accept(payload);
    });
    void listener.then(() => invoke<StartApp[]>('read_start_apps')).then((entries) => {
      if (!refreshed) accept(entries);
    }).catch((error) => {
      if (alive && !lastApps) setError(String(error));
    });
    return () => {
      alive = false;
      void listener.then((unlisten) => unlisten()).catch(console.error);
    };
  }, [attempt]);

  return { apps, error, retry: () => { setError(''); setAttempt((count) => count + 1); } };
}

export function useStartIcons(list: RefObject<HTMLDivElement | null>, visibleApps: StartApp[], observeViewport = false) {
  useSyncExternalStore(subscribeToIcons, getIconRevision);
  useEffect(() => {
    const root = list.current;
    if (!root || !visibleApps.length) return;
    const queued = new Set<string>();
    let loading = false;
    let alive = true;

    async function load() {
      if (loading) return;
      loading = true;
      try {
        while (alive && queued.size) {
          const ids = [...queued].slice(0, 12);
          for (const id of ids) queued.delete(id);
          const batch = ids.filter((id) => !loadedIcons.has(id) && !loadingIcons.has(id));
          if (!batch.length) continue;
          for (const id of batch) loadingIcons.add(id);
          try {
            const icons = await invoke<Record<string, string | null>>('read_start_icons', { ids: batch });
            for (const id of batch) {
              if (loadedIcons.has(id)) continue;
              const icon = icons[id] ?? null;
              loadedIcons.set(id, icon);
              if (!icon) failedIcons.add(id);
            }
          } catch {
            // Show the fallback after a failed request and retry when the catalog refreshes.
            for (const id of batch) {
              if (loadedIcons.has(id)) continue;
              loadedIcons.set(id, null);
              failedIcons.add(id);
            }
          } finally {
            for (const id of batch) loadingIcons.delete(id);
          }
          publishIcons();
        }
      } finally { loading = false; }
    }

    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const id = (entry.target as HTMLElement).dataset.startApp;
        if (!id) continue;
        if (entry.isIntersecting && !loadedIcons.has(id)) queued.add(id);
      }
      void load();
    }, { root: observeViewport ? null : root, rootMargin: '72px' });
    for (const element of root.querySelectorAll<HTMLElement>('[data-start-app]')) observer.observe(element);
    return () => { alive = false; observer.disconnect(); };
  }, [list, visibleApps, observeViewport]);
  return loadedIcons;
}
