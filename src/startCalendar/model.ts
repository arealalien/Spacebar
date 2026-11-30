export const views = { week: 'Week', month: 'Month', year: 'Year' } as const;
export type CalendarView = keyof typeof views;
export const calendarColors = { violet: 'Violet', sky: 'Blue', mint: 'Mint', amber: 'Amber', rose: 'Rose', slate: 'Slate' } as const;
export type CalendarColor = keyof typeof calendarColors;

export interface CalendarEvent {
  id: string;
  title: string;
  labelId?: string;
  details: string;
  // All-day ranges contain inclusive dates. Timed ranges use local wall time and an exclusive end.
  start: string;
  end: string;
  allDay: boolean;
}

export interface CalendarLabel {
  id: string;
  name: string;
  color: CalendarColor;
}

export interface CalendarSchedule {
  events: CalendarEvent[];
  labels: CalendarLabel[];
}

export const calendarSources = ['outlook', 'google'] as const;
export type CalendarSource = typeof calendarSources[number];
export const calendarSourceInfo = {
  outlook: { name: 'Outlook', shortName: 'Outlook', color: 'sky' },
  google: { name: 'Google Calendar', shortName: 'Google', color: 'mint' },
} as const satisfies Record<CalendarSource, { name: string; shortName: string; color: CalendarColor }>;

type DisplayedCalendarEvent = CalendarEvent & { label: string; color: CalendarColor };
export type ImportedCalendarItem = DisplayedCalendarEvent & { source: CalendarSource };
export type CalendarItem = (DisplayedCalendarEvent & { source: 'local' }) | ImportedCalendarItem;
export type DayIndex = Map<string, CalendarItem[]>;
export interface CalendarFeedSettings { url: string; visible: boolean }

export const monthLabel = new Intl.DateTimeFormat(undefined, { month: 'long', year: 'numeric' });
export const monthName = new Intl.DateTimeFormat(undefined, { month: 'long' });
export const shortMonth = new Intl.DateTimeFormat(undefined, { month: 'short' });
export const weekdayLabel = new Intl.DateTimeFormat(undefined, { weekday: 'short' });
export const shortDate = new Intl.DateTimeFormat(undefined, { weekday: 'short', month: 'short', day: 'numeric' });
export const fullDate = new Intl.DateTimeFormat(undefined, { dateStyle: 'full' });
const timeLabel = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const weekLabel = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' });
const twoDigits = (number: number) => String(number).padStart(2, '0');

export function dateAt(year: number, month: number, day: number) {
  const date = new Date(0);
  date.setFullYear(year, month, day);
  date.setHours(12, 0, 0, 0);
  return date;
}

export function dateFromKey(key: string) {
  return dateAt(Number(key.slice(0, 4)), Number(key.slice(5, 7)) - 1, Number(key.slice(8, 10)));
}

export const addDays = (date: Date, days: number) => dateAt(date.getFullYear(), date.getMonth(), date.getDate() + days);
export const weekday = (date: Date) => (date.getDay() + 6) % 7;
export const daysInMonth = (date: Date) => dateAt(date.getFullYear(), date.getMonth() + 1, 0).getDate();

export function dateKey(date: Date) {
  return `${String(date.getFullYear()).padStart(4, '0')}-${twoDigits(date.getMonth() + 1)}-${twoDigits(date.getDate())}`;
}

export function clockKey(date: Date) {
  return `${twoDigits(date.getHours())}:${twoDigits(date.getMinutes())}`;
}

export function visibleDays(cursor: Date, view: 'week' | 'month') {
  const start = view === 'week' ? cursor : dateAt(cursor.getFullYear(), cursor.getMonth(), 1);
  const offset = weekday(start);
  const length = view === 'week' ? 7 : Math.ceil((offset + daysInMonth(start)) / 7) * 7;
  return Array.from({ length }, (_, index) => addDays(start, index - offset));
}

export function stepPeriod(cursor: Date, view: CalendarView, amount: number) {
  if (view === 'week') return addDays(cursor, amount * 7);
  const start = dateAt(cursor.getFullYear(), cursor.getMonth() + amount * (view === 'year' ? 12 : 1), 1);
  return addDays(start, Math.min(cursor.getDate(), daysInMonth(start)) - 1);
}

export function formatWeek(days: Date[]) {
  return weekLabel.formatRange(days[0], days[6]);
}

function minuteAt(minute: number) {
  const date = dateAt(2000, 0, 1);
  date.setHours(Math.floor(minute / 60), minute % 60);
  return date;
}

export const formatMinute = (minute: number) => timeLabel.format(minuteAt(minute));
const minuteOf = (time: string) => Number(time.slice(11, 13)) * 60 + Number(time.slice(14, 16));

export function itemTime(item: CalendarEvent) {
  if (item.allDay) return 'All day';
  const start = minuteAt(minuteOf(item.start));
  const end = minuteAt(minuteOf(item.end));
  return item.start.slice(0, 10) === item.end.slice(0, 10)
    ? timeLabel.formatRange(start, end)
    : `${timeLabel.format(start)}–${timeLabel.format(end)}`;
}

export function itemDateRange(item: CalendarEvent) {
  const start = dateFromKey(item.start);
  const end = dateFromKey(item.end);
  return dateKey(start) === dateKey(end) ? fullDate.format(start) : fullDate.formatRange(start, end);
}

export function indexDays(items: CalendarItem[], first: Date, last: Date): DayIndex {
  const from = dateKey(first);
  const to = dateKey(last);
  const result: DayIndex = new Map();
  const ordered = [...items].sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.start.localeCompare(b.start));
  for (const item of ordered) {
    const start = item.start.slice(0, 10);
    const end = !item.allDay && item.end > item.start && item.end.endsWith('T00:00')
      ? dateKey(addDays(dateFromKey(item.end), -1)) : item.end.slice(0, 10);
    if (end < from || start > to) continue;
    for (let day = dateFromKey(start > from ? start : from), key = dateKey(day); Number.isFinite(+day) && key <= end && key <= to;
      day = addDays(day, 1), key = dateKey(day)) {
      const entries = result.get(key) ?? [];
      entries.push(item);
      result.set(key, entries);
    }
  }
  return result;
}

export interface ScheduledItem {
  item: CalendarItem;
  start: number;
  end: number;
  lane: number;
  lanes: number;
}

export function scheduleDay(items: CalendarItem[], day: string): ScheduledItem[] {
  const spans = items.filter(item => !item.allDay).map(item => {
    const start = item.start.slice(0, 10) === day ? minuteOf(item.start) : 0;
    const end = item.end.slice(0, 10) === day ? minuteOf(item.end) : 24 * 60;
    return { item, start, end: Math.min(24 * 60, Math.max(start + 24, end)), lane: 0, lanes: 1 };
  }).sort((a, b) => a.start - b.start || b.end - a.end);
  let group: ScheduledItem[] = [];
  let lanes: number[] = [];
  let groupEnd = 0;
  const finishGroup = () => { for (const span of group) span.lanes = lanes.length; };
  for (const span of spans) {
    if (span.start >= groupEnd) {
      finishGroup();
      group = [];
      lanes = [];
    }
    const free = lanes.findIndex(end => end <= span.start);
    span.lane = free === -1 ? lanes.length : free;
    lanes[span.lane] = span.end;
    groupEnd = Math.max(groupEnd, span.end);
    group.push(span);
  }
  finishGroup();
  return spans;
}
