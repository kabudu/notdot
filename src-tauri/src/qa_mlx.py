"""QA only. One offline model per process, framed anonymous pipes, no audio files."""
import hashlib
import json
import sys
from pathlib import Path

import mlx.core as mx
import mlx_whisper
import numpy as np
from scipy.signal import resample_poly

root = Path(sys.argv[1])
if mx.default_device() != mx.gpu or (root / "weights.safetensors").exists():
    raise RuntimeError("Expected the pinned MLX GPU model")
for name, expected in {
    "config.json": "b0f55e86f8092c1188306dc346742253f759aecea0da7b00ae526e566fd53b14",
    "weights.npz": "b6c8ee500656e04e8e57c2949a5253f0dda002ba36cd1561846574dbcf01132e",
}.items():
    with (root / name).open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != expected:
            raise RuntimeError("Unexpected model")


def decode(audio):
    return mlx_whisper.transcribe(
        audio, path_or_hf_repo=str(root), language="en", temperature=0.0,
        condition_on_previous_text=False, verbose=None,
    )


decode(np.zeros(16000, dtype=np.float32))
print("ready", flush=True)
while header := sys.stdin.buffer.read(8):
    if len(header) != 8:
        break
    rate, count = np.frombuffer(header, dtype="<u4").tolist()
    if not (8000 <= rate <= 192000 and 0 < count <= 4000000):
        break
    data = sys.stdin.buffer.read(2 * count)
    if len(data) != 2 * count:
        break
    audio = np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768
    if rate != 16000:
        audio = resample_poly(audio, 16000, rate)
    output = decode(audio)
    segments = output["segments"]
    text = output["text"].strip()
    if not segments or any(s["no_speech_prob"] > 0.6 for s in segments):
        text = ""
    uncertain = any(s["avg_logprob"] < -0.7 for s in segments)
    print(json.dumps([text, uncertain]), flush=True)
    del data, audio, output, segments, text
