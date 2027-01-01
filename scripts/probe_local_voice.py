"""Silent Mac smoke test. Only fixed synthetic prompts and local, preinstalled models."""

import array
import hashlib
import http.client
import json
import os
from pathlib import Path
import random
import re
import signal
import struct
import subprocess
import sys
import tempfile
import time
import wave

MODEL = "phi4-mini:latest"
CASES = [
    ("What is eight plus six?", r"14|fourteen"),
    ("Now add one to that.", r"15|fifteen"),
    ("The project colour is green. What colour did I choose?", "green"),
    ("Actually, change that to blue. What colour is it now?", "blue"),
    ("What is five plus seven?", r"12|twelve"),
    ("What colour did we settle on?", "blue"),
]


def elapsed(start):
    return round(1000 * (time.monotonic() - start))


def request(path, payload=None):
    # Fixed loopback transport, no environment proxies, redirects or model pull.
    conn = http.client.HTTPConnection("127.0.0.1", 11434, timeout=60)
    try:
        conn.request(
            "GET" if payload is None else "POST",
            "/api/" + path,
            None if payload is None else json.dumps(payload),
            {"Content-Type": "application/json"},
        )
        response = conn.getresponse()
        if response.status != 200:
            raise RuntimeError(f"Ollama {path} returned {response.status}")
        return json.loads(response.read(2**20))
    finally:
        conn.close()


def synthesise(text, voice):
    with tempfile.TemporaryDirectory() as folder:
        output = Path(folder) / "voice.wav"
        subprocess.run(
            [
                "/usr/bin/say",
                "-v",
                voice,
                "-o",
                output,
                "--data-format=LEI16@16000",
                "-f",
                "-",
            ],
            input=text.encode(),
            check=True,
            timeout=20,
        )
        with wave.open(str(output), "rb") as wav:
            if wav.getparams()[:3] != (1, 2, 16000):
                raise ValueError("Expected 16 kHz mono PCM16")
            pcm = wav.readframes(wav.getnframes())
            if len(pcm) < 1600 or not any(pcm):
                raise ValueError("Empty audio")
            return pcm


def render(worker, text):
    start = time.monotonic()
    worker.stdin.write((json.dumps(text) + "\n").encode())
    worker.stdin.flush()
    samples = array.array("f")
    first = None
    duration = 0
    while True:
        rate, frames = struct.unpack("<II", worker.stdout.read(8))
        if frames == 0:
            break
        if not (8000 <= rate <= 96000 and frames <= rate * 10):
            raise ValueError("Unexpected speech format")
        block = worker.stdout.read(frames * 4)
        samples.frombytes(block)
        duration += frames / rate
        if first is None and any(block):
            first = elapsed(start)
    if duration < 0.05 or not samples or max(map(abs, samples)) < 0.001:
        raise ValueError("Silent reply")
    return first, round(duration * 1000)


def main(root, worker):
    rng = random.Random(42)
    available = {m["name"]: m["digest"] for m in request("tags")["models"]}
    if MODEL not in available or request("ps")["models"]:
        raise SystemExit(
            "Requires installed Phi-4 Mini and an idle local Ollama server."
        )
    helper = Path(__file__).resolve().parents[1] / "src-tauri/src/qa_mlx.py"
    start = time.monotonic()
    with subprocess.Popen(
        [root / "env/bin/python", "-I", "-B", helper, root / "base.en"],
        env={"HOME": os.environ["HOME"], "HF_HUB_OFFLINE": "1"},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as proc:
        try:
            if proc.stdout.readline() != b"ready\n":
                raise RuntimeError("Whisper unavailable")
            print(
                json.dumps(
                    dict(
                        model=MODEL, digest=available[MODEL], startup_ms=elapsed(start)
                    )
                ),
                flush=True,
            )
            passed = True
            for voice in ["Daniel", "Samantha"]:
                history = [
                    dict(
                        role="system",
                        content="Give only the answer in a few words, without explanation.",
                    )
                ]
                for i, (prompt, expected) in enumerate(CASES):
                    pcm = synthesise(prompt, voice)
                    start = time.monotonic()
                    proc.stdin.write(struct.pack("<II", 16000, len(pcm) // 2) + pcm)
                    proc.stdin.flush()
                    question, uncertain = json.loads(proc.stdout.readline())
                    recognition = elapsed(start)
                    if not question:
                        raise RuntimeError("Empty transcript")
                    history.append(dict(role="user", content=question))
                    answer = request(
                        "chat",
                        dict(
                            model=MODEL,
                            messages=history,
                            stream=False,
                            options=dict(temperature=0, num_predict=32, num_ctx=2048),
                            keep_alive="1m",
                        ),
                    )
                    generation = elapsed(start) - recognition
                    text = answer["message"]["content"].strip()
                    if not text or not answer["done"]:
                        raise RuntimeError("Incomplete response")
                    ok = bool(re.fullmatch(r"(?i)(?:" + expected + r")[.!]?", text))
                    passed &= ok
                    history.append(dict(role="assistant", content=text))
                    for method in rng.sample(["fresh", "resident"], 2):
                        before = time.monotonic()
                        if method == "resident":
                            first, duration = render(worker, text)
                            resident = elapsed(before)
                        else:
                            audio = synthesise(text, "Samantha")
                            fresh = elapsed(before)
                    if abs(duration - len(audio) // 32) > 20:
                        raise ValueError("Inconsistent speech duration")
                    total = recognition + generation + resident
                    print(
                        json.dumps(
                            dict(
                                voice=voice,
                                case=i,
                                sha256=hashlib.sha256(pcm).hexdigest(),
                                question=question,
                                uncertain=uncertain,
                                answer=text,
                                exact=ok,
                                recognition_ms=recognition,
                                generation_ms=generation,
                                load_ms=round(answer["load_duration"] / 1e6),
                                synthesis_ms=total - generation - recognition,
                                total_ms=total,
                                audio_ms=duration,
                                fresh_audio_ms=len(audio) // 32,
                                fresh_ms=fresh,
                                first_ms=first,
                            )
                        ),
                        flush=True,
                    )
            return 0 if passed else 1
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


def deadline(*_):
    raise TimeoutError("Local voice probe exceeded four minutes")


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.platform != "darwin":
        sys.exit("On macOS, pass the MLX directory and compiled QA speech worker")
    signal.signal(signal.SIGALRM, deadline)
    signal.alarm(240)
    with subprocess.Popen(
        [Path(sys.argv[2]).resolve()], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as worker:
        sys.exit(main(Path(sys.argv[1]).resolve(), worker))
