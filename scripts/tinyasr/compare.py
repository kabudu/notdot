"""Replay synthetic QA clips only. Prints no audio or local paths."""
import hashlib
import json
import os
from pathlib import Path
import random
import struct
import subprocess
import sys
import time
import wave

from scoring import tokens

clock = time.perf_counter
root = Path(__file__).resolve().parents[2]
mlx = Path(os.environ['NOTDOT_QA_MLX_DIR'])
tiny = Path(os.environ['NOTDOT_QA_TINYASR_DIR'])
rows = [json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines()]
paired = len(rows)
if len(sys.argv) > 2:
    rows += json.loads(Path(sys.argv[2]).read_text())


def start(args, banner):
    t = clock()
    child = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             env={'HF_HUB_OFFLINE': '1', 'OPENBLAS_NUM_THREADS': '1'})
    assert child.stdout.read(len(banner)) == banner
    print(json.dumps({'startup_ms': round((clock()-t)*1000), 'worker': banner.decode().strip()}), flush=True)
    return child


def run(i, warm=False):
    row = rows[i]
    path = Path(row['path'])
    with wave.open(str(path)) as wav:
        assert wav.getnchannels() == 1 and wav.getsampwidth() == 2
        rate = wav.getframerate()
        pcm = wav.readframes(wav.getnframes())
    stats = dict(i=i, warmup=warm, reference=row['expected'],
                 sha=hashlib.sha256(path.read_bytes()).hexdigest())
    if i < paired:
        assert row['provider'] == 'deepgram'
        stats['flux'] = [row['realtime'], row['final_ms']]
    # Pace streaming to the recording clock. MLX begins with the completed PCM.
    a.stdin.write(struct.pack('<I', rate))
    first = None
    t = clock()
    size = rate // 10 * 2
    for off in range(0, len(pcm), size):
        chunk = pcm[off:off+size]
        end = t + (off+len(chunk))/(2*rate)
        if not warm:
            time.sleep(max(0, end-clock()))
        a.stdin.write(struct.pack('<I', len(chunk)//2)+chunk)
        a.stdin.flush()
        flag = a.stdout.read(1)
        assert flag in (b'\0', b'\1')
        if flag == b'\1' and first is None:
            first = round((clock()-t)*1000)
    stats['partial_ms'] = first
    t = clock()
    a.stdin.write(bytes(4))
    a.stdin.flush()
    length, = struct.unpack('<I', a.stdout.read(4))
    text = a.stdout.read(length).decode()
    stats['tiny'] = [text, round((clock()-t)*1000, 2)]
    stats['tiny_from_last_packet_ms'] = round((clock()-end)*1000, 2) if not warm else None
    t = clock()
    b.stdin.write(struct.pack('<II', rate, len(pcm)//2)+pcm)
    b.stdin.flush()
    text, uncertain = json.loads(b.stdout.readline())
    stats['mlx'] = [text, round((clock()-t)*1000, 2)]
    stats['mlx_uncertain'] = uncertain
    stats['matches'] = {k:tokens(stats[k][0]) == tokens(row['expected'])
                        for k in ('tiny', 'mlx', 'flux') if k in stats}
    print(json.dumps(stats), flush=True)


with start([tiny/'notdot-tinyasr'], b'TAS1') as a, start(
    [mlx/'env/bin/python', '-I', '-u', '-c', (root/'src-tauri/src/qa_mlx.py').read_text(),
     mlx/'base.en'], b'ready\n') as b:
    run(0, True)
    order = list(range(len(rows)))
    random.Random(94).shuffle(order)
    for index in order:
        run(index)
