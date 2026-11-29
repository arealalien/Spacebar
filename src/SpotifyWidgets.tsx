import { invoke } from '@tauri-apps/api/core';
import { AudioLines, Music2, Volume2, VolumeX } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { useHoverPopup, type HoverPopupKind } from './HoverPopup';
import { contrastingInk, defaults, desktop, type Settings } from './model';
import { Calendar } from './Calendar';
import { PlaybackControls, type MediaAction } from './PlaybackControls';
import { sampleSpotifyArtwork, type SpotifyArtworkColors } from './spotifyArtworkColors';
import { spotify, type SpotifyTrack } from './spotifyPlayback';
import { TrackProgress } from './SpotifyProgress';
import { defaultSpotifyArtworkStyle, spotifyArtworkProgress, type StartSpotifyArtworkStyle } from './startLayout';
import { useDockAppearance } from './dockAppearance';
import { SurfaceSnow } from './SurfaceSnow';
import { useSurfacePayload } from './useSurfacePayload';
import { isWeatherKind, type SpotifyKind } from './widgetCatalog';
import { WeatherPanel } from './WeatherWidgets';

const previewTrack: SpotifyTrack = {
  available: true, title: 'Sample track', artist: 'Sample artist',
  playing: false, canPrevious: true, canToggle: true, canNext: true,
};
type PlaybackProps = { track?: SpotifyTrack; specimen?: boolean; onError?: (error: unknown) => void };

function trackTitle(track: SpotifyTrack | undefined, specimen?: boolean) {
  return track?.title || (specimen ? 'Spotify' : track?.available ? 'No track playing' : 'Open Spotify to play');
}

function Artwork({ track, className, onImageLoad }: {
  track?: SpotifyTrack; className?: string; onImageLoad?: (image: HTMLImageElement) => void;
}) {
  return <span className={`spotify-artwork${className ? ` ${className}` : ''}`} data-loaded={!!track?.artwork} aria-hidden="true">
    <Music2 />
    {track?.artwork && <img src={track.artwork} alt="" draggable={false}
      onLoad={onImageLoad && ((event) => onImageLoad(event.currentTarget))} />}
  </span>;
}

async function controlSpotify(action: MediaAction) {
  await invoke('spotify_control', { action });
  await spotify.refresh();
}

function SpotifyControls({ track, ...props }: PlaybackProps & { compact?: boolean }) {
  return <PlaybackControls playback={track} label="Spotify controls" className="spotify-controls" onAction={controlSpotify} {...props} />;
}

function TrackInfo({ track, specimen, tooltip }: Pick<PlaybackProps, 'track' | 'specimen'> & { tooltip?: boolean }) {
  const title = trackTitle(track, specimen);
  const label = track?.artist ? `${title} · ${track.artist}` : title;
  return <div className="spotify-track" title={tooltip ? label : undefined}>
    <strong>{title}</strong>{track?.artist && <small>{track.artist}</small>}
  </div>;
}

export function SpotifyFace({ kind, widget, specimen, live, onError }: {
  kind: SpotifyKind; widget?: string; specimen: boolean; live?: boolean; onError?: (error: unknown) => void;
}) {
  const snapshot = spotify.useValue(!specimen || !!live);
  const track = specimen && !snapshot?.title ? previewTrack : snapshot;
  const compact = kind === 'spotify-mini';
  const cover = kind === 'spotify' || compact;
  const trackCard = kind === 'spotify-card';
  const interaction = !specimen && widget;
  const face = useRef<HTMLDivElement>(null);
  const open = useHoverPopup(face, interaction || undefined, 'spotify', onError);

  return <div ref={face} className={`widget-face ${cover ? 'spotify-face' : 'spotify-track-face'} ${kind}`} role={interaction ? 'group' : undefined}
    tabIndex={interaction ? 0 : undefined} aria-label={interaction ? `Spotify, ${trackTitle(track)}` : undefined}
    onPointerEnter={interaction ? (event) => { if (event.pointerType !== 'touch') open(event.currentTarget); } : undefined}
    onClick={interaction ? (event) => { if (!(event.target as Element).closest('button')) open(event.currentTarget, true); } : undefined}
    onKeyDown={interaction ? (event) => {
      if (event.target === event.currentTarget && !event.repeat && (event.key === 'Enter' || event.key === ' ')) {
        event.preventDefault();
        open(event.currentTarget, true, true);
      }
    } : undefined}>
    {cover && <Artwork track={track} className="spotify-backdrop" />}
    {compact ? <SpotifyControls track={track} specimen={specimen} compact onError={onError} />
      : <>
        {trackCard && <Artwork track={track} className="spotify-tile" />}
        {kind === 'spotify-text' && <AudioLines className="spotify-text-icon" aria-hidden="true" />}
        <div className="spotify-card-info">
          <TrackInfo track={track} specimen={specimen} />
          {kind !== 'spotify-text' && <SpotifyControls track={track} specimen={specimen} onError={onError} />}
        </div>
      </>}
  </div>;
}

type WidgetPopupDetails = { id: number; kind: HoverPopupKind; keyboard: boolean; edge: Settings['edge']; animated: boolean; closing: boolean };

type SpotifyVolume = { level: number; muted: boolean };

function SpotifyVolumeControl({ colors, playing, onError }: {
  colors?: SpotifyArtworkColors;
  playing: boolean;
  onError: (error: unknown) => void;
}) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [reading, setReading] = useState<SpotifyVolume | null | 'unavailable'>();
  const [draft, setDraft] = useState<number>();
  const pending = useRef<number | undefined>(undefined);
  const writing = useRef(false);
  const revision = useRef(0);
  const expanded = hovered || focused;
  const volume = typeof reading === 'object' ? reading : undefined;
  const value = draft ?? Math.round((volume?.level ?? 0) * 100);
  const Icon = volume && (volume.muted || value === 0) ? VolumeX : Volume2;

  useEffect(() => {
    if (!expanded) return;
    let active = true;
    let reading = false;
    async function read() {
      if (writing.current || reading) return;
      const version = revision.current;
      reading = true;
      try {
        const next = await invoke<SpotifyVolume | null>('spotify_volume');
        if (active && version === revision.current) setReading(next);
      } catch {
        if (active && version === revision.current) setReading('unavailable');
      } finally {
        reading = false;
      }
    }
    void read();
    const timer = window.setInterval(() => void read(), 1000);
    return () => { active = false; window.clearInterval(timer); };
  }, [expanded, playing]);

  async function change(nextValue: number) {
    pending.current = nextValue;
    setDraft(nextValue);
    revision.current++;
    if (writing.current) return;
    writing.current = true;
    try {
      while (pending.current !== undefined) {
        const next = pending.current;
        pending.current = undefined;
        setReading(await invoke<SpotifyVolume | null>('spotify_volume', { level: next / 100 }));
      }
    } catch (error) {
      pending.current = undefined;
      onError(error);
    } finally {
      writing.current = false;
      setDraft(undefined);
    }
  }

  return <div className="spotify-volume" data-expanded={expanded}
    style={colors && { '--volume-dark-swatch': colors.dark, '--volume-bright-swatch': colors.bright } as CSSProperties}
    onPointerEnter={() => setHovered(true)} onPointerLeave={() => setHovered(false)}
    onFocus={() => setFocused(true)} onBlur={(event) => {
      if (!event.currentTarget.contains(event.relatedTarget)) setFocused(false);
    }}>
    <button className="spotify-volume-trigger" type="button" aria-label="Spotify volume"
      aria-expanded={expanded} aria-controls="spotify-volume-slider" onClick={(event) => event.currentTarget.focus()}>
      <Icon aria-hidden="true" />
    </button>
    <div className="spotify-volume-panel" id="spotify-volume-slider" inert={!expanded}>
      {volume ? <div className="slider-field" style={{ '--progress': `${value}%` } as CSSProperties}>
        <input type="range" min="0" max="100" value={value} aria-label="Spotify playback volume"
          aria-valuetext={`${value}%${volume.muted ? ', muted' : ''}`} onChange={(event) => void change(event.currentTarget.valueAsNumber)} />
      </div> : <span role="status">{reading === undefined ? 'Checking Spotify…'
        : reading === 'unavailable' || playing ? 'Spotify volume unavailable' : 'Play Spotify to adjust volume'}</span>}
    </div>
  </div>;
}

function SpotifyPlayer({ onError, specimen = false }: { onError: (error: unknown) => void; specimen?: boolean }) {
  const liveTrack = spotify.useValue(!specimen);
  const track = specimen ? previewTrack : liveTrack;
  const [artworkColors, setArtworkColors] = useState<{ src: string; colors: SpotifyArtworkColors }>();
  const colors = artworkColors && artworkColors.src === track?.artwork ? artworkColors.colors : undefined;

  function readArtworkColors(image: HTMLImageElement) {
    const colors = sampleSpotifyArtwork(image);
    setArtworkColors(colors ? { src: image.currentSrc, colors } : undefined);
  }

  return <section className="spotify-player" aria-label="Spotify playback">
    <Artwork track={track} className="spotify-player-cover" onImageLoad={specimen ? undefined : readArtworkColors} />
    {specimen ? <span className="spotify-volume"><span className="spotify-volume-trigger"><Volume2 /></span></span>
      : <SpotifyVolumeControl colors={colors} playing={track?.playing ?? false} onError={onError} />}
    <div className="spotify-player-info">
      <TrackInfo track={track} tooltip />
      {track?.timeline && <TrackProgress key={`${track.title}\0${track.artist}`} timeline={track.timeline}
        playing={track.playing} onError={onError} />}
      <SpotifyControls track={track} onError={onError} specimen={specimen} />
    </div>
  </section>;
}

export function StartSpotify({ onError, specimen = false }: { onError: (error: unknown) => void; specimen?: boolean }) {
  return <div className="spotify-player-frame start-spotify">
    <SpotifyPlayer onError={onError} specimen={specimen} />
  </div>;
}

const artworkPreviewTrack: SpotifyTrack = {
  ...previewTrack,
  timeline: { position: 64, duration: 150, updatedAt: null, playbackRate: 1, canSeek: false },
};

export function StartSpotifyArtwork({ onError, specimen = false, style = defaultSpotifyArtworkStyle }: {
  onError: (error: unknown) => void;
  specimen?: boolean;
  style?: StartSpotifyArtworkStyle;
}) {
  const liveTrack = spotify.useValue(!specimen);
  const track = specimen ? artworkPreviewTrack : liveTrack;
  const player = useRef<HTMLElement>(null);
  const [lightArtwork, setLightArtwork] = useState<string>();
  const curved = spotifyArtworkProgress(style) === 'curved';

  function readArtworkTone(image: HTMLImageElement) {
    const colors = sampleSpotifyArtwork(image);
    setLightArtwork(colors && contrastingInk(colors.dark) === '#000' ? image.currentSrc : undefined);
  }

  const alignSkipControls = useCallback((endY: number, slope: number) => {
    const element = player.current;
    if (!element) return;
    element.style.setProperty('--artwork-rail-end', `${endY}px`);
    element.style.setProperty('--artwork-rail-slope', String(slope));
    element.style.setProperty('--artwork-rail-angle', `${Math.atan(slope)}rad`);
  }, []);

  return <div className="start-spotify-artwork" data-shape={style.shape}>
    <section className="start-spotify-artwork-player" ref={player} aria-label="Spotify Artwork" data-curved={curved || undefined}
      data-light-artwork={!!lightArtwork && lightArtwork === track?.artwork || undefined}>
      <Artwork track={track} className="start-spotify-artwork-backdrop" onImageLoad={specimen ? undefined : readArtworkTone} />
      <TrackInfo track={track} specimen={specimen} tooltip />
      <SpotifyControls track={track} specimen={specimen} onError={onError} />
      <TrackProgress key={`${track?.title}\0${track?.artist}`} timeline={track?.timeline} playing={track?.playing ?? false}
        onError={onError} artwork curved={curved} onRailLayout={specimen ? undefined : alignSkipControls} />
    </section>
  </div>;
}

export function WidgetPopup() {
  const popup = useSurfacePayload<WidgetPopupDetails>('widget-popup-changed', 'read_widget_popup');
  const weatherKind = popup && isWeatherKind(popup.kind) ? popup.kind : undefined;
  const cleanWeather = weatherKind === 'weather';
  const settings = useSurfacePayload<Settings>('settings-changed', 'read_settings') ?? defaults;
  const { tint, material, ...appearance } = useDockAppearance(settings, !!popup);
  const panel = useRef<HTMLElement>(null);
  const reveal = useRef(0);
  const [error, setError] = useState('');
  const onError = useCallback((error: unknown) => setError(String(error)), []);
  const close = useCallback(() => invoke<void>('close_widget_popup'), []);

  useLayoutEffect(() => {
    const element = panel.current;
    if (!element || !popup) {
      reveal.current = 0;
      return;
    }
    const { id, closing, animated } = popup;
    const from = reveal.current;
    const to = closing ? 0 : 1;
    const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    const fullDuration = reducedMotion ? 90 : closing ? 130 : 185;
    const duration = animated ? fullDuration * Math.abs(to - from) : 0;
    const started = performance.now();
    let timer = 0;

    // The transparent Windows WebView can stall compositor-driven transitions.
    const draw = () => {
      const position = duration ? Math.min(1, (performance.now() - started) / duration) : 1;
      const eased = closing ? position ** 2 : 1 - (1 - position) ** 3;
      reveal.current = from + (to - from) * eased;
      element.style.setProperty('--panel-reveal', String(reveal.current));
      if (position < 1) {
        timer = window.setTimeout(draw, 16);
      } else if (closing) {
        void invoke('finish_widget_popup_exit', { id }).catch(console.error);
      }
    };

    draw();
    return () => window.clearTimeout(timer);
  }, [popup]);

  useEffect(() => {
    if (!popup || popup.closing) return;
    setError('');
    if (popup.keyboard) {
      const selector = popup.kind === 'calendar' ? '.system-calendar-heading button' : 'button[data-control="toggle"]:enabled';
      const target = panel.current?.querySelector<HTMLButtonElement>(selector) ?? panel.current;
      target?.focus();
    }
    const dismiss = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !event.defaultPrevented) void close().catch(onError);
    };
    window.addEventListener('keydown', dismiss);
    return () => window.removeEventListener('keydown', dismiss);
  }, [popup, close, onError]);

  if (!popup) return null;
  const showSnow = settings.dockSnow && !popup.closing;
  const frame = {
    'data-edge': popup.edge,
    'data-closing': popup.closing,
    ref: panel,
    tabIndex: -1,
    inert: popup.closing,
  };
  const themedFrame = { ...frame, ...appearance, 'data-material': material, style: { '--dock-tint': tint } as CSSProperties };
  if (popup.kind === 'calendar') {
    return <main {...themedFrame} className="system-panel start-calendar clock-calendar-popup widget-popup-motion"
      style={{ ...themedFrame.style, '--calendar-day-ink': material === 'tinted' ? contrastingInk(tint) : undefined } as CSSProperties}
      role="dialog" aria-label="Clock calendar">
      {showSnow && <SurfaceSnow />}
      <Calendar key={popup.id} />
    </main>;
  }
  if (weatherKind) {
    return <WeatherPanel kind={weatherKind} frame={cleanWeather || appearance['data-spotify-style'] ? themedFrame : frame}
      keyboard={popup.keyboard} snow={showSnow} error={error} onError={onError} />;
  }
  return <main {...themedFrame} className="spotify-player-frame widget-popup-motion" role="dialog" aria-label="Spotify playback">
    {showSnow && <SurfaceSnow />}
    <SpotifyPlayer key={popup.id} onError={onError} />
    {error && <p className="spotify-popup-error" role="alert" title={error}>{error}</p>}
  </main>;
}
