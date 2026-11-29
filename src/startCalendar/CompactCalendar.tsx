import { Maximize2 } from 'lucide-react';
import { useEffect, useMemo, useRef, type CSSProperties } from 'react';
import { useSpotifyArtworkColors } from '../spotifyArtworkColors';
import { spotify } from '../spotifyPlayback';
import { useCalendarData, useCalendarItems } from './CalendarData';
import { addDays, clockKey, dateFromKey, dateKey, indexDays, itemTime, type CalendarItem } from './model';

const dateLabel = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' });
const weekdayLabel = new Intl.DateTimeFormat(undefined, { weekday: 'long' });
const preview = [
  { id: 'review', title: 'Design review', color: 'sky', start: '12:00', end: '13:30' },
  { id: 'focus', title: 'Focus time', color: 'amber', start: '14:00', end: '16:00' },
] as const;

function calendarGlance(items: CalendarItem[], day: string, clock: string, specimen: boolean) {
  if (specimen) {
    const upcoming = preview.map((item): CalendarItem => ({
      ...item, start: `${day}T${item.start}`, end: `${day}T${item.end}`, allDay: false,
      source: 'local', label: '', details: '',
    }));
    return { count: upcoming.length, upcoming };
  }

  const today = dateFromKey(day);
  const through = dateKey(addDays(today, 7));
  const upcoming = items.filter(item => item.start.slice(0, 10) <= through && (item.allDay ? item.end >= day : item.end > clock))
    .sort((a, b) => a.start.localeCompare(b.start)).slice(0, 2);
  return { count: indexDays(items, today, today).get(day)?.length ?? 0, upcoming };
}

export function CompactCalendar({ specimen = false, onExpand }: { specimen?: boolean; onExpand?: () => void }) {
  const { now, loading, readFailed } = useCalendarData();
  const today = new Date(now);
  const day = dateKey(today);
  const clock = `${day}T${clockKey(today)}`;
  const items = useCalendarItems(today.getFullYear());
  const { count, upcoming } = useMemo(() => calendarGlance(items, day, clock, specimen), [items, day, clock, specimen]);
  const ready = specimen || (!loading && !readFailed);
  const track = spotify.useValue(!specimen);
  const colors = useSpotifyArtworkColors(track?.available ? track.artwork : undefined);
  const datePanel = useRef<HTMLDivElement>(null);
  const drifting = !!(colors && track?.playing);
  const palette = colors && { '--calendar-date-bright': colors.bright, '--calendar-date-dark': colors.dark } as CSSProperties;

  useEffect(() => {
    const panel = datePanel.current;
    if (!panel || !drifting) return;
    let visible = false;
    const sync = () => panel.toggleAttribute('data-date-drifting', visible && !document.hidden);
    const observer = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      sync();
    });
    observer.observe(panel);
    document.addEventListener('visibilitychange', sync);
    return () => {
      observer.disconnect();
      document.removeEventListener('visibilitychange', sync);
      panel.removeAttribute('data-date-drifting');
    };
  }, [drifting]);

  return <section className="start-calendar-widget calendar-compact" data-specimen={specimen || undefined} aria-label="Compact Calendar">
    <div className="calendar-compact-layout">
      <div ref={datePanel} className="calendar-compact-date" data-spotify-palette={!!colors || undefined} style={palette}>
        <time dateTime={day}>{dateLabel.format(today)}</time>
        <div className="calendar-compact-day">
          <strong>{weekdayLabel.format(today)}</strong>
          {ready && <span>{count} {count === 1 ? 'event' : 'events'}</span>}
        </div>
      </div>
      <div className="calendar-compact-agenda">
        <h3>Upcoming</h3>
        {upcoming.length ? <ul>
          {upcoming.map(event => {
            const date = event.start.slice(0, 10);
            const time = `${date === day ? '' : `${dateLabel.format(dateFromKey(date))} · `}${itemTime(event)}`;
            return <li key={`${event.source}:${event.id}`} data-color={event.color} title={`${event.title}, ${time}`}>
              <strong>{event.title}</strong><span>{time}</span>
            </li>;
          })}
        </ul> : <p>{ready ? 'No upcoming events' : readFailed ? 'Couldn’t load events' : 'Loading events…'}</p>}
      </div>
    </div>
    {onExpand && <button type="button" className="calendar-compact-open" data-calendar-size-toggle
      aria-label="Expand calendar" aria-expanded="false" title="Expand calendar" onClick={onExpand}>
      <span><Maximize2 size={15} aria-hidden="true" /></span>
    </button>}
  </section>;
}
