# Changelog

## [Unreleased]

Try Codex voice recognition in Settings → Voice. Keep ElevenLabs or Deepgram as a backup and ElevenLabs for spoken replies.

## [0.8.3] - 2026-12-15

You can now change a running Codex task by voice. If notdot has one task in progress, try “Actually, change that task to compare train fares for Friday.”

- **Confirm the change.** Hear the chat name and new instruction, then say “Yes, add it” or “No”.
- **Interrupt a reply.** With voice interruption on, notdot starts listening while you speak and waits for your full request before acting.
- **Use the keyboard.** The orb shows when it has focus, and screen readers can announce task updates.

## [0.8.2] - 2026-11-22

Ask your own notdot companion to look up current information, work in a separate browser or use approved Mac apps.

- **Live web search.** Turn on current web results in Settings for your own companion.
- **Browser Use.** Open sites, switch tabs and interact in a separate browser on macOS, Windows and Linux, with approval for new sites and sensitive actions. An installed Chrome, Chromium, Edge or Brave is required.
- **Computer Use (preview).** Read and press controls in approved apps on macOS, Windows and Linux. macOS requires Accessibility permission.
- **Screenshots and spoken approvals.** Approve browser screenshots and Mac window captures individually, or answer a permission prompt by voice.

## [0.8.1] - 2026-11-20

Check for updates without opening Settings, and interrupt spoken replies more naturally.

- **Quick update checks.** Choose **Check for Updates…** from the app or tray menu to check in a compact panel with download progress and retry controls.
- **First-click controls on Mac.** Settings, About and update panels accept the first click when the app is inactive.
- **Smoother spoken replies.** notdot prepares upcoming sentences in order and pauses playback when you interrupt.
- **More time to interrupt.** With voice interruption enabled, a brief pause after “Actually” gives you time to finish your request.

- **Quicker update checks.** **Check for Updates…** in the app and tray menus now opens a small update panel and checks straight away, instead of opening Settings. It shows checking, up to date, an available update with download progress, errors with **Try again**, and package-manager guidance on Linux. A check that is already running is shown rather than reported as an error.
- **One click is enough.** Buttons in Settings and the update panel now respond to the first click on macOS, even when notdot isn't the active app.

## [0.8.0] - 2026-11-12

Interrupt replies naturally, keep voice notes and lists, and protect your memories with encrypted backups.

- **Saved keys after unlocking.** A voice key that loads once the system keyring is unlocked now makes voice ready, without asking again.

- **Smoother replies on Mac.** Speech uses direct playback to avoid repeated starts caused by the audio-metering connection.

- **Natural interruption.** Say “Stop”, “Actually…” or a new request during replies, without repeating the wake phrase, with optional echo-cancelled listening.

- **Voice notes and lists.** Dictate, read back, add to, tick off, rename, find, export and delete notes and lists by voice. “Add oat milk to that list” only uses the list you just used; anything unclear is asked about. Notes stay on this computer, separate for each person.
- **Correct memories by speaking.** notdot reads back the exact saved detail it will replace and waits for “yes, replace that memory”. Quoted words can't change memory, and a replaced detail doesn't return later.
- **Encrypted backup.** Save one person's memories and notes with a password, preview a restore before it happens, and keep keys, voices and permissions out of the file. An interrupted restore is undone at the next start.

## [0.7.0] - 2026-11-09

An easier first conversation, more careful memories and less background work.

- **Guided setup.** Connect Codex, follow official installation guidance, sign in and test a spoken conversation, with clear retry and cancellation.
- **Grounded memories.** New learned facts preserve your original wording, with bounded memory checks that skip simple acknowledgements.
- **Clearer check-ins.** Ask why a recent update was suggested, say “Later” or dismiss it by voice, with existing quiet hours and permissions respected.
- **Lower overhead.** Idle memory-analysis runtimes close after two minutes, task-status polling avoids unnecessary journal copies, and the orb draws fewer frames behind Settings.
- **No extra pass for empty speech.** An empty transcription no longer triggers a second batch request.
- **Easier troubleshooting.** Export a small report without keys, chats, memories or recordings.

## [0.6.1] - 2026-11-09

Chat permissions now take effect when saved, and task updates are available to screen readers.

- **Reliable chat permissions.** Changing access to other Codex chats refreshes the connection automatically, including when returning to Read only.
- **Accessible task updates.** The orb’s accessible label includes the current task status and updates when that status changes.

## [0.6.0] - 2026-11-09

Keep track of delegated work without opening every Codex chat.

- **Know what needs you.** Ask what is running or needs attention, with requested spoken updates and subtle, themed cues inside the orb.
- **Understand the result.** Reports distinguish success, failure, partial results and unverified work across coding and everyday tasks. Checks are reported by the task, not independently verified by notdot.
- **Stay in control.** Listening and speaking take priority over task cues. Dismiss saved updates without stopping work, with reliable status after cancellation and restart.

## [0.5.0] - 2026-11-08

A new fluid orb and clearer settings make notdot easier to see and use.

- **A fluid, luminous orb.** A dark core stays clear over other apps, with themed waves, a travelling thinking light, a smooth speech-led pulse and matching app icons.
- **Clear listening feedback.** An inner glow acknowledges your wake phrase, with smoother speech starts.
- **Clearer glass settings.** A subtle themed backdrop keeps labels and controls readable, with solid surfaces when reduced transparency or high contrast is preferred, reliable dragging and responsive Linux controls.

## [0.4.0] - 2026-11-07

Let the people you live with talk to notdot too, each with their own conversations and memories.

- **Recognise trusted voices.** Keep separate conversations and memories, with explicit sharing for other Codex chats. Voice matching stays on your computer and is not authentication.
- **Remove people safely.** Remove someone in Settings, or let them leave by voice with a one-time spoken code and a confirmation on screen. Their saved voice and private memories are deleted.
- **Catch a change of speaker.** If someone else takes over partway through a request, notdot asks one person to ask again instead of sending it.
- **Change settings by voice.** Hear proposed changes and approve before saving, or use a cleaner Settings panel with categories and search.
- **Hear task results.** Ask for a spoken report when delegated Codex work ends, with quiet hours, failure handling and optional follow-up listening.
- **Measure releases.** Define voice reliability and response-time targets, with checks that reject incomplete acceptance evidence.

## [0.3.0] - 2026-11-04

Work with your other local Codex chats by voice, with control over when notdot may act.

- **Find context.** Read relevant messages from other Codex chats.
- **Choose control.** Keep access read-only, require spoken confirmation, or allow clear requests to be sent directly.
- **Manage work.** Send instructions, add follow-ups and stop tasks that notdot started.
- **Recover wake listening.** Restart interrupted Windows wake helpers safely and show recognition problems in Settings.

Other-chat access is read-only by default. Chats already in use by the Codex desktop app need a handoff before notdot can control them.

## [0.2.0] - 2026-11-04

Keep a conversation going without repeating your wake phrase or clicking the orb.

- **Optional follow-ups.** Choose a listening window of 3–20 seconds after spoken replies, with two soft orb rings showing when you can answer.
- **Easy stopping.** Say “That’s all”, press Escape or stay silent to end the conversation. The microphone pauses while notdot speaks.
- **Clearer listening cues.** A short cue confirms the microphone is ready, helping avoid clipped opening words.
- **Better voice handling.** Preserve sentence endings on Linux, close empty follow-ups quietly and improve local wake responsiveness.

Follow-up listening is off by default. Enable **Keep the conversation going** under **Settings → Wake phrase and microphone**. Audio during that window goes to your selected speech-recognition service and may count towards usage.

## [0.1.0] - 2026-10-30

Talk to notdot through a desktop orb that listens and replies aloud using ChatGPT Codex.

- **Speak hands-free.** Use your chosen wake phrase, or click once and pause when you finish.
- **Choose a voice.** Search and preview voices, with separate choices for speech recognition and replies.
- **Control memory.** Review, edit, forget or reset saved notes, and choose whether notdot learns useful context.
- **Make it yours.** Set the name, orb colour, reminders and startup preferences.
- **Stay up to date.** Get update notices and choose when to install, with progress and automatic restart.

Download the universal Mac disk image for Apple Silicon or Intel, the Windows installer, or the Linux AppImage or Debian package. Windows installers do not have publisher signing. Linux corresponding sources and third-party terms accompany the downloads.

You need Codex signed into your account and your own speech-service keys. See the [setup guide](https://github.com/kabudu/notdot/blob/master/docs/guide.md) and [Settings guide](https://github.com/kabudu/notdot/blob/master/docs/settings.md).
