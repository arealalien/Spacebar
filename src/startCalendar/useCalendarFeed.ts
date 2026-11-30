import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useWidgetContent, writeWidgetContent } from '../widgetContent';
import type { CalendarFeedSettings, CalendarSource, ImportedCalendarItem } from './model';

type Feed = { url: string; loadedAt: number; events: (year: number) => ImportedCalendarItem[] };
type Cache = { current?: Feed; request?: { url: string; promise: Promise<Feed> } };
const refreshInterval = 5 * 60_000;
const disconnected: CalendarFeedSettings = { url: '', visible: false };
const noEvents: ImportedCalendarItem[] = [];
const caches: Record<CalendarSource, Cache> = { outlook: {}, google: {} };

function fetchFeed(source: CalendarSource, url: string, force: boolean) {
  const cache = caches[source];
  if (!force && cache.current?.url === url && Date.now() - cache.current.loadedAt < refreshInterval) return Promise.resolve(cache.current);
  if (cache.request?.url === url) return cache.request.promise;
  const promise = Promise.all([invoke<string>(`fetch_${source}_calendar`, { address: url }), import('./calendarFeed')])
    .then(([text, parser]) => ({ url, loadedAt: Date.now(), events: parser.readCalendarFeed(text, source) }));
  const pending = { url, promise };
  cache.request = pending;
  void promise.then((feed) => {
    if (cache.request === pending) { cache.current = feed; cache.request = undefined; }
  }, () => { if (cache.request === pending) cache.request = undefined; });
  return promise;
}

export function useCalendarFeed(source: CalendarSource, enabled: boolean) {
  const kind = `${source}-calendar` as const;
  const [settingsError, setSettingsError] = useState(false);
  const [visibilityError, setVisibilityError] = useState(false);
  const reportSettingsError = useCallback(() => setSettingsError(true), []);
  const { value, loading, setValue, retry } = useWidgetContent(kind, reportSettingsError, enabled);
  const settings = value ?? disconnected;
  const [feed, setFeed] = useState(() => caches[source].current);
  const [refreshing, setRefreshing] = useState(false);
  const [failedUrl, setFailedUrl] = useState<string>();
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const [refreshCount, setRefreshCount] = useState(0);
  const forceRefresh = useRef(false);

  useEffect(() => {
    const { url, visible } = settings;
    if (!enabled || !url || !visible) {
      setRefreshing(false);
      return;
    }
    let active = true;
    async function refresh(force: boolean) {
      setRefreshing(true);
      try {
        const next = await fetchFeed(source, url, force);
        if (active) { setFeed(next); setFailedUrl(undefined); }
      } catch {
        if (active) setFailedUrl(url);
      } finally {
        if (active) setRefreshing(false);
      }
    }
    void refresh(forceRefresh.current);
    forceRefresh.current = false;
    const timer = window.setInterval(() => void refresh(false), refreshInterval);
    return () => { active = false; window.clearInterval(timer); };
  }, [source, enabled, settings.url, settings.visible, refreshCount]);

  const eventsForYear = useMemo(() => {
    if (!enabled || !settings.visible || !feed || feed.url !== settings.url) return () => noEvents;
    const byYear = new Map<number, ImportedCalendarItem[]>();
    return (year: number) => {
      const cached = byYear.get(year);
      if (cached) return cached;
      const events = feed.events(year);
      if (byYear.size === 3) byYear.clear();
      byYear.set(year, events);
      return events;
    };
  }, [enabled, settings.visible, settings.url, feed]);

  async function save(next: CalendarFeedSettings, connect = false) {
    if (!value || savingRef.current) return;
    savingRef.current = true;
    setSaving(true);
    try {
      const incoming = connect ? await fetchFeed(source, next.url, true) : undefined;
      await writeWidgetContent(kind, next);
      if (incoming) setFeed(incoming);
      if (!next.url) {
        caches[source] = {};
        setFeed(undefined);
      }
      setFailedUrl(undefined);
      setVisibilityError(false);
      setValue(next);
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  return {
    settings, eventsForYear, refreshing, saving, loading, settingsError, visibilityError,
    feedError: !!settings.url && failedUrl === settings.url,
    save,
    toggleVisible() {
      setVisibilityError(false);
      void save({ ...settings, visible: !settings.visible }).catch(() => setVisibilityError(true));
    },
    refresh() { forceRefresh.current = true; setRefreshCount(count => count + 1); },
    retrySettings() { setSettingsError(false); retry(); },
  };
}

export type CalendarFeed = ReturnType<typeof useCalendarFeed>;
