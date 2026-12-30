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

## Optional short-command recognition on Apple Silicon

For an isolated Local QA build with both recognisers above, add [Miskal English](https://huggingface.co/freyavoice/miskal-en). Its separate Python worker uses the existing MLX environment for NumPy. Setup downloads the pinned arm64 wheel and English model into a new private directory. At runtime the worker verifies the local weights and tokenizer and passes the folder directly to Miskal. It needs no provider key or network access.

```sh
export NOTDOT_QA_MISKAL_DIR="$PWD/.local/miskal-en"
scripts/tinyasr/prepare_miskal.sh "$NOTDOT_QA_MISKAL_DIR"
NOTDOT_QA_BUILD_ONLY=1 scripts/build_local_voice_qa.sh
```

The build checks Miskal before packaging. Build-only mode skips the executable probe. Launch the bundle through Finder or Launch Services when ready, so macOS supplies the paths in its Info.plist. To return to the two-worker setup, unset `NOTDOT_QA_MISKAL_DIR` and rebuild.

Only an interruption of at most two seconds with no TinyASR activity qualifies. Miskal may supply one word, “stop”, after capture finishes and TinyASR either finds no speech or agrees. It cannot supply a replacement request, approve an action or handle an ordinary question. “Actually…” corrections with speech activity keep the usual TinyASR and Whisper processing. A missing or busy Miskal worker leaves the original hybrid available. If the worker times out it is discarded until the next warm-up.

The interruption log's `miskal_stop` field is true when Miskal supplies Stop, false when the check runs and Whisper wins, and absent on the original path. A late worker response can drain its own pipe but cannot publish another result. Only one such race may be in flight. The ordinary speaker and echo checks still apply.

### Comparing short commands

Use the preceding trials manifest. Set `start_dir` to the directory containing the four synthetic “Start” controls, `start0.wav` through `start3.wav`. Run these commands with all three directories exported. Keep the logs private because synthetic transcripts are printed.

```sh
for seed in 734 527 316; do
  subset=short
  if [ "$seed" = 316 ]; then subset=all; fi
  python3 -B scripts/tinyasr/short_commands.py prepare "$work/trials.json" "$start_dir" "$seed" "$subset" > "$work/$seed.json"
  NOTDOT_HYBRID_MANIFEST="$work/$seed.json" TAURI_CONFIG="$(cat src-tauri/tauri.local-qa.conf.json)" \
    cargo test -p notdot --locked -- --ignored --nocapture hybrid_replay > "$work/$seed.log"
done
python3 -B scripts/tinyasr/short_commands.py report "$work/734.log" "$work/527.log" "$work/316.log"
```

The full run adds four conversational “Actually…” clips and four “Start” controls to the 24 interruption clips. The two short runs repeat just “Stop” and “Start”. Each run warms the workers once, randomises the order per clip and feeds packets at recording speed. Timings begin at the scheduled arrival of the last packet and end at the final transcript. They exclude microphone endpoint detection and audible playback changes.

### Apple M4 results with Miskal 0.3.0

Median milliseconds across the three runs, excluding warm-up. Each row counts trials per route. The standalone commands use four different recordings each, repeated three times.

| Phrase | Trials | Original hybrid | Sequential | Concurrent |
| --- | ---: | ---: | ---: | ---: |
| Stop | 12 | 142 | 74 | 147 |
| Start | 12 | 84 | 164 | 121 |
| Actually… | 8 | 103 | 64 | 85 |

All three routes made the expected decisions on all 48 trials per route, including four “Do not stop” clips and twelve longer stop commands. Miskal supplied nine standalone stops in the sequential run and eight in the concurrent run. All “Actually…” clips stayed on TinyASR. The differences for those questions reflect timing variability. This small synthetic trial cannot establish live response times.

The three-worker QA build uses sequential recognition. When TinyASR reports no interim speech, Miskal checks for Stop while TinyASR finishes. If that check cannot supply Stop, Whisper decodes the buffered clip. Running Whisper concurrently reduced the delay on “Start” but increased variability on “Stop”. The middle half of standalone stop timings spanned 61–100 ms sequentially and 65–229 ms concurrently. The concurrent variant remains available in the replay harness.

A separate 40-clip challenge with four synthetic voices checked the selected default. It continued on eight negated stops, redirected all four “Stop the timer” requests and all sixteen corrections, and continued on eleven of twelve similar words. One “Stock” caused a false stop, also seen with the earlier hybrid. The 39/40 decision score includes transcription errors. Only 35/40 transcripts matched after normalisation. In one correction, “bees” became “these”. Live microphone testing remains necessary.
