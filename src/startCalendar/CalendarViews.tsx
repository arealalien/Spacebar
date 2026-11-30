import { ArrowUpRight, Plus } from 'lucide-react';
import { useLayoutEffect, useRef, type CSSProperties, type KeyboardEvent } from 'react';
import { addDays, calendarSourceInfo, clockKey, dateAt, dateKey, daysInMonth, formatMinute, fullDate, itemTime, monthLabel, scheduleDay,
  shortDate, shortMonth, weekday, weekdayLabel, type CalendarItem, type DayIndex } from './model';

const noItems: CalendarItem[] = [];
const hours = Array.from({ length: 24 }, (_, hour) => formatMinute(hour * 60));
const hourHeight = 54;

type DayNavigation = {
  dates: Date[];
  activeDay: string;
  today: string;
  index: DayIndex;
  onDay: (day: Date) => void;
  onDayKey: (event: KeyboardEvent<HTMLButtonElement>, date: Date) => void;
};

type OpenItem = (item: CalendarItem) => void;
const itemKey = (item: CalendarItem) => item.source + ':' + item.id;
const eventLabel = (item: CalendarItem, time = itemTime(item)) => [item.title, time, item.label, item.source !== 'local' ? calendarSourceInfo[item.source].name : '']
  .filter(Boolean).join(', ');

function DateDots({ items }: { items: CalendarItem[] }) {
  const colors = [...new Set(items.map(event => event.color))].slice(0, 4);
  return <span className="calendar-date-dots" aria-hidden="true">
    {colors.map(color => <i key={color} data-color={color} />)}
  </span>;
}

function DayAgenda({ date, items, onItem }: { date: Date; items: CalendarItem[]; onItem: OpenItem }) {
  return <section className="calendar-day-agenda" aria-label="Selected day events">
    <header><h4>{shortDate.format(date)}</h4><span>{items.length} {items.length === 1 ? 'event' : 'events'}</span></header>
    {items.length === 0 ? <p>No events scheduled</p> : <ul>
      {items.map(item => <li key={itemKey(item)}>
        <button type="button" className="calendar-agenda-event" data-color={item.color} aria-haspopup="dialog" onClick={() => onItem(item)}>
          <span className="calendar-event-title">{item.title}</span>
          <span className="calendar-event-meta">
            <time>{itemTime(item)}</time>
            {item.label && <span>{item.label}</span>}
            {item.source !== 'local' && <span>{calendarSourceInfo[item.source].shortName}</span>}
          </span>
        </button>
      </li>)}
    </ul>}
  </section>;
}

export function CalendarMonth({ cursor, dates, activeDay, today, index, onDay, onDayKey, onItem, specimen }: DayNavigation & {
  cursor: Date; onItem: OpenItem; specimen: boolean;
}) {
  return <div className="calendar-month">
    <div className="calendar-month-dates">
      <div className="calendar-weekdays" aria-hidden="true">
        {dates.slice(0, 7).map(date => <span key={date.getDay()}>{weekdayLabel.format(date)}</span>)}
      </div>
      <div className="calendar-month-grid" style={{ '--calendar-weeks': dates.length / 7 } as CSSProperties}>
        {dates.map(date => {
          const key = dateKey(date);
          const items = index.get(key) ?? noItems;
          const label = fullDate.format(date);
          return <button type="button" className="calendar-date" key={key} data-date={key} data-outside={date.getMonth() !== cursor.getMonth() || undefined}
            aria-current={key === today ? 'date' : undefined} aria-pressed={key === activeDay} tabIndex={key === activeDay ? 0 : -1}
            aria-label={items.length ? `${label}, ${items.length} ${items.length === 1 ? 'event' : 'events'}` : label}
            onClick={() => onDay(date)} onKeyDown={(event) => onDayKey(event, date)}>
            <time dateTime={key}>{date.getDate()}</time><DateDots items={items} />
          </button>;
        })}
      </div>
    </div>
    {!specimen && <DayAgenda key={activeDay} date={cursor} items={index.get(activeDay) ?? noItems} onItem={onItem} />}
  </div>;
}

export function CalendarWeek({ dates, activeDay, today, index, ready, now, scrollRequest, onDay, onDayKey, onItem, onCreate, onShowDay }: DayNavigation & {
  now: Date; scrollRequest: number;
  ready: boolean; onItem: OpenItem; onCreate: (day: Date, hour: number) => void; onShowDay: (day: Date) => void;
}) {
  const scroll = useRef<HTMLDivElement>(null);
  const lastScroll = useRef<number>(undefined);
  const days = dates.map(date => {
    const key = dateKey(date);
    const items = index.get(key) ?? noItems;
    return { date, key, label: fullDate.format(date), allDay: items.filter(item => item.allDay), timed: scheduleDay(items, key) };
  });
  const firstHour = Math.min(...days.map(day => day.timed.length ? Math.floor(day.timed[0].start / 60) : 24));
  const hasAllDay = days.some(day => day.allDay.length > 0);
  const showsToday = days.some(day => day.key === today);
  const minute = now.getHours() * 60 + now.getMinutes() + now.getSeconds() / 60;
  const currentTime = formatMinute(Math.floor(minute));

  useLayoutEffect(() => {
    const grid = scroll.current;
    if (!ready || lastScroll.current === scrollRequest || !grid) return;
    lastScroll.current = scrollRequest;
    const heading = grid.querySelector<HTMLElement>('.calendar-week-top');
    const gridHeight = Math.max(0, grid.clientHeight - (heading?.offsetHeight ?? 0));
    const lead = gridHeight >= 4 * hourHeight ? 1 : 0;
    grid.scrollTop = activeDay === today
      ? Math.max(0, minute / 60 * hourHeight - Math.min(hourHeight, gridHeight / 3))
      : (firstHour === 24 ? 8 : Math.max(0, firstHour - lead)) * hourHeight;
    const day = grid.querySelector<HTMLElement>(`[data-date="${activeDay}"]`);
    const bounds = grid.getBoundingClientRect();
    const gutter = grid.querySelector<HTMLElement>('.calendar-time-labels')?.offsetWidth ?? 0;
    if (day) {
      const column = day.getBoundingClientRect();
      grid.scrollLeft += Math.min(0, column.left - bounds.left - gutter) + Math.max(0, column.right - bounds.left - grid.clientWidth);
    }
  }, [ready, firstHour, activeDay, today, minute, scrollRequest]);

  return <div className="calendar-week" ref={scroll} tabIndex={0} aria-label="Weekly time grid"
    style={{ '--calendar-hour-height': `${hourHeight}px`, '--calendar-now-top': `${minute / 14.4}%` } as CSSProperties}>
    <div className="calendar-week-table">
      <div className="calendar-week-top">
        <div className="calendar-week-header">
          <span aria-hidden="true" />
          {days.map(({ date, key, label }) => <button type="button" className="calendar-week-date" key={key} data-date={key}
            aria-current={key === today ? 'date' : undefined} aria-pressed={key === activeDay} tabIndex={key === activeDay ? 0 : -1}
            aria-label={label} onClick={() => onDay(date)} onKeyDown={(event) => onDayKey(event, date)}>
            <span>{weekdayLabel.format(date)}</span><time dateTime={key}>{date.getDate()}</time>
          </button>)}
        </div>
        {hasAllDay && <div className="calendar-all-day">
          <span>All day</span>
          {days.map(({ date, key, allDay }) => <div key={key}>
            {allDay.slice(0, 2).map(item => <button type="button" key={itemKey(item)} className="calendar-week-event"
              aria-label={eventLabel(item)} aria-haspopup="dialog" title={eventLabel(item)} data-color={item.color}
              onClick={() => onItem(item)}>{item.title}</button>)}
            {allDay.length > 2 && <button type="button" className="calendar-more" aria-label={`See all events for ${fullDate.format(date)}`}
              onClick={() => onShowDay(date)}>+{allDay.length - 2}</button>}
          </div>)}
        </div>}
      </div>
      <div className="calendar-week-times">
        <div className="calendar-time-labels" aria-hidden="true">
          {hours.map((label, hour) => <span key={hour}>{label}</span>)}
          {showsToday && <time className="calendar-now-time" dateTime={clockKey(now)}>{currentTime}</time>}
        </div>
        {days.map(({ date, key, label, timed }) => <div className="calendar-time-day" key={key} data-today={key === today || undefined}>
          {hours.map((time, hour) => <button type="button" className="calendar-time-slot" key={hour} tabIndex={-1}
            disabled={!ready} aria-label={`New event on ${label} at ${time}`} onClick={() => onCreate(date, hour)}>
            <Plus size={13} aria-hidden="true" />
          </button>)}
          {timed.map(({ item, start, end, lane, lanes }) => {
            const time = itemTime(item);
            const label = eventLabel(item, time);
            const tag = item.label || (item.source === 'local' ? '' : calendarSourceInfo[item.source].shortName);
            const rangeBreak = time.indexOf('–') + 1;
            return <button key={itemKey(item)} type="button" className="calendar-timed-event" data-color={item.color}
              data-short={end - start < 32 || undefined} aria-haspopup="dialog" title={label} aria-label={label}
              onClick={() => onItem(item)} style={{
                '--event-top': `${start / 14.4}%`, '--event-height': `${(end - start) / 14.4}%`,
                '--event-left': `${lane / lanes * 100}%`, '--event-width': `${100 / lanes}%`,
              } as CSSProperties}>
              <span className="calendar-week-event-title">{item.title}</span>
              <time className="calendar-week-event-time">{time.slice(0, rangeBreak)}<wbr />{time.slice(rangeBreak)}</time>
              {tag && <span className="calendar-week-event-tag">{tag}</span>}
              {item.details && <span className="calendar-week-event-detail">{item.details}</span>}
            </button>;
          })}
          {key === today && <div className="calendar-now-line" role="img" aria-label={`Current time, ${currentTime}`} />}
        </div>)}
      </div>
    </div>
  </div>;
}

export function CalendarYear({ cursor, today, index, onMonth }: {
  cursor: Date; today: string; index: DayIndex; onMonth: (date: Date) => void;
}) {
  return <div className="calendar-year">
    {Array.from({ length: 12 }, (_, month) => {
      const first = dateAt(cursor.getFullYear(), month, 1);
      const dates = Array.from({ length: daysInMonth(first) }, (_, day) => dateKey(addDays(first, day)));
      const count = new Set(dates.flatMap(key => (index.get(key) ?? noItems).map(itemKey))).size;
      const label = monthLabel.format(first);
      return <button type="button" key={month} className="calendar-year-month" data-current={month === cursor.getMonth() || undefined}
        aria-label={count ? `${label}, ${count} ${count === 1 ? 'event' : 'events'}` : label}
        onClick={() => onMonth(first)}>
        <span className="calendar-year-month-title">
          {shortMonth.format(first)}{count > 0 ? <span>{count}</span> : <ArrowUpRight size={12} aria-hidden="true" />}
        </span>
        <span className="calendar-year-dates" aria-hidden="true">
          {dates.map((key, day) => <i key={key} data-color={index.get(key)?.[0]?.color} data-today={key === today || undefined}
            style={day === 0 ? { gridColumnStart: weekday(first) + 1 } : undefined} />)}
        </span>
      </button>;
    })}
  </div>;
}
