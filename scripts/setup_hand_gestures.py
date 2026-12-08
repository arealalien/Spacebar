"""Prepare Spacebar's optional hand tracking runtime without using a camera."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import urllib.request


MODEL_URL = "https://storage.googleapis.com/mediapipe-models/hand_landmarker/hand_landmarker/float16/1/hand_landmarker.task"
MODEL_SHA256 = "fbc2a30080c3c557093b5ddfc334698132eb341044ccee322ccf8bcf3607cde1"
PACKAGES = ["mediapipe==1.3.0", "opencv-contrib-python==5.1.0.95"]


def model_digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def download_model(path: Path) -> None:
    if path.is_file() and model_digest(path) == MODEL_SHA256:
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary_path = None
    try:
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix="hand_landmarker-", delete=False) as output:
            temporary_path = Path(output.name)
            with urllib.request.urlopen(MODEL_URL, timeout=60) as response:
                shutil.copyfileobj(response, output)
        if model_digest(temporary_path) != MODEL_SHA256:
            raise RuntimeError("The downloaded hand tracking model did not match the expected checksum.")
        temporary_path.replace(path)
    finally:
        if temporary_path is not None:
            temporary_path.unlink(missing_ok=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--installed", action="store_true", help="Configure the installed app instead of the dev checkout")
    args = parser.parse_args()
    if sys.platform != "win32" or sys.version_info < (3, 10):
        parser.exit(1, "The hand gestures prototype requires Windows and Python 3.10 or newer.\n")

    scripts = Path(__file__).resolve().parent
    root = scripts.parent
    runtime = root
    model = scripts / "hand_landmarker.task"
    if args.installed:
        config = json.loads((root / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
        runtime = Path(os.environ["APPDATA"]) / config["identifier"] / "gestures"
        model = runtime / "hand_landmarker.task"

    venv = runtime / ".venv"
    interpreter = venv / "Scripts" / "python.exe"
    try:
        if not interpreter.is_file():
            subprocess.run([sys.executable, "-m", "venv", str(venv)], check=True)
        if not (venv / "pyvenv.cfg").is_file():
            raise RuntimeError(f"{venv} is not a Python virtual environment.")
        subprocess.run([
            interpreter, "-m", "pip", "--disable-pip-version-check", "install", "--only-binary=:all:", *PACKAGES,
        ], check=True)
        download_model(model)
        check = subprocess.run(
            [interpreter, scripts / "hand_gestures.py", "--model", model, "--check"],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
        )
        if check.returncode:
            detail = check.stderr.strip() or check.stdout.strip()
            raise RuntimeError(f"The hand tracking model self-test failed. {detail}")
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Hand gesture setup could not finish. {error}\n")
    print("Hand gesture setup is ready. Choose Start camera under Settings > Gestures.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
