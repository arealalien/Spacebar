import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { clockFormats, plainClockFormats } from './clockFormats';
import { useSpotifyArtworkColors } from './spotifyArtworkColors';
import { spotify } from './spotifyPlayback';
import { defaultStartClockStyle, type StartClockKind, type StartClockStyle } from './startLayout';
import './StartClock.css';

const weekday = new Intl.DateTimeFormat(undefined, { weekday: 'short' });
const dateLabel = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' });
const fullDateLabel = new Intl.DateTimeFormat(undefined, { weekday: 'long', month: 'long', day: 'numeric' });
const numerals = ['XII', '', '', 'III', '', '', 'VI', '', '', 'IX', '', ''];
const demoTime = new Date(2026, 7, 30, 8, 54, 14).getTime();
const plainDemoTime = new Date(2025, 4, 6, 9, 41).getTime();
const demoColors = ['#5871fa', '#5adeef', '#b88aff'];
const segments = ['abcdef', 'bc', 'abdeg', 'abcdg', 'bcfg', 'acdfg', 'acdefg', 'abc', 'abcdefg', 'abcdfg'];
const pad = (value: number) => String(value).padStart(2, '0');

function secondsIntoDay(now: Date) {
  return now.getHours() * 3600 + now.getMinutes() * 60 + now.getSeconds() + now.getMilliseconds() / 1000;
}

function ClockHands({ now, epoch }: { now: Date; epoch?: number }) {
  const seconds = secondsIntoDay(now);
  const phase = epoch === undefined ? seconds : secondsIntoDay(new Date(epoch));
  return <span className="start-clock-hands" key={epoch}>
    {(['hour', 'minute', 'second'] as const).map((hand, index) => {
      const cycle = [43200, 3600, 60][index];
      return <span key={hand} className="start-clock-arm" data-hand={hand} style={{
        '--clock-angle': (seconds % cycle) / cycle + 'turn',
        '--clock-cycle': cycle + 's',
        '--clock-start': -(phase % cycle) + 's',
      } as CSSProperties}><i /></span>;
    })}
    <span className="start-clock-pin" />
  </span>;
}

function SevenSegmentPair({ value }: { value: string }) {
  return <span className="start-clock-segment-pair">
    {[...value].map((digit, index) => <span className="start-clock-digit" key={index}>
      {[...'abcdefg'].map(segment => <i key={segment} data-segment={segment} data-lit={segments[Number(digit)].includes(segment)} />)}
    </span>)}
  </span>;
}

export function StartClock({ widget, style = defaultStartClockStyle, specimen = false }: {
  widget: StartClockKind; style?: StartClockStyle; specimen?: boolean;
}) {
  const plain = widget === 'clock';
  const finish = plain ? undefined : style.finish;
  const [{ now, epoch }, setTime] = useState<{ now: number; epoch?: number }>(() =>
    ({ now: specimen ? (plain ? plainDemoTime : demoTime) : Date.now() }));
  const surface = useRef<HTMLElement>(null);
  const track = spotify.useValue(finish === 'spotify' && epoch !== undefined);
  const palette = useSpotifyArtworkColors(track?.available ? track.artwork : undefined);
  const colors = specimen ? demoColors : palette?.gradient;
  const selected = finish === 'spotify' && colors ? {
    '--start-clock-first': colors[0], '--start-clock-second': colors[1], '--start-clock-third': colors[2],
  } as CSSProperties : undefined;

  useEffect(() => {
    const tile = surface.current;
    if (!tile || specimen) return;
    let onscreen = false;
    let active = false;
    let timer: number | undefined;
    function tick() {
      const time = Date.now();
      setTime(previous => ({
        now: time,
        epoch: Math.abs(time - previous.now) > 2000 ||
          new Date(time).getTimezoneOffset() !== new Date(previous.now).getTimezoneOffset() ? time : previous.epoch,
      }));
      timer = window.setTimeout(tick, 1000 - time % 1000);
    }
    function sync() {
      const next = onscreen && !document.hidden;
      if (next === active) return;
      active = next;
      window.clearTimeout(timer);
      const time = Date.now();
      setTime({ now: time, epoch: next ? time : undefined });
      if (next) timer = window.setTimeout(tick, 1000 - time % 1000);
    }
    const observer = new IntersectionObserver(([entry]) => { onscreen = entry.isIntersecting; sync(); });
    observer.observe(tile);
    document.addEventListener('visibilitychange', sync);
    return () => {
      observer.disconnect();
      window.clearTimeout(timer);
      document.removeEventListener('visibilitychange', sync);
    };
  }, [specimen]);

  const time = new Date(now);
  const formatter = (plain ? plainClockFormats : clockFormats)[style.format];
  const parts = formatter.formatToParts(time);
  const period = parts.find(part => part.type === 'dayPeriod')?.value;
  const cycle = formatter.resolvedOptions().hourCycle;
  const hour = time.getHours();
  const hours = pad(cycle === 'h12' ? hour % 12 || 12 : cycle === 'h11' ? hour % 12 : cycle === 'h24' ? hour || 24 : hour);
  const minutes = pad(time.getMinutes());
  const date = dateLabel.format(time);
  const day = weekday.format(time);
  const dateCaption = plain ? fullDateLabel.format(time) : day + ', ' + date;

  return <section ref={surface} className="start-clock" data-face={widget} data-finish={finish}
    data-specimen={specimen || undefined} data-running={epoch !== undefined || undefined}
    data-drifting={(epoch !== undefined && !!palette && !!track?.playing) || undefined} style={selected}>
    <time dateTime={time.toISOString()} aria-label={formatter.format(time) + (style.showDate ? ', ' + dateCaption : '')}>
      {plain ? <span className="start-clock-plain" aria-hidden="true">
        {style.showDate && <span className="start-clock-plain-date">{dateCaption}</span>}
        <span className="start-clock-plain-reading">
          {parts.filter(part => part.type !== 'dayPeriod').map(part => part.value).join('').trim()}
          {period && <small>{period}</small>}
        </span>
      </span> : widget === 'clock-segment' ? <span className="start-clock-segment-face" aria-hidden="true">
        <span className="start-clock-segments"><SevenSegmentPair value={hours} /><SevenSegmentPair value={minutes} /></span>
        {(style.showDate || period) && <span className="start-clock-rail">
          {style.showDate && <><strong>{date}</strong><small>{day}</small></>}
          {period && <span>{period}</span>}
        </span>}
      </span> : <span className="start-clock-dial" aria-hidden="true">
        {widget === 'clock-hybrid' ? <>
          {[0, 3, 6, 9].map(index => <i key={index} className="start-clock-tick" style={{ rotate: index * 30 + 'deg' }} />)}
          <span className="start-clock-readout"><b>{hours}</b><span>{minutes}</span>{period && <small>{period}</small>}</span>
          {style.showDate && <span className="start-clock-dial-date">{day} · {date}</span>}
        </> : <>
          {numerals.map((mark, index) => mark ? <b key={index} className="start-clock-numeral"
            style={{ rotate: index * 30 + 'deg' }}><span style={{ rotate: -index * 30 + 'deg' }}>{mark}</span></b>
            : <i key={index} className="start-clock-tick" style={{ rotate: index * 30 + 'deg' }} />)}
          <span className="start-clock-seconds">{pad(time.getSeconds())}</span>
          {(style.showDate || style.format !== 'system') && <span className="start-clock-dial-date">
            {style.format !== 'system' && <b>{hours}:{minutes}{period ? ' ' + period : ''}</b>}
            {style.showDate && <span>{date}</span>}
          </span>}
        </>}
        <ClockHands now={time} epoch={epoch} />
      </span>}
    </time>
  </section>;
}
