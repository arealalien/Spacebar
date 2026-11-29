import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useWidgetContent, writeWidgetContent } from '../widgetContent';
import type { CalendarItem, OutlookCalendarSettings } from './model';

type Feed = { url: string; loadedAt: number; events: (year: number) => CalendarItem[] };
const refreshInterval = 5 * 60_000;
const disconnected: OutlookCalendarSettings = { url: '', visible: false };
const noEvents: CalendarItem[] = [];
let cache: Feed | undefined;
let request: { url: string; promise: Promise<Feed> } | undefined;

function fetchFeed(url: string, force: boolean) {
  if (!force && cache?.url === url && Date.now() - cache.loadedAt < refreshInterval) return Promise.resolve(cache);
  if (request?.url === url) return request.promise;
  const promise = Promise.all([invoke<string>('fetch_outlook_calendar', { address: url }), import('./outlookFeed')])
    .then(([text, parser]) => ({ url, loadedAt: Date.now(), events: parser.readOutlookFeed(text) }));
  const pending = { url, promise };
  request = pending;
  void promise.then((feed) => {
    if (request === pending) { cache = feed; request = undefined; }
  }, () => { if (request === pending) request = undefined; });
  return promise;
}

export function useOutlookCalendar(enabled: boolean) {
  const [settingsError, setSettingsError] = useState(false);
  const reportSettingsError = useCallback(() => setSettingsError(true), []);
  const { value, loading, setValue, retry } = useWidgetContent('outlook-calendar', reportSettingsError, enabled);
  const settings = value ?? disconnected;
  const [feed, setFeed] = useState(() => cache);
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
        const next = await fetchFeed(url, force);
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
  }, [enabled, settings.url, settings.visible, refreshCount]);

  const eventsForYear = useMemo(() => {
    if (!enabled || !settings.visible || !feed || feed.url !== settings.url) return () => noEvents;
    const byYear = new Map<number, CalendarItem[]>();
    return (year: number) => {
      const cached = byYear.get(year);
      if (cached) return cached;
      const events = feed.events(year);
      if (byYear.size === 3) byYear.clear();
      byYear.set(year, events);
      return events;
    };
  }, [enabled, settings.visible, settings.url, feed]);

  async function save(next: OutlookCalendarSettings, connect = false) {
    if (!value || savingRef.current) return;
    savingRef.current = true;
    setSaving(true);
    try {
      const incoming = connect ? await fetchFeed(next.url, true) : undefined;
      await writeWidgetContent('outlook-calendar', next);
      if (incoming) setFeed(incoming);
      if (!next.url) {
        cache = undefined;
        request = undefined;
        setFeed(undefined);
      }
      setFailedUrl(undefined);
      setValue(next);
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  return {
    settings, eventsForYear, refreshing, saving, loading, settingsError,
    feedError: !!settings.url && failedUrl === settings.url,
    save,
    refresh() { forceRefresh.current = true; setRefreshCount(count => count + 1); },
    retrySettings() { setSettingsError(false); retry(); },
  };
}
