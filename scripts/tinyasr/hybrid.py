"""Prepare a matched replay or summarise its native test log, without launching the app."""
import hashlib
import json
from pathlib import Path
import random
import statistics
import sys

from scoring import tokens


def read_rows(path):
    return [json.loads(line) for line in Path(path).read_text().splitlines()]


def prepare(corpus, baseline):
    cases = read_rows(corpus)
    refs = {x["i"]: x for x in read_rows(baseline) if x.get("warmup") is False}
    if len(cases) != 72 or len(refs) != len(cases):
        raise ValueError("Expected 48 requests followed by 24 interruption clips")
    trials = []
    for i, case in enumerate(cases):
        sha = hashlib.sha256(Path(case["path"]).read_bytes()).hexdigest()
        if sha != refs[i]["sha"] or case["expected"] != refs[i]["reference"]:
            raise ValueError(f"Clip {i} differs from baseline")
        trials.append(dict(i=i, path=case["path"], sha=sha, interrupt=i >= 48))
    random.Random(94).shuffle(trials)
    print(json.dumps([dict(trials[0], i=-1), *trials]))


def paired(manifest):
    """Randomise which worker gets each interruption clip first."""
    rng = random.Random(316)
    trials = []
    for case in json.loads(Path(manifest).read_text()):
        if case["i"] >= 0 and case["interrupt"]:
            pair = [case, dict(case, interrupt=False)]
            rng.shuffle(pair)
            trials.extend(pair)
    print(json.dumps([dict(trials[0], i=-1), *trials]))


def paired_report(log, baseline):
    refs = {x["i"]: x for x in read_rows(baseline)
            if x.get("warmup") is False and x["i"] >= 48}
    groups = {}
    for line in Path(log).read_text().splitlines():
        if "HYBRID {" not in line:
            continue
        sample = json.loads(line.split("HYBRID ", 1)[1])
        i = sample.get("i", -1)
        if i not in refs:
            continue
        if sample["sha"] != refs[i]["sha"]:
            raise ValueError("Clip mismatch")
        key = (i, sample["verified"] is not None)
        if key in groups:
            raise ValueError("Duplicate clip")
        groups[key] = sample
    if len(refs) != 24 or len(groups) != 48:
        raise ValueError("Expected two runs of each of 24 interruptions")
    for phrase in ["All", *sorted({r["reference"] for r in refs.values()})]:
        ids = [i for i, r in refs.items() if phrase in ("All", r["reference"])]
        print(phrase)
        for hybrid in (False, True):
            matches = sum(tokens(groups[i, hybrid]["text"]) == tokens(refs[i]["reference"])
                          for i in ids)
            ms = statistics.median(groups[i, hybrid]["last_ms"] for i in ids)
            print("  Hybrid" if hybrid else "  MLX", f"{matches}/{len(ids)} exact, {ms:.1f} ms")


def report(log, baseline):
    refs = {x["i"]: x for x in read_rows(baseline) if x.get("warmup") is False}
    rows = []
    for line in Path(log).read_text().splitlines():
        if "HYBRID {" not in line:
            continue
        sample = json.loads(line.split("HYBRID ", 1)[1])
        if sample.get("i", -1) < 0:
            continue
        ref = refs[sample["i"]]
        if sample["sha"] != ref["sha"]:
            raise ValueError("Clip mismatch")
        ref["hybrid"] = [sample["text"], sample["ms"]]
        ref["matches"]["hybrid"] = tokens(sample["text"]) == tokens(ref["reference"])
        rows.append(dict(**ref, result=sample))
    if sorted(r["i"] for r in rows) != list(range(72)):
        raise ValueError("Expected each of 72 clips once")

    def group(label, subset):
        print(label, len(subset))
        for engine in ("tiny", "mlx", "flux", "hybrid"):
            hits = sum(r["matches"][engine] for r in subset)
            times = [r[engine][1] for r in subset]
            q1, med, q3 = statistics.quantiles(times, method="inclusive")
            print(f"  {engine} {hits} exact, {med:.1f} ms median [{q1:.1f}, {q3:.1f}]")
        print("  Hybrid from last packet", round(statistics.median(
            r["result"]["last_ms"] for r in subset), 1))
        if len(subset) == 4:
            print("  Decisions", [r["result"]["outcome"] for r in subset])

    group("All", rows)
    group("Ordinary", [r for r in rows if r["i"] < 48])
    commands = [r for r in rows if r["i"] >= 48]
    group("Interruptions", commands)
    print("Interruptions verified by MLX", sum(r["result"]["verified"] for r in commands))
    for phrase in sorted({r["reference"] for r in commands}):
        group(phrase, [r for r in commands if r["reference"] == phrase])


if __name__ == "__main__":
    commands = {"prepare": prepare, "report": report, "paired": paired,
                "paired-report": paired_report}
    commands[sys.argv[1]](*sys.argv[2:])
