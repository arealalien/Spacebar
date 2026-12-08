import base64
import unittest
from dataclasses import dataclass, replace
from queue import SimpleQueue
from threading import Event
from types import SimpleNamespace
from unittest.mock import Mock, patch

from hand_gestures import (
    GestureError, GestureRecognizer, Hand, MAX_PREVIEW_JPEG,
    host_commands, preview_packet, preview_tracking, read_hand, track_camera,
)


@dataclass
class Point:
    x: float
    y: float
    z: float = 0.0


def landmarks(extended: tuple[int, ...] = (5, 9, 13, 17), spread: float = 0.0) -> list[Point]:
    points = [Point(0.5, 0.8) for _ in range(21)]
    points[4] = Point(0.3, 0.57)
    for base, x in zip((5, 9, 13, 17), (0.42, 0.50, 0.57, 0.62)):
        if base not in extended:
            points[base:base + 4] = [Point(x, 0.56), Point(x, 0.49), Point(x + 0.023, 0.52), Point(x + 0.02, 0.57)]
        else:
            direction = {5: -1, 9: 1}.get(base, 0)
            points[base:base + 4] = [
                Point(x + direction * spread * i / 3, y) for i, y in enumerate((0.56, 0.49, 0.42, 0.36))
            ]
    return points


PEACE = Hand(palm=(0.5, 0.5), pointer=(0.5, 0.5), peace_sign=True, pointing=False, pinch=0.7)
POINT = replace(PEACE, peace_sign=False, pointing=True)
PINCH = replace(POINT, pointing=False, pinch=0.13)
OPEN_PALM = replace(PEACE, peace_sign=False, open_palm=True)


class GestureRecognizerTests(unittest.TestCase):
    def setUp(self):
        self.recognizer = GestureRecognizer()
        self.update = self.recognizer.update

    def arm(self):
        self.assertIsNone(self.update(PEACE, 1.0))
        self.assertEqual(self.update(PEACE, 1.51), {"type": "reveal"})

    def select(self):
        self.arm()
        self.assertIsNone(self.update(POINT, 1.6))
        event = {"type": "point", "x": 0.5, "y": 0.5}
        if not self.recognizer.mouse_mode:
            event["reanchor"] = True
        self.assertEqual(self.update(POINT, 1.73), event)

    def test_reads_peace_sign_at_different_hand_scales_and_rotations(self):
        posed = landmarks((5, 9), spread=0.03)
        for scale in (0.25, 1, 3):
            world = [Point(point.y * scale, -point.x * scale, point.z * scale) for point in posed]
            peace = read_hand(posed, world)
            self.assertTrue(peace.peace_sign)
            self.assertFalse(peace.pointing)

    def test_open_palm_other_pairs_and_parallel_fingers_do_not_wake_the_dock(self):
        for pose in (landmarks(), landmarks((5, 13)), landmarks((5, 9)), landmarks((5, 9, 13), spread=0.03)):
            hand = read_hand(pose, pose)
            self.assertFalse(hand.peace_sign)
            self.assertIsNone(self.update(hand, 1.0))
            self.assertIsNone(self.update(hand, 1.6))

    def test_mirrors_pointer_with_one_index_finger(self):
        posed = landmarks((5,))
        pointing = read_hand(posed, posed)
        self.assertFalse(pointing.peace_sign)
        self.assertTrue(pointing.pointing)
        self.assertAlmostEqual(pointing.pointer[0], 0.58)
        self.assertAlmostEqual(pointing.pointer[1], 0.36)

    def test_moving_peace_sign_must_hold_again(self):
        self.assertIsNone(self.update(PEACE, 1.0))
        moved = replace(PEACE, palm=(0.71, 0.5))
        self.assertIsNone(self.update(moved, 1.51))
        self.assertIsNone(self.update(moved, 1.95))
        self.assertEqual(self.update(moved, 2.05), {"type": "reveal"})

    def test_interrupted_peace_sign_restarts_the_wake_hold(self):
        self.assertIsNone(self.update(PEACE, 1.0))
        self.assertIsNone(self.update(POINT, 1.3))
        self.assertIsNone(self.update(PEACE, 1.51))
        self.assertEqual(self.update(PEACE, 2.02), {"type": "reveal"})

    def test_launches_only_on_stable_release_and_requires_new_peace_sign(self):
        self.select()
        self.assertIsNone(self.update(PINCH, 1.8))
        self.assertIsNone(self.update(PINCH, 1.94))
        self.assertIsNone(self.update(POINT, 2.0))
        self.assertEqual(self.update(POINT, 2.1), {"type": "activate"})
        self.assertIsNone(self.update(PINCH, 2.24))
        self.assertIsNone(self.update(POINT, 2.49))
        self.assertIsNone(self.update(PEACE, 2.5))
        self.assertEqual(self.update(PEACE, 3.03), {"type": "reveal"})

    def test_pointer_tracks_more_than_half_of_a_small_movement_on_the_next_frame(self):
        self.select()
        moved = replace(POINT, pointer=(0.54, 0.46))
        self.assertEqual(self.update(moved, 1.79), {"type": "point", "x": 0.522, "y": 0.478})

    def test_dock_feeds_small_movements_without_waiting_for_keepalive(self):
        self.arm()
        self.assertIsNone(self.update(POINT, 1.60))
        self.assertEqual(self.update(POINT, 1.67), {"type": "point", "x": 0.5, "y": 0.5, "reanchor": True})
        moved = replace(POINT, pointer=(0.506, 0.5))
        self.assertEqual(self.update(moved, 1.74), {"type": "point", "x": 0.5033, "y": 0.5})

    def test_open_palm_previews_a_selection_then_pointing_reanchors(self):
        opened = landmarks()
        self.assertTrue(read_hand(opened, opened).open_palm)
        self.select()
        self.assertIsNone(self.update(OPEN_PALM, 1.8))
        self.assertIsNone(self.update(OPEN_PALM, 2.02))
        self.assertEqual(self.update(OPEN_PALM, 2.1), {"type": "window-preview", "open": True})
        self.assertEqual(preview_tracking(opened, self.recognizer, 2.1, 0.0)["pose"], "previewing")
        self.assertEqual(self.update(OPEN_PALM, 2.4), {"type": "window-preview", "open": True})
        self.assertIsNone(self.update(replace(OPEN_PALM, open_palm=False), 2.46))
        moved = replace(POINT, pointer=(0.7, 0.5))
        self.assertEqual(self.update(moved, 2.5), {"type": "window-preview", "open": False})
        self.assertEqual(self.update(moved, 2.57), {"type": "point", "x": 0.7, "y": 0.5, "reanchor": True})

    def test_preview_requires_a_dock_selection_and_cannot_turn_into_a_pinch(self):
        self.arm()
        self.assertIsNone(self.update(OPEN_PALM, 1.7))
        self.assertIsNone(self.update(OPEN_PALM, 2.1))
        self.recognizer.reset(mouse_mode=True)
        self.select()
        self.assertIsNone(self.update(OPEN_PALM, 1.8))
        self.assertIsNone(self.update(OPEN_PALM, 2.2))
        self.recognizer.reset(mouse_mode=False)
        self.select()
        self.assertIsNone(self.update(OPEN_PALM, 1.8))
        self.assertEqual(self.update(OPEN_PALM, 2.1), {"type": "window-preview", "open": True})
        self.assertEqual(self.update(PINCH, 2.2), {"type": "window-preview", "open": False})
        self.assertIsNone(self.update(PINCH, 2.4))
        self.assertIsNone(self.update(POINT, 2.5))
        self.assertEqual(self.update(None, 2.86), {"type": "dismiss"})

    def test_pinches_without_a_point_never_activate(self):
        self.arm()
        self.assertIsNone(self.update(PINCH, 1.64))
        self.assertIsNone(self.update(PINCH, 1.95))
        self.assertIsNone(self.update(POINT, 2.05))
        self.assertEqual(self.update(POINT, 2.2)["type"], "point")

    def test_steady_pointing_keeps_the_selection_fresh(self):
        self.select()
        self.assertIsNone(self.update(POINT, 1.85))
        self.assertEqual(self.update(POINT, 2.0), {"type": "point", "x": 0.5, "y": 0.5})
        self.assertEqual(self.update(POINT, 2.3), {"type": "point", "x": 0.5, "y": 0.5})

    def test_mouse_pointer_reports_small_vertical_and_horizontal_movements(self):
        self.recognizer.reset(mouse_mode=True)
        self.select()
        up = replace(POINT, pointer=(0.5, 0.494))
        self.assertEqual(self.update(up, 1.79), {"type": "point", "x": 0.5, "y": 0.4967})
        side = replace(POINT, pointer=(0.506, 0.4967))
        self.assertEqual(self.update(side, 1.85), {"type": "point", "x": 0.5033, "y": 0.4967})

    def test_relaxed_pointing_pose_only_moves_the_mouse_mode_pointer(self):
        posed = landmarks((5, 13))
        hand = read_hand(posed, posed)
        self.assertFalse(hand.pointing)
        self.assertTrue(hand.mouse_pointing)
        self.arm()
        self.assertIsNone(self.update(hand, 1.65))
        self.assertIsNone(self.update(hand, 1.82))
        self.recognizer.reset(mouse_mode=True)
        self.arm()
        self.assertIsNone(self.update(hand, 1.65))
        self.assertEqual(self.update(hand, 1.82), {"type": "point", "x": 0.58, "y": 0.36})

    def test_mouse_click_stays_armed_but_requires_fresh_pointing_for_next_click(self):
        self.recognizer.reset(mouse_mode=True)
        self.select()
        self.assertIsNone(self.update(PINCH, 1.8))
        self.assertIsNone(self.update(PINCH, 1.94))
        self.assertIsNone(self.update(POINT, 2.0))
        self.assertEqual(self.update(POINT, 2.1), {"type": "activate"})
        self.assertTrue(self.recognizer.armed)
        self.assertIsNone(self.update(PINCH, 2.2))
        self.assertIsNone(self.update(PINCH, 2.35))
        self.assertIsNone(self.update(POINT, 2.45))
        self.assertEqual(self.update(POINT, 2.6)["type"], "point")
        self.assertIsNone(self.update(PINCH, 2.66))
        self.assertIsNone(self.update(PINCH, 2.80))
        self.assertIsNone(self.update(POINT, 2.87))
        self.assertEqual(self.update(POINT, 2.99), {"type": "activate"})
        self.assertEqual(self.update(None, 3.4), {"type": "dismiss"})

    def test_short_or_interrupted_pinch_cannot_activate(self):
        self.select()
        self.assertIsNone(self.update(PINCH, 1.80))
        self.assertIsNone(self.update(POINT, 1.84))
        self.assertIsNone(self.update(POINT, 1.88))
        self.assertEqual(self.update(POINT, 2.02)["type"], "point")
        self.assertIsNone(self.update(PINCH, 2.12))
        self.assertIsNone(self.update(PINCH, 2.27))
        self.assertIsNone(self.update(None, 2.30))
        self.assertIsNone(self.update(POINT, 2.35))
        self.assertEqual(self.update(POINT, 2.55)["type"], "point")

    def test_hand_loss_dismisses_after_grace_period(self):
        self.select()
        self.assertIsNone(self.update(None, 1.90))
        self.assertEqual(self.update(None, 2.12), {"type": "dismiss"})
        self.assertIsNone(self.update(POINT, 2.25))

    def test_idle_hand_dismisses(self):
        self.arm()
        idle = replace(PEACE, peace_sign=False)
        self.assertIsNone(self.update(idle, 4.0))
        self.assertEqual(self.update(idle, 4.55), {"type": "dismiss"})


class CameraPreviewTests(unittest.TestCase):
    def test_preview_is_opt_in_and_follows_latest_control_byte(self):
        enabled = Event()
        resets = SimpleQueue()
        host_commands(b"\x01", enabled, resets)
        self.assertFalse(enabled.is_set())
        host_commands(b"\x02", enabled, resets)
        self.assertTrue(enabled.is_set())
        host_commands(b"\x03\x02\x03", enabled, resets)
        self.assertFalse(enabled.is_set())
        self.assertTrue(resets.empty())

    def test_reset_acknowledgments_precede_frames_from_the_fresh_recognizer(self):
        preview = Event()
        resets = SimpleQueue()
        host_commands(b"\x02\x05\x04\x06", preview, resets)
        cv2 = Mock(CAP_PROP_FPS=5)
        frame = SimpleNamespace(shape=(240, 320, 3))
        cv2.VideoCapture.return_value.read.side_effect = [(True, frame), StopIteration]
        landmarker = Mock()
        landmarker.detect_for_video.return_value = SimpleNamespace(hand_landmarks=[])
        recognizer = GestureRecognizer()
        recognizer.update(PEACE, 1.0)
        recognizer.update(PEACE, 1.6)
        self.assertTrue(recognizer.armed)
        reset_modes = []

        def record_reset_mode(event):
            if event == {"type": "reset"}:
                reset_modes.append(recognizer.mouse_mode)

        with (
            patch("hand_gestures.GestureRecognizer", return_value=recognizer),
            patch("hand_gestures.preview_packet", return_value={"type": "preview"}) as pack,
            patch("hand_gestures.emit", side_effect=record_reset_mode) as emit,
            self.assertRaises(StopIteration),
        ):
            track_camera(landmarker, Mock(), cv2, None, preview, resets)
        self.assertFalse(recognizer.armed)
        self.assertEqual(reset_modes, [True, True, False])
        self.assertEqual(pack.call_args.args[2]["pose"], "searching")
        self.assertEqual([call.args[0]["type"] for call in emit.call_args_list if call.args[0]],
                         ["reset", "reset", "reset", "ready", "preview"])

    def test_overlay_mirrors_points_and_reports_gesture_state(self):
        recognizer = GestureRecognizer()
        opened = landmarks((5, 9), spread=0.03)
        self.assertEqual(preview_tracking([], recognizer, 0.0, 0.0)["pose"], "searching")
        recognizer.update(PEACE, 1.0)
        wake_frame = preview_tracking(opened, recognizer, 1.25, 0.0)
        self.assertEqual(wake_frame["pose"], "palm")
        self.assertEqual(wake_frame["progress"], 0.5)
        self.assertEqual(len(wake_frame["landmarks"]), 21)
        self.assertEqual(wake_frame["landmarks"][4], (0.7, 0.57))
        recognizer.update(PEACE, 1.51)
        self.assertEqual(preview_tracking(opened, recognizer, 1.51, 0.0)["pose"], "armed")

        pointing = landmarks((5,))
        recognizer.update(POINT, 1.6)
        recognizer.update(POINT, 1.73)
        point_frame = preview_tracking(pointing, recognizer, 1.75, 0.0)
        self.assertEqual(point_frame["pose"], "pointing")
        self.assertEqual(point_frame["pointer"], (0.5, 0.5))
        recognizer.update(PINCH, 1.8)
        self.assertEqual(preview_tracking(pointing, recognizer, 1.8, 0.0)["pose"], "pinching")
        recognizer.update(PINCH, 1.94)
        recognizer.update(POINT, 2.0)
        self.assertEqual(preview_tracking(pointing, recognizer, 2.0, 0.0)["pose"], "release")
        recognizer.update(POINT, 2.1)
        self.assertEqual(preview_tracking(pointing, recognizer, 2.1, 2.65)["pose"], "activated")

    def test_invalid_landmarks_are_left_out_of_the_overlay(self):
        points = landmarks()
        points[3].x = float("nan")
        self.assertEqual(preview_tracking(points, GestureRecognizer(), 1.0, 0.0)["landmarks"], [])

    def test_preview_fits_the_size_cap_and_retries_large_jpegs(self):
        class Jpeg(bytes):
            @property
            def size(self):
                return len(self)

        cv2 = Mock(INTER_AREA=3, IMWRITE_JPEG_QUALITY=1)
        cv2.imencode.side_effect = [
            (True, SimpleNamespace(size=MAX_PREVIEW_JPEG + 1)),
            (True, Jpeg(b"test")),
        ]
        frame = SimpleNamespace(shape=(720, 1280, 3))
        packet = preview_packet(cv2, frame, {"landmarks": [], "pose": "searching"})
        cv2.resize.assert_called_once_with(frame, (480, 270), interpolation=cv2.INTER_AREA)
        cv2.flip.assert_called_once_with(cv2.resize.return_value, 1)
        self.assertEqual(cv2.imencode.call_count, 2)
        self.assertEqual((packet["width"], packet["height"]), (480, 270))
        self.assertEqual(base64.b64decode(packet["jpeg"]), b"test")

    def test_explicit_camera_index_uses_directshow_and_releases_on_failure(self):
        cv2 = Mock(CAP_DSHOW=700)
        camera = cv2.VideoCapture.return_value
        camera.isOpened.return_value = False
        with patch("hand_gestures.sys.platform", "win32"):
            with self.assertRaisesRegex(GestureError, "selected webcam"):
                track_camera(None, None, cv2, 2, Event(), SimpleQueue())
        cv2.VideoCapture.assert_called_once_with(2, cv2.CAP_DSHOW)
        camera.release.assert_called_once()

    def test_inference_resizes_widescreen_input_without_forcing_capture_dimensions(self):
        cv2 = Mock(INTER_AREA=3, CAP_PROP_FPS=5)
        camera = cv2.VideoCapture.return_value
        camera.isOpened.return_value = True
        frame = SimpleNamespace(shape=(1080, 1920, 3))
        camera.read.side_effect = [(True, frame), StopIteration]
        landmarker = Mock()
        landmarker.detect_for_video.return_value = SimpleNamespace(hand_landmarks=[])
        with patch("hand_gestures.emit"), self.assertRaises(StopIteration):
            track_camera(landmarker, Mock(), cv2, None, Event(), SimpleQueue())
        camera.set.assert_called_once_with(cv2.CAP_PROP_FPS, 15)
        cv2.resize.assert_called_once_with(frame, (640, 360), interpolation=cv2.INTER_AREA)
        cv2.cvtColor.assert_called_once_with(cv2.resize.return_value, cv2.COLOR_BGR2RGB)
        camera.release.assert_called_once()


if __name__ == "__main__":
    unittest.main()
