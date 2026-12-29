# Voice interruption: design and validation

## Current candidate: unprefixed speech interruption

Silero detects speech locally in the echo-cancelled microphone stream. Once speech is confirmed, notdot pauses the reply and sends the half-second pre-roll and subsequent audio in 80 ms chunks over one recognition session. Incoming audio wakes the sender directly. Partial words never trigger actions. The final transcript still requires a valid session and speaker check.

After a second of fluent speech, 200 ms of quiet ends capture. Silero already includes a silence tail. A pause of 300 ms or more keeps at least 560 ms for the next pause. For a brief command with no earlier pause, up to 250 ms of detected speech gets 700 ms of quiet and up to 300 ms gets 900 ms. Other short lead-ins under 800 ms get 1.2 seconds. A short burst alone cannot cancel a reply. The final transcript and speaker checks still decide what happens. Capture is bounded at 12 seconds. Only the original reply owner is admitted, and cancellation revokes admission. No raw audio is stored on disk. Eleven lifecycle regression scenarios, native onset/buffer/owner tests and simulated production-WASM interruption checks cover software behaviour. They do not establish real-person overlapping speech reliability. External-person overlap and Windows/Linux webview capability checks remain pending.

Before reducing microphone audio to 16 kHz, the worklet filters high frequencies that could be mistaken for speech. It queues up to four blocks if the computer is briefly busy. A sustained backlog ends capture to avoid acting on words with gaps. The local detector checks consecutive blocks against the recent background level before pausing a reply.

Mac QA saves the latest 16 completed recognition reports and 16 interruption outcomes in the current session, alongside up to 128 visual transitions. Match their timestamps to distinguish playback pausing, recognition finishing and a new reply starting. These reports contain no transcript or audio. The pause time cannot establish exactly when a person first spoke.

### Checking short interruptions

When Deepgram returns only “Start” for a short interruption, notdot checks the same audio in memory with its bundled English recogniser. Only an independent “Stop” can change the decision to stop playback. It cannot authorise a request. Speaker and turn checks still apply. Clear stops need no extra recognition. On a Mac with Daniel, Karen, Samantha and Moira installed, run `python3 scripts/test_stop_replay.py` for a silent synthetic check.

The QA report records a reason for resuming, the service error category if present, the local check result and the time from capture ending to a decision. An expired capture can mean a later click cancelled it. Never count that as a confirmed spoken stop.

### Comparing local recognition

In a debug QA build, set `NOTDOT_QA_WHISPER_BASE_EN` to an absolute path to the original whisper.cpp `ggml-base.en.bin` file. The digest is pinned in the app. Turn experimental Codex dictation off. Use English and Deepgram for the comparison. Ordinary owner questions and interruptions during the owner’s reply use the local model. The transcript still goes to Codex and the reply to the configured voice service. Approvals and other speakers retain the configured recogniser. This is a developer experiment, not an offline mode.

For a silent comparison, pass `--stt-evaluate` and a JSON array file with `path` and `expected` per synthetic clip. Use mono PCM16 WAV files. Set the local model variable for the offline run. Without it, the command uses the configured service and may incur charges. The evaluation output includes synthetic text. Keep personal recordings out of this test.

### Mac QA comparison

With Deepgram Flux, Astra 6.3 Medium and ElevenLabs, six interleaved injections of the same recorded “Stop” during playback produced six correct stops. The only difference between groups was the short silence threshold. From playback pause to idle the three baseline runs took 2.30, 2.27 and 2.24 seconds. The shorter threshold took 2.03, 1.84 and 1.78 seconds. Capture itself ended about 300 ms earlier. Recognition service timing varied. The player had already paused during this wait.

Run `node scripts/test_interrupt_lifecycle.mjs` for the ordered packet, overload and resampling checks. With a 48 kHz input, a 12 kHz test tone previously appeared in the speech band at 0.707 RMS. Filtering reduced that to 0.00055 RMS while the 3 kHz reference remained near 0.707. These checks can catch lost audio and interference. They cannot establish how often a particular speaker will be misheard.

## Historical wake-only investigation

The sections below record the earlier native capture investigation, before the current echo-cancelled speech-onset candidate. Their scope decisions and limitations are historical, not the v0.8.0 acceptance criteria.

## Goal and scope

The roadmap goal is to stop a spoken reply by speaking, without notdot reacting to its own speaker output. Two scopes were considered:

- **Unprefixed interruption.** Say "Stop" or "Actually, ..." while notdot speaks. This needs reliable separation of a person's voice from notdot's own playback, and is now required for v0.8.0.
- **Wake-phrase-first interruption.** Say the wake phrase while notdot speaks, then "stop", a correction or a new request. This keeps the local wake detector as the only listener until the phrase is heard, so no audio leaves the computer before then.

## What the current capture path can do

Wake listening uses native capture (cpal) with an on-device keyword spotter and a fallback decoder. Neither path cancels acoustic echo, and voice activity detection is not echo cancellation.

Synthetic measurements used the licensed Piper fixtures, mixed digitally. The mix has no room acoustics, output latency or loudspeaker distortion, and no real person was recorded. Diagnostics: `cargo test -p notdot --release --bin notdot -- wake::tests::interruption --include-ignored --nocapture`.

| Case | Result |
| --- | --- |
| Reply audio alone, echo 1% to 100% of full scale | No activation |
| The name alone over reply audio | No activation |
| A reply sentence that is itself the wake phrase, 1% to 100% | Activates at every level |
| Wake phrase (35%) overlapping reply audio at 1% or 2% | Detected |
| Wake phrase (35%) overlapping reply audio at 5% to 100% | Missed by both detectors |
| Wake phrase (80%) overlapping reply audio at 20% | Missed by both detectors |
| Wake phrase in a pause between reply sentences | Detected |
| Wake phrase directly after reply speech, no overlap | Detected by the fallback decoder only |

The keyword spotter produced no candidate under overlap, so this is not a threshold or decoder-window effect. Relaxing thresholds would not fix it and would raise false activations. Without echo cancellation, interruption would work mainly in pauses or with headphones, which does not meet the goal of interrupting while notdot speaks.

## What a supported version needs

A clean microphone signal while notdot speaks. Two practical routes:

1. **Webview capture with echo cancellation.** Replies already play in the webview. Capture with `getUserMedia({audio: {echoCancellation: true}})`, convert to 16 kHz PCM in an AudioWorklet and feed the existing local detector. WebView2 (Chromium) and WKWebView document echo cancellation for their own playback. WebKitGTK support depends on how the distribution builds WebKit and GStreamer, and is unverified. Each platform needs real speaker-and-microphone measurement before any claim.
2. **Native playback with a reference canceller.** Play replies natively and pass the exact playback signal to a mature canceller, such as the WebRTC audio processing module, before the detector. This is more portable but moves playback out of the webview and adds a native C++ dependency.

Either route then needs: the sentence guard (no interruption listening while a sentence that contains the wake phrase plays), a post-recognition check that the request is not the reply's own words, trusted-voice checks that resume the reply for an unknown or different person, and resuming the reply after silence or a refusal. These behaviours exist on a local work branch, not in this release.

## Release measures

Before shipping, measure per platform and microphone/speaker setup: detection while speaking at normal and loud playback, false activations per hour of playback (including replies that quote the wake phrase), time from the end of the wake phrase to silence, and resumption after a refusal. Synthetic results must be labelled as such and kept apart from real-person results.

For the Apple Silicon QA comparison, set only `NOTDOT_QA_MLX_DIR` to a trusted absolute directory. It must contain a Python 3.12 environment at `env/bin/python` with mlx-whisper 0.4.3, MLX 0.33.0, NumPy and SciPy. Put the original `config.json` and `weights.npz` from mlx-community/whisper-base.en-mlx revision `aa0678c3466ed62c5c6114ec600a0e1f96820089` in `base.en/` there. This runs that environment's interpreter with an embedded script and anonymous pipes. The worker checks both files, warms the GPU with silence and stays loaded. Check for `mlx_ready` at idle and `mlx_whisper` on each completed turn. A failed local request is never retried against a hosted recogniser. Timing comparisons must separate cold model loading, warm finalisation and time to playback.

### Connected mode on the Mac QA build

Use the MLX setup above and an owner QA profile with English recognition, Codex recognition switched off, Astra 6.3 Medium and a configured ElevenLabs voice. Set `NOTDOT_QA_CONNECTED_DIR` to a private, writable absolute directory with a trusted Python environment at `env/bin/python` containing httpx 0.29.0 and PyJWT[crypto] 2.15.1. The app opens Google Chrome for ChatGPT sign-in. To restart the session, use Settings → App → Connection → Sign in with ChatGPT. Leave the variable unset to use the usual Codex route.

The Mac recognises speech locally. ChatGPT receives the transcript and relevant recalled memories when enabled. ElevenLabs receives reply text and uses separate voice credits. No hosted transcription retry is allowed. By default the direct conversation keeps a bounded set of recent turns in memory until sign-in ends. With saved history enabled, the admitted profile supplies recent exchanges and relevant excerpts from SQLite after sign-in. The registration and a hash of the account identifier stay in the private directory. The app does not save access or refresh tokens. Codex tools, other chats, trusted member sessions and automatic memory learning are outside this trial.

For a silent inference smoke test, set `NOTDOT_QA_CONNECTED_PROBE=1` for the launch. This spends a small amount of plan usage on one arithmetic question after sign-in and discards the response. Check `direct_chatgpt`, `direct_ready` and `mlx_ready` in the QA voice stream status before speaking. Repeat with the Codex executable unavailable. Confirm a normal reply, a follow-up, a correction mid-reply and a spoken stop. Check each turn’s provider separately from startup readiness.

### Silent local voice comparison on Apple Silicon

This standalone probe uses the QA MLX recogniser, an already installed local Phi-4 Mini and macOS speech synthesis. It does not start notdot, change the selected model, read personal history or require a provider key. It exercises a small in-memory conversation, without agent tools or microphone input.

Use the trusted MLX directory described above. Have Daniel and Samantha installed and Ollama running on loopback port 11434 with `phi4-mini:latest` already present and no models loaded. The probe will not fetch models. From the repository root, run the following in a shell with `NOTDOT_QA_MLX_DIR` set.

```sh
(
  set -eu
  work=$(mktemp -d)
  trap 'rm -f "$work/speech" && rmdir "$work"' EXIT
  swiftc scripts/qa_local_speech.swift -o "$work/speech"
  python3 -B scripts/probe_local_voice.py "$NOTDOT_QA_MLX_DIR" "$work/speech"
)
```

Each input voice starts with a fresh conversation. Check the transcripts and expected answers for arithmetic, a follow-up, a correction and recall after changing topic. The probe renders the same reply twice in a seeded random order, comparing a fresh system command with a resident synthesiser. It checks for non-silent audio and comparable durations. No audio plays.

Keep the initial MLX setup and first model load separate from warm turns. Times are milliseconds. `total_ms` sums recognition of an already captured clip, complete answer generation and resident synthesis. `first_ms` measures the first non-zero audio buffer from the worker. `fresh_ms` includes command launch and file handling. Neither path measures time to audible playback. Short synthetic turns cannot verify real interruption, wake behaviour or perceived voice quality.

### Local mode in the Mac QA app

Choose **notdot Local QA** for a local conversation. The standard app and Connected trial keep their own settings. Local QA uses its own profile and conversation history, with saving off by default. It does not import your other profile, voice keys or account session. The owner can use tap-to-talk, follow-ups, interruption and local notes. The trial has no Codex tools, web search or trusted-member sessions. It does not authenticate whoever is sitting at an unlocked Mac.

This trial requires Apple Silicon, either the MLX environment above or the [experimental TinyASR worker](tinyasr.md), the default English (US) Samantha voice and an existing local Ollama server on port 11434. Use a trusted local installation. The app checks the installed Phi-4 Mini manifest against the tested digest in `src-tauri/src/qa_local.rs` before sending a request. It rejects other versions and does not pull models. The loopback client ignores proxies and rejects redirects. A missing component stops the turn. There is no retry with a hosted voice or language service.

For MLX, set `NOTDOT_QA_MLX_DIR` to the absolute path of the trusted MLX environment and run the following from the repository root.

```sh
scripts/build_local_voice_qa.sh
open "${CARGO_TARGET_DIR:-$PWD/.local/local-voice-qa/target}/debug/bundle/macos/notdot Local QA.app"
```

The build script creates an ad-hoc signed, machine-specific QA app and runs a silent check before you open it. Keep the bundle on this Mac. It uses a local path to find the recogniser. The check cancels a request, recognises two synthesised questions, streams the replies through the app's conversation adapter and generates WAV audio without playing it. It expects 14 followed by 15. For the synthetic UI check, open the conversation harness with `#local-voice` and run the silent checks.

To test with your voice, click the orb once and allow microphone access if macOS asks. Ask “What is eight plus six?” and wait for the follow-up cue. Say “Now add one to that” and end with “That’s all.” For interruption, ask for a long explanation and say “Stop” or “Actually, what’s five plus seven?” during playback. Microphone timing, echo and speaker quality require live testing. For a long pause, Ollama may reload its model on the next request.

After a reply, the brighter core and rising tone mean the microphone is ready. Wait for that cue and speak without clicking. Reduced motion keeps the glow steady. The window starts with the first microphone frames, after the echo guard.

For a missed follow-up, inspect the QA profile's `voice-stream-status.json` history. The capture record reports whether this was a follow-up, its duration, peak input level, time classified as speech and whether finish was requested. `no_speech_detected` means the detector accepted no speech. It cannot establish that the room was silent. `speech_too_short` means some speech was detected but it fell below the submission threshold. These fields contain no audio or transcript.

For timing, compare `local_decode_ms` (including worker wait and transfer) with `transcription_ms` (capture end to transcript collection). The timings overlap. In `visual-status.json`, `clip_setup_ms`, `interrupt_setup_ms` and `player_ms` divide first-clip startup into preparation, remaining interruption setup and playback request through player start. Player start is a software event, not a measurement at the speaker.

In Local QA, an ordinary tap opens one echo-cancelled microphone with automatic gain control off. The same track supplies 16 kHz speech for the question, interruption detection during playback and automatic follow-ups. Between consumers the webview discards audio. A 600 ms echo guard separates playback from follow-up capture. The listening timer starts with the first microphone frames. Test that silence, cancellation, mute and “That’s all” release the track.

After at least 10 seconds idle, the first ordinary tap also starts a local model load and runs a synthetic clip through the selected local worker. This uses no user audio or conversation history. To compare identical synthetic turns in the packaged QA app, set `NOTDOT_QA_IDLE_PROBE` to `baseline` or `prepare` when running `--local-probe`. Both variants wait 46 seconds and simulate a 3.24 second question. Only the latter starts model preparation during that window. The results exclude microphone and speaker startup.
