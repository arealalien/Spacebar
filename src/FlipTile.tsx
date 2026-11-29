import { useLayoutEffect, useRef } from 'react';

export function FlipTile({ value, previous }: { value: string; previous: string }) {
  const tile = useRef<HTMLSpanElement>(null);
  const changed = value !== previous;

  useLayoutEffect(() => {
    const element = tile.current;
    if (!element || value === previous || document.hidden || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    if (!element.offsetWidth) return;

    const start = performance.now();
    let timer = 0;
    const clearFlip = () => {
      delete element.dataset.flipping;
      element.style.removeProperty('--flip-angle');
    };
    // Use elapsed time to keep the hinge moving in an unfocused dock WebView.
    const draw = () => {
      const progress = Math.min(1, (performance.now() - start) / 260);
      if (progress === 1) {
        clearFlip();
        return;
      }
      const swing = progress * progress * (3 - 2 * progress);
      element.dataset.flipping = swing < .5 ? 'top' : 'bottom';
      element.style.setProperty('--flip-angle', -180 * swing + 'deg');
      timer = window.setTimeout(draw, 16);
    };
    draw();
    return () => { window.clearTimeout(timer); clearFlip(); };
  }, [value, previous]);

  const half = (side: 'top' | 'bottom', digits: string) =>
    <span className="flip-half" data-half={side}><span className="flip-glyph">{digits}</span></span>;

  return <span className="flip-digit" ref={tile} aria-hidden="true">
    <span className="flip-glyph">{value}</span>
    {changed && <>
      {half('top', value)}
      {half('bottom', previous)}
      <span className="flip-flap">{half('top', previous)}{half('bottom', value)}</span>
    </>}
  </span>;
}
