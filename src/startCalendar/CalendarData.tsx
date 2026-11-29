import { createContext, useCallback, useContext, useMemo, useRef, useState, type ReactNode } from 'react';
import { useAgendaTime, useWidgetContent, writeWidgetContent } from '../widgetContent';
import type { CalendarItem, CalendarSchedule } from './model';
import { useOutlookCalendar } from './useOutlookCalendar';

function useCalendarDataState(enabled: boolean) {
  const now = useAgendaTime(enabled);
  const [readFailed, setReadFailed] = useState(false);
  const reportFailure = useCallback(() => setReadFailed(true), []);
  const { value, setValue, loading, retry } = useWidgetContent('calendar-events', reportFailure, enabled);
  const outlook = useOutlookCalendar(enabled);
  const writing = useRef(false);
  const local = useMemo(() => {
    if (!value) return [];
    const labels = new Map(value.labels.map(label => [label.id, label]));
    return value.events.map((event): CalendarItem => {
      const label = event.labelId ? labels.get(event.labelId) : undefined;
      return { ...event, source: 'local', label: label?.name ?? '', color: label?.color ?? 'slate' };
    });
  }, [value]);

  async function storeSchedule(update: (schedule: CalendarSchedule) => CalendarSchedule) {
    if (!value || writing.current) throw new Error('Calendar events are unavailable.');
    writing.current = true;
    try {
      const next = update(value);
      await writeWidgetContent('calendar-events', next);
      setValue(next);
    } finally {
      writing.current = false;
    }
  }

  return {
    now, local, value, loading, readFailed, outlook, storeSchedule,
    retry() { setReadFailed(false); retry(); },
  };
}

const CalendarData = createContext<ReturnType<typeof useCalendarDataState> | undefined>(undefined);

export function CalendarDataProvider({ enabled, children }: { enabled: boolean; children: ReactNode }) {
  return <CalendarData.Provider value={useCalendarDataState(enabled)}>{children}</CalendarData.Provider>;
}

export function useCalendarData() {
  const data = useContext(CalendarData);
  if (!data) throw new Error('Calendar data provider is missing.');
  return data;
}

export function useCalendarItems(year: number) {
  const { local, outlook: { eventsForYear } } = useCalendarData();
  return useMemo(() => [...local, ...eventsForYear(year)], [local, eventsForYear, year]);
}
