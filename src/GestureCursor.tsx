import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useEffect, useRef } from 'react';
import './gestureCursor.css';

type Point = { x: number; y: number };
type InkMark = Point & { at: number; speed: number };

const radius = 154;
const diameter = radius * 2;
const inkLifetime = 230;
const maxMarks = 14;

function drawTrail(context: CanvasRenderingContext2D, marks: InkMark[], center: Point, now: number) {
  for (const [index, mark] of marks.entries()) {
    const x = radius + mark.x - center.x;
    const y = radius + mark.y - center.y;
    const age = (now - mark.at) / inkLifetime;
    const edgeFade = Math.max(0, Math.min(1, (radius - Math.hypot(x - radius, y - radius)) / 36));
    if (edgeFade === 0) continue;
    const opacity = .3 * (1 - age) ** 2 * edgeFade;
    const size = (8.5 + age * 3) * (1 - mark.speed * .35);
    const next = marks[index + 1] ?? center;
    if (Math.hypot(mark.x - next.x, mark.y - next.y) < radius) {
      context.beginPath();
      context.moveTo(x, y);
      context.lineTo(radius + next.x - center.x, radius + next.y - center.y);
      context.strokeStyle = `rgba(255, 255, 255, ${opacity})`;
      context.lineWidth = size * 2;
      context.stroke();
    }
    context.beginPath();
    context.ellipse(x, y, size * 1.22, size, Math.sin(mark.at / 55) * .6, 0, Math.PI * 2);
    context.fillStyle = `rgba(255, 255, 255, ${opacity})`;
    context.fill();
  }
}

function drawBlob(context: CanvasRenderingContext2D, angle: number, speed: number) {
  context.save();
  context.translate(radius, radius);
  context.rotate(angle);
  context.scale(1 + speed * .38, 1 - speed * .18);
  context.beginPath();
  context.moveTo(12, -.8);
  context.bezierCurveTo(12, 5.6, 6, 11.5, -.5, 11.6);
  context.bezierCurveTo(-7, 11.7, -12.7, 6.7, -12, .2);
  context.bezierCurveTo(-11.4, -6.3, -8.2, -11.8, -1.3, -11.8);
  context.bezierCurveTo(5.8, -11.8, 12, -7, 12, -.8);
  context.closePath();
  context.shadowColor = 'rgba(12, 17, 24, .55)';
  context.shadowBlur = 5;
  context.fillStyle = '#fff';
  context.fill();
  context.shadowBlur = 0;
  context.lineWidth = 1.3;
  context.strokeStyle = 'rgba(35, 41, 52, .52)';
  context.stroke();
  context.restore();
}

export function GestureCursor() {
  const canvas = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const node = canvas.current;
    const paintContext = node?.getContext('2d');
    if (!node || !paintContext) return;
    const element = node;
    const context = paintContext;
    const motion = window.matchMedia('(prefers-reduced-motion: reduce)');
    const marks: InkMark[] = [];
    let target: Point | undefined;
    let position: Point | undefined;
    let frame = 0;
    let lastMove = 0;
    let stretch = 0;
    let angle = 0;

    function configureCanvas() {
      const scale = Math.min(window.devicePixelRatio || 1, 2);
      element.width = Math.round(diameter * scale);
      element.height = element.width;
      context.setTransform(scale, 0, 0, scale, 0, 0);
      context.lineCap = 'round';
    }

    function requestPaint() {
      if (!frame) frame = window.requestAnimationFrame(paint);
    }

    function paint(now: number) {
      frame = 0;
      if (!target) return;
      const aim = {
        x: target.x * window.innerWidth,
        y: target.y * window.innerHeight,
      };
      const previous = position ?? aim;
      position = aim;
      const dx = aim.x - previous.x;
      const dy = aim.y - previous.y;
      const distance = Math.hypot(dx, dy);
      if (!motion.matches && distance > 1.6) {
        const elapsed = lastMove ? Math.max(1, Math.min(80, now - lastMove)) : 16.7;
        stretch = Math.min(1, distance / elapsed * .6);
        angle = Math.atan2(dy, dx);
        lastMove = now;
        marks.push({ ...previous, at: now, speed: stretch });
      }
      while (marks.length && (marks.length > maxMarks || now - marks[0].at >= inkLifetime)) marks.shift();

      // The trail and stretch animate around the actual click position.
      element.style.transform = `translate3d(${aim.x - radius}px, ${aim.y - radius}px, 0)`;
      context.clearRect(0, 0, diameter, diameter);
      if (!motion.matches) drawTrail(context, marks, position, now);
      const decay = Math.max(0, 1 - (now - lastMove) / inkLifetime);
      drawBlob(context, motion.matches ? 0 : angle, stretch * decay ** 2);
      element.hidden = false;
      if (marks.length) requestPaint();
    }

    function update(point: Point | null) {
      if (!point) {
        target = position = undefined;
        marks.length = 0;
        window.cancelAnimationFrame(frame);
        frame = lastMove = stretch = angle = 0;
        element.hidden = true;
        return;
      }
      if (!Number.isFinite(point.x) || !Number.isFinite(point.y)) return;
      const x = Math.max(0, Math.min(1, point.x));
      const y = Math.max(0, Math.min(1, point.y));
      if (target?.x === x && target.y === y) return;
      target = { x, y };
      requestPaint();
    }

    function resize() {
      position = undefined;
      marks.length = 0;
      stretch = lastMove = 0;
      configureCanvas();
      if (target) requestPaint();
    }

    function motionChanged() {
      marks.length = 0;
      stretch = lastMove = 0;
      if (target) requestPaint();
    }

    configureCanvas();
    window.addEventListener('resize', resize);
    motion.addEventListener('change', motionChanged);
    let disposed = false;
    let changed = false;
    const listener = getCurrentWindow().listen<Point | null>('gesture-cursor-changed', ({ payload }) => {
      if (disposed) return;
      changed = true;
      update(payload);
    });
    void listener.then(() => invoke<Point | null>('read_gesture_cursor')).then((point) => {
      if (!disposed && !changed) update(point);
    }).catch(console.error);

    return () => {
      disposed = true;
      update(null);
      window.removeEventListener('resize', resize);
      motion.removeEventListener('change', motionChanged);
      void listener.then((unlisten) => unlisten(), () => {}).catch(console.error);
    };
  }, []);

  return <canvas ref={canvas} className="gesture-cursor" style={{ width: diameter, height: diameter }} hidden aria-hidden="true" />;
}
