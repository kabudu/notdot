"""Build interleaved short-command trials from the digest-checked hybrid manifest."""
import hashlib
import json
from pathlib import Path
import random
import statistics
import sys

ROUTES = ("hybrid", "sequential", "concurrent")


def prepare(manifest, start_dir, seed, subset="all"):
    trials = []
    for case in json.loads(Path(manifest).read_text()):
        i = case["i"]
        if 48 <= i <= 71 or i in (14, 15, 38, 39):
            trials.append(dict(case, interrupt=True))
    if len(trials) != 28:
        raise ValueError("Expected the original interruption and correction corpus")
    for i in range(4):
        wav = Path(start_dir) / f"start{i}.wav"
        trials.append(dict(i=100+i, interrupt=True, path=str(wav),
                           sha=hashlib.sha256(wav.read_bytes()).hexdigest()))
    if subset == "short":
        trials = [c for c in trials if 48 <= c["i"] <= 51 or c["i"] >= 100]
    elif subset != "all":
        raise ValueError("Expected short or all")
    rng = random.Random(int(seed))
    rng.shuffle(trials)
    warm = next(c for c in trials if c["i"] == 48)
    print(json.dumps([dict(warm, i=-1, route="sequential")] +
                     [dict(c, route=r) for c in trials for r in rng.sample(ROUTES, 3)]))


def report(*logs):
    rows = {}
    for n, log in enumerate(logs):
        for line in Path(log).read_text().splitlines():
            if "HYBRID {" not in line:
                continue
            r = json.loads(line.split("HYBRID ", 1)[1])
            if r.get("i", -1) < 0:
                continue
            group = rows.setdefault((n, r["i"]), {})
            if r["route"] in group:
                raise ValueError("Duplicate trial")
            group[r["route"]] = r
    for group in rows.values():
        if set(group) != set(ROUTES) or len({r["sha"] for r in group.values()}) != 1:
            raise ValueError("Unmatched trials")
    for name, ids, expected in [
        ("Stop", range(48,52), "stop"), ("Other stops", range(52,64), "stop"),
        ("Start", range(100,104), "resume"), ("Do not stop", range(64,68), "resume"),
        ("Actually", (14,15,38,39,68,69,70,71), "redirect"),
    ]:
        groups = [g for (_, i), g in rows.items() if i in ids]
        if not groups:
            continue
        print(name, len(groups))
        for mode in ROUTES:
            times = [g[mode]["last_ms"] for g in groups]
            correct = sum(g[mode]["outcome"] == expected for g in groups)
            print(mode, correct, "correct, median ms", round(statistics.median(times)),
                  "middle half", [round(x) for x in statistics.quantiles(times, method="inclusive")[::2]],
                  "Miskal stops", sum(g[mode]["miskal"] is True for g in groups))


if __name__ == "__main__":
    {"prepare": prepare, "report": report}[sys.argv[1]](*sys.argv[2:])
