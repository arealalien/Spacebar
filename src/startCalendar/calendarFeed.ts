import ICAL from 'ical.js';
import { calendarSourceInfo, clockKey, dateAt, dateKey, type CalendarSource, type ImportedCalendarItem } from './model';

const recurrenceLimit = 12000;
const dateOf = (time: ICAL.Time) => dateKey(dateAt(time.year, time.month - 1, time.day));
const stamp = (date: Date) => `${dateKey(date)}T${clockKey(date)}`;
const occurrenceKey = (time: ICAL.Time) => time.isDate ? dateOf(time) : String(time.toUnixTime());
const cancelled = (component: ICAL.Component) => String(component.getFirstPropertyValue('status')).toUpperCase() === 'CANCELLED';

function occurrence(item: ICAL.Event, start: ICAL.Time, end: ICAL.Time, id: string, source: CalendarSource): ImportedCalendarItem | undefined {
  if (!start || !end || cancelled(item.component)) return;
  const allDay = start.isDate;
  const begins = allDay ? dateOf(start) : stamp(start.toJSDate());
  const finishes = allDay ? dateOf(end.clone().adjust(-1, 0, 0, 0)) : stamp(end.toJSDate());
  const label = item.component.getFirstPropertyValue('categories');
  return {
    id, allDay, source, color: calendarSourceInfo[source].color,
    title: item.summary?.trim().slice(0, 120) || 'Busy',
    label: typeof label === 'string' ? label.slice(0, 40) : '',
    details: item.description?.slice(0, 2000) ?? '',
    start: begins,
    end: finishes < begins ? begins : finishes,
  };
}

export function readCalendarFeed(text: string, source: CalendarSource) {
  const calendar = new ICAL.Component(ICAL.parse(text));
  if (calendar.name !== 'vcalendar') throw new Error('This link didn’t return an iCalendar feed.');
  const components = calendar.getAllSubcomponents('vevent');
  const zones = calendar.getAllSubcomponents('vtimezone').map(component => new ICAL.Timezone({ component }));
  const exceptions = new Map<string, ICAL.Component[]>();
  for (const component of components) {
    const uid = component.getFirstPropertyValue('uid');
    if (typeof uid !== 'string' || !component.hasProperty('recurrence-id')) continue;
    if (cancelled(component) && !component.hasProperty('dtstart')) {
      const time = component.getFirstPropertyValue('recurrence-id');
      if (time instanceof ICAL.Time) component.updatePropertyWithValue('dtstart', time);
    }
    const related = exceptions.get(uid) ?? [];
    related.push(component);
    exceptions.set(uid, related);
  }

  return (year: number) => {
    const firstDay = dateKey(dateAt(year - 1, 11, 1));
    const lastDay = dateKey(dateAt(year + 1, 1, 1));
    const items = new Map<string, ImportedCalendarItem>();
    const priorZones = zones.map(zone => [zone.tzid, ICAL.TimezoneService.get(zone.tzid)] as const);
    const add = (entry: ImportedCalendarItem | undefined) => {
      if (entry && entry.start.slice(0, 10) < lastDay && entry.end.slice(0, 10) >= firstDay) items.set(entry.id, entry);
    };
    try {
      for (const zone of zones) if (zone.tzid) ICAL.TimezoneService.register(zone);
      for (const [index, component] of components.entries()) {
        // One malformed event should not hide the rest of the feed.
        try {
          const uid = component.getFirstPropertyValue('uid');
          const key = typeof uid === 'string' ? uid : String(index);
          const related = component.hasProperty('recurrence-id') ? [] : exceptions.get(key) ?? [];
          const event = new ICAL.Event(component, { exceptions: related });
          if (!event.isRecurring() || event.isRecurrenceException()) {
            if (event.startDate && !cancelled(component)) {
              add(occurrence(event, event.startDate, event.endDate, key + ':' + (event.recurrenceId ? occurrenceKey(event.recurrenceId) : 'single'), source));
            }
            continue;
          }
          const occurrences = event.iterator();
          for (let step = 0; step < recurrenceLimit; step++) {
            const time = occurrences.next();
            if (!time || dateKey(time.toJSDate()) >= lastDay) break;
            const { item, startDate, endDate } = event.getOccurrenceDetails(time);
            add(occurrence(item, startDate, endDate, key + ':' + occurrenceKey(time), source));
          }
        } catch { /* Leave invalid entries out of the timeline. */ }
      }
      return [...items.values()];
    } finally {
      for (const [id, zone] of priorZones) {
        if (!id) continue;
        if (zone) ICAL.TimezoneService.register(zone, id);
        else ICAL.TimezoneService.remove(id);
      }
    }
  };
}
