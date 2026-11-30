import { useEffect, useState } from 'react';

export interface SpotifyArtworkColors {
  dark: string;
  bright: string;
  gradient: [string, string, string];
}

let lastArtwork: { src: string; colors?: SpotifyArtworkColors } | undefined;
let pendingArtwork: { src: string; reading: Promise<SpotifyArtworkColors | undefined> } | undefined;

function readArtwork(src: string) {
  if (lastArtwork?.src === src) return Promise.resolve(lastArtwork.colors);
  if (pendingArtwork?.src === src) return pendingArtwork.reading;
  const reading = new Promise<SpotifyArtworkColors | undefined>(resolve => {
    const image = new Image();
    image.onload = () => resolve(sampleSpotifyArtwork(image));
    image.onerror = () => resolve(undefined);
    image.src = src;
  });
  pendingArtwork = { src, reading };
  void reading.then(colors => {
    if (pendingArtwork?.reading !== reading) return;
    lastArtwork = { src, colors };
    pendingArtwork = undefined;
  });
  return reading;
}

export function useSpotifyArtworkColors(artwork?: string) {
  const [colors, setColors] = useState(() => lastArtwork?.src === artwork ? lastArtwork?.colors : undefined);

  useEffect(() => {
    if (!artwork) {
      setColors(undefined);
      return;
    }
    let active = true;
    void readArtwork(artwork).then(next => { if (active) setColors(next); });
    return () => { active = false; };
  }, [artwork]);

  if (!artwork) return;
  return lastArtwork?.src === artwork ? lastArtwork.colors : colors;
}

export function sampleSpotifyArtwork(image: HTMLImageElement): SpotifyArtworkColors | undefined {
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 32;
  const context = canvas.getContext('2d');
  if (!context) return;

  let pixels: Uint8ClampedArray;
  try {
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
  } catch {
    return;
  }

  // Group similar pixels so large color regions outweigh isolated details.
  const swatches = new Map<number, { red: number; green: number; blue: number; count: number }>();
  let largest = 0;
  for (let index = 0; index < pixels.length; index += 4) {
    if (pixels[index + 3] < 128) continue;
    const red = pixels[index];
    const green = pixels[index + 1];
    const blue = pixels[index + 2];
    const key = (red >> 5) * 64 + (green >> 5) * 8 + (blue >> 5);
    const swatch = swatches.get(key) ?? { red: 0, green: 0, blue: 0, count: 0 };
    swatch.red += red;
    swatch.green += green;
    swatch.blue += blue;
    swatch.count++;
    largest = Math.max(largest, swatch.count);
    swatches.set(key, swatch);
  }
  if (!largest) return;

  let dark = { color: '', score: -1 };
  let bright = dark;
  const colors: { color: string; rgb: number[]; weight: number }[] = [];
  for (const { red, green, blue, count } of swatches.values()) {
    if (count < Math.min(4, largest)) continue;
    const highest = Math.max(red, green, blue) / count / 255;
    const lowest = Math.min(red, green, blue) / count / 255;
    const lightness = (highest + lowest) / 2;
    const chroma = highest - lowest;
    const coverage = Math.sqrt(count);
    const darkScore = coverage * (1 - lightness) ** 2;
    const brightScore = coverage * (.2 + 5 * chroma) * (.25 + lightness);
    const rgb = [red, green, blue].map(channel => Math.round(channel / count));
    const color = '#' + rgb.map(channel => channel.toString(16).padStart(2, '0')).join('');
    colors.push({ color, rgb, weight: coverage * (.55 + chroma) });
    if (darkScore > dark.score) dark = { color, score: darkScore };
    if (brightScore > bright.score) bright = { color, score: brightScore };
  }
  const picked = [colors.find(color => color.color === bright.color)!];
  while (picked.length < 3) {
    let next = picked[0];
    let best = 0;
    for (const candidate of colors) {
      const distance = Math.min(...picked.map(({ rgb }) => Math.hypot(
        candidate.rgb[0] - rgb[0], candidate.rgb[1] - rgb[1], candidate.rgb[2] - rgb[2],
      )));
      // Favor a different part of the cover without elevating a handful of stray pixels.
      const score = distance * Math.sqrt(candidate.weight);
      if (score > best) { best = score; next = candidate; }
    }
    picked.push(next);
  }
  return { dark: dark.color, bright: bright.color, gradient: [picked[0].color, picked[1].color, picked[2].color] };
}
