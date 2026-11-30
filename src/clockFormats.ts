import type { ClockFormat } from './widgets';

function timeFormats(hour: 'numeric' | '2-digit'): Record<ClockFormat, Intl.DateTimeFormat> {
  return {
    system: new Intl.DateTimeFormat(undefined, { hour, minute: '2-digit' }),
    '12h': new Intl.DateTimeFormat(undefined, { hour, minute: '2-digit', hourCycle: 'h12' }),
    '24h': new Intl.DateTimeFormat(undefined, { hour, minute: '2-digit', hourCycle: 'h23' }),
  };
}

export const clockFormats = timeFormats('2-digit');
export const plainClockFormats = timeFormats('numeric');
