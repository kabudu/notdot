"""Offline macOS check for the bundled Stop verifier. No microphone or speaker."""
import os
from pathlib import Path
import subprocess
import tempfile
import wave


def main():
    root = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory(prefix="notdot-stop-") as folder:
        for index, voice in enumerate(("Daniel", "Karen", "Samantha", "Moira")):
            for prefix, text in (("pad", "Stop."), ("start", "Start.")):
                output = Path(folder) / f"{prefix}{index}.wav"
                subprocess.run(
                    ["say", "-v", voice, "-r", str(145 + 15 * index),
                     "-o", str(output), "--file-format=WAVE", "--data-format=LEI16@16000", text],
                    check=True,
                )
                if prefix == "pad":
                    with wave.open(str(output)) as source:
                        frames = source.readframes(source.getnframes())
                    with wave.open(str(output), "wb") as target:
                        target.setparams((1, 2, 16000, 0, "NONE", ""))
                        target.writeframes(bytes(9600) + frames + bytes(16000))
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "notdot", "local_stop_replay",
             "--", "--ignored", "--nocapture"],
            cwd=root, env={**os.environ, "STOP_AUDIO": folder}, check=True,
        )


if __name__ == "__main__":
    main()
