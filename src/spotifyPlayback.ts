import { invoke } from '@tauri-apps/api/core';
import type { PlaybackState } from './PlaybackControls';
import { widgetSnapshot } from './widgetSnapshots';

export interface SpotifyTimeline {
  position: number;
  duration: number;
  updatedAt: number | null;
  playbackRate: number;
  canSeek: boolean;
}

export interface SpotifyTrack extends PlaybackState {
  available: boolean;
  title: string;
  artist: string;
  artwork?: string;
  timeline?: SpotifyTimeline | null;
}

export const spotify = widgetSnapshot<SpotifyTrack>('spotify_snapshot', 1100, 'spotify-changed');

type PeakListener = (peak: number | null) => void;
const peakListeners = new Set<PeakListener>();
let peakTimer: number | undefined;
let readingPeak = false;

async function samplePeak() {
  if (readingPeak || !peakListeners.size) return;
  readingPeak = true;
  const value = await invoke<number | null>('spotify_output_peak').catch(() => null);
  readingPeak = false;
  if (!peakListeners.size) return;
  const peak = typeof value === 'number' && Number.isFinite(value) ? value : null;
  for (const listener of peakListeners) listener(peak);
  peakTimer = window.setTimeout(samplePeak, peak === null ? 240 : 80);
}

export function subscribeSpotifyPeak(listener: PeakListener) {
  peakListeners.add(listener);
  if (peakListeners.size === 1) void samplePeak();
  return () => {
    peakListeners.delete(listener);
    if (!peakListeners.size) window.clearTimeout(peakTimer);
  };
}
