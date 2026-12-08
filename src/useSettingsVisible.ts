import { getCurrentWindow } from '@tauri-apps/api/window';
import { useEffect, useState } from 'react';
import { desktop } from './model';

export function useSettingsVisible() {
  const [visible, setVisible] = useState(!desktop);
  useEffect(() => {
    if (!desktop) return;
    const settings = getCurrentWindow();
    let disposed = false;
    let hiddenByApp = false;
    let sequence = 0;

    function checkVisibility() {
      if (disposed) return;
      const request = ++sequence;
      if (hiddenByApp || document.hidden) {
        setVisible(false);
        return;
      }
      void Promise.all([settings.isVisible(), settings.isMinimized()]).then(([shown, minimized]) => {
        if (!disposed && request === sequence) setVisible(shown && !minimized);
      }).catch(console.error);
    }

    const visibility = settings.listen<boolean>('settings-visibility-changed', ({ payload }) => {
      if (disposed) return;
      hiddenByApp = !payload;
      ++sequence;
      setVisible(payload);
    });
    const focus = settings.onFocusChanged(checkVisibility);
    document.addEventListener('visibilitychange', checkVisibility);
    void visibility.then(checkVisibility, (error) => { console.error(error); checkVisibility(); });
    return () => {
      disposed = true;
      document.removeEventListener('visibilitychange', checkVisibility);
      for (const listener of [visibility, focus]) void listener.then((unlisten) => unlisten()).catch(console.error);
    };
  }, []);
  return visible;
}
