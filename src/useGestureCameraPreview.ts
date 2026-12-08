import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import type { GesturePreviewFrame } from './GestureCameraPreview';

// Settings can unmount and remount while a previous preview request is in flight.
let previewCommands = Promise.resolve();

function requestPreview(enabled: boolean) {
  const result = previewCommands.then(() => invoke<void>('set_gesture_preview', { enabled }));
  previewCommands = result.catch(() => {});
  return result;
}

export function useGestureCameraPreview(enabled: boolean, cameraId: string | null) {
  const [preview, setPreview] = useState<{ cameraId: string | null; frame: GesturePreviewFrame }>();
  const [error, setError] = useState('');

  useEffect(() => {
    setPreview(undefined);
    setError('');
    if (!enabled) return;
    let disposed = false;
    let timer: number | undefined;

    async function readFrame() {
      if (disposed) return;
      try {
        const frame = await invoke<GesturePreviewFrame | null>('read_gesture_preview');
        if (disposed) return;
        setPreview(frame ? { cameraId, frame } : undefined);
        timer = window.setTimeout(readFrame, 125);
      } catch (error) {
        if (!disposed) {
          setError(String(error));
          setPreview(undefined);
          void requestPreview(false).catch(console.error);
        }
      }
    }

    void requestPreview(true).then(readFrame).catch((error) => {
      if (!disposed) setError(String(error));
    });
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      void requestPreview(false).catch(console.error);
    };
  }, [cameraId, enabled]);

  return { frame: enabled && preview?.cameraId === cameraId ? preview.frame : undefined, error: enabled ? error : '' };
}
