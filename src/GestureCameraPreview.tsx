import { Video, VideoOff } from 'lucide-react';
import { useEffect, useRef } from 'react';
import './gestureCameraPreview.css';

type CameraPoint = [number, number];
type CameraPhase = 'off' | 'starting' | 'active' | 'paused' | 'error';

const gestureLabels = {
  searching: ['Looking for a hand', 'Bring one hand into view.'],
  hand: ['Hand detected', 'Make a peace sign to reveal the dock.'],
  palm: ['Peace sign detected', 'Hold still to reveal the dock.'],
  armed: ['Ready to point', 'Point with your index finger to highlight an app.'],
  pointing: ['Pointing', 'Open your palm to preview, or pinch and release to open the app.'],
  previewing: ['Preview gesture detected', 'Point again to browse apps.'],
  pinching: ['Pinch detected', 'Separate your fingers to open the app.'],
  release: ['Release detected', 'Keep your fingers apart.'],
  activated: ['Pinch and release detected', 'Make a peace sign to choose another app.'],
} as const;

const mouseHints: Partial<Record<keyof typeof gestureLabels, string>> = {
  hand: 'Make a peace sign to start controlling the pointer.',
  palm: 'Hold still to start controlling the pointer.',
  armed: 'Point with your index finger to move the pointer.',
  pointing: 'Move your hand to steer. Pinch and release to click.',
  pinching: 'Separate your fingers to click.',
  activated: 'Point again to keep moving the pointer.',
};

export interface GesturePreviewFrame {
  jpeg: string;
  width: number;
  height: number;
  landmarks: CameraPoint[];
  pose: keyof typeof gestureLabels;
  sequence?: number;
  progress?: number;
  pointer?: CameraPoint;
}

const handConnections = [
  [0, 1, 2, 3, 4],
  [0, 5, 6, 7, 8],
  [5, 9, 10, 11, 12],
  [9, 13, 14, 15, 16],
  [13, 17, 18, 19, 20],
  [17, 0],
] as const;

function drawTracking(context: CanvasRenderingContext2D, frame: GesturePreviewFrame) {
  const { width, height, landmarks, pointer, pose } = frame;
  const scale = Math.max(0.65, Math.min(width, height) / 300);
  context.lineJoin = context.lineCap = 'round';
  if (landmarks.length === 21) {
    const color = pose === 'palm' || pose === 'pinching' || pose === 'release' ? '#ffe188' : '#a8f6db';
    const points = landmarks.map(([x, y]) => [x * width, y * height]);
    context.beginPath();
    for (const [start, ...joints] of handConnections) {
      const [x, y] = points[start];
      context.moveTo(x, y);
      for (const joint of joints) {
        const [jointX, jointY] = points[joint];
        context.lineTo(jointX, jointY);
      }
    }
    context.lineWidth = 4.3 * scale;
    context.strokeStyle = '#10172ac9';
    context.stroke();
    context.lineWidth = 1.8 * scale;
    context.strokeStyle = color;
    context.stroke();

    for (const [x, y] of points) {
      context.beginPath();
      context.arc(x, y, 2.1 * scale, 0, Math.PI * 2);
      context.fillStyle = color;
      context.fill();
      context.lineWidth = 1.15 * scale;
      context.strokeStyle = '#10172ac9';
      context.stroke();
    }
  }

  if (pointer) {
    const [x, y] = pointer;
    context.beginPath();
    context.arc(x * width, y * height, 8 * scale, 0, Math.PI * 2);
    context.fillStyle = '#15102773';
    context.fill();
    context.lineWidth = 3.8 * scale;
    context.strokeStyle = '#10172aca';
    context.stroke();
    context.lineWidth = 1.75 * scale;
    context.strokeStyle = '#f5e6ff';
    context.stroke();
  }
}

function cameraStatus(phase: CameraPhase) {
  switch (phase) {
    case 'active': return 'Waiting for camera preview';
    case 'starting': return 'Starting camera…';
    case 'paused': return 'Camera paused';
    case 'error': return 'Camera unavailable';
    default: return 'Camera off';
  }
}

export function GestureCameraPreview({ frame, phase, practice = false, mouse = false }: {
  frame?: GesturePreviewFrame;
  phase: CameraPhase;
  practice?: boolean;
  mouse?: boolean;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const current = phase === 'active' ? frame : undefined;

  useEffect(() => {
    const context = canvas.current?.getContext('2d', { alpha: false });
    if (!context || !current) return;

    // Paint the tracking result only after its matching camera frame has decoded.
    const image = new Image();
    image.onload = () => {
      context.drawImage(image, 0, 0, current.width, current.height);
      drawTracking(context, current);
    };
    image.src = `data:image/jpeg;base64,${current.jpeg}`;
    return () => { image.onload = null; };
  }, [current]);

  const [label, defaultHint] = current ? gestureLabels[current.pose] : [cameraStatus(phase), ''];
  const detail = mouse && current ? mouseHints[current.pose] ?? defaultHint : defaultHint;
  const progress = current?.pose === 'palm' ? current.progress : undefined;
  const StatusIcon = phase === 'active' || phase === 'starting' ? Video : VideoOff;

  return <figure className="gesture-camera-preview" aria-label="Camera preview">
    <div className="gesture-camera-preview__view">
      {current ? <canvas ref={canvas} width={current.width} height={current.height}
        role="img" aria-label="Mirrored camera image with hand tracking overlay" />
        : <StatusIcon size={26} strokeWidth={1.5} aria-hidden="true" />}
    </div>
    <figcaption className="gesture-camera-preview__status">
      <div role={practice && current ? undefined : 'status'}>
        <div className="gesture-camera-preview__label">{label}</div>
        {!practice && detail && <div className="gesture-camera-preview__detail">{detail}</div>}
      </div>
      {current && <span className="gesture-camera-preview__orientation">Mirrored view</span>}
      {progress !== undefined && <progress className="gesture-camera-preview__progress"
        aria-label="Peace sign hold" value={progress} max={1} />}
    </figcaption>
  </figure>;
}
