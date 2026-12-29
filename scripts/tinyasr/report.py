"""Summarise a complete matched replay. Timing includes all trials, even misses."""
import json
from pathlib import Path
import statistics
import sys

def summary(name, rows):
    print(f'{name} ({len(rows)} trials)')
    for engine in ('tiny', 'mlx', 'flux'):
        trials = [r for r in rows if engine in r]
        if len(trials) < 2:
            continue
        times = [r[engine][1] for r in trials]
        hits = sum(r['matches'][engine] for r in trials)
        lower, middle, upper = statistics.quantiles(times, method='inclusive')
        print(f'  {engine} {hits}/{len(trials)} exact, median {middle:.1f} ms, '
              f'interquartile range {lower:.1f}–{upper:.1f} ms')
    print('  TinyASR median from scheduled last packet',
          round(statistics.median(r['tiny_from_last_packet_ms'] for r in rows), 1), 'ms')
    print('  TinyASR faster than MLX from last packet',
          sum(r['tiny_from_last_packet_ms'] < r['mlx'][1] for r in rows))


raw = [json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines()]
rows = [r for r in raw if r.get('warmup') is False]
if sorted(r['i'] for r in rows) != list(range(int(sys.argv[2]))):
    raise ValueError('Incomplete replay or repeated trial index')
summary('All', rows)
if len(sys.argv) > 3:
    split = int(sys.argv[3])
    summary('Questions and requests', [r for r in rows if r['i'] < split])
    commands = [r for r in rows if r['i'] >= split]
    summary('Commands', commands)
    for phrase in sorted({r['reference'] for r in commands}):
        subset = [r for r in commands if r['reference'] == phrase]
        print(phrase, {k: sum(r['matches'][k] for r in subset)
                       for k in ('tiny', 'mlx', 'flux') if k in subset[0]})
