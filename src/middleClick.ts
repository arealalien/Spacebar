import type { MouseEvent } from 'react';

export function middleClick(action: () => void) {
  return {
    onMouseDown(event: MouseEvent<HTMLButtonElement>) {
      if (event.button === 1) event.preventDefault();
    },
    onAuxClick(event: MouseEvent<HTMLButtonElement>) {
      if (event.button !== 1) return;
      event.preventDefault();
      action();
    },
  };
}
