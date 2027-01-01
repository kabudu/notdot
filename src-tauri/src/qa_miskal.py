"""Optional local QA worker. Only an exact standalone stop may leave this process."""
import hashlib
import json
import sys
from pathlib import Path

import numpy as np

root = Path(sys.argv[1])
folder = root / "models" / "44eed05c0b7c4917732d62558785f8f7bef21139"
for name, expected in {
    "miskal-en.lct2": "4e33219daf775b16fc2ea7decd5d8c689e833d67d9ad525382e9876e75b1030e",
    "spm-en-1024-v1.model": "277660be595c3c99abecbcc7b5375507920cf76a6a6d7f765389cd3331f74d4f",
}.items():
    with (folder / name).open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != expected:
            raise RuntimeError("Unexpected model")

sys.path.insert(0, str(root / "lib"))
import miskal

model = miskal.load("miskal-en", model_dir=folder, threads=3, device="cpu")
print("ready", flush=True)
while header := sys.stdin.buffer.read(8):
    if len(header) != 8:
        break
    rate, count = np.frombuffer(header, dtype="<u4").tolist()
    if not (8000 <= rate <= 192000 and 0 < count <= rate * 2):
        break
    data = sys.stdin.buffer.read(2 * count)
    if len(data) != 2 * count:
        break
    audio = np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768
    stop = model.transcribe(audio, sample_rate=rate)["text"].strip().lower() == "stop"
    print(json.dumps(["stop" if stop else "", False]), flush=True)
    del data, audio
