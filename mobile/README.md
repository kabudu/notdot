# notdot mobile (prototype)

Status: **private prototype on a draft branch.** Native SwiftUI (iOS) and Jetpack Compose (Android) shells over a shared Rust core. Not a release. No store submission or paid service is used. Existing developer membership may be used for device provisioning; no new purchase is authorised.

The conversation is voice-only. Text fields exist only for setup (pairing). There is no chat composer.

Use the bottom tabs to switch between **Talk**, **History**, **Notes** and **Settings**. On a new
phone, choose **Link this phone** on Talk to scan the computer’s pairing QR
code. After setup, manage the connection under **Settings → Linked computer**.
Settings also explains hands-free wake, links to app permissions, and offers
reduced orb motion. Change the reply voice on your linked computer.

**History** shows recent completed exchanges from this phone. **Notes** shows
the notes and lists for the person this phone was linked to. To create or
edit a note, use Talk. Both screens read from the linked computer and clear
when the phone is removed. A pill on Talk, History and Notes shows whether
the computer is online, reconnecting or offline.

For access away from home, [run a relay on your own server](../deploy/relay/SELF-HOST.md).
Set it up once on the desktop. Pair on the same Wi-Fi to give your phone
access to the relay.

Tap to talk sends one request. On the home screen, Start conversation listens
again for up to six seconds once each reply has finished playing. Say “That’s
all”, use Stop, or leave the screen to end the session. This is a foreground
mode and is separate from hands-free wake listening.

To interrupt a reply, turn on **Settings → Voice and wake → Interrupt replies
by voice**. While a reply plays on the Talk screen, say “Stop” to end it or
“Actually…” followed by your correction. The phone uses echo cancellation
and sends a short candidate to your linked computer for speech recognition.
The computer uses your existing transcription provider. With Deepgram on
Android, recognition starts while you speak. Playback continues until your
command is confirmed. You can also tap Stop during playback.

## Task updates

On Talk, choose **Tasks** to see what Codex is working on, what needs your
attention and what it reported when it finished. The sheet keeps the last
update in the current app session while the connection recovers and shows
when it was checked. If the computer restarts before the outcome is known,
the receipt asks you to check the chat before sending the request again.
A task check-in shows that it is waiting for a status update if notdot can
no longer see the running task.

The owner’s paired phone can open an eligible task in Codex on the computer.
In **Confirm before sending** mode, the phone reads back the task and the
target chat. Answer on the same phone with “Yes, please send that message”
or say “No” to cancel. If needed, tap **Tap to talk** to answer. Review any
tool approval requested by the task in Codex on the computer. Use **Share report** on a
finished task to share its title, status and summary through the phone’s
share sheet. A reported outcome reflects what Codex said about the work.

Talk also understands these requests:

- “Tell me when Garden plan finishes” watches a running Codex task with
  that name. Say “Stop my task check-ins” to stop watching tasks.
- “Check in tomorrow morning about the garden plan” schedules a reminder
  for 9 am in the computer’s time zone. The desktop follows your quiet
  hours and reminder preferences. The Tasks sheet lists pending check-ins.
  Say “Cancel my check-ins” to clear pending check-ins and reminders.
- “Save my standing instruction to keep answers brief” saves a preference
  for the person using notdot. Read or clear it by saying “Read my standing
  instruction” or “Clear my standing instruction”.

### Physical phone checks

Use a disposable local Codex chat and a matching desktop and phone build.
Record the phone model, OS, desktop OS and build revision with the result.

1. **Receipts and recovery.** Start a task and open **Tasks**. Verify the
   receipt moves from working to a reported result. Disconnect the phone
   while the task runs. The last checked time should remain visible, and
   reconnecting should refresh the receipt without starting the task again.
2. **Handoff and sharing.** From the owner’s phone, tap **Open in Codex** and
   verify that the computer opens the exact chat. Use **Share report** and
   check the text in the share sheet, then cancel. On a member’s phone,
   verify that the owner’s private receipt is absent.
3. **Check-ins and standing instructions.** Request a check-in for the running
   task, verify it appears in **Tasks**, then cancel it. Save a standing
   instruction and verify the wording in **Settings**, then clear it.
4. **Screen readers.** Repeat the Tasks navigation with TalkBack or VoiceOver
   and larger system text. Verify the sheet announces its title, task status
   and action labels, and that **Close** returns to Talk.

## Layout

| Path | What it is |
| --- | --- |
| `crates/notdot-orb` | Canonical orb shader (`orb.frag`), state/motion (`visual_state.rs`), `theme.rs` and `contract.rs`, shared with the desktop. Golden vectors and golden frames are in `fixtures/`. |
| `crates/notdot-orb-gen` | Generates platform shaders from the canonical source (Android: verbatim GLSL; iOS: Metal via naga) and lints for hand copies. |
| `crates/notdot-link` | Pairing, typed `link/1` protocol and Iroh transport; `attest` verifies Android key attestation and Apple App Attest for step-up keys. `examples/desktop_sim.rs` is a test-only desktop that approves automatically. |
| `crates/notdot-wake-kws` | The desktop's sherpa-onnx keyword spotter and the Whisper backup's utterance cutting (`Utterances`), shared with mobile. |
| `crates/notdot-wake-runtime` | The desktop's Whisper decode rules (`engine`), used unchanged by the mobile backup. |
| `crates/notdot-mobile-core` | UniFFI layer: orb engine, hands-free session lifecycle, wake engine (spotter + Whisper backup), phone link with restorable identity. |
| `mobile/rust` | Builds the app library. Its own lockfile pins `libc` 0.2.189 (see below); `scripts/check_mobile_lock.py` keeps every other package equal to the desktop lock. |
| `mobile/ios` | SwiftUI app, Live Activity extension, unit tests. The Xcode project is generated by `scripts/generate_project.py`. |
| `mobile/android` | Compose app, microphone foreground service, JVM and instrumented tests. |
| `deploy/relay` | Local proof of concept: iroh-relay behind a TLS reverse proxy. Not deployed. |

Generated code (Swift/Kotlin bindings, static/shared libraries, Metal sources) is written to ignored build folders and is never committed.

## Build and test (all silent)

Unattended tests never play audio and never open a microphone. The iOS test scheme passes `-NotdotSilentTest YES`. Android instrumented tests set silent mode, and the emulator runs with `-no-audio`.

```bash
cargo test -p notdot-orb -p notdot-orb-gen -p notdot-wake-kws -p notdot-mobile-core
cargo test -p notdot-link --features test-relay
```

```bash
python3 mobile/ios/scripts/generate_project.py
```

```bash
cd mobile/ios && xcodebuild -project Notdot.xcodeproj -scheme Notdot -destination 'platform=iOS Simulator,name=iPhone 17' CODE_SIGNING_ALLOWED=YES CODE_SIGN_IDENTITY=- test
```

The simulator Keychain needs a signed app, so tests use ad-hoc "sign to run locally" signing (`CODE_SIGN_IDENTITY=-`). It uses no certificate and does not touch the Mac's keychain.

Both apps build with the Whisper backup by default. Set `NOTDOT_WHISPER=0` for `build-core.sh` (and `embed-native.sh` on iOS), or pass `-PnotdotWhisper=false` to Gradle, to build the spotter alone. whisper.cpp builds with CMake; on Android it uses CMake's NDK support. On a macOS host, whisper-rs-sys 0.15 picks BLAS from the host rather than the target, so the Android script links an empty `ggml-blas` stub there; Linux hosts need nothing extra.

```bash
mobile/android/scripts/build-core.sh debug
```

```bash
cd mobile/android && ./gradlew :app:testDebugUnitTest :app:assembleDebug :app:assembleDebugAndroidTest
```

```bash
emulator -avd <avd> -no-audio -no-window -gpu swiftshader_indirect
```

To include the end-to-end link tests, run `cargo run -p notdot-link --features test-relay --example desktop_sim -- <qr-file> [bind-ip]` on the host. Then pass the code to the tests: on iOS with `TEST_RUNNER_NOTDOT_TEST_QR_FILE=<qr-file>`; on Android with `adb shell am instrument -w -e notdotQr "$(cat <qr-file>)" dev.notdot.mobile.prototype.test/androidx.test.runner.AndroidJUnitRunner`. Use the host's LAN address as `bind-ip` for an emulator. The simulator desktop approves every request: use it in tests only.

## What is proven, and how

| Item | Evidence level | Result |
| --- | --- | --- |
| Desktop unchanged by the orb/wake refactors | Unit + release test suites, browser shader and settings harnesses | Pass; desktop dependency graphs identical to v0.8.0 |
| Orb contract (uniforms, overlays, timing) | Rust golden vectors | Pass |
| Generated Metal equals canonical GLSL | macOS GPU (runtime and offline compile) vs WebKit WebGL, 64 frames | Byte-identical |
| iOS adapter draws the canonical orb | iOS simulator, 16 golden frames | Byte-identical |
| Android adapter draws the canonical orb | Android emulator (SwiftShader via ANGLE/Vulkan), 16 golden frames | Worst mean 0.009/255 |
| Session lifecycle (idle timeout default 10 min, interruptions, every stop path) | Rust tests, plus iOS/Android tests through the bindings | Pass |
| Pairing, revocation, scopes, step-up, idempotency, cancellation, backpressure, isolation | Rust unit and loopback QUIC tests | Pass |
| Phone pairs and links over real QUIC; direct, then relay-only; retry commits once | iOS simulator and Android emulator vs `desktop_sim` | Pass |
| Relay behind nginx (TLS + HTTP Upgrade), negative config, outage/reconnect | Local containers on loopback | Pass (see `deploy/relay/README.md`) |
| Wake spotter on the desktop's synthetic corpus | Offline audio files: Rust (macOS arm64 and x86_64 CI), Android JVM, iOS simulator with the embedded sherpa framework | No false accepts; recall 3/3 on arm64 and the iOS simulator, lower on x86_64 (see W1) |
| Silent test mode never starts audio | iOS simulator, Android emulator | Pass |
| Wake through the air (synthetic macOS voices, Mac speakers to built-in mic) | **Mac acoustic**, not a phone: desktop native mic path, one clip at a time | Full desktop detector 4/6 voices; spotter alone 0/6; no false accepts (10 negatives) |
| Wake on the same synthetic clips without air | Offline | Full desktop detector 6/6; spotter alone 1/6; no false accepts |
| Mobile wake engine with the Whisper backup, same synthetic clips | Offline, the actual mobile engine on the Mac (host) | Full engine 16/16 correct at 16 kHz and 48 kHz input (6/6 wakes, 0/10 false); spotter alone 11/16 (1/6 wakes) |
| Mobile wake engine on 10 minutes of continuous non-wake speech | Offline, host | No false wakes; 420 backup decodes, about 6.6–6.8 s of decoding per minute of speech, longest 290 ms (rerun after the utterance fix: same recall, same false wakes) |
| Full detector on the desktop corpus (3 wake clips at conversational and quiet levels, 2 negatives at 3 levels) | Rust (host), Android JVM, iOS simulator, Android emulator | 6/6 wakes, no false wakes on all four. Mean backup decode: host about 160 ms, iOS simulator about 470 ms, Android emulator about 1.5 s (longest 2.0 s of the 3 s budget) |
| Backup cancellation | Rust (host) | Reset plus drop during a decode returns in about 150 ms |
| Slow decodes keep utterances apart (unrelated speech, the name alone, then a quiet "Hey Ava" in one live stream, with every decode 2.5 s slower) | Rust (host), real Whisper behind an injected delay | Quiet wake phrase wakes once for each of the 3 clips, near misses and other speech never; failed before the fix (the phrase was joined to the speech before it) |
| Backup overload and reset with queued work | Rust, model-free test decoder | Two utterances wait at most; older ones are dropped and counted; a reset discards the running decode and everything waiting, even from a decoder that would say yes |
| Phone identity survives restart; revoked phone refused after restart; profiles isolated | Rust, mobile API over loopback QUIC with an in-process desktop | Pass |
| A phone removed at the desktop (while connected, or before a restart) is told it is unpaired, forgets the pairing, and the apps wipe their stored keys | Rust over loopback QUIC; app handling compiled, not run against a desktop | Pass |
| Attestation verifier on **genuine platform data** | Rust: Apple's published sample App Attest object verified to the real Apple App Attestation Root (at its 2026-04 validity date), and refused today as expired, for another challenge, key id, App ID or category, any changed byte outside the receipt, and against any other root. Real Pixel chains (Google's Apache-2.0 test data; TEE and StrongBox under the RSA root, TEE under the 2025 ECDSA root) validate to Google's roots, parse, and are refused for their foreign challenge, as expired today, when any certificate is on the status list, and when the list is missing or older than 48 h. Google's own invalid samples are refused. Google's live status list (1,773 entries) matches the strict parser | Pass |
| Attestation verifier, adversarial (synthetic test CA) | Rust: every key property (security levels, challenge bound to desktop, phone and nonce; purpose, algorithm, curve, origin, per-use strong biometric, locked verified boot, one package, every signer allowed), chain shape (missing, reordered, impostor issuer, non-CA issuer, unknown critical extension, extension above the leaf, every single-byte change, random bytes), App Attest binding of the separate step-up key, development vs production, App ID, category, assertion counter and replay, strict CBOR | Pass; nothing panics |
| Enrolment and sensitive action over the protocol | Rust over loopback QUIC with **test-only adapters** (synthetic keys and evidence from a test CA; the desktop marks them `test_only`): Android and iPhone flows; not set up, not granted, cancelled, expired, a single confirmed action, same-id retry with no second prompt or effect, re-enrolment ends the grant, members refused, restart keeps the key, removal forgets it, offline reported; the genuine-roots policy refuses test-CA evidence | Pass |
| Withdrawal and lost replies | Rust: a certificate revoked after enrolment, the app or signer removed, or a stale list withdraws the key before the next action. Android emulator: a key whose set-up reply was lost is kept only if the computer holds it | Pass |
| Real refusal paths | iOS simulator vs `desktop_sim`: no Secure Enclave or App Attest, so set-up is refused before anything is sent and nothing is enrolled. Android emulator (API 35, test PIN and fingerprint) vs `desktop_sim` with Google's roots: the emulator's attested chain ends at "Android Keystore Software Attestation Root" and the desktop refuses it ("not signed by Google or Apple"); the key is deleted. API 36 emulator: its KeyMint needs remote key provisioning, which it had not done, so it reports offline | Pass |
| Sensitive-actions screens | iOS simulator and Android emulator with a **debug-only scripted backend**: every state (not set up, set up, not allowed, confirm, working, done, cancelled, denied, expired, offline, revoked, unavailable), destructive alert with "Erase memories" and "Keep memories", double tap starts one request, large text (iOS accessibility XL; Android 1.6×) with results kept on screen | Pass (screenshots kept locally) |
| Identity storage: Keychain (iOS), Keystore-sealed files (Android), including tamper and swap refusal on Android | iOS simulator, Android emulator, disposable names | Pass; no prompts |

### Voice turns (phone to computer)

**Tap to talk is the default way to speak to the computer** on both apps: the main button opens the microphone only while the app is in use, captures one request, sends it and plays the reply; a second tap stops listening or stops the reply (here and on the computer). Hiding the app drops an unfinished request; a reply keeps playing. Hands-free wake listening is a separate, opt-in experiment ("Hands-free (experimental)"); while it runs, a tap starts a request there instead, so one part of the app owns the microphone. Whichever detector hands-free uses ignores wakes while a reply plays and for 400 ms after, then restarts, so the assistant cannot wake itself. A custom-name phonetic detector is used for hands-free only in builds that include it, and only once a phonetic enrolment has been saved in the debug lab; it has not met the wake gate (synthetic evaluation), so it stays experimental.

After a tap (or the wake phrase), the phone's Rust core endpoints the request (`RequestCapture`: speech start, an 800 ms pause ends it, at most 15 s, nothing kept after it is sent) and sends it over the link as 16 kHz PCM16 (`Op::VoiceTurn`, audio chunks on the same stream, checked against a SHA-256 in the call). The computer transcribes it, runs a turn for the phone's own profile and streams numbered reply events: what it heard, each sentence, and that sentence's audio. The phone plays each clip as soon as it is complete. The computer keeps the events (bounded), so after a drop the phone reconnects and resumes from the first event it lacks; the turn is never cancelled by a drop and never run twice (same request id). Stop sends a Cancel frame (or sends it after reconnecting).

| Item | Evidence level | Result |
| --- | --- | --- |
| Upload, streamed reply, resume after a mid-reply drop, same-id retry replays without re-running, mismatched audio refused | Rust, real Iroh QUIC through iroh's local test relay, synthetic voice pipeline (fake transcription, turn and speech) | Pass |
| Cancel mid-reply; silence, over-long audio, a second concurrent turn and unknown resumes refused plainly; removed phone refused | Same | Pass |
| Phone API: captured fixture request, drop as the reply starts, every event delivered once in order, clips byte-identical, one turn on the computer; Stop cancels on the computer | Rust mobile core over loopback QUIC with an in-process desktop | Pass |
| Request capture at 16 kHz PCM16 and 48 kHz float (iOS hardware rate) | Rust | Pass |
| Desktop orchestration: transcript, sentence-by-sentence reply with speech, cancel stops the desktop turn, silence and provider failures | Rust, fake providers | Pass |
| Android controller (wake → capture → send → ordered playback, Stop, offline) | Android JVM against the host core, fake computer | Pass |
| iOS controller (same, with 48 kHz input) | iOS simulator unit tests, fake computer | Pass |
| Tap to talk: one request per tap, microphone closed when the request ends, second tap stops listening or the reply (cancelled on the computer), microphone failure, app hidden mid-request; wake muted during a reply and for 400 ms after | Android JVM and iOS simulator unit tests against the core's endpointer, fake microphone and computer | Pass |
| Tap to talk end to end: real pairing, a spoken request over the relay and over the direct route, transcript and all three spoken reply clips in order, idle afterwards | iOS simulator and Android emulator (API 36) vs `desktop_sim` | Pass. Relay about 0.25 s per turn on both; direct under 1 s on the iOS simulator but about 20 s on the Android emulator (its NAT UDP path is slow for the upload; small calls are fast), so direct-route voice must be timed on a real phone |
| **Not verified:** the live desktop path with the real speech service, Codex and voice (paid services were off); a real phone's microphone and speaker; echo while a reply plays (Android records with `VOICE_RECOGNITION`, which has no echo cancellation; iOS uses voice processing); voice barge-in (a reply is now stopped with the button; hands-free wakes are muted while it plays) | — | Owner device checks |

The table above describes offline and simulator checks. Physical Android findings and the newer on-device recogniser experiment are recorded below; those results have separate acceptance gaps.

App microphone capture could not be exercised on this Mac. With Xcode 27, the iOS simulator's host audio input is never authorised: no Simulator app or helper declares microphone use, so macOS shows no prompt, and the app's audio unit aborts with an RPC timeout. The Android emulator hung when host audio was enabled. App microphone evidence must come from devices; debug builds include an unattended auto-start hook for that (`-NotdotAutoStart YES` on iOS; the `notdotAutoStart` intent extra on Android).

## Still open (hypotheses and hardware-only gates)

- **W1, wake on device:** the apps now run the desktop's full detector: the keyword spotter plus the same Whisper backup (model `ggml-tiny.en-q5_1`, decode rules and utterance cutting shared with the desktop). Offline it matches the desktop on every corpus and synthetic clip, including quiet speech the spotter misses. Still unmeasured, and only measurable on phones: accuracy and false wakes per hour in real rooms, CPU and battery per hour, and decode time. Risks to check first:
  - **Decode time.** The backup decodes every utterance of speech it hears (about 41 a minute of continuous speech on the synthetic set). On the Android emulator a decode averaged 1.5 s and peaked at 2.0 s of the 3 s budget; a slow phone may time out or fall behind. If so, options are fewer threads or a lower duty cycle, a smaller model, or decoding only near-misses of the spotter; each changes recall and needs measuring.
  - **Budget overrun under load.** The 3 s budget and cancellation both act through Whisper's abort callback, which runs between processing steps. On a contended 4-core CI runner (several engines decoding at once) a decode took 3.7 s and a drop 3.8 s. Tests now run one engine at a time, as a phone does, but a slow or busy phone may still overrun by one step; check `decode_ms_max` on the device.
  - **Queued utterances (fixed offline, unmeasured on phones).** Utterances used to be held while a decode ran and kept growing, so on a slow decoder unrelated speech was joined to a following "Hey Ava", which the address rule rejects. They now end at their pause regardless and wait (at most two, oldest dropped first and counted in `dropped`). On a phone that cannot keep up, a wake phrase can therefore be decoded up to about two decodes late, or dropped under sustained overload; `dropped` and decode times in the debug log show whether that happens. The desktop shares the change (its wake tests pass).
  - **Memory and size.** On the host, a spotter-only engine added 72.5 MiB of resident memory and a full engine 84.9 MiB (its own spotter plus the backup). A release arm64 Android build grows by 2.5 MB of native code (1.2 MB in the core library, 1.3 MB for `libc++_shared.so`) plus the 32 MB model, which is stored uncompressed in the APK and copied once to app storage.
  - Spotter-only recall is CPU-sensitive (the x86_64 CI runner missed one clip); the backup covers it offline. On iOS the sherpa library is embedded as `SherpaOnnxC.framework`, the form sherpa-onnx ships; App Store packaging of it is untested.
- **W2 / W2-A, long hands-free sessions:** behaviour through lock, Doze and OEM battery managers on real devices; battery drain per hour; App Review and Play review of a long user-started session.
- **W3–W5:** starting from an Action button, Control, Siri, widget or tile while suspended or after a force-quit; pre-emption by calls and assistants on hardware.
- **Keys:** the phone's link identity (an Ed25519 key) is created when the user starts pairing and kept this-device-only: in the Keychain on iOS (readable after first unlock, no access control, so no prompt), and on Android in no-backup files sealed by an AES-GCM key held in the Keystore (no user authentication). It is not hardware-bound: the 32 bytes pass through app memory when stored and restored. If the desktop removes the phone, the core reports it unpaired and the apps delete the identity, record and step-up key. On Android, files that cannot be unsealed are replaced the next time the user pairs, rather than blocking pairing.
- **Step-up and attestation:** the step-up key is set up from the sensitive-actions screen, not at pairing. The desktop issues a single-use enrolment challenge (5 min) and verifies platform evidence itself (`crates/notdot-link/src/attest`); nothing the phone says about its hardware is trusted, and an unconfigured desktop accepts nothing. Each sensitive action then needs a live owner grant at the desktop, a fresh 60 s challenge bound to the operation, and a biometric signature; setting up a new key ends the grant. Before every challenge and action the enrolment is rechecked against the current policy and Google's latest status list: a key whose chain was revoked later, whose app or signer is no longer allowed, or whose list has gone stale is forgotten, and the phone is told why. If the reply to set-up is lost, the phone keeps the new key pending and settles it from the key fingerprint the computer reports.
  - **Android:** the key (P-256, StrongBox first, strong biometric per signature, invalidated by new enrolment) is created with the challenge, and its Keystore attestation chain is the evidence. The desktop requires Google's root (pinned keys from `android.googleapis.com/attestation/root`), every certificate current and off Google's status list (fetched by the desktop, at most 48 h old), TEE or StrongBox for both levels, the exact key properties, a locked bootloader with verified boot, and an allowed package and signing certificate. The experimental desktop build (`cargo run -p notdot --features phones`) now runs the link over the real profile stores, saves the trusted-app policy, and fetches the official status list over HTTPS. a device whose factory certificates have expired is refused; chains signed with algorithms other than RSA and ECDSA are refused.
  - **iOS: what is and is not attested.** Apple offers no attestation for an arbitrary Secure Enclave key. The step-up key is a Secure Enclave key (biometryCurrentSet). App Attest attests a different key, held by `DCAppAttestService`, as belonging to a genuine instance of this app on Apple hardware. The app binds the step-up public key into the App Attest client data, and every action carries both the step-up signature and an App Attest assertion (counter must rise). So the desktop knows the genuine app vouched for the step-up key; that the key is in the Secure Enclave behind biometrics is the app's behaviour, not an Apple attestation. The desktop records this as "app attested".
  - **iOS blocker (owner action and payment):** App Attest needs the `com.apple.developer.devicecheck.appattest-environment` entitlement on an App ID registered by an Apple Developer Program team, which is not authorised. Until then every iPhone build reports App Attest unavailable and sensitive actions stay off. After enrolment: add the entitlement, put the team ID and bundle ID in the desktop policy, and record the `apple_validation_category_01` value a TestFlight build reports (Apple documents only `1` in its sample) before accepting it. Apple's receipt (fraud metric) is stored but not checked: that needs server-to-server access to Apple.
  - **Not proven on hardware:** key creation in StrongBox, TEE or Secure Enclave; the biometric prompt; a genuine attestation accepted by a desktop; App Attest attestation and assertions on an iPhone; invalidation after a new enrolment. The verifiers are tested on genuine platform data from Apple and Google, but not on evidence from the owner's own phones.
- **Personal relay:** [the self-hosting package](../deploy/relay/SELF-HOST.md) is available on this branch. Physical mobile-data handoff remains a device check.

## iOS: two lifetimes, kept separate

- **Audio session.** With the `audio` background mode, recording with `record`/`playAndRecord` continues when the app moves to the background, for example when the screen locks. Apple documents no time limit for this.
- **Live Activity.** It can be active for up to eight hours, and then the system ends it. It may stay on the Lock Screen for up to four more hours.
- **AudioRecordingIntent** (iOS 18). Apple says the app must start a Live Activity when recording begins and keep it active while recording, and that recording stops if no Live Activity is started. Apple does not say what happens to the recording when the Live Activity reaches its limit.
- **notdot's rule.** A hands-free session is tied to its visible Live Activity. When that ends, for any reason, the session ends. The eight-hour maximum is therefore a product rule derived from the Live Activity limit, not an audio-session limit. Whether recording would continue past a Live Activity's end is undocumented and untested; it is not relied on.

## Real-device test plans (nothing sent or enrolled yet)

**Android: Motorola phone on Android 14 (owner's device)**
1. Enable developer options and USB debugging; connect; check `adb devices`.
2. Build with `mobile/android/scripts/build-core.sh debug && ./gradlew :app:assembleDebug :app:assembleDebugAndroidTest`. It is debug-signed with the local debug key, so no Play account is needed.
3. Install both APKs with `adb install -r -t`. Run the instrumented tests as above. The silent tests need no audio.
4. Audible and acoustic checks wait until the owner lifts the night-time restriction, and need the owner present: wake from across a room, during playback and with media playing; session through screen-off and Doze (1 h and 8 h); Motorola battery settings; a call during a session; reboot or force-stop recovery with one tap. Record drain per hour.
5. Wake measurements (W1): start a session with the debug `notdotAutoStart` extra after `adb shell pm grant dev.notdot.mobile.prototype android.permission.RECORD_AUDIO`, then read `adb logcat -s notdot.voice`. Once a second it logs input level and the backup's state, decode count, wakes, failures and decode time (never audio or text). Compare `decode_ms_max` with the 3 s budget and decode time per minute with the host's 6.6 s; repeat with `-PnotdotWhisper=false` for the spotter alone.
6. Step-up and attestation (silent; needs the owner's fingerprint): with a screen lock and fingerprint set up and the phone online once (attestation certificates come from Google), run `desktop_sim` with `NOTDOT_SIM_ANDROID_APP=dev.notdot.mobile.prototype:<debug signing certificate SHA-256>` and `NOTDOT_SIM_STATUS_LIST=<freshly fetched status list>` (values from the local machine, never committed), pair, then use "Sensitive actions" → "Set up sensitive actions". Expect the desktop log to show `android_strong_box` or `android_trusted_environment`, not `test_only`. Unlike the emulators, a retail phone's chain should verify; if it is refused, the reason is in the app. Then rerun `desktop_sim` with `NOTDOT_SIM_GRANT_MINUTES=10` as well (it stands in for the owner's grant), set up again, and use "Erase assistant memories": cancel once (expect "Cancelled"), then confirm with the fingerprint (expect "Erased 0 memories" and the desktop log unchanged otherwise). Finally add a new fingerprint in Settings and try again: expect a request to set up again.
7. Android 14 specifics to check: the `microphone` foreground service starts only from the visible app or the notification; `FOREGROUND_SERVICE_MICROPHONE` and `RECORD_AUDIO` are required; `BOOT_COMPLETED` cannot start it.

**iOS: external TestFlight (a colleague's iPhone)**
- Needs: access to the existing Apple Developer team, an App Store Connect record, signing for the app and the widget extension, and a beta description with review information. The first external build of a version goes through Beta App Review. Builds expire after 90 days. Testers join by email invitation or public link, up to 10,000 per app.
- Plan, once approved: the owner enrols, then archives a Release build with the wake library embedded, uploads it, and invites one named tester by email (no public link). The tester runs a short silent checklist first (pairing, orb, Live Activity Stop), then the audible checks with the owner present.
- Step-up on that iPhone, after the App Attest entitlement is added: set up sensitive actions against `desktop_sim` with `NOTDOT_SIM_APPLE_APP=<team id>.<bundle id>` and the category the build reports (`NOTDOT_SIM_APPLE_CATEGORIES`; add `NOTDOT_SIM_APPLE_DEVELOPMENT=1` for an Xcode-installed build, which uses the development environment); expect `apple_app_attested`. Then erase once with Face ID, cancel once, and check a second erase advances the assertion counter (a replay is refused).
- Until then, iOS evidence is simulator-only.

## Native dependency note: libc and iOS

libc 0.2.190 stopped exposing `net/route.h` constants and `in6_ifreq` on iOS, but iroh's `netwatch` and `netdev` still use them there, so the mobile core does not compile for iOS with the desktop's libc 0.2.191. `mobile/rust` builds the app library with libc 0.2.189. `scripts/check_mobile_lock.py` (run in CI) fails if any other locked package differs from the desktop lock. Remove the split once libc or iroh fixes iOS.


### Real desktop integration checks

Build the experimental desktop with `cargo run -p notdot --features phones`. It is opt-in on this draft branch, not enabled in packaged desktop releases. Use App → Phones to turn on phone connections and show a pairing QR code. In notdot on your phone, open Linked computer and choose Scan QR code. When the request appears on the desktop, compare the codes shown on both devices, then approve the request. A paste option is available for pairing without a camera. This section also manages per-person access, trusted apps, certificate checks and time-limited permissions. See [Phones settings](../docs/settings.md#phones-experimental-mobile-builds) for supported operations and limits.

The phone orb follows the linked computer’s colour. The phone remembers the last colour it received, so it can use it offline. The short launch screen uses the bundled orb artwork.

`cargo test -p notdot --features phones --release phones:: -- --test-threads=1` exercises the actual desktop handlers and real profile stores over loopback QUIC: private notes, restart-safe retries, member refusal, policy persistence, malformed/newer-file protection, revocation, attestation, owner grant and one-time memory erasure. Synthetic roots are dev dependencies and test-only adapters, not physical attestation evidence. A retry after erasure must preserve a newly saved memory. HTTP fixtures cover redirects, bad formats, excessive size, timeouts, cache retention and backoff. Run the ignored `live_google_list_uses_the_production_tls_client_and_survives_restart` test explicitly to verify the official HTTPS endpoint without any paid service.

The desktop's default build does not include the phone transport dependency graph. The `phones` feature needs its own expanded third-party notice inventory before distributing an installer with it enabled. CI exercises the feature on the native desktop runners; testing does not enable it in release packaging.

### Apple provisioning still needed

The existing GitHub secrets configure desktop signing and notarisation; secret values cannot be read back. No iOS provisioning profile was found in the local profile directories. An existing Apple Developer membership can be reused. Device builds need the selected team, unique iOS app and widget IDs, an App Attest-capable app profile, and an iOS development signing identity; TestFlight later needs distribution signing and an App Store Connect app. Supply credentials through local Xcode or the intended CI secrets, never source control. No additional membership purchase is required if the existing team supports these capabilities. Physical iPhone assertions, biometric prompts and the build's actual App Attest validation category remain device checks.


### Physical Android findings

A retail Android 14 phone exposed two issues that simulator tests did not: granting microphone permission after first launch did not update the cached session policy, and a detected wake did not switch the Android orb to its listening animation. Permission restoration now has a shared Rust regression test for both platforms; Android applies the visual cue and shows when its detector is still preparing. App permissions can be reopened from Linked computer. Android uses the existing desktop logomark as its adaptive launcher icon.

The same device's packaged-model corpus missed quiet speech with two or four decoder threads. Six bounded Android decoder threads accepted all six positive cases and rejected all six negative cases, but one unrelated-speech decode still exceeded the unchanged three-second budget. The zero-failure performance assertion remains failing on that phone; this is not a full wake-acceptance pass. Three subsequent live wake detections had no decoder errors, with 2.46-2.71 seconds of decode work each. Battery use, thermal behaviour, extended false-wake rates and lock/Doze behaviour still need device checks. Desktop and iOS decoder thread limits are unchanged.

### Android native wake experiment

An opt-in Android 13+ adapter uses the phone's on-device recogniser, with no speech-service key or Whisper fallback. Its cancellation and startup tests pass, but physical-phone tests still show missed wakes and false activations. It is **not enabled by default**. See [Android wake validation](docs/ANDROID-WAKE-VALIDATION.md) for results, limits and reproduction steps.
