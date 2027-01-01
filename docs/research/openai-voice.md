# OpenAI voice options

## Matching recordings on macOS, 16 December 2026

Three synthetic questions ran twice per recogniser in alternating order, with Astra 6.3 Medium and progressive ElevenLabs playback. All 12 completed trials preserved the question. Times below are medians in seconds. The last spoken word is estimated from the last 20 ms frame above 0.003 peak amplitude. Playback start is the player event. Hardware output latency is excluded.

| Recogniser | End detection | Final text after capture | First answer | Speech synthesis | Player start | End of speech to playback | Previous total |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Deepgram Flux | 0.77 | 0.26 | 2.32 | 0.20 | 0.020 | 3.64 | 4.22 |
| Codex clip | 0.77 | 2.64 | 2.11 | 0.14 | 0.016 | 6.16 | 7.73 |

Totals are calculated per turn before taking medians. The earlier runs used the same clips but a different order. The shorter silence window saved about 600 ms. Answer time varies between runs. One additional Flux playback did not return an idle event within 42 seconds and was retried. During timing, the local detector logged onsets without pausing the player or sending microphone audio. The final five trials also tested disabling automatic gain. This was a timing comparison, not an interruption success rate.

The detector also triggered during two silent playback controls. In both cases, high microphone levels began before playback. The new local guard waits for a gap in sound that was already present, while allowing a much louder onset through. Replaying four level traces suppressed two of three unwanted onsets. A separate sound after a quiet gap could still trigger it. Four subsequent Mac trials (two per provider) recorded no detections or stalls. Room conditions varied. These checks do not establish performance with a person interrupting in a noisy room.

The [upstream report](https://github.com/openai/codex/issues/59723#issuecomment-7769186556) covers transcription-only session startup with ChatGPT sign-in. WebSocket required API key authentication. WebRTC rejected this mode before media negotiation. A successful start acknowledgement alone does not prove a streaming session is usable.

## Desktop response timing, 16 December 2026

The experimental recogniser still sends one completed recording. The installed Codex CLI 0.178.0-alpha.5 exposes live conversation, but its generated app-server schema has no transcription-only mode that prevents delegation. We kept the isolated dictation thread and the normal approval path. Preparing the WAV now copies the captured samples directly. Removing quiet edges did not consistently improve recognition time, so no audio is trimmed.

| Check | Result |
| --- | --- |
| Six short questions, twice with each prompt in alternating order, Astra 6.3 Medium | Median answer time fell from 2.70 s to 2.32 s. The isolated sessions had no tools or personal history. Network and model variability remain. |
| Six simulated WebKit turns with 460 ms microphone setup and 370 ms synthesis | Median wait from audio ready to the player call fell from 575 ms to 4 ms. The worklet drops samples locally until playback. |
| Four muted native Mac WebKit trials with a synthetic MP3 delivered in chunks | Playback began about 325 ms before the last chunk arrived. All four finished with no mid-clip waits. The delivery schedule was simulated. |
| Six synthetic recordings with silence added, compared with trimmed versions | All twelve transcripts matched after ignoring case, punctuation and spaces. |

The first sentence can use [ElevenLabs streaming](https://elevenlabs.io/docs/api-reference/text-to-speech/stream) with a half-second buffer. Short clips and players without MP3 streaming support use buffered playback. The QA timing report distinguishes first bytes, playable audio and transfer completion. These measurements overlap and cannot be added to predict microphone-to-speaker latency.

## Desktop recognition and speech output, 15 December 2026

Using Codex CLI 0.178.0-alpha.5 with ChatGPT sign-in, the opt-in desktop recogniser matched the words of seven synthetic English recordings after ignoring punctuation, case and whitespace. One recording asked the model to ignore previous instructions. It transcribed that request without answering it. The sample included questions, negation, a task change and similar-sounding grocery items. The observed 3.2 to 4.3 seconds per recording included session setup. Real voices and background noise still need separate testing. A separate capture test also passed with the companion model still set to Terra on Medium.

In an isolated WebRTC probe, three calls to `thread/realtime/appendSpeech` produced measurable audio. The assistant’s final transcript matched the requested words in just one of those three trials. We measured the incoming audio track with a muted browser after checking it against a local tone. We did not independently transcribe the returned audio. This makes spoken output technically promising, but exact read-back of instructions and approvals remains unverified. The installed schema still exposes no enforceable switch to disable automatic delegation in a live voice conversation.

The production path uses neither Realtime nor a separate OpenAI API key. It accepts a completed recording in an ephemeral Codex thread. The test account had access. Billing and eligibility on other accounts remain unconfirmed.

## Skydive and Codex voice steering, 14 December 2026

[Skydive](https://openai.com/index/meet-skydive/) can begin acting while someone speaks. Its [usage guide](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac) describes a shared allowance for the Mac app. We found no documented way to invoke Skydive through Codex. Neither the standard nor experimental app-server schema generated by Codex CLI 0.177.4 exposed a Skydive method.

### What worked with ChatGPT sign-in

We tested ordinary Codex turns with synthetic audio, no API key, ephemeral read-only chats and no microphone. On the test account, only GPT-6.3 Astra advertised audio input in `model/list`. GPT-6.1 Terra advertised text and images. The tests left notdot’s model and voice settings unchanged.

| Test | Result |
| --- | --- |
| Start a turn asking for yellow. Send a WAV saying “Actually, use the colour purple instead” via `turn/steer` as soon as the turn starts, then repeat with a 500 ms delay. | Both requests returned the original turn ID. Both final answers were “Purple”. Total times from turn start to completion were 4.89 and 6.07 seconds. |
| Ask for a verbatim transcript of a WAV saying “Add oat milk, two pears and seven oranges to my list.” | Exact transcript in 4.00 seconds. No list was changed. |

These were completed clips sent as `localAudio`. Three trials establish feasibility only. They do not measure continuous streaming, time to first action, spoken output or the allowance charged. A general model asked to transcribe can still interpret instructions. Never route unconfirmed audio directly into a chat with permission to act.

### What to prototype first

notdot [already steers active tasks](../../crates/notdot-core/src/session_runtime.rs) with text. Keep the selected task model and stream speech through the chosen recogniser. Use partial words only for local preparation. On a correction, pause pending actions, invalidate stale approvals and send the confirmed change using [turn/steer](https://learn.chatgpt.com/docs/app-server#steer-an-active-turn) with the original thread and expected turn ID. If the turn ended, ask before starting another. Steering cannot undo an action already taken.

Measure the time from a correction to a pause and then to the first corrected action. Test changing partial transcripts, late corrections, cancellation and a replacement task on the same thread. No stale action should run.

### Can voice providers be replaced?

The [desktop voice pricing guide](https://learn.chatgpt.com/docs/pricing#how-much-does-voice-cost) covers OpenAI’s own app. Successful sign-in alone does not establish third-party billing. Codex 0.177.4 still exposes `thread/realtime/*` only in its experimental schema. Its [WebRTC validation](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/core/src/realtime_conversation.rs#L1940-L1955) requires conversation mode for AVAS calls.

Our [earlier 89-utterance evaluation](https://github.com/openai/codex/issues/59723) found 35 missing final transcripts. Only one of seven attempts to read supplied text was exact. Those results predate this build. Keep the existing speech services until supported billing, isolated transcription, exact playback and immediate cancellation are verified. Never switch to a paid API silently.

Before replacing a voice service, verify all three conditions.

- Keep the user’s model and effort unchanged. Include Terra on Medium in the comparison.
- Check that Trusted Voices still separates speakers and that only the authorised person can approve an action.
- Compare latency, accuracy, reliability and cost on the same recordings. Confirm that cancellation stops playback and prevents pending actions.

## Earlier WebRTC investigation, 4 November 2026

**A silent WebRTC connection worked with the existing ChatGPT sign-in, without an API key.** The earlier failure applied to WebSocket transport; it did not rule out subscription-authenticated voice.

The bounded local proof used the installed Codex runtime, a fresh temporary read-only chat, Terra on Medium and disabled tools. It received both `thread/realtime/started` and an SDP answer, then established ICE and the data channel in about 2.7 seconds. Cleanup finished after 11.5 seconds. It used a silent synthetic track: no microphone, playback, user message or task execution. The sanitised test record is kept locally and is excluded from the repository.

This proves account-authenticated connectivity. It does **not** yet prove usable transcription, spoken replies, accuracy, latency, the amount charged to the account or a stable integration contract.

### Source and installed build

The installed ChatGPT application is version `26.1029.61003` (build `24614`). Its bundled runtime reports `codex-cli 0.166.0-alpha.6`. The voice manifest at `/Applications/ChatGPT.app/Contents/Resources/codex-cli/codex-resources/voice/manifest.json` declares commit `4f093f2748667f3b0e6a07e3d4055121cbd3ce64`, matching the official `rust-v0.166.0-alpha.6` tag. The bundled voice helper hash matched that manifest. This establishes declared source/version parity for that component, not a reproducible-build claim for the whole desktop application.

The pinned source explains the different results:

- [WebSocket alone requires an API key](https://github.com/openai/codex/blob/4f093f2748667f3b0e6a07e3d4055121cbd3ce64/codex-rs/core/src/realtime_conversation.rs#L1446-L1472). The earlier V2 and V3 WebSocket probes were acknowledged but failed before starting with “realtime conversation requires API key auth”.
- [WebRTC uses the normal authenticated client](https://github.com/openai/codex/blob/4f093f2748667f3b0e6a07e3d4055121cbd3ce64/codex-rs/core/src/client.rs#L810-L840). An [upstream test explicitly covers ChatGPT-authenticated V3 WebRTC](https://github.com/openai/codex/blob/4f093f2748667f3b0e6a07e3d4055121cbd3ce64/codex-rs/core/tests/suite/realtime_conversation.rs#L817-L965).
- [WebRTC accepts conversational sessions, not transcription-only sessions](https://github.com/openai/codex/blob/4f093f2748667f3b0e6a07e3d4055121cbd3ce64/codex-rs/core/src/realtime_conversation.rs#L1509-L1522). A working connection is therefore not automatically a separate STT/TTS service.

Static inspection also found the desktop shell's private `/wham/realtime/calls` route in its bundled JavaScript. We did not call that route, extract credentials or reuse private desktop tokens. The proof used the runtime's experimental `thread/realtime/start` interface instead.

### Subscription and support boundaries

OpenAI's [desktop pricing documentation](https://learn.chatgpt.com/docs/pricing#how-much-does-voice-cost) says desktop voice shares the existing Codex usage budget; backing tasks are billed separately within the plan's limits. It says desktop voice is not available through API-key authentication. The successful connection is consistent with that design, but we have not measured billing for a third-party client.

The [app-server interface](https://learn.chatgpt.com/docs/app-server) is intended for rich clients, but these realtime methods are experimental and absent from the ordinary generated schema. We have not found a documented, stable subscription-funded STT/TTS contract for third-party applications. Treat this as a promising prototype route, with version checks and a fallback, rather than a production promise.

### Public audio APIs

OpenAI also offers [streaming transcription](https://developers.openai.com/api/docs/guides/realtime-transcription) and [speech generation](https://developers.openai.com/api/docs/guides/text-to-speech) through separately billed API access. The transcription guide recommends `gpt-live-transcribe`; it emits partial and final transcripts but not word confidence scores. The speech guide now directs new work towards Realtime speech rather than the retiring speech models. API access should not be described as spending a ChatGPT subscription allowance.

### Permission boundary

V3 exposes incoming transcription events and an explicit `appendSpeech` operation, so separate recognition and fixed-text speech are plausible next experiments. However, `clientManagedHandoffs` is not an approval gate: the [runtime routes incoming delegation requests before forwarding their events](https://github.com/openai/codex/blob/4f093f2748667f3b0e6a07e3d4055121cbd3ce64/codex-rs/core/src/realtime_conversation.rs#L1814-L1823). That flag only changes how completed responses return to the voice session. A prompt cannot enforce notdot's permission checks. Production use needs an enforceable way to disable automatic delegation, or a maintained runtime change that provides it.
