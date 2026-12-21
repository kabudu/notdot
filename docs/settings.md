# Settings, in plain language

Right-click the orb or press **Cmd/Ctrl+,** to open Settings. Drag the header to move the window. Choose **Personalise**, **Voice**, **Codex**, **Memory** or **App** to see the settings you need. Use **Find a setting** to search across them. Each section opens and closes when you select its heading; clearing search returns to where you were. Changes take effect when you choose **Save**; **Close** leaves your saved choices as they were.

## First-time setup

The floating setup panel checks Codex and offers the official installation guide if it cannot start. Installation is completed through OpenAI’s own installer; notdot does not silently install software or ask for your ChatGPT password. Sign-in opens in your browser and returns you to notdot after it succeeds. Keep the setup panel open during sign-in, or cancel and continue later.

Choose your companion’s name and speech services, save their keys in the secure key store, then choose **Try a conversation**. Speak, pause and listen for the reply. Choose **I heard it. Finish setup** only when you hear the answer. Saving Settings alone does not complete setup. Silence or Escape brings you back to setup so you can try again. Setup does not grant microphone access on your behalf.

Learning and unsolicited spoken check-ins are separate choices, both off by default. Existing installations keep their completed setup and saved keys. You can reopen setup under **App → Connection → Check setup and sign-in**. Codex’s desktop window does not need to stay open: notdot starts the conversation runtime itself.

## Change settings by speaking

Ask what your settings are, or say what you want to change. For example: **“Change your colour to blue”**, **“Turn on follow-up listening for ten seconds”** or **“Use medium thinking.”** notdot reads back the proposed change before saving it. Say **“Yes, please change those settings”** to approve; a plain “yes” does not approve a change.

Say no or press Escape to leave your settings unchanged. Opening Settings also cancels a pending voice change. If you change a setting another way while approval is pending, the old proposal cannot overwrite it. Unavailable models, voices or services are rejected rather than silently substituted.

Enter API keys in Settings, never in conversation. Voice settings changes do not reset memories or delete chats. If you change access to other Codex chats, the readback explains that permission before you approve it.

## People and voices

Open **Voice → People and voices** to choose who notdot responds to:

- **Anyone:** accept unrecognised voices using your conversation and memories. Saved voices can still use their own context.
- **Only me:** respond only to your saved voice.
- **Trusted people:** recognise people you add, each with their own conversation and memories.

Teach your own voice before adding anyone else. The first time, type what notdot should call you; until then notdot doesn't address you by name. Adding a person turns on **Trusted people** so an unrecognised voice does not use your context; you can explicitly choose Anyone later. To teach a voice, the person must be present and agree. The panel names whose voice you are teaching, and notdot records when you confirmed their agreement. Speak full phrases: very short replies may need repeating. Teach a voice from where that person usually talks to notdot, with the microphone at its usual level. A voice taught close up may not be recognised from across a desk; teaching it again fixes that. Select **Teach voice**, confirm their consent, then record each of the four phrases. Pause after each one and save when all four are ready. Audio is processed on this computer and discarded; saved voiceprints are encrypted. You can rename people or forget a voice here.

If notdot can't match a request to a saved voice, it says so aloud, for example "I couldn't quite tell who that was", and sends nothing. Very short requests are the hardest to match, so add a few words and ask again.

notdot checks the whole of each spoken request, not just its start. If a different voice takes over partway through, notdot says it heard more than one voice and sends nothing. It can't reliably tell when two people speak at exactly the same time, so ask one at a time.

**Removing someone.** Select **Remove** on their card and type their name to confirm. From then on they can't use notdot by voice, and anything they asked for that's still waiting is cancelled. Their saved voice and private memories on this computer are deleted, and their shares end. Their own notdot chat is archived in Codex and hidden everywhere in notdot; if Codex isn't available, notdot keeps trying and shows that it's still archiving. Messages they already added to chats you shared stay in those chats. If notdot stops partway, for example in a power cut, it finishes the removal the next time it starts. You can never remove yourself, the owner, this way; use reset instead.

A trusted person can also remove their own profile. They say "remove my profile", then repeat the one-time code notdot reads out, and finally type their name and select **Remove my profile** on this computer. The code and the on-screen step mean a recording of their voice is not enough on its own. **Keep my profile** cancels it.

To share a Codex chat, choose a person, select **Load available chats** (your 40 most recent) and choose one. The chat's title is kept with the share, so you can see what each person has. **Share for reading** gives read access first. **Allow messages** is a separate approval. Their messages are added to the chosen chat’s context without starting work or creating a separate completed turn. The chat can continue later in Codex. This does not give them files, computer controls or connected tools. The main chat-control setting still applies; Read only prevents posting. Stop sharing whenever you want. People management and sharing are local controls, not voice commands. **Current profile** shows whose context is selected; choose **Use my profile** on this computer to return to your own.

**Reset voice recognition** appears if saved voices cannot be used. It removes the saved voices and returns to Anyone mode, keeping people, memories, chats and sharing. **Recover people setup** appears for damaged people settings: it clears voices, people and sharing, keeps your history and memories, leaves previous member folders on disk and restarts notdot. Both require an explicit confirmation. Anyone can use your context until you teach your voice and restrict listening again. A missing voice model needs a reinstall; resetting voices cannot repair it.

When you add another person or restrict listening to saved voices, the direct companion chat uses only notdot’s own controls. Use your other Codex chats to delegate work with your usual tools and permissions.

Voice matching can miss someone or be fooled by a recording or imitation. It is a convenience, **not authentication**. These choices do not stop someone with access to your unlocked computer from using its local controls.

## Make it yours

**Name** is what you call your companion. **Orb colour** changes both the orb and Settings while you try it. Closing without saving puts the saved colour back.

## Intelligence

Open the single Intelligence card to choose a model, then its **thinking level**. Higher levels can take longer to answer. Choose **Done** to close the picker, then **Save** to apply the choice. The starting choice is GPT-6.1 Terra with Medium thinking.

The choices come from your installed Codex tool and account. notdot checks them again before saving and sending a request. If a choice disappears, it asks you to choose another instead of switching silently. The same choice is used for replies and background memory checks.

## Web search

notdot can look things up with Codex web search. By default it uses your Codex search setting, which normally searches an index of published pages and cannot open a particular site's current page.

Turn on **Live web search** to let your own companion read current web pages for an answer, for example **“Open example.com and tell me its main heading.”** It is off by default. It is search only: notdot cannot open a browser, sign in, fill in forms, act on websites or control your computer. Web pages are treated as untrusted, and nothing on a page can tell notdot to use a tool or change anything. It is not used while other people are set up or trusted voices are on; their conversations keep web search off. Voice requests cannot change this setting.

**Browser Use** and **Computer Use** in the same section are on by default, and turning one off is remembered. A line under each says whether it is ready, needs setup or isn't available on this computer. They work through notdot's own tools, not the ChatGPT desktop app's: Browser Use opens sites in notdot's private browser, which has none of your sign-ins; Computer Use reads and presses controls in apps on macOS, Windows and Linux. On macOS, choose **Set up Computer Use…** to open the system permission flow. notdot asks before each new site or app and before sensitive actions or typing; **Don't allow** is the default, and no answer within 60 seconds means no. They are only for your own companion, never while other people are set up or trusted voices are on. See the [guide](guide.md#browser-and-computer-tools) for details.

## Other Codex chats

Ask something like **“Find my Codex chat about the website and remind me what we decided.”** notdot can find saved local chats by title and read relevant messages. If several match, it can ask which one you mean.

Choose what it may do under **Other Codex chats**:

| Mode | What happens |
| --- | --- |
| **Read only** | Find chats and read messages. This is the default. |
| **Confirm before sending** | Read back the destination and instruction before each change. Say **“Yes, send it”** to send a message or **“Yes, stop it”** to stop a task. You can also say **“Yes, please send that message”** or **“Yes, please stop that task”**. A bare “yes” does not approve it. |
| **Send when asked** | Act directly on an exact request such as **“Tell Website to make the button clearer”**, using the chat's saved name and your original words. Different or ambiguous wording is read back for confirmation. |

### Change a running task by voice

When notdot has one task running in another Codex chat, say **“Actually, change that task to compare train fares for Friday.”** Use your usual wake phrase or click the orb first. If you’ve enabled voice interruption, you can also say it while notdot is speaking.

notdot reads back the chat and the change. Say **“Yes, add it”** or **“No”**. The longer **“Yes, please add that instruction”** also works. If your answer is unclear, notdot asks once more. If it still can’t confirm, the task continues unchanged. This shortcut always asks, even in **Send when asked** mode, because you didn’t name a chat. It’s available to the owner with chat changes enabled. If several tasks are running, name the chat instead.

Wait for the read-back to finish before answering. The task keeps running while you speak. A correction can’t undo work already done. If the original task ends before you confirm, notdot won’t send the instruction to a replacement task. Check the result before starting new work.

### Hear task results

Add **“and let me know when it’s done”** to a request, for example **“Tell Website to make the button clearer, and let me know when it’s done.”** Or turn on **Report task results** to receive reports for tasks notdot starts from then on. This does not change your chat-control permissions.

When you change a running task, notdot asks Codex to check the updated request and leave out any goals you replaced. notdot separates a task ending from its outcome. Reports distinguish **reported success**, **failure**, **partly complete** and **unverified**. This applies to drafts, research, bookings and coding. The task reports what it checked and what remains; notdot does not independently verify those claims. A success claim with a failed check is reported as failure. Missing or unusable checks stay unverified. Runtime failures and interruptions cannot be overwritten by a success claim. An unsupported request for approval or input is flagged as needing attention, without granting approval or answering it. A task can also report that it needs clarification, sign-in or help with a blocker. notdot tells you to check that chat; the report cannot authorise an action.

Ask **“What needs me?”**, **“What’s still running?”** or **“Read my task updates.”** These cover tasks notdot started, not the live state of every chat open in Codex Desktop. Spoken updates still require your request or **Report task results**; the quiet task cues do not enable announcements.

Inside the orb, a slow coloured current means **working**, a paired breath of light means **needs attention**, a brief expanding bloom means **reported success**, and a settled cluster low in the core means **review the result** (failed, partial or unverified). These are part of the orb's light, without separate symbols or badges. Pattern and spoken updates supplement colour. Listening, thinking and speaking take priority. Reduced motion keeps task cues steady. Review indicators remain until dismissed in **Follow-ups** or by saying **“Clear task updates.”** This clears saved updates, not running work. Successful cues settle after a short interval; their reports remain available.

notdot never retries a send automatically. A finished turn does not prove that background work or external activity succeeded.

Reports wait until you are idle, with Settings closed and the microphone unmuted. They respect your quiet hours. Requested results work even in Reactive mode and do not use the daily allowance for unsolicited check-ins; simultaneous reports are spaced at least five seconds apart. Reports use your computer’s voice, so they do not need another paid voice request.

The orb shows a pending follow-up dot. Review or dismiss reports in **Follow-ups**. If follow-up listening is enabled, you can answer after a report without another wake phrase. Listening starts only after speech ends and the echo guard has passed. Say **“That’s all”**, press Escape or stay silent to stop. Escape and opening Settings also cancel a spoken report.

Completed reports remain available locally for seven days. A claimed report is marked delivered before playback to avoid duplicate announcements after a crash; interrupted or failed audio remains available for review. Keep notdot open while tasks run: it cannot resume tracking a running task after restarting. Turning off Report task results affects future requests; dismiss already requested reports in Follow-ups to cancel them.

Each spoken request controls one chat action. With control enabled, notdot can send work to an available chat, add an instruction to a task it started, stop that task, and check its progress. A send acknowledgement means Codex accepted the request, not that the work finished. Ask notdot to check progress or read the chat for the answer.

For your own profile, sending can start work using the target chat's existing model, working directory and permissions. A trusted person's messages are added to a shared chat without starting work; that chat can continue later in Codex. They cannot start, steer or stop tasks, or use that chat's files, computer controls or connected tools. notdot does not grant extra permissions. It cannot take over a chat held by the desktop app or another runtime, and it cannot steer or stop their active tasks. It explains that a handoff is needed instead of forcing one. Desktop-only tools and approval flows may still require the desktop app.

Approval is for one action only and expires after two minutes. Escape, muting, opening Settings, hiding notdot or a new request cancels pending approval. An action already accepted by Codex cannot be unsent. Changing to Read only prevents new actions; it does not stop work already running. Keep notdot open while tasks it started are running. Stopping cancels the current Codex turn; background processes may continue.

Selected chat messages go to the Codex model to answer your request. These controls do not provide access to chats that are not stored in the local Codex runtime. Empty, unsaved chats may not appear in its history index.

## Voice

With wake listening on, say your wake phrase. Orb clicks and Enter/Space do not start a separate recording. Drag still moves the orb, right-click opens Settings, and Escape cancels.

With wake listening off, click the orb once. A short chime tells you the microphone is ready; then speak and pause. notdot sends the request after 1.4 seconds of silence. A second click sends sooner; Escape cancels. Silence without speech is discarded after eight seconds.

**Keep the conversation going** is off by default. Turn it on in the wake and microphone settings, choose a follow-up window from **3 to 20 seconds** (normally **8**), then **Save**. After the complete spoken reply finishes, a short chime and a glow inside the orb show that notdot is listening for another request. You do not need another click or wake phrase. If you start speaking within the window, you can finish your request normally; a pause sends it.

Say **“That’s all”** while it is listening, or press **Escape**, to end the exchange. It also stops on silence, mute, opening Settings or About, hiding the window, loss of voice-service access or an error. Ending an exchange returns to the usual wake or click mode.

**Interrupt while notdot speaks** is off by default. Turn it on to change a reply while it is playing. Say “Stop”, “Actually…” or a new request; no wake phrase is needed. The orb glows and pauses the reply when it detects speech. A clear stop ends it, a new request replaces it, and empty, unclear or refused speech lets it carry on. Escape always cancels. If listening cannot start, notdot stops trying; toggle the setting off and on to retry. Listening covers the whole reply, including the short pauses between sentences, and the next sentence waits while notdot is listening to you.

The setting stays unavailable if the microphone cannot provide echo cancellation. Speech detected during a reply goes to your selected recognition service, with its usual usage charges; idle audio stays local. A reply or background sound can still be mistaken for speech, so use mute whenever you want listening to stop.

Follow-up audio is sent to your chosen speech-recognition service and may count towards its usage. Follow-up capture waits until notdot’s reply and the short pause afterwards finish; optional voice interruption is separate. Follow-up listening currently requires a streaming speech service.

**Codex voice recognition · experimental** is off by default. Turn it on in **Settings → Voice**, choose your backup and save. Sign in to Codex with ChatGPT. You need access to Astra 6.3 with audio input. You can keep your usual model and effort for tasks.

- After you finish speaking, Codex receives your recording, including any notes you dictate. Recognition takes a few seconds and may use your allowance. A temporary audio file is removed when the request ends.
- Keep ElevenLabs set up for spoken replies. Your backup (ElevenLabs or Deepgram) handles interruptions, spoken approvals and trusted members. It also takes over if Codex cannot start. After sending audio to Codex, notdot will ask you to try again if transcription fails.
- Turn the switch off to use your backup for every request. Check important names and numbers before approving changes.

**Speech recognition** normally uses your voice service. To try **Deepgram Flux · experimental**, select it, keep **Spoken language** set to **English**, enter its key in **Deepgram API key**, then choose **Save**. Leave the key blank to keep a saved one; use **Allow saved Deepgram key access** if macOS needs approval. Your selected ElevenLabs voice still handles replies. It uses one streaming pass, with no premium hints or second decoding pass. Its usage is separate from the voice-usage bar. In QA builds, the Deepgram key has a separate keychain entry from the normal app.

**Spoken language** starts with English, which gives the service a language hint. Choose **Detect automatically** for other languages. This does not guarantee that every word will be recognised correctly.

A **voice service** turns replies into speech and, unless you choose separate recognition, turns recordings into words. With ElevenLabs, notdot starts sending your request after activation while you speak, so transcription can run sooner. Only final transcription results are sent to the model. If live transcription fails, notdot can retry the captured request. Escape cancels and prevents that retry; audio already sent may still count toward usage. Replies are prepared a sentence at a time so speech can start sooner. Escape stops playback and discards queued speech; requests already sent to the service may still count toward usage. ElevenLabs is currently the available service. Save its API key, choose **Load voices**, and pick a voice. Use the play icon to hear a sample. Search is built into the voice picker when the list is long.

An **API key** is a secret that lets notdot use your service account. It stays in your computer’s secure key store. macOS may ask you to allow access, especially after a development build changes. Do not put a key in an issue, screenshot or chat.

**Voice usage** shows the provider’s reported allowance: percentage used, credits left and reset date. The progress bar follows that percentage. Open **Details** for billing limits and the last successful check. An old balance is marked as the last known balance.

A key can allow speech but block account-usage checks. In ElevenLabs, the key needs **User → Access** to read the account information used here. You can keep voice working without balance monitoring. The displayed allowance does not tell you exactly how many recording minutes or replies remain. notdot warns at 80%, 90% and 100%, once at each level per billing cycle. It does not turn on extra spending.

If you use Windows through Windows App on a Mac, enable **Microphone** in the saved connection's **Devices & Audio** settings, then reconnect. Windows should list **Remote Audio** as a recording device. This forwards your Mac microphone to the Windows session.

## Hands-free voice

Turn on **Listen for my wake phrase** to try “Hey” followed by your companion’s name. Wait for the orb to respond, then speak. A pause ends the request. Detection happens on your computer; only the request after activation goes to the voice service.

This feature is experimental and works in English. It can miss you or wake by mistake. A wake phrase is not proof of who is speaking. **Mute microphone** stops both wake listening and recording. Wake listening pauses while Settings is open or notdot speaks. Optional voice interruption uses separate echo-cancelled listening only during replies.

## Memory

Turn on **Remember useful details** to learn preferences, goals and important facts. New learned facts retain the user’s original evidence clause, preserving names, negation and qualifications instead of relying on an AI paraphrase. Fragments that drop a surrounding qualification are rejected. Correcting a fact retires other records containing that same outdated mixed quote, so it cannot remain in recall under a second label. Before saving a new fact from speech, notdot reads it back and listens for your answer. Say **“yes, please save that memory”** to save it, or **“no”** if it heard you wrongly. “Yes” alone, silence or Escape saves nothing. You can then repeat the corrected detail. This also applies to “Remember…” requests. Memory checks and spoken confirmations use your selected AI and voice services.

### Keep conversation history

Choose **This session only** (the default), **7 days**, **30 days**, **90 days** or **Until I delete it**, then save. Saved history helps you pick up a conversation after a restart or a model change. If you already enabled history, your existing exchanges are kept until you delete them. Earlier exchanges that had already been discarded cannot be recovered.

The retention period applies to everyone on this computer. Shortening it requires confirmation because saving removes older exchanges for everyone. Choosing **This session only** clears all saved local conversations. Sharing a Codex chat never grants access to another person’s local history.

With history enabled, use **Search my conversations** to find words in your questions or replies. Leave it blank to see recent exchanges. Open a result to review it or delete that exchange. Deleting it also removes its search entry and local summary. **Hide results** clears the search from the screen.

Only completed exchanges are saved. Your chosen model may receive recent messages and excerpts of relevant older replies even when learning is off. Forgetting a learned memory leaves the conversation intact, and deleting a conversation leaves learned memories intact. Resetting memory also clears the owner’s local conversation history. Provider chats are separate. Local conversation history is excluded from encrypted backups.

### Correct a memory by speaking

Say what changed, for example “Actually, my favourite tea is rooibos now.” If notdot already remembers something on that subject, it reads back both: “I'll replace ‘My favourite tea is jasmine’ with ‘my favourite tea is rooibos’.” Say **“yes, replace that memory”** to change it. “Yes, save that” or “Yes” alone does not replace anything, and other memories stay as they are. The old wording is kept in the memory's history, and summaries that used it are retired, so it won't come back from a later chat.

If notdot can't tell which saved detail you mean, it says what it found and asks you to name the old detail. Nothing changes until you confirm. Words you quote from someone else, a message or a web page are not treated as your own correction. A confirmation belongs to the person who was asked: if someone else speaks, or you press Escape, it is cancelled.

**Review memories** lets you read, confirm, correct and forget memories. **Tidy memories** reviews memories and makes shorter summaries. The review shows where a memory came from and how sure the AI was; that confidence is an estimate, not a guarantee.

Declining a proposed memory keeps it out of the memory ledger; it does not erase the original transcript from chat history. Unconfirmed proposals expire and are not kept across restarts.

With memory off, notdot stops saving and using memories. Existing memories stay on your computer, and voice notes and lists keep working. The current chat still has its own history, including anything already said or supplied to the model. Turning memory off does not erase that history.

**Reset memory** deletes all local memories, their older stored versions, reminders and suggestions, then starts a fresh companion chat. It keeps your notes and lists, settings and saved key. Old chats in Codex / ChatGPT, backups and other copies remain. The confirmation explains what will be removed; the reset cannot be undone.

A summary is checked separately from new facts. If it cannot be verified, notdot skips it and can still keep valid facts. The memory status tells you when a summary was skipped.

## Notes and lists

Dictate notes and lists by voice. They are kept exactly as you said them, separate from memories, reminders and chat history.

| Say | What happens |
| --- | --- |
| “Make a shopping list” | Creates a list called *shopping list*. |
| “Start a packing list with socks, a charger and a hat” | Creates the list with three items. |
| “Add oat milk to that list” | Adds to the list you used in the last two minutes. |
| “Take a note” | Asks for a name, then what the note should say. |
| “Read my packing list” or “What's on my shopping list?” | Reads it back. |
| “Tick off oat milk on the shopping list” | Marks the item done. |
| “Remove bread from that list” | Removes the item. |
| “Rename the shopping list to weekly shop” | Renames it. |
| “Find my note about the boiler” | Finds notes that mention it. |
| “What notes do I have?” | Lists their names. |
| “Delete the packing list” | Reads back what will go, then waits for **“yes, delete that list”**. |
| “Change my gate code note to say 5 5 5 1” | Reads back the new text, then waits for **“yes, replace that note”**. |

“That list” and “it” only mean the note or list you used in the last two minutes. If that is unclear, or two names match, notdot asks which one you mean. When you say “eggs and milk” without a pause between items, notdot asks whether that is one item or separate items. If notdot asks for a name or text, answer within a minute or say “Never mind”.

Saved notes stay on this computer. Your recognition service hears the dictation, including Codex if you enable it. Your voice service receives the words you ask notdot to read back.

Each person you add in **People and voices** has their own notes. Before anyone teaches notdot their voice, whoever uses your unlocked computer can use these notes, as with memories. Once voices are set up, notes need a recognised voice. Voice matching is a convenience, not a password.

**Notes & lists** in Settings shows the current person's notes. You can export one note or all of them as plain text, and delete a note after confirming. Closing Settings or a change of speaker clears them from the screen. Resetting memory does not delete notes.

## Encrypted backup

**Encrypted backup** saves the current person's memories and notes in one file, locked with a password you choose. Use at least 12 characters. notdot never stores the password and can't recover it. The owner's backup also keeps the orb colour, quiet hours, reminder limits and follow-up length.

A backup never includes voice-service keys, Codex sign-ins, saved voices, chat access, confirmations, or your microphone, wake, startup and check-in choices. It never includes anyone else's notes or memories.

To restore, enter the password and choose **Restore from backup…**. notdot checks the file and shows what it will add before anything changes. Restoring adds memories and notes and deletes nothing: memories you already have are skipped, and a note whose name is taken is added with “(restored)”. For the owner, the orb colour, quiet hours, reminder limits and follow-up length are replaced with the backup’s. If your notes, memories or settings change before you confirm, or someone else starts speaking, choose the backup again for a fresh preview. A wrong password, a damaged or changed file, or a backup from a newer notdot is refused without changing anything. If a restore is interrupted, notdot undoes it the next time it starts, keeping settings changed since. Until the undo finishes, notes and memories can be read but not changed, so nothing newer is lost.

## Reminders and check-ins

Remembering something does not give notdot permission to interrupt you. Choose one behaviour:

| Choice | What happens |
| --- | --- |
| Only when I speak | notdot responds when you address it. |
| Show quiet suggestions | A small dot on the orb shows that a suggestion is waiting. |
| Speak when allowed | notdot can speak reminders and check-ins you have allowed. |

Try “Remind me in ten minutes to take a break.” Use whole-number minutes, hours or days, up to 30 days. Other date formats are not supported yet. Ask “What are my reminders?” to hear what is waiting.

After a spoken update, ask “Why did you suggest that?”, say “Later” to snooze it for one hour, or “Stop asking about this” to dismiss that saved item. These phrases refer to the exact update spoken within the last two minutes; if that reference is unavailable, choose the item in Follow-ups.

Choose which suggested check-ins may be spoken. Quiet hours, the daily limit and the minimum gap can delay them. **Snooze** delays an item for an hour; **Dismiss** removes it from the list. These settings do not allow notdot to send messages, change files or take other outside actions without a separate request.

## Startup and updates

Choose **notdot → Check for Updates…** from the app menu, or open **Startup & updates** here. The same command is in the tray menu. On macOS, the notdot menu sits beside the Apple menu. The menu command checks straight away in a small update panel, without opening Settings; press Escape or **Close** to dismiss it. Installing always needs your approval.

**Start when I sign in** opens notdot after you sign in. You can choose to wait until Codex / ChatGPT opens. notdot’s conversation service runs separately, so the desktop window does not have to stay in front. Opening the desktop app in the background is available on macOS.

When update checks are on, notdot checks every six hours. It asks before installing, shows progress and restarts afterward. The same published installers are available from GitHub Releases.

## Connection and privacy

**Save troubleshooting report** writes a small JSON report to Downloads for you to review before sharing. It includes the app version, platform, connection state and service-readiness flags. It excludes API keys, authentication details, names, chats, memories and recordings. Reports are never uploaded automatically.

**Reconnect companion** restarts the conversation service. It interrupts any reply in progress. **Remove voice key** removes the saved service key.

Voice recordings go to the selected recognition service, and spoken replies are made by the selected voice service. Words from your request and relevant saved memories go to the model through the Codex tool. Saved notes and lists stay on this computer. Dictation goes to your recognition service, which can be Codex, and read-backs go to your voice service. Local memories are not separately encrypted by notdot; your computer’s account and backups matter. See [Security](../SECURITY.md) for the full boundaries.

If fallback wake recognition fails on a phrase, the primary detector keeps listening and the fallback can retry on the next phrase. Settings shows a short warning while that fallback failure remains unresolved. Initial model-loading or microphone errors still need attention; notdot does not silently grant microphone permission.

For a browser or desktop approval prompt, choose **Answer by voice** to hear the question and record a short reply. After the prompt finishes, say “Allow this action” or “Do not allow”. Your speech recognition service receives the short recording. You can also answer with the buttons or press Escape to decline.

On macOS, a desktop screenshot needs Screen Recording permission and separate approval for each image shared with Codex. Leave one window of the approved app visible before asking for a screenshot.
