import type { Settings } from './model';
import { useSpotifyArtworkColors } from './spotifyArtworkColors';
import { spotify } from './spotifyPlayback';

const spotifyGreen = '#1db954';

export function useDockAppearance(settings: Settings, visible = true) {
  const reactive = settings.material === 'spotify';
  const artwork = spotify.useValue(reactive && visible)?.artwork;
  const colors = useSpotifyArtworkColors(artwork);
  const tint = reactive ? (colors?.bright ?? spotifyGreen) : settings.tintColor;
  return {
    tint,
    material: reactive ? 'tinted' : settings.material,
    'data-spotify-style': reactive ? (settings.spotifyFrosted ? 'frosted' : 'solid') : undefined,
  } as const;
}
