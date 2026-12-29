# TinyASR recognition trial

TinyASR is an opt-in English speech recogniser for isolated desktop QA builds. The default Local QA route still uses MLX Whisper. This trial leaves the answer model, speech synthesis and the microphone's end-of-speech rules unchanged. There is no new preference in the released app.

## Prepare the worker

From the repository root, choose a **new** private directory on the Mac. The command needs Git, Cargo, gzip and network access to fetch source, build dependencies and two model files. It does not launch the app.

```sh
export NOTDOT_QA_TINYASR_DIR="$PWD/.local/tinyasr-en"
scripts/tinyasr/prepare.sh "$NOTDOT_QA_TINYASR_DIR"
```

The script uses [the pinned Apache-2.0 upstream source](https://github.com/dkaraush/tinyasr/tree/c2e03f26442ab2e4b9e14c3919a85eede2f86d84) and the English/Russian/Ukrainian pack with Silero VAD. The identically numbered crates.io release has a different licence and API. The worker verifies the uncompressed models against pinned SHA-256 digests before parsing them. Only use a trusted private directory since it also contains the executable.

To exercise the adapter without launching the app, run these tests with the desktop build prerequisites installed.

```sh
NOTDOT_TEST_TINYASR_DIR="$NOTDOT_QA_TINYASR_DIR" \
  cargo test --locked -p notdot -- --ignored qa_tiny::
env -u NOTDOT_QA_MLX_DIR TAURI_CONFIG="$(cat src-tauri/tauri.local-qa.conf.json)" \
  cargo test --locked -p notdot -- --ignored tinyasr_through_local_provider
```

For a later [Local QA build](voice-interruption.md), select the workers before running `scripts/build_local_voice_qa.sh`. The bundle records the directories locally. Keep them available.

| Directories set | Ordinary requests | Interruptions |
| --- | --- | --- |
| Only `NOTDOT_QA_MLX_DIR` | MLX Whisper | MLX Whisper |
| Only `NOTDOT_QA_TINYASR_DIR` | TinyASR | TinyASR |
| Both | MLX Whisper | TinyASR with MLX verification |

In hybrid mode both workers warm up together. During an interruption, the app streams audio to TinyASR and keeps a temporary copy in memory for Whisper. A final stop command or a short, explicit “Actually…” question can take the fast path. The routing heuristic excludes common negations and action words. It grants no permissions. The existing identity, echo, interruption and confirmation checks still apply.

When TinyASR reports no partial activity, the app starts MLX as soon as capture ends, while TinyASR finishes. Other ambiguous or empty results also go to MLX. The app preserves MLX uncertainty and records `local_verified` in the timing report when using this route. True means MLX supplied the words. False means TinyASR supplied them.

## What reaches the app

The local worker accepts mono PCM16 over anonymous pipes, resamples to 16 kHz when necessary and receives a fresh recognition session for each turn. It reports interim activity without returning partial words. Only the final transcript can be submitted. The app counts audio blocks with text activity and records the first such time. TinyASR does not expose calibrated word confidence through this interface. A blank final result means no speech. A cancelled stream discards its worker. A failed local turn is never sent to a hosted recogniser for a retry.

## Replay synthetic clips

Use existing **synthetic** Flux evaluation records in JSON Lines format. Each line contains `provider` set to `deepgram`, `path` pointing to a mono PCM16 WAV, `expected`, `realtime` and `final_ms`. Keep the manifests and transcripts out of version control. Set both worker directories. The comparison reads the saved Flux responses offline. It needs no account keys.

```sh
cat "$requests" "$commands" > "$work/corpus.jsonl"
python3 scripts/tinyasr/compare.py "$work/corpus.jsonl" > "$work/replay.jsonl"
python3 scripts/tinyasr/report.py "$work/replay.jsonl" 72 48
```

The trial shuffles the 72 clip indices with seed 94 after one excluded warm-up. TinyASR receives paced 100 ms blocks. MLX receives the same complete recording after the streaming trial. The script measures both finalisation after the last block has been processed and elapsed time from the scheduled arrival of that block, so delays in streaming cannot disappear from the second measure. Flux timings are historical commit-to-text observations. They exclude live microphone endpointing and earlier network setup. None of these times measure the full delay to hearing a reply.

Exact matches ignore case, punctuation and the corpus's equivalent digit and plus-sign spellings. An empty result counts as a miss. Each phrase has four synthetic variants. Repeated phrases are useful for regression testing but cannot establish accuracy for people speaking in real rooms.

## Apple M4 replay results

A single measured pass used 72 distinct WAVs, including 48 requests and 24 short commands. The TinyASR worker used four threads and the default beam width of four. MLX Whisper 0.4.3 used base.en on the GPU. The Flux baseline used recorded flux-general-en results for the same clip paths. No paid requests were made.

| Recogniser | Requests exact | Commands exact | Median finalisation | Middle 50% |
| --- | ---: | ---: | ---: | ---: |
| TinyASR | 34/48 | 19/24 | 44 ms | 37–62 ms |
| MLX Whisper | 44/48 | 24/24 | 177 ms | 146–224 ms |
| Deepgram Flux (historical) | 34/48 | 22/24 | 243 ms | 168–283 ms |

Including the last streaming block, TinyASR took a median 52 ms and finished faster than MLX on 71/72 trials. The median paired saving was 114 ms. This includes empty answers. Startup to worker readiness was 249 ms for TinyASR and 4,452 ms for MLX in this run. MLX includes a synthetic decode before signalling readiness, so these startup numbers describe different work.

TinyASR produced an empty result for three of four standalone “Stop” clips. It got all four “Stop now” and all four “Actually, what is eight plus six?” clips right, but once rendered “Do not stop” as “Do not start”. It also confused names and ordinary words such as “fence” and “fans”. MLX got all four standalone stops right. These are transcription results before confidence checks or action handling. Keep MLX as the Local QA default and verify short utterances on live microphones before considering a switch.

## Hybrid interruption replay

Set both worker directories and use the same corpus and reference file as above. The native test checks each WAV digest, feeds paced packets through the app's local provider and checks the final transcript against the interruption classifier with a fixed, unrelated reply. Only use synthetic recordings because the test prints transcripts. The paired run alternates the order of hybrid and MLX-only processing at random (seed 316), with both workers already loaded.

```sh
python3 -B scripts/tinyasr/hybrid.py prepare "$work/corpus.jsonl" "$work/replay.jsonl" > "$work/trials.json"
python3 -B scripts/tinyasr/hybrid.py paired "$work/trials.json" > "$work/paired.json"
for pass in trials paired; do
  NOTDOT_HYBRID_MANIFEST="$work/$pass.json" TAURI_CONFIG="$(cat src-tauri/tauri.local-qa.conf.json)" \
    cargo test -p notdot --locked -- --ignored --nocapture hybrid_replay > "$work/$pass.log"
done
python3 -B scripts/tinyasr/hybrid.py report "$work/trials.log" "$work/replay.jsonl"
python3 -B scripts/tinyasr/hybrid.py paired-report "$work/paired.log" "$work/replay.jsonl"
```

The hybrid matched 44/48 ordinary requests and all 24 interruption transcripts. The classifier stopped on all 16 stop commands, continued on all four “Do not stop” clips and redirected all four “Actually, what is eight plus six?” clips. MLX supplied eight interruption transcripts, including three standalone stops.

Median finalisation was 311 ms overall, 227 ms for interruptions, 361 ms for standalone “Stop” and 89 ms for “Actually…”. The earlier MLX-only run took 177, 171, 125 and 248 ms respectively. Even ordinary requests, which always use MLX, took 329 ms compared with 184 ms previously. Use the paired comparison below to judge speed under more comparable conditions.

### Paired replay with warm workers

Each cell gives median milliseconds from the scheduled arrival of the final packet to the final transcript, including any streaming backlog. MLX alone used the ordinary MLX route with the same recordings. Both routes matched all 24 transcripts.

| Phrase | Clips | MLX alone | Hybrid |
| --- | ---: | ---: | ---: |
| All interruptions | 24 | 304 | 151 |
| Stop | 4 | 313 | 205 |
| Stop, stop | 4 | 222 | 157 |
| Stop now | 4 | 169 | 136 |
| Please stop talking | 4 | 372 | 120 |
| Do not stop | 4 | 269 | 274 |
| Actually, what is eight plus six? | 4 | 443 | 91 |

The hybrid again made all 24 expected decisions. Four additional “Start” recordings from the stop regression fixtures caused no stops or redirects. These four controls are outside the 72-clip score.

“Actually…” consistently benefited from the fast path. Standalone “Stop” still depended heavily on Whisper, and its timing varied between runs. Keep the hybrid optional until live tests measure how quickly playback actually stops with the microphone, echo cancellation and speech endpoint detection active.
