import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { desktop } from './model';
import { spotify, type SpotifyTimeline } from './spotifyPlayback';

type RailGeometry = { width: number; center: number; depth: number; played: number };
type RailLayout = (endY: number, slope: number) => void;

const wavePeriod = 1600;
const waveMargin = 6;
const defaultAmplitude = 2.7;

function railY(x: number, rail: RailGeometry) {
  const fraction = x / rail.width;
  return rail.center + 4 * rail.depth * fraction * (1 - fraction);
}

function remainingPath(rail: RailGeometry) {
  const { width, center, depth, played } = rail;
  if (played >= width) return '';
  const fraction = played / width;
  const startY = railY(played, rail);
  // Start on the same curve as the wave so the two strokes meet at the scrubber.
  const controlY = startY + 2 * depth * (1 - 2 * fraction) * (1 - fraction);
  return `M${played} ${startY}Q${(played + width) / 2} ${controlY} ${width} ${center}`;
}

function progressWavePath(rail: RailGeometry, phase: number, amplitude: number) {
  const { played, center } = rail;
  if (played <= 0) return '';
  const angle = phase * 2 * Math.PI;
  const radiansPerPixel = 2 * Math.PI / 32;
  let path = `M0 ${center}`;
  let lastX = 0;
  let lastY = center;
  for (let x = 3; x < played; x += 3) {
    const edge = Math.min(x, played - x, 12) / 12;
    const taper = edge * edge * (3 - 2 * edge);
    const y = railY(x, rail) + amplitude * taper * Math.sin(x * radiansPerPixel - angle);
    // Joining the sample midpoints keeps the curve smooth as its phase changes.
    path += `Q${lastX} ${lastY.toFixed(2)} ${(lastX + x) / 2} ${((lastY + y) / 2).toFixed(2)}`;
    lastX = x;
    lastY = y;
  }
  return `${path}Q${lastX} ${lastY.toFixed(2)} ${played.toFixed(2)} ${railY(played, rail).toFixed(2)}`;
}

function ProgressRail({ active, fraction, curved, onRailLayout }: {
  active: boolean; fraction: number; curved: boolean; onRailLayout?: RailLayout;
}) {
  const bounds = useRef<SVGSVGElement>(null);
  const remainder = useRef<SVGPathElement>(null);
  const curve = useRef<SVGPathElement>(null);
  const marker = useRef<SVGCircleElement>(null);
  const geometry = useRef<RailGeometry>({ width: 0, center: 0, depth: 0, played: 0 });
  const settings = useRef({ fraction, curved });
  const phase = useRef(0);
  const amplitude = useRef(defaultAmplitude);
  const speed = useRef(1);

  const paintWave = useCallback(() => {
    curve.current?.setAttribute('d', progressWavePath(geometry.current, phase.current, amplitude.current));
  }, []);

  const placeRail = useCallback(() => {
    const element = bounds.current;
    if (!element) return;
    const width = element.clientWidth;
    const height = element.clientHeight;
    const depth = settings.current.curved ? Math.max(0, Math.min(width * .19, height - 2 * waveMargin)) : 0;
    const center = (height - depth) / 2;
    const played = width * settings.current.fraction;
    const rail = { width, center, depth, played };
    geometry.current = rail;
    if (settings.current.curved) onRailLayout?.(center, width > 0 ? 4 * depth / width : 0);
    remainder.current?.setAttribute('d', remainingPath(rail));
    marker.current?.setAttribute('cx', String(played));
    marker.current?.setAttribute('cy', String(width > 0 ? railY(played, rail) : center));
    paintWave();
  }, [onRailLayout, paintWave]);

  useLayoutEffect(() => {
    settings.current = { fraction, curved };
    placeRail();
  }, [fraction, curved, placeRail]);

  useLayoutEffect(() => {
    if (!bounds.current) return;
    const observer = new ResizeObserver(placeRail);
    observer.observe(bounds.current);
    return () => observer.disconnect();
  }, [placeRail]);

  useEffect(() => {
    if (!active) return;
    const motion = matchMedia('(prefers-reduced-motion: no-preference) and (forced-colors: none)');
    let stop: (() => void) | undefined;
    const updateMotion = () => {
      stop?.();
      stop = undefined;
      if (!motion.matches) return;
      let lastFrame = performance.now();
      let frameTimer = 0;
      let sampleTimer = 0;
      let stopped = false;
      let averageDb: number | undefined;
      let levelVariation = .4;
      let targetAmplitude = defaultAmplitude;
      let targetSpeed = 1;

      const sample = async () => {
        const peak = await invoke<number | null>('spotify_output_peak').catch(() => null);
        if (stopped) return;
        const hasPeak = typeof peak === 'number' && Number.isFinite(peak);
        if (hasPeak) {
          const decibels = 20 * Math.log10(Math.max(.001, Math.min(1, peak)));
          const reference = averageDb ?? decibels;
          const change = decibels - reference;
          // Use the track's recent range so even similarly loud peaks produce visible accents.
          const range = Math.max(.28, levelVariation) * 2.2;
          const audible = Math.min(1, (decibels + 60) / 20);
          const intensity = audible * Math.min(1, Math.max(0, .45 + change / range));
          averageDb = audible > 0 ? reference + change * .035 : undefined;
          levelVariation = audible > 0 ? levelVariation + (Math.abs(change) - levelVariation) * .035 : .4;
          targetAmplitude = .75 + 4.25 * intensity;
          targetSpeed = .42 + 1.78 * intensity;
        } else {
          averageDb = undefined;
          levelVariation = .4;
          targetAmplitude = defaultAmplitude;
          targetSpeed = 1;
        }
        sampleTimer = window.setTimeout(sample, hasPeak ? 32 : 240);
      };

      // Repaint the path in unfocused transparent Windows WebViews as well.
      const draw = () => {
        const now = performance.now();
        const elapsed = now - lastFrame;
        lastFrame = now;
        const amplitudeResponse = targetAmplitude > amplitude.current ? 30 : 120;
        amplitude.current = targetAmplitude + (amplitude.current - targetAmplitude) * Math.exp(-elapsed / amplitudeResponse);
        const previousSpeed = speed.current;
        const speedResponse = targetSpeed > previousSpeed ? 85 : 275;
        speed.current = targetSpeed + (speed.current - targetSpeed) * Math.exp(-elapsed / speedResponse);
        // Accumulate movement so changes in speed never restart the wave.
        const frameSpeed = (previousSpeed + speed.current) / 2;
        phase.current = (phase.current + frameSpeed * elapsed / wavePeriod) % 1;
        paintWave();
        frameTimer = window.setTimeout(draw, 16);
      };
      draw();
      if (desktop) void sample();
      stop = () => {
        stopped = true;
        window.clearTimeout(frameTimer);
        window.clearTimeout(sampleTimer);
      };
    };
    updateMotion();
    motion.addEventListener('change', updateMotion);
    return () => {
      stop?.();
      motion.removeEventListener('change', updateMotion);
    };
  }, [active, paintWave]);

  return <svg className="spotify-progress-rail" ref={bounds} aria-hidden="true" focusable="false">
    <path className="spotify-progress-unplayed" ref={remainder} />
    <path className="spotify-progress-wave" ref={curve} />
    <circle className="spotify-progress-marker" ref={marker} r={3.25} />
  </svg>;
}

function playbackTime(seconds: number) {
  const wholeSeconds = Math.floor(seconds);
  const minutes = Math.floor(wholeSeconds / 60);
  const remainder = String(wholeSeconds % 60).padStart(2, '0');
  return `${minutes}:${remainder}`;
}

export function TrackProgress({ timeline, playing, onError, artwork = false, curved = false, onRailLayout }: {
  timeline?: SpotifyTimeline | null;
  playing: boolean;
  onError: (error: unknown) => void;
  artwork?: boolean;
  curved?: boolean;
  onRailLayout?: RailLayout;
}) {
  const [now, setNow] = useState(Date.now);
  const [preview, setPreview] = useState<number>();
  const [seeking, setSeeking] = useState(false);
  const [visible, setVisible] = useState(false);
  const slider = useRef<HTMLInputElement>(null);
  const control = useRef<HTMLDivElement>(null);
  const advancing = !!timeline && playing && timeline.updatedAt !== null;
  const duration = timeline?.duration ?? 0;
  const canSeek = duration > 0 && timeline?.canSeek;
  useEffect(() => {
    const element = control.current;
    if (!element) return;
    let intersecting = false;
    const updateVisibility = () => setVisible(intersecting && !document.hidden);
    const observer = new IntersectionObserver(([entry]) => {
      intersecting = entry.isIntersecting;
      updateVisibility();
    });
    observer.observe(element);
    document.addEventListener('visibilitychange', updateVisibility);
    return () => {
      observer.disconnect();
      document.removeEventListener('visibilitychange', updateVisibility);
    };
  }, []);

  useEffect(() => {
    if (!advancing || !visible) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 200);
    return () => window.clearInterval(timer);
  }, [advancing, visible]);

  const elapsedSinceUpdate = advancing ? Math.max(0, now - (timeline.updatedAt ?? now)) / 1000 : 0;
  const projected = timeline ? timeline.position + elapsedSinceUpdate * timeline.playbackRate : 0;
  const position = Math.max(0, Math.min(duration, preview ?? projected));
  const elapsed = playbackTime(position);
  const remaining = playbackTime(Math.ceil(duration - position));
  const valueText = `${elapsed} of ${playbackTime(duration)}`;
  const minuteDigits = Math.max(2, playbackTime(Math.ceil(duration)).length - 3);
  const timeSlot = `${'0'.repeat(minuteDigits)}:00`;

  useEffect(() => {
    const input = slider.current;
    if (!input || seeking) return;
    const seek = async () => {
      const position = input.valueAsNumber;
      setSeeking(true);
      try {
        await invoke('spotify_control', { action: 'seek', position });
        await spotify.refresh();
      } catch (error) {
        onError(error);
      } finally {
        setSeeking(false);
        setPreview(undefined);
      }
    };
    // The native change event fires when a drag commits. React's onChange also fires as the thumb moves.
    input.addEventListener('change', seek);
    return () => input.removeEventListener('change', seek);
  }, [canSeek, seeking, onError]);

  const waveActive = visible && playing && !seeking && preview === undefined && position > 0 && position < duration;
  return <div className="spotify-progress" data-artwork={artwork || undefined} data-curved={curved || undefined}
    data-empty={!duration || undefined}>
    {!artwork && <span className="spotify-progress-time" data-slot={timeSlot} aria-hidden="true"><span>{elapsed}</span></span>}
    <div className="spotify-progress-control" ref={control}>
      <ProgressRail active={waveActive} fraction={duration ? position / duration : 0} curved={curved} onRailLayout={onRailLayout} />
      {canSeek
        ? <input ref={slider} type="range" min={0} max={duration} step="any" value={position} aria-disabled={seeking}
            aria-label="Playback position" aria-valuetext={valueText}
            onChange={(event) => { if (!seeking) setPreview(event.currentTarget.valueAsNumber); }}
            onPointerDown={(event) => { if (seeking) event.preventDefault(); }}
            onPointerCancel={() => { if (!seeking) setPreview(undefined); }}
            onKeyDown={(event) => { if (seeking && event.key !== 'Tab') event.preventDefault(); }} />
        : duration > 0 && <progress aria-label="Playback progress" aria-valuetext={valueText} max={duration} value={position} />}
    </div>
    {!artwork && <span className="spotify-progress-time" data-slot={`−${timeSlot}`} aria-hidden="true"><span>−{remaining}</span></span>}
  </div>;
}
