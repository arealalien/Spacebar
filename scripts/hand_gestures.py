"""Track one hand locally and send gesture events to Spacebar over stdout."""

import argparse
import base64
from dataclasses import dataclass
import json
import math
import os
from pathlib import Path
from queue import SimpleQueue
import sys
from threading import Event, Thread
import time
from typing import Protocol, Sequence


PREVIEW_INTERVAL = 0.125
MAX_PREVIEW_JPEG = 60 * 1024
MAX_INFERENCE_SIDE = 640


class Landmark(Protocol):
    x: float
    y: float
    z: float


@dataclass(frozen=True)
class Hand:
    palm: tuple[float, float]
    pointer: tuple[float, float]
    peace_sign: bool
    pointing: bool
    pinch: float
    mouse_pointing: bool = False
    open_palm: bool = False


def straight_joint(first: Landmark, middle: Landmark, last: Landmark, alignment: float = 0.82) -> bool:
    a = (first.x - middle.x, first.y - middle.y, first.z - middle.z)
    b = (last.x - middle.x, last.y - middle.y, last.z - middle.z)
    lengths = math.hypot(*a) * math.hypot(*b)
    return lengths > 0 and sum(x * y for x, y in zip(a, b)) / lengths < -alignment


def distance(a: Landmark, b: Landmark) -> float:
    return math.dist((a.x, a.y, a.z), (b.x, b.y, b.z))


def read_hand(image: Sequence[Landmark], world: Sequence[Landmark]) -> Hand | None:
    if len(image) != 21 or len(world) != 21:
        return None
    palm_scale = (distance(world[0], world[9]) + distance(world[5], world[17])) / 2
    if not 0 < palm_scale < math.inf:
        return None
    enabled_fingers = [
        straight_joint(world[base], world[base + 1], world[base + 2])
        and straight_joint(world[base + 1], world[base + 2], world[base + 3])
        for base in (5, 9, 13, 17)
    ]
    # A V opens wider at the fingertips than at the knuckles. Measure that
    # spread relative to the palm so the same pose works at different distances.
    peace_sign = enabled_fingers == [True, True, False, False] and (
        distance(world[8], world[12]) > distance(world[5], world[9]) + 0.15 * palm_scale
    )
    pinch = distance(world[4], world[8]) / palm_scale
    # Mouse control tolerates a slightly bent index and relaxed ring/pinky fingers.
    mouse_pointing = not enabled_fingers[1] and (
        enabled_fingers[0] or (
            straight_joint(world[5], world[6], world[7], 0.71)
            and straight_joint(world[6], world[7], world[8], 0.71)
        )
    )
    palm = (image[9].x, image[9].y)
    pointer = (1 - image[8].x, image[8].y)
    if not all(math.isfinite(value) for value in (*palm, *pointer, pinch)):
        return None
    return Hand(
        palm=palm,
        pointer=(min(1.0, max(0.0, pointer[0])), min(1.0, max(0.0, pointer[1]))),
        peace_sign=peace_sign,
        pointing=enabled_fingers[0] and not any(enabled_fingers[1:]),
        pinch=pinch,
        mouse_pointing=mouse_pointing,
        open_palm=all(enabled_fingers),
    )


class GestureRecognizer:
    WAKE_HOLD = 0.5
    WAKE_DRIFT = 0.09
    HAND_LOSS_TIMEOUT = 0.35
    INACTIVITY_TIMEOUT = 3.0
    DOCK_POINT_HOLD = 0.065
    MOUSE_POINT_HOLD = 0.12
    POINT_FRESH = 0.55
    POINT_KEEPALIVE = 0.24
    DOCK_POINT_DEADBAND = 0.0025
    MOUSE_POINT_DEADBAND = 0.002
    WINDOW_PREVIEW_HOLD = 0.28
    WINDOW_PREVIEW_GRACE = 0.14
    PINCH_CLOSE = 0.26
    PINCH_OPEN = 0.39
    PINCH_HOLD = 0.11
    RELEASE_HOLD = 0.08
    PINCH_TIMEOUT = 1.5
    PINCH_PALM_DRIFT = 0.20

    def __init__(self, mouse_mode: bool = False) -> None:
        self.mouse_mode = mouse_mode
        self.reset()

    def reset(self, mouse_mode: bool | None = None) -> None:
        if mouse_mode is not None:
            self.mouse_mode = mouse_mode
        self.armed = False
        self.wake_since: float | None = None
        self.wake_anchor: tuple[float, float] | None = None
        self.last_seen = 0.0
        self.last_activity = 0.0
        self.preview_since: float | None = None
        self.previewing = False
        self.preview_sent_at = 0.0
        self.reset_selection()

    def reset_selection(self) -> None:
        self.point_since: float | None = None
        self.pointed_at: float | None = None
        self.smooth: tuple[float, float] | None = None
        self.sent_point: tuple[float, float] | None = None
        self.sent_at = 0.0
        self.pinch_at: float | None = None
        self.pinch_anchor: tuple[float, float] | None = None
        self.pinch_confirmed = False
        self.release_at: float | None = None

    def update(self, hand: Hand | None, now: float) -> dict | None:
        if not self.armed:
            return self.arm_if_held(hand, now)

        if hand is None:
            # An interrupted pinch can never activate a selection when tracking returns.
            self.reset_selection()
            self.preview_since = None
            if now - self.last_seen >= self.HAND_LOSS_TIMEOUT:
                self.reset()
                return {"type": "dismiss"}
            return None

        self.last_seen = now
        if self.pinch_at is not None:
            return self.track_pinch(hand, now)
        recent_point = self.pointed_at is not None and now - self.pointed_at <= self.POINT_FRESH
        if not self.mouse_mode:
            if hand.open_palm and hand.pinch >= self.PINCH_OPEN and (
                recent_point or self.preview_since is not None or self.previewing
            ):
                return self.track_window_preview(now)
            self.preview_since = None
            if self.previewing:
                if (
                    not hand.pointing and hand.pinch >= self.PINCH_OPEN
                    and now - self.last_activity < self.WINDOW_PREVIEW_GRACE
                ):
                    return None
                self.previewing = False
                self.reset_selection()
                if hand.pointing and hand.pinch >= self.PINCH_OPEN:
                    self.point_since = now
                return {"type": "window-preview", "open": False}
        if hand.pinch <= self.PINCH_CLOSE and recent_point:
            self.pinch_at = now
            self.pinch_anchor = hand.palm
            self.last_activity = now
            return None

        pointing = hand.pointing or (self.mouse_mode and hand.mouse_pointing)
        if pointing and hand.pinch >= self.PINCH_OPEN:
            self.last_activity = now
            return self.track_point(hand.pointer, now)

        self.point_since = None
        self.smooth = None
        if now - self.last_activity >= self.INACTIVITY_TIMEOUT:
            self.reset()
            return {"type": "dismiss"}
        return None

    def track_window_preview(self, now: float) -> dict | None:
        self.point_since = None
        self.smooth = None
        self.last_activity = now
        if self.preview_since is None:
            self.preview_since = now
        if not self.previewing and now - self.preview_since < self.WINDOW_PREVIEW_HOLD:
            return None
        if not self.previewing or now - self.preview_sent_at >= self.POINT_KEEPALIVE:
            self.previewing = True
            self.preview_sent_at = now
            return {"type": "window-preview", "open": True}
        return None

    def arm_if_held(self, hand: Hand | None, now: float) -> dict | None:
        if not hand or not hand.peace_sign:
            self.wake_since = None
            self.wake_anchor = None
            return None
        if self.wake_anchor is None or math.dist(self.wake_anchor, hand.palm) > self.WAKE_DRIFT:
            self.wake_anchor = hand.palm
            self.wake_since = now
            return None
        if self.wake_since is not None and now - self.wake_since >= self.WAKE_HOLD:
            self.armed = True
            self.last_seen = self.last_activity = now
            return {"type": "reveal"}
        return None

    def track_point(self, pointer: tuple[float, float], now: float) -> dict | None:
        if self.point_since is None:
            self.point_since = now
        x, y = pointer
        if self.smooth is not None:
            x = self.smooth[0] * 0.45 + x * 0.55
            y = self.smooth[1] * 0.45 + y * 0.55
        self.smooth = (x, y)
        hold = self.MOUSE_POINT_HOLD if self.mouse_mode else self.DOCK_POINT_HOLD
        if now - self.point_since < hold:
            return None
        reanchor = self.pointed_at is None or self.pointed_at < self.point_since
        self.pointed_at = now
        deadband = self.MOUSE_POINT_DEADBAND if self.mouse_mode else self.DOCK_POINT_DEADBAND
        if (
            not reanchor
            and self.sent_point is not None
            and math.dist(self.sent_point, self.smooth) < deadband
            and now - self.sent_at < self.POINT_KEEPALIVE
        ):
            return None
        self.sent_point = self.smooth
        self.sent_at = now
        event = {"type": "point", "x": round(x, 4), "y": round(y, 4)}
        if reanchor and not self.mouse_mode:
            event["reanchor"] = True
        return event

    def track_pinch(self, hand: Hand, now: float) -> dict | None:
        if self.pinch_at is None or self.pinch_anchor is None:
            return None
        held = now - self.pinch_at
        if held > self.PINCH_TIMEOUT or math.dist(self.pinch_anchor, hand.palm) > self.PINCH_PALM_DRIFT:
            self.reset_selection()
        elif hand.pinch < self.PINCH_OPEN:
            self.release_at = None
            self.pinch_confirmed |= held >= self.PINCH_HOLD
        elif not self.pinch_confirmed:
            self.reset_selection()
        elif self.release_at is None:
            self.release_at = now
        elif now - self.release_at >= self.RELEASE_HOLD:
            if self.mouse_mode:
                self.last_activity = now
                self.reset_selection()
            else:
                self.reset()
            return {"type": "activate"}
        return None


class GestureError(Exception):
    pass


def emit(event: dict | None) -> None:
    if event is not None:
        print(json.dumps(event, separators=(",", ":")), flush=True)


def host_commands(commands: bytes, preview: Event, reset_requests: SimpleQueue[bool | None]) -> None:
    for command in commands:
        if command == 2:
            preview.set()
        elif command == 3:
            preview.clear()
        elif command == 4:
            reset_requests.put(None)
        elif command == 5:
            reset_requests.put(True)
        elif command == 6:
            reset_requests.put(False)


def watch_host(preview: Event, reset_requests: SimpleQueue[bool | None]) -> None:
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes
        import msvcrt

        # A blocking CRT read can hold stdin's descriptor lock during ML imports.
        kernel = ctypes.WinDLL("kernel32")
        peek = kernel.PeekNamedPipe
        peek.argtypes = [
            wintypes.HANDLE, wintypes.LPVOID, wintypes.DWORD,
            wintypes.LPDWORD, wintypes.LPDWORD, wintypes.LPDWORD,
        ]
        peek.restype = wintypes.BOOL
        read = kernel.ReadFile
        read.argtypes = [
            wintypes.HANDLE, wintypes.LPVOID, wintypes.DWORD,
            wintypes.LPDWORD, wintypes.LPVOID,
        ]
        read.restype = wintypes.BOOL
        pipe = msvcrt.get_osfhandle(sys.stdin.fileno())
        available = wintypes.DWORD()
        received = wintypes.DWORD()
        buffer = ctypes.create_string_buffer(64)
        while peek(pipe, None, 0, None, ctypes.byref(available), None):
            if not available.value:
                time.sleep(0.05)
                continue
            if not read(pipe, buffer, min(available.value, len(buffer)), ctypes.byref(received), None):
                break
            host_commands(buffer[:received.value], preview, reset_requests)
    else:
        while commands := os.read(sys.stdin.fileno(), 64):
            host_commands(commands, preview, reset_requests)
    os._exit(0)


def preview_point(x: float, y: float) -> tuple[float, float]:
    return round(min(1.0, max(0.0, x)), 4), round(min(1.0, max(0.0, y)), 4)


def preview_tracking(landmarks: Sequence[Landmark], recognizer: GestureRecognizer,
                     now: float, activated_until: float) -> dict:
    points = [preview_point(1 - point.x, point.y) for point in landmarks] if (
        len(landmarks) == 21 and all(math.isfinite(axis) for point in landmarks for axis in (point.x, point.y))
    ) else []
    tracking = {"landmarks": points, "pose": "searching"}
    if now < activated_until:
        tracking["pose"] = "activated"
    elif points:
        if recognizer.armed:
            if recognizer.previewing:
                tracking["pose"] = "previewing"
            elif recognizer.pinch_at is not None:
                tracking["pose"] = "release" if recognizer.release_at is not None else "pinching"
            else:
                tracking["pose"] = "pointing" if recognizer.point_since is not None else "armed"
            pointer = recognizer.sent_point
            if pointer is not None and tracking["pose"] in ("pointing", "pinching", "release", "previewing"):
                tracking["pointer"] = preview_point(*pointer)
        elif recognizer.wake_since is not None:
            # Keep the existing host pose ID for the wake progress overlay.
            tracking["pose"] = "palm"
            tracking["progress"] = round(min(1.0, max(0.0, (now - recognizer.wake_since) / recognizer.WAKE_HOLD)), 3)
        else:
            tracking["pose"] = "hand"
    return tracking


def fit_camera_frame(cv2, frame, max_width: int, max_height: int):
    height, width = frame.shape[:2]
    scale = min(1.0, max_width / width, max_height / height)
    size = max(1, int(width * scale)), max(1, int(height * scale))
    if size != (width, height):
        frame = cv2.resize(frame, size, interpolation=cv2.INTER_AREA)
    return frame, size


def preview_packet(cv2, frame, tracking: dict) -> dict | None:
    height, width = frame.shape[:2]
    if width < 1 or height < 1:
        return None
    frame, size = fit_camera_frame(cv2, frame, 480, 360)
    mirrored = cv2.flip(frame, 1)
    for quality in (62, 35):
        success, jpeg = cv2.imencode(".jpg", mirrored, [cv2.IMWRITE_JPEG_QUALITY, quality])
        if success and jpeg.size <= MAX_PREVIEW_JPEG:
            return {
                "type": "preview",
                "jpeg": base64.b64encode(jpeg).decode("ascii"),
                "width": size[0],
                "height": size[1],
                **tracking,
            }
    return None


def track_camera(landmarker, mp, cv2, index: int | None, preview: Event,
                 reset_requests: SimpleQueue[bool | None]) -> None:
    # Spacebar resolves explicit indices in Windows DirectShow enumeration order.
    # Use OpenCV's usual backend selection for the default camera.
    if index is not None and sys.platform == "win32":
        camera = cv2.VideoCapture(index, cv2.CAP_DSHOW)
    else:
        camera = cv2.VideoCapture(index or 0)
    recognizer = GestureRecognizer()
    last_capture = time.monotonic()
    next_inference = 0.0
    next_preview = 0.0
    activated_until = 0.0
    ready = False
    try:
        if not camera.isOpened():
            source = "the selected webcam" if index is not None else "the webcam"
            raise GestureError(f"Couldn’t open {source}. Check whether it is connected and available in Windows.")
        # Preserve the driver's negotiated aspect ratio when fitting both outputs.
        camera.set(cv2.CAP_PROP_FPS, 15)
        while True:
            success, frame = camera.read()
            now = time.monotonic()
            # The capture loop is the only writer to stdout. Each reset marker
            # separates old actions and preview frames from the next session.
            while not reset_requests.empty():
                recognizer.reset(reset_requests.get_nowait())
                activated_until = 0.0
                next_preview = 0.0
                emit({"type": "reset"})
            if not success or frame is None or not all(frame.shape[:2]):
                emit(recognizer.update(None, now))
                if now - last_capture > 2.0:
                    raise GestureError("The webcam stopped sending frames.")
                time.sleep(0.05)
                continue
            if not ready:
                emit({"type": "ready"})
                ready = True
            last_capture = now
            if now < next_inference:
                continue
            # Keep the camera queue moving and tolerate small variations in its frame timing.
            next_inference = now + 0.06
            inference, _ = fit_camera_frame(cv2, frame, MAX_INFERENCE_SIDE, MAX_INFERENCE_SIDE)
            rgb = cv2.cvtColor(inference, cv2.COLOR_BGR2RGB)
            image = mp.Image(image_format=mp.ImageFormat.SRGB, data=rgb)
            result = landmarker.detect_for_video(image, int(now * 1000))
            landmarks = result.hand_landmarks[0] if result.hand_landmarks else []
            hand = None
            if landmarks and result.hand_world_landmarks:
                hand = read_hand(landmarks, result.hand_world_landmarks[0])
            event = recognizer.update(hand, now)
            emit(event)
            if event and event["type"] == "activate":
                activated_until = now + 0.55
            if preview.is_set() and now >= next_preview:
                next_preview = now + PREVIEW_INTERVAL
                packet = preview_packet(cv2, frame, preview_tracking(landmarks, recognizer, now, activated_until))
                if preview.is_set():
                    emit(packet)
    finally:
        camera.release()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--camera", type=int, help="DirectShow camera index on Windows")
    parser.add_argument("--model", type=Path, default=Path(__file__).with_name("hand_landmarker.task"))
    parser.add_argument("--check", action="store_true", help="Verify model inference without opening a camera")
    parser.add_argument("--host", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    preview = Event()
    reset_requests = SimpleQueue()
    if args.host:
        if os.read(sys.stdin.fileno(), 1) != b"\x01":
            return 0
        Thread(target=watch_host, args=(preview, reset_requests), daemon=True).start()
    try:
        if not args.model.is_file():
            raise GestureError("The hand tracking model is missing. Run the Spacebar hand gestures setup.")
        if sys.prefix != sys.base_prefix:
            os.environ.setdefault("MPLCONFIGDIR", str(Path(sys.prefix) / "matplotlib"))
        try:
            import cv2
            import mediapipe as mp
            from mediapipe.tasks.python import BaseOptions, vision
        except ImportError as error:
            raise GestureError("The camera packages could not load. Run the Spacebar hand gestures setup.") from error

        options = vision.HandLandmarkerOptions(
            base_options=BaseOptions(model_asset_path=str(args.model)),
            running_mode=vision.RunningMode.VIDEO,
            num_hands=1,
            min_hand_detection_confidence=0.65,
            min_hand_presence_confidence=0.65,
            min_tracking_confidence=0.55,
        )
        with vision.HandLandmarker.create_from_options(options) as landmarker:
            if args.check:
                import numpy as np

                image = mp.Image(image_format=mp.ImageFormat.SRGB, data=np.zeros((128, 128, 3), dtype=np.uint8))
                landmarker.detect_for_video(image, 1)
                emit({"type": "ready"})
            else:
                track_camera(landmarker, mp, cv2, args.camera, preview, reset_requests)
        return 0
    except BrokenPipeError:
        return 0
    except GestureError as error:
        emit({"type": "error", "message": str(error)})
        return 1
    except Exception as error:
        print(str(error), file=sys.stderr, flush=True)
        emit({"type": "error", "message": "Hand tracking could not start or stopped unexpectedly."})
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
