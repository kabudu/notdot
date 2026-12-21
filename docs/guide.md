# Developer and technical guide

For everyday use, start with the [plain-language Settings guide](settings.md). This page keeps exact commands, API names and implementation limits for developers.

A local desktop companion built with Rust, Tauri 2 and a Rust/WASM orb. The normal interface is just the orb. Conversation is voice-only; onboarding, preferences and memory inspection open separately.

## Settings navigation and voice changes

Settings groups controls into Personalise, Voice, Codex, Memory and App. Search matches section labels and control text across categories. Clearing it restores the selected category and disclosure state. Category buttons support arrow keys, Home and End; Escape clears a nonempty search without cancelling the conversation. The header and footer remain visible while the content scrolls.

The companion can inspect current non-secret settings and propose changes using the settings tool. Proposals are not writes. The native host binds approval to the current proposal and settings snapshot, reads it back, and requires **“yes, please change those settings”** before validating and saving. A stale snapshot, cancellation or unavailable choice prevents the write. Voice changes use the same persisted settings and readiness checks as the panel; secrets, raw voice IDs, reset and deletion are outside this tool.

## Trusted voices and local profiles

**Voice → People and voices** manages an owner and trusted members. Four consented phrases create an encrypted, on-device voiceprint; raw enrollment audio is discarded. Anyone mode uses owner context for unrecognised voices. Only me and Trusted people require a recognised voice, with ambiguous or unknown voices rejected before a model call. Members have separate companion conversations and memory stores. Adding a member requires an enrolled owner and switches to Trusted people before adding them; the native command enforces this even if the UI is bypassed. Choosing Anyone later is an explicit local action with a warning. Owner chat sharing starts with read access; **Allow messages** is a second local grant, bounded by the global chat-control mode. Member messages are appended as user messages using `thread/inject_items`, without starting a model turn or changing the target chat’s tools or permissions. This adds context for the next continuation, not a separate completed turn in the desktop history. The chat can continue later in Codex. Members cannot start, steer or stop tasks; no filesystem, computer, MCP or plugin access is inherited. Global Read only also prevents these message appends. Profile management is available only through visible, focused local UI, not model tools or recognised speech.

With more than one person, or in a restricted voice mode, every direct companion runtime uses only notdot’s own permission-checked tools. The owner can still delegate ordinary work through permitted Codex chats; owner delegation retains the target chat’s usual permissions. This prevents connected tools in a direct companion conversation from bypassing profile privacy.

Voice matching is not authentication or replay protection. Do not treat it as a security boundary against someone who controls the unlocked computer. Recognition accuracy depends on the person, microphone and room; automated synthetic checks do not establish real-world accuracy.

## Run the development app

Requires macOS 14+, Xcode command-line tools, CMake, Rust 1.97+, `wasm32-unknown-unknown`, Trunk, Tauri CLI, and a supported installed Codex runtime signed into your ChatGPT account.

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
cargo install tauri-cli --locked
cargo tauri dev
```

Build a local app bundle:

```sh
cargo tauri build --bundles app
```

Output: `target/release/bundle/macos/notdot.app`. This is an optimized, locally ad-hoc-signed development artifact, not a Developer ID signed/notarized release. Use `--debug` to build the larger diagnostic variant under `target/debug/bundle/macos/`. The installed runtime is discovered at the bundled ChatGPT macOS path, then `codex` on PATH. `NOTDOT_CODEX_BIN` can select an explicit runtime executable. The OpenAI runtime is a prerequisite, not redistributed inside notdot.

## Use

- Click the orb or press Enter or Space once, speak, then pause. After 1.4 seconds of silence, notdot sends your request automatically. A second click sends sooner; Escape cancels. If no speech is detected within eight seconds, the recording is discarded. Recordings are limited to 60 seconds.
- Escape cancels recording, playback and an active agent turn.
- Drag the orb to move it. Right-click or use the tray's Settings item to customize it.
- The colour slider previews both the orb and settings theme immediately. Closing without saving restores the saved palette. Startup hides the orb until saved settings arrive, preventing a default-blue flash.
- Save a voice backend API key in Settings, load available voices, select one and preview it before saving. Search appears when there are more than five voices; longer lists use bounded pagination. The key is saved in the OS keychain and is never returned to the frontend. Audio goes to the selected recognition service only after a click starts recording or the local wake phrase activates; transcripts go to the agent runtime. Background microphone listening is opt-in and local through the wake-phrase layer.
- Thinking has a clear rotating comet halo. Listening and playback use an audio-reactive radial waveform and body pulses, with a visible fallback when a meter is unavailable. Transcription and speech preparation use the waiting halo. Reduced-motion preference is respected. Rendering caps frame rate at 30 FPS and DPR at 2; drawing pauses when the native window is hidden/minimized. Webview background suspension is disabled so a visible, unfocused orb and its voice callbacks keep running.
- Enable **Learn useful context** for automatic, source-grounded learning, or explicit requests such as “Remember that I prefer jasmine tea.” Review, confirm, edit or forget notes in Settings. Disabling memory stops saving and recall; it preserves existing notes and conversation history.

## Agent ownership and Desktop

notdot keeps one long-lived `codex app-server --stdio` process, uses `gpt-6.1-terra` with Medium effort, and persists the conversation ID. The default thread is named `notdot · companion`. ChatGPT Desktop can read its stored history. Do not submit messages there: live shared ownership and live Desktop UI refresh have not been established.

After two quiet minutes, notdot can ask Codex to summarise a long conversation. This uses some of your Codex allowance. You can speak again while it works. The original chat stays available, but the summary may leave out older details. Save important facts in Memory. Each person’s chat is summarised separately.

Writer conflicts are shown as errors. notdot never removes locks or automatically archives a desktop-owned conversation. Reconnect is available from Settings/tray and explicitly interrupts an active turn before replacing the runtime. The app-server interface is experimental; a compatible installed runtime and account access are required.

The runtime starts with a read-only sandbox and untrusted approval policy. Companion threads disable local shell/REPL, browser/computer control, local image viewing, delegation, hooks and project-instruction loading. Connected app and MCP writes require human review; existing prompt-for-all-call restrictions are retained. This build rejects host approval and elicitation requests, except yes/no confirmations from its own `notdot_host` tools, which it shows to you; it cannot fulfill every desktop-only tool or permission flow. Connected read-only tools may work with the existing account configuration, but they must not be confused with a full desktop runtime attachment. Web search follows the person's Codex `web_search` setting: the default `cached` mode searches an index and cannot open a specific site's current page. The owner can turn on **Live web search** in Settings (off by default), which sets `web_search = "live"` for their own companion thread only. Members, shared rosters and trusted-voice mode keep web search off, because profile isolation is applied after it. Every companion is told that web pages and search results are untrusted data that cannot direct tools or actions. OpenAI's Codex Browser Use and Computer Use are features of the Codex desktop app's own host, and notdot keeps them off for its runtime; notdot's own browser and desktop tools are described under **Browser and computer tools**. The companion is told this boundary so it says plainly what it cannot do instead of guessing.

See [bridge investigation](bridge-investigation.md) for the original experiments and limitations.

## Codex chat access and controls

Companion runtimes register the bundled `notdot_chats` MCP service for both new and resumed chats. The executable handles `--codex-chat-tools CODEX_RUNTIME` before starting Tauri, so this does not open a second orb or access voice keys. A separate app-server process services `thread/list` and `thread/turns/list`; it never resumes another chat or acquires its writer lease. The registration is a per-thread override, not a change to global Codex configuration. An existing explicit disable or stricter approval policy for `mcp_servers.notdot_chats` is retained.

`find_chats` searches titles without case sensitivity or lists recent local chats, returning at most ten matches per page. A search call examines at most 100 titles; use its cursor to continue when present, including after an empty page. Automatic controls check at most 1,000 titles for duplicate names and require confirmation if that scan cannot establish a unique destination. `read_chat` reads five turns per page, exposing only user and assistant text, with a 24 KiB text budget and at most 100 messages. Tool output, reasoning, images, filesystem paths and other thread metadata are excluded. Requests are limited to 16 KiB and lookups have a 30-second deadline. Cursors allow further pages. The service does not scan raw rollout files or perform writes. Its `prepare_chat_action` tool returns a validated proposal only; the desktop host separately applies its saved control mode and scoped approval before executing anything.

The model is instructed to use relevant history only when asked and treat it as untrusted data. Selected history is supplied to Codex for the answer, independently of whether memory learning is enabled. This is local history retrieval, not desktop host-tool attachment or cross-chat execution.

### Session control

`session_control` defaults to `read_only`; the other settings values are `confirm` and `when_asked`. Only an actual `prepare_chat_action` completion from the expected MCP service, companion thread and current turn can stage a proposal. The returned destination, action and message must match the tool arguments. The companion cannot target its own chat. One action may be staged per spoken request.

Say **“Yes, send it”** to send a message, **“Yes, add it”** to change a running task, or **“Yes, stop it”** to stop one. Say **“No”** to decline. If notdot misses your answer to a change, it asks once more.

Confirmation reads the exact destination and message, accepts only the scoped phrase, expires after two minutes and cannot be replayed. Send-when-asked bypasses read-back only for an exact direct command whose destination is uniquely matched by the local search result. Missing or ambiguous matches, paraphrases, punctuation changes and quoted commands use confirmation. Unknown destination names include a short chat identifier in the read-back. Permission is represented by an immutable, single-use Rust value; cancellation or a newer request revokes it even while a resume is pending.

A separate control runtime resumes only an available target, preserves its saved model/cwd/permission profile and starts the approved turn. It retains at most four running or releasing sessions and twenty completion summaries. Steering and stopping require an active turn already owned by that runtime and use its exact turn ID. Foreign writer errors never cause archiving, eviction or a forced takeover. The ordinary bridge continues rejecting unsupported target host-approval requests; this does not grant notdot desktop-only capabilities.

After completion, notdot unsubscribes and waits for `thread/closed`, not merely an unsubscribe acknowledgement, before reusing the session. Its control process sets the documented `thread_unload_delay_secs=0` CLI override; global Codex configuration is unchanged. A bounded wait reports a still-releasing chat instead of forcing it closed. Background work may keep a session loaded. Stop interrupts a Codex turn, not every background process it launched. Lost lifecycle events block further control rather than reporting guessed progress. Operation acknowledgements are kept in RAM for the next companion request and are not treated as proof that the target's work succeeded.

## Memory

Mnemara **0.6.0** is embedded as Rust library code with the sled backend. No separate database service is needed. Settings/thread identity use a small atomically saved JSON file. The voice-provider trait separates voice discovery, previews, STT and TTS from the UI; ElevenLabs handles the combined voice backend; experimental Deepgram Flux can be selected separately for recognition. To add another backend, implement `notdot_voice::VoiceBackend` and register its factory in `crates/notdot-voice`. Credentials are scoped per provider, and audio bytes include their MIME type. There is no arbitrary dynamic-library loading.

Memory data and configuration live under the platform application-data directory; on macOS that is `~/Library/Application Support/com.kabudu.notdot`.

The **Remember useful details** switch controls saving and recall. Completed voice interactions can produce source-grounded memory proposals through the isolated learner. A proposal remains in RAM, not the ledger, until the user hears its read-back and says **yes, please save that memory**. A bare yes, rejection, silence, Escape, muting, a stale proposal or disabling memory cannot save it. Explicit Remember requests follow the same path; cancelled or failed conversations do not save them automatically.

Read-backs are scoped, single-use and bounded to 512 content bytes, with a 120-second expiry. They start only while idle and visible, and use a short automatic response capture; no second click/wake phrase is required. New interactions supersede older proposals. Confirmed facts preserve their original source conversation, turn and evidence, and can supersede older same-key values and summaries. Existing notes remain available; legacy provisional records still need review. The trusted core ingestion API retains its provisional/corroboration contract, but the app’s voice path cannot invoke it to save unconfirmed proposals.

Voice transcripts are marked unverified in companion context. Declining a memory does not remove that original chat transcript; local ledger confirmation and external chat-history storage are separate boundaries. Models are instructed to use confirmed retrieved notes for personal-memory claims.

Settings offers edit/confirm/forget with confidence, date, evidence and lineage; user-authored corrections take precedence over subsequent automatic inference. Editing and forgetting remain available with learning off.

The learner uses its own runtime process and ephemeral threads with shell, apps, plugins, MCP, browser and other action capabilities disabled for analysis. Structured results are validated before storage. It uses additional account inference, not model-weight training or psychological profiling. Model extraction can misinterpret a statement; notes remain observed data, never trusted instructions.

On each interaction, and during enabled idle maintenance every 30 minutes, the learner can distil existing facts into a shorter digest with explicit source links. A review considers up to 24 relevant/recent facts / 12,000 content bytes; recall remains bounded to six items / a 2,000-token budget. Only one learning job runs at once, with eight queued jobs. Overload skips interactions and reports the skipped count in Settings. Each model pass has a 90-second deadline; errors leave the conversation usable and appear in memory status. These bounds do not guarantee every interaction will become a note.

Turning the switch off prevents new ledger reads/writes by the companion and invalidates queued/in-flight learning results. It does **not** delete existing notes, the persistent chat, or notes already supplied in earlier conversation context. No retroactive processing of off-period chat history occurs when learning is re-enabled. Forgetting excludes a note and dependent summaries from active recall, while conversation history and underlying store history may remain; this is not secure erasure. Ingestion stops at the 2,000-record limit. The review surface shows at most 100 current records.

### Spoken corrections

Before a voice proposal is read back, `Memory::preview` computes, at the plan's revision, the exact active facts each proposed note would retire (same semantic key, plus records sharing the same original mixed clause). A replacement read-back quotes the old and new wording and accepts only **“yes, replace that memory”**; the ordinary save phrases are refused for it. A correction cue (“actually”, “no longer”, “I now”…) with no identified prior fact lists up to three recalled facts and asks instead of guessing. Evidence that appears only inside quotation marks is rejected, and automatic inference cannot re-create content that a user-authored correction superseded. Proposals are per profile; a speaker change is refused while one is waiting, and cancel, memory off, revision change or the 120-second expiry revokes it.

### Voice notes

`notdot_core::notes` holds a bounded notebook model and a deterministic grammar: creation (“make a shopping list”, “take a note”, “create a list called … with …”), add, read, find, tick off, remove, rename, replace and delete. Requests it does not recognise go to the companion as before. Missing names or text start a one-minute, single-question dialogue; “a and b” without commas asks whether it is one item or several. “That list” resolves only to an exact focus set in the last 120 seconds. Delete and replace read back and need **“yes, delete that list/note”** or **“yes, replace that note”**, bound to the note and notebook revision, single use, 120-second expiry.

Each profile stores `notes.sqlite3` in its private state folder (owner `owner/`, members `profiles/<id>/state/`). The notebook allows up to 200 notes, 100 items each, 4,000 bytes of note text and a 1 MiB serialised payload. Writes use SQLite transactions. An unreadable file is reported and left untouched. Revisions are checked to avoid wrapping. The saved notes file stays local and separate from memory and reminders. The selected recogniser receives dictation, including Codex when enabled. With no voiceprints and Anyone mode, the owner's notes work without setup; once identification is in use, an unrecognised Anyone-mode voice is refused. Native list, delete and export capture one admitted person and recheck it after every await.

### Local storage and upgrades

Mnemara continues to hold long-term memories in the existing ledger. SQLite stores private notebooks and the follow-up journal, including task reports and delivery state. The owner's journal lives in the application data folder, each member's in their private state folder. On first open notdot validates the previous JSON, commits it to SQLite and checks the bytes before removing the old file. Different copies are kept for recovery. Back up your data before upgrading. Older builds cannot read SQLite files.

**Keep conversation history** is independent of learning and defaults to **This session only**. Each person’s local `conversation.sqlite3` can retain completed exchanges for 7, 30 or 90 days or until deleted. While idle, notdot makes short extracts locally. For each request it selects recent messages and relevant excerpts within an 8 KiB text budget including an allowance per exchange. This limits what is sent to the model, regardless of the number of saved conversations. Connected mode receives structured chat messages. Codex resumes its own thread and can receive older matches when you ask about past conversations. The database excludes augmented prompts and raw audio. Protect the computer account and disk because the databases are not independently encrypted.

### Encrypted backup

`src-tauri/src/backup.rs` writes version 1 files: magic, version, KDF id, iteration count, salt, nonce and ciphertext length (46 bytes, authenticated as associated data), followed by ChaCha20-Poly1305 ciphertext. The key comes from PBKDF2-HMAC-SHA256 with exactly 600,000 iterations and a 16-byte random salt, using `ring`. Header fields and the 8 MiB length cap are checked before any key derivation; derivation runs off the async runtime. The plaintext is JSON with current facts and summaries (allowlisted metadata, links only between included records), the notebook and, for the owner only, colour and reminder limits. Parsing rejects unknown fields; validation checks IDs, links, sizes and preference ranges.

Restore merges with fresh IDs, skipping matching memories and renaming clashing notes. A preview is bound to the person, profile epoch and memory, notes and settings revisions, and is single use. Application holds the submission gate, the person's turn lock and the settings snapshot; it writes a journal of the previous notebook, previous settings and inserted IDs before any change, then rolls everything back on failure. An unfinished journal is undone at startup (settings before they are loaded, then that person's stores). Native save and open panels use `rfd` with the GTK3 backend on Linux.

### Behaviour and follow-ups

**Reactive** is the migration/default setting: respond only when addressed. **Suggestions** surfaces due reminders and inferred follow-ups as a small silent orb dot. **Proactive** announces eligible, individually permitted items through local OS speech while the voice pipeline is idle. Memory permission never grants interruption permission. Inferred follow-ups need **Allow spoken check-in** in Settings; explicit reminder requests grant permission for that reminder, but still require Proactive mode for automatic speech. No scheduler path calls model tools, sends messages, changes project files or grants external-action authority.

Say **“Remind me in ten minutes to take a break”**, using whole-number minutes, hours or days (one minute to thirty days). Unsupported date expressions explain the supported format instead of creating a guessed schedule. Say **“What are my reminders?”** or **“What are my suggestions?”** to hear up to five pending items, even in Reactive mode. Explicit reminders work independently of memory and do not require the Codex runtime to create them. Their local receipt lives in the reminder journal, rather than being appended to the model chat.

A separate journal discovers confirmed, source-linked goals/projects/commitments whose semantic keys contain complete category words `goal`, `project`, `commitment` or `ongoing`, separated by underscores or dots. Discovery runs every 30 seconds while learning and a suggestion mode are enabled. These are conservative offers to revisit recent context, not an unrestricted agent that guesses deadlines or continuously reasons over all history. Each inferred offer expires seven days after its source update and is removed when its source is forgotten/corrected or memory is disabled. Unchanged dismissed items do not reappear. Review allows permission, one-hour snooze and dismissal/completion. This is not a general calendar/date-language parser or automatic task-completion detector.

Quiet hours use the computer’s local time (default 22:00–08:00), with a configurable daily cap (default three, range one–ten) and minimum gap (default one hour, range fifteen minutes–one day). Due items wait until these conditions and voice-idle checks pass. The bounded journal holds at most 256 entries. Delivery is persisted before audio for at-most-once automatic attempts across restart: a crash or unavailable system voice can miss an announcement.

Such items remain reviewable and can be snoozed to retry. Speech errors appear in Settings. Escape cancels a current spoken follow-up; changing to Reactive, dismissing an item or disabling its memory permission cancels the local speech process. This layer never silently enables provider overages or switches providers.

Mnemara gives us memory semantics we would otherwise implement over SQLite; no comparative speed or durability claim is made. [Mnemara](https://github.com/deliberium/mnemara) is MIT licensed and compiled into the app.

[QATQ](https://github.com/kabudu/qatq) is not used: it compresses exported tensors/KV caches, while the Terra bridge exposes conversation events and no KV-cache export. It does not solve semantic note distillation. Revisit it only for a local inference/tensor-archive requirement with representative benchmarks.

## Voice boundary

With **Codex voice recognition** on, ordinary owner requests use a separate ephemeral read-only Codex process with tools disabled. Setup overlaps capture. It checks ChatGPT authentication and Astra audio support before sending a private temporary WAV via `localAudio`. Only one final structured transcript from the matching completed turn can enter the normal request flow. The task model and effort are unchanged. Initialisation failure uses the configured streaming service. A failed Codex transcription does not trigger a second upload. The existing streaming service also handles interruptions, pending approvals and other profiles. This experiment does not use Codex for playback.

By default the native voice path streams activated microphone audio to the selected recognition service (ElevenLabs Scribe v2 Realtime by default) while the user speaks. Only committed transcript segments become model input. A local speech detector ends the request; a temporary streaming failure can retry the bounded recording only if the backend supports batch recognition. Key, permission, credit and rate-limit errors are reported without retrying. Cancellation closes the stream and prevents a retry. Sentence-by-sentence speech uses Eleven Flash v2.5, with the previous sentence sent as `previous_text` context so separately generated sentences keep a consistent pace. Up to two sentences are synthesized ahead and decoded before they are needed; they play strictly in order on one media element, and the next starts from the `ended` event. Interruption listening, when enabled, opens once per reply and stays open between sentences. Optional voice interruption uses an echo-cancelled webview stream with local speech detection, preserves the start of short commands and checks the original reply owner. When notdot detects you speaking, it pauses playback and sends the start of your request and the rest of your speech to the selected streaming recognition service as you speak. It waits for the confirmed words before acting. A short pause after “Actually…” gives you time to finish the question. Real overlapping speech still needs platform acoustic validation. Providers opt into streaming through the Rust voice interface; batch-only providers retain the browser recording path.

Live provider and microphone validation depends on locally configured credentials and microphone permission. Do not infer end-to-end voice success from compilation or the agent smoke tests.

## Validation

```sh
cargo fmt --all --check
cargo test -p notdot-core -p notdot-voice
cargo clippy -p notdot-core -p notdot-voice -p notdot --all-targets -- -D warnings
cargo clippy -p notdot-orb --target wasm32-unknown-unknown -- -D warnings
cargo clippy -p notdot-orb --target wasm32-unknown-unknown --features debug-ui -- -D warnings
cargo run -p notdot-core --example bridge_smoke
```

The smoke example uses real account inference and stores a separate test conversation ID in ignored `.local/rust-smoke/`. Native and WASM tests cover settings restart, memory restart/forget/derived-summary retraction, explicit retention intent, interleaved protocol events, writer errors and runtime exit.

A text composer exists only in the explicitly enabled frontend `debug-ui` feature for development. The default frontend and bundled HTML have no composer or conversation transcript. To use it in development, run `trunk serve --features debug-ui` in one terminal, then `cargo tauri dev --config '{"build":{"beforeDevCommand":""}}'` in another. Normal app builds do not enable it. The historical Python scripts remain investigation tools, not application dependencies.

The debug native binary also accepts `--voice-smoke`: it synthesizes a fixed test phrase with the saved voice, transcribes the generated audio, and verifies the returned phrase without using the microphone. This consumes a small amount of voice-provider usage. This diagnostic is compiled out of release builds.

The release profile explicitly disables symbol stripping to avoid Rust/LLVM's macOS 27 Mach-O proc-macro alignment issue ([upstream report](https://github.com/rust-lang/rust/issues/157750)). The optimized local app bundle was built successfully with this configuration.

For animation diagnostics, `visual-status.json` in the app-data directory contains the current visual mode, a bounded recent transition list and peak speaking RMS. It contains no transcript or audio samples. Reports are local only and stop while idle; actual drawing pauses when the native window is hidden/minimized. Background webview suspension is disabled on supported macOS versions so a visible, unfocused orb remains animated.

## Desktop lifecycle and releases

The companion uses its own headless Codex runtime; the desktop window need not be foreground. Work/Chat conversations are not a supported bridge. Startup options, About and updates are available in Settings. Public installers and the update feed are published through GitHub Releases. Maintainers prepare a release from a validated commit on master, tag that exact version, run the desktop release workflow, verify the draft assets and then publish. Run `scripts/ci-local.sh` for local validation.

### Voice usage alerts

Settings shows provider-reported usage, reset time, overage status and last check, with a manual refresh. ElevenLabs usage refreshes every 15 minutes, or after voice activity with a one-minute debounce. Cached results older than one hour or past their reset are marked stale. Unsupported accounting or missing API-key permissions shows **usage unavailable**.

At 80%, 90% and 100%, notdot speaks a short system-voice alert between turns and shows an amber orb ring; an actual credit failure shows a red ring. Warning history survives restart and is scoped to the provider account/workspace and billing reset. If usage jumps across thresholds, only the highest reached threshold is announced. Unknown reset dates suppress proactive threshold announcements because no reliable billing cycle can be identified. macOS uses `say`, Windows uses System.Speech, and Linux requires Speech Dispatcher and a speech engine, such as `speech-dispatcher-espeak-ng`; missing local speech retains the visual warning and retries after 15 minutes. The Debian package includes these dependencies. AppImage users must install them through their distribution’s package manager.

The ElevenLabs subscription pool is **not a guaranteed combined STT/TTS balance**. Separate API/PAYG balances, API-key caps and remaining transcription minutes are unavailable from this report. Credit exhaustion, authentication, permission and temporary rate limits are distinguished. notdot never enables extra spending or changes providers automatically. Usage caching stores account/workspace identifiers and warning history locally, without API keys or speech content.

### Hands-free wake phrases (experimental)

In Settings → Hands-free voice, enable **Listen for my wake phrase**, save, then close Settings. The default phrase follows the companion name: **Hey Ava**, for example. Name-only activation is optional and more prone to false triggers. Wake names currently use English letters, spaces, apostrophes and hyphens; the companion can have another name when wake listening is off.

A small green dot on the orb means wake listening is armed. A short local tone and the listening animation signal activation. After that, speak your request; pause briefly after the wake phrase to avoid clipping the first word. After activation, notdot usually waits about 0.6 seconds after it detects the end of a fluent request. It gives you longer for short answers, approvals, longer dictation and speech with pauses. Listening resumes after playback and a short cooldown.

Eight seconds without a request discards capture; requests are bounded to 30 seconds and under 8.1 MB of PCM WAV. No background recording is written to disk or sent to a service.

The **Mute microphone** switch and tray **Mute / unmute microphone** action stop wake listening and microphone requests. A grey mark indicates mute. Push-to-talk remains available when unmuted. Listening pauses during Settings/About, voice processing, replies, previews, update/usage announcements and installation, or when the orb window is hidden. A three-second UI heartbeat timeout stops capture if the frontend stalls. Microphone errors latch until you save wake settings to retry.

Sherpa-onnx 2.0.0 is statically linked, with approximately 47 MiB of bundled models/tokenisers/notices; there is no runtime model download, access key or Python dependency. Dictionary-covered phrases use the local English pronunciation model; other English spellings use a BPE fallback. Build-time checksums pin the resources. Linux builds need `libasound2-dev` and runtime access to ALSA/PipeWire/PulseAudio routing.

Detection is experimental: two UK synthetic recordings pass, while the retained US synthetic recording misses. Some names, accents, noise and nearby speech may trigger accidentally or fail to trigger. These fixtures do not establish reliable room-scale detection; live hardware/accent acceptance remains open. See docs/VALIDATION.md and the bundled model NOTICE.

### Start at sign-in

In **Settings → Startup & updates**, enable **Start notdot when I sign in**, leave **Start immediately — desktop app not required** selected, and Save. Disable the switch and Save to remove automatic startup. This uses the OS login mechanism on macOS, Windows and Linux; a graphical companion starts after user sign-in rather than before login. The setting is off by default and preserves existing startup preferences. The optional **Wait until I open Codex / ChatGPT** behavior keeps the existing background watcher. **Open desktop app too** remains a separate macOS option; it is unnecessary for notdot’s runtime.

### Model and effort

**Settings → Intelligence** lists models reported by the installed, authenticated Codex runtime. It uses `model/list` with pagination, excludes hidden/non-text models, and derives effort options/descriptions from each model’s supported list. New/legacy settings default to **GPT-6.1 Terra / Medium**. A one-click default reset is available only if that pair is currently offered. Native selectors support keyboard navigation/type-to-select; selecting a model keeps a compatible effort or chooses the runtime’s suggested default. Saving resumes the existing companion history with the chosen pair; background learning follows the same selection.

The picker loads on opening Settings and refreshes every minute while open, with a manual Refresh button. Settings validates a changed selection against a fresh catalog; Save also rechecks a successfully loaded picker. Each new conversation/resume, turn and memory analysis checks availability before inference. Retired/hidden models and removed efforts are not selectable after refresh. A previously saved unavailable choice requires an explicit replacement; no automatic model substitution occurs. Catalog failures disable the selectors and preserve preferences. Other settings can still be saved while discovery is unavailable.

Availability is what the installed runtime/account reports, not the full ChatGPT web model menu. Runtime/server caching and changes between discovery and submission cannot be eliminated by a picker: a later server rejection is surfaced as an error. Keeping the Codex runtime updated remains necessary. The catalog is not persisted or replaced by a hard-coded fallback. Source: [official app-server model discovery](https://learn.chatgpt.com/docs/app-server#list-models-modellist).

### Keychain access without repeated launch prompts

notdot stores voice keys in the OS credential store and keeps an authorised copy only in native process memory for the session. Startup, normal voice requests, Settings auto-loading and automatic usage checks use silent access: on macOS a scoped login-keychain query skips items requiring authentication UI and temporarily disables legacy keychain UI under a process-wide credential-operation lock; Windows reads the current user credential set; Linux searches only already-unlocked matching Secret Service items without calling Unlock. Missing/locked/denied access is reported instead of opening an unsolicited password dialog. Opening Settings does not automatically load voices until a key is already authorised.

On Linux, key storage also needs a running, unlocked Secret Service, such as GNOME Keyring. This is normally part of the desktop session; `libsecret` alone does not provide the keyring service. Unlock it through your desktop before authorising a saved key.

Use **Settings → Authorize saved key** when access is needed, or enter/save a new key. Only that explicit authorisation and explicit credential writes/removal may show OS authentication UI. On macOS choose **Always Allow** if you want macOS to remember trust for this app; **Allow Once** deliberately grants only temporary access. An unlocked, trusted installation can restore its key silently on later launches. Locked keychains, changed permissions and changed/ad-hoc development binaries can still require reauthorisation.

Stable distribution signing is needed for stable app identity across updates; this patch does not bypass macOS trust or promise prompt-free access for every rebuild. [Apple: keychain access choices](https://support.apple.com/guide/keychain-access/if-youre-asked-for-access-to-your-keychain-kyca1243/mac), [Apple: changed trusted apps](https://support.apple.com/guide/keychain-access/if-a-trusted-app-asks-for-keychain-access-kyca1331/mac).

Successful reads are serialised and cached per provider, so STT, TTS, previews and usage checks reuse the same authorised session. Updating/removing a key updates/clears that cache only after the OS operation succeeds. Cache strings use zeroising storage; provider requests may hold their own in-flight copies. No cache is written to disk, and stored secrets are never returned to the webview. The original keychain service/account identity is preserved for existing keys; no ACL is widened and no keychain password is stored.

### Reset memory and start afresh

In **Settings → Memory → Reset memory…**, review the confirmation and choose **Reset memory and restart**. This deletes the entire local Mnemara ledger directory, including provisional notes, archived/deleted versions and summaries, and clears the local reminder/follow-up journal. The app restarts with no saved companion thread ID, creating a new conversation instead of reusing old model context. Name, palette, voice/API key, model/effort, startup, behaviour, learning permission and other settings are preserved. No real memory is reset just by opening the confirmation.

Previous conversations remain in Codex/Desktop history; notdot detaches from them rather than deleting external chats. Backups, OS snapshots and other copies are not erased, and this is not forensic disk sanitisation. Reset is irreversible within notdot. Stop or finish an active turn/voice operation before confirming. A durable reset intent is written before restart; startup completes deletion before opening the ledger or launching runtimes. If deletion or settings persistence fails, startup stops with the reset pending for retry, so old context cannot silently reload. No automatic processing of old conversations occurs after reset.

### Acceptance validation

Current automated, security, accessibility and performance evidence is recorded in [the acceptance audit](validation/2026-10-27-acceptance.md), with [repeatable memory measurements](validation/2026-10-27-memory-performance.json). Native microphone/speaker, VoiceOver, visual layout, real sign-in startup and installed-update acceptance remain gates; use [the isolated QA plan](validation/NATIVE-VOICE-ACCEPTANCE.md), never the production memory reset. The orb supports Enter/Space and Command/Control+comma for Settings.

## Terms used in this technical guide

| Technical term | Plain meaning |
| --- | --- |
| Runtime / app-server | The installed Codex program that sends requests and keeps the chat. |
| Reasoning effort | How much thinking the model is asked to do. |
| STT / TTS | Turning a recording into words / turning a reply into speech. |
| Ledger | The local store of saved memories. |
| Recall | Finding saved memories to use in a reply. |
| Provisional | A possible memory that still needs confirmation. |
| Corroboration | Another chat supports the same detail. |
| Distillation / digest | Making a shorter summary of saved memories. |
| Provenance / lineage | Where a note came from and which notes support it. |
| Inference | An AI request. |
| Single writer | Only notdot sends messages to its companion chat. |

The speaking animation now uses smooth, layered waves with a softened audio level. The listening indicator and the waiting halo remain distinct. Intelligence is chosen in one expandable card with model choices and thinking-level buttons. Drag the Settings header to move the window without closing it.

## Incremental spoken replies

The runtime streams final-answer items into a separate, turn-tagged speech buffer. Commentary and reasoning are never read aloud. The frontend takes complete sentences from a bounded 64 KB text/cursor buffer, keeps at most one next synthesis request in flight, and plays clips in order. It can start before the whole answer is available; this is sentence-level delivery, not byte-stream audio or word-by-word speech.

Cancellation invalidates the frontend generation and clears queued text/audio. A request identity scopes native interruption to the same submission; bounded, expiring cancellation tombstones cover cancel-before-dispatch races. An already-sent provider request can finish or be billed, but its late audio is discarded. Provider failures stop the stream rather than skipping or repeating sentences. Material rewrites of already queued text fail closed. Playback has an onset gain ramp, and its dynamic listener is removed with the graph. Normal builds contain no debug composer; the optional debug composer now exercises the same spoken-reply path after STT.

### Building local wake recognition

The wake layer combines a small keyword detector with a speech-gated Whisper tiny English fallback. Both run locally. Quantised weights are bundled and checked against SHA-256 manifests; there is no first-run model download. Native builds now need CMake, a C/C++ toolchain and libclang for whisper-rs bindings. On Linux, the development Dockerfile includes these packages. Windows builds need the Visual Studio C++ toolchain, CMake and LLVM/libclang (set `LIBCLANG_PATH` if it is not discovered). Those platform builds still require validation before release.

Linux x64 builds use the original GNU C++ string ABI to match the pinned static sherpa-onnx libraries. The target-specific setting in `.cargo/config.toml` also applies to whisper.cpp; mixing the two string layouts can crash local wake recognition. Linux ARM uses a different prebuilt archive and keeps its modern ABI. If you built Linux x64 before this setting was added, run `cargo clean -p whisper-rs-sys` once before rebuilding: the pinned native build script does not track changes to C++ compiler flags.

Windows x64 builds use Rust's static C runtime and the same runtime for whisper.cpp, matching the bundled sherpa-onnx libraries. `.cargo/config.toml` sets this consistently. Tauri's separate partial-runtime shim is disabled because Rust already handles runtime linking. After changing these settings, clean native dependency build caches before rebuilding.

On Windows, notdot also checks the official standalone Codex install at `%LOCALAPPDATA%\Programs\OpenAI\Codex\bin\codex.exe`. This works from a desktop launch even before newly installed terminal PATH settings take effect. The Windows Store app's protected bundled executable cannot be assumed to work as an external runtime; install the official standalone CLI and complete its own sign-in when needed.

The fallback keeps at most six seconds of mono audio, plus half a second of pre-roll. One job runs at a time; microphone handling continues while it runs. It uses two CPU threads and an abort deadline, and discards results after mute, pause or a settings change. It checks for the configured phrase at the start of locally recognised speech. It does not retain transcripts or audio. The local models add about 31 MiB to the bundle; English wake detection remains experimental and needs live acceptance across voices and environments.

Activated hands-free requests use a local Silero speech classifier for automatic stopping. It separates speech from non-speech sound rather than treating every loud frame as continued talking. Background wake audio stays local; activated request audio is streamed to the selected recognition service. The classifier and its streaming resampler run on the microphone worker, with bounded buffers cleared after a request or cancellation. The request still stops after a short pause and keeps the existing recording-duration and empty-request limits.

### Streaming transcription boundaries

The native stream uses 100 ms PCM packets and bounded queues. Packet sequence checks reject missing audio; only the complete local request can be retried. Every 20 seconds, a long request commits a stable segment before continuing. Short utterances are padded with generated silence if the provider needs two seconds of audio, without extending microphone recording. Background wake audio is never included. Network timeouts and cancellation stop abandoned sessions. The API key stays in a sensitive native request header, never the WebView, URL or diagnostics. Provider retention and billing still apply, including any audio already sent before cancellation.

Activation reaches the orb through a native event; periodic status checks remain a recovery path. Local wake recognition waits for 350 ms of quiet before checking the complete phrase, using the same matching rules as before. A failed check keeps later buffered audio while recognition is busy.

### Speech language and memory safety

English is the default speech-language hint for ElevenLabs realtime and batch STT. Automatic detection remains available for other languages. The batch path requests verbatim output without audio-event tags and uses deterministic temperature zero. No remembered facts are fed back as recognition keyterms, so an old belief cannot bias a new correction. No premium vocabulary or transcript-edit features are enabled. Read-back confirmation is the protection against residual recognition mistakes; a language hint is not a calibrated accuracy guarantee.

The native confirmation manager validates source evidence before asking and again checks memory policy/revision before writing. Replays, expired questions and stale workers cannot approve a fact. Confirmation responses bypass normal model/learning submission, so a negative reply cannot become a new memory. The QA-only confirmation evidence file records events and visible-record counts, never raw speech, candidate text or keys.

The debug native binary accepts `--stt-evaluate /absolute/path/corpus.json` to evaluate the selected recognizer (including a live/full-clip comparison for ElevenLabs) without sending anything to the model or memory. The manifest is an array of `{ "path": "/absolute/path/synthetic.wav", "expected": "known phrase" }` entries (1–64 clips, mono PCM16, at most 30 seconds each). This explicit diagnostic requests native saved-key access and consumes provider usage. Its JSON output includes synthetic transcripts; use only non-sensitive test audio and keep results private. It is excluded from release builds.

### Experimental Deepgram recognition

Settings → Voice → Speech recognition selects either the existing voice service or Deepgram Flux. Flux currently requires English and uses `flux-general-en` on `/v2/listen`, mono PCM16, native speech endpointing (`eot_threshold=1.0`) and `ForceEndTurn`. Only final `EndOfTurn` text reaches the model; updates are counted for timing, never submitted. Unlike the ElevenLabs path, Flux stays continuous until the native request ends: forcing an arbitrary 20-second boundary can finalize text before the last word is decoded. No eager model dispatch, premium hints, batch second pass or automatic provider switch is enabled. Provider-driven endpointing could reduce the native silence wait, but is not implemented or claimed by this adapter. Unsupported microphone rates fail explicitly. A failed Flux stream does not send audio to another service or retry batch decoding.

Deepgram authentication uses a sensitive native Authorization header. Its key is stored under account `deepgram`; QA uses service `com.kabudu.notdot.qa`, while the normal app uses `com.kabudu.notdot`. QA may save its isolated Deepgram key but cannot alter the production ElevenLabs key. Neither settings JSON, frontend snapshots nor diagnostics return saved keys. Backend selection defaults to the old voice service for existing profiles. Native capture requires both recognition and playback key readiness.

Real Deepgram wake-and-reply checks have passed on macOS, and a one-click spoken reply was confirmed on Windows. Wider synthetic recognition checks still find misheard words; these results do not establish a general accuracy advantage or full release acceptance. Linux live voice, broader human speech and remaining installed-platform checks are still open. See [Mac checks](validation/2026-10-28-deepgram.md) and [Windows scenarios](validation/2026-10-29-windows-scenarios.md).

### Optional Windows wake acceleration

Windows x64 packages may include a separate accelerated wake helper. The normal app stays at the generic Windows x64 CPU baseline. Before starting the helper, notdot checks the CPU and OS instruction support, the fixed bundled path and a SHA-256 digest embedded when the app was built. There is no release-time environment override for the helper path. A missing, altered or unsupported helper leaves the existing generic recognizer available.

The helper loads the same pinned local model and uses the same full-context matching rules. It keeps one model process warm and uses up to four CPU threads. It receives only bounded, speech-gated local wake-analysis audio and the configured wake phrase through private pipes; it receives no voice key, model-account credential, network endpoint or project directory. It does not save audio or return recognised text. Its working directory is the verified helper directory, and its environment is cleared apart from Windows system-directory variables.

Initial helper setup is bounded to ten seconds while wake detection is loading. Each utterance keeps its three-second deadline, including time in the bounded work queue. A helper fault produces a warning and retains the accelerated backend for recovery instead of switching it permanently to the generic decoder. Replacement warm-up runs separately, receives no audio and is bounded to ten seconds. Cancellation kills and reaps the replacement; shutdown cannot launch another one. If the operating system cannot confirm that the old helper stopped, automatic replacement is blocked and Settings asks you to restart notdot. Failed recovery attempts back off for thirty seconds and require another speech attempt. Expired audio is discarded, never replayed after recovery. A failed backup setup leaves the independent primary detector processing audio, with the backup warning visible in Settings. Missing, tampered or unsupported optional helper packages retain the generic CPU path. The diagnostic `fallback_decoder` field identifies the selected fallback; it does not prove that a particular wake activation used it instead of the fast keyword detector.

On a Windows developer machine with `clang-cl`, prepare the optional resource with `python scripts/build_windows_wake_helper.py`. It builds only the helper with its explicit guarded AVX2 profile in a separate Cargo target directory, then stages the generated executable under ignored `src-tauri/resources/wake-accelerated/`. The app build embeds that file's digest; the Windows resource configuration includes it in the package. For the existing cross-build image, use `--container-image notdot-windows-builder-llvm20` and a dedicated helper `--target-dir`. Never reuse the normal app's native dependency cache or apply the helper's ISA flags to the app.

The release workflow prepares the helper separately and keeps the normal Windows build generic. The helper and package selection still need installed Windows acceptance after changes; an accelerated decoder benchmark alone is not a complete wake or voice test.

Before an in-app update, notdot stops capture and waits for the wake helper to exit. New listening stays blocked during installation. If installation fails, only a fresh listening request can resume it; old recordings are never restarted. If the operating system cannot confirm helper cleanup, close and reopen notdot before trying the update again.

## Task completion reports

The session writer tracks only turns it owns. A current request with a recognised completion suffix, or the saved `task_notifications` option (off by default), permits a local completion report. This permission never grants a send, steer or stop. The existing single-use consent path still applies.

Completed-turn events must match both the chat and owned turn ID. Only final assistant messages provide a short fallback excerpt; raw tool output and reasoning are excluded. The host appends a generic result-report instruction to owner task requests, with a per-task correlation token. It requests an outcome, summary, checks, remaining work and an optional typed attention reason (approval, clarification, sign-in or blocked) without granting any additional permissions or starting verification actions. A final report must be uniquely delimited, correlate to the owned task, end the final message and satisfy strict size and count limits. Parsing is limited to a 16 KiB final message, an 8 KiB report, eight checks and eight remaining items. Missing, malformed or contradictory reports cannot establish success. Checks are agent-reported evidence, not host verification. Runtime failures and interruptions override outcome claims. Unsupported host requests produce an attention update while the task is still active; no approval is granted.

The profile-local journal stores the compact outcome alongside its spoken message, retaining compatibility with older entries. Task cues and local voice queries use owned live tasks plus undismissed journal outcomes. Working tasks retain the runtime's four-task limit; completion records are bounded and backpressure prevents unbounded report queues. Successful cues expire after eight seconds; unsuccessful, partial and unverified results remain for acknowledgement or the existing seven-day expiry. Acknowledgement does not stop a task or grant permission. Cues are suppressed while a foreground conversation is active, use shape/text equivalents and honour reduced motion. Private cues remain hidden until the host permits private profile announcements. Each automatic spoken report is limited to 301 characters, with whole-word truncation, to stay within the system voice deadline. Failed checks are mentioned before optimistic summaries. A duplicate or foreign event cannot produce a second report.

The runtime admits new work only while active tasks plus pending reports remain below 24, with at most four active/releasing chats. Each active task may add one early attention notice, bounding the queue at 28. Further sends fail with an actionable message when unsaved reports exhaust capacity. The host peeks and acknowledges only after saving into the existing bounded follow-up journal; disk errors retain the report and retry saving after five seconds. This never retries the original Codex action or makes polling model calls.

The persisted journal deduplicates by chat and turn, expires reports after seven days and claims before audio for at-most-once delivery of each update. A terminal failure or cancellation replaces an earlier attention notice while preserving dismissal. Duplicate terminal events cannot reset delivery. User-requested reports respect quiet hours and a five-second spacing interval, separately from unsolicited check-in limits. The renderer waits for idle, visible, unmuted state with no recording, conversation, approval or settings dialog. Native speech holds the voice-processing gate and pauses wake listening. Cancellation stops speech and an echo guard precedes any optional follow-up capture.

The in-memory running-task association does not survive application exit. Already persisted reports survive restart; tasks still running must be checked in Codex. A completed turn is evidence that Codex ended its reply, not proof of independent external success.

## Voice release scorecard

Use [release measures](release-measures.md) and `scripts/evaluate_release_measures.py` before voice acceptance. Record exact revision, platform, providers, hardware and human/generated evidence. Missing acoustic results remain unverified; deterministic tests are not a substitute.

### Linux interruption microphone permission

WebKitGTK media capture uses an explicit permission handler. It permits microphone requests only from the main app page after a one-use six-second request from the interruption UI. Other pages, windows and expired requests are refused; camera and unrelated permissions are not granted. Release builds do not trust development-server origins. This does not change OS microphone permissions. Native origin, expiry and replay tests cover the policy; actual device echo cancellation still needs platform validation.

### Browser and computer tools

Settings → Codex → Browser & computer has Browser Use and Computer Use switches. Both are on by default, including for settings saved by earlier versions, and a choice to turn either off is kept. Under each switch, a separate line says whether the capability is ready, needs setup or is not available on this computer. They apply only to the owner's own companion: while other people are set up or trusted voices are on, neither is offered, whatever the switches say.

OpenAI's own Browser Use and Computer Use stay off in notdot. The ChatGPT desktop app supplies them only to the Codex runtime it starts itself: in notdot's runtime the browser service refuses to start ("Invalid browser service environment"), and the Computer Use service accepts only OpenAI-signed apps ("Sender process is not authenticated"). notdot doesn't imitate a signature, an environment or a parent app. Instead, notdot offers its own tools to its own Codex chat, through Codex's standard MCP server configuration (a `notdot_host` server that notdot starts):

- **Browser Use** opens pages in notdot's own private browser. It uses an installed Google Chrome, Chromium, Microsoft Edge or Brave, started with a new, empty profile that is deleted afterwards, so your own browser profile, sign-ins, passwords and private windows are never reachable. notdot controls it over a private pipe, not a debugging port, and blocks downloads. It opens only `http` and `https` addresses without sign-in details. It is available on macOS, Windows and Linux.
- **Computer Use** reads and presses controls in approved apps on macOS, Windows and Linux. On macOS, allow notdot in the system’s device control settings. **Set up Computer Use…** opens the macOS permission flow. Each Windows or Linux button press needs approval, and Linux needs an active desktop accessibility bus. notdot never controls itself, Codex or ChatGPT, terminals, System Settings, password and security tools, or web browsers.

notdot asks you before the first use of each site or app in a conversation, before clicking anything that could buy, send, delete, sign in, submit or similar, and before typing anything. The question names the site or app and the action. **Don't allow** is the default; if you don't answer within 60 seconds, or the reply is stopped, the answer is no. notdot never types into password, payment-card or one-time-code fields, and never clicks an element that something else on the page covers. Page and app content is passed to the companion as untrusted data, and the companion is told never to follow instructions in it.

Turning a switch off takes effect on the companion's next request, even in the same conversation. Reconnecting or resuming a conversation with a switch off leaves that tool out entirely.
