//! Scoped, single-use authority for changing another Codex chat.
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    ReadOnly,
    Confirm,
    WhenAsked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Send,
    Steer,
    Stop,
    Status,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub action: Action,
    pub thread_id: String,
    pub title: String,
    #[serde(default)]
    pub unambiguous: bool,
    #[serde(default)]
    pub message: String,
}
impl Plan {
    pub fn from_tool_event(
        event: &serde_json::Value,
        source_thread: &str,
        source_turn: &str,
    ) -> Result<Option<Self>, String> {
        let item = &event["params"]["item"];
        if event["method"] != "item/completed"
            || event["params"]["threadId"] != source_thread
            || event["params"]["turnId"] != source_turn
            || item["type"] != "mcpToolCall"
            || item["server"] != "notdot_chats"
            || item["tool"] != "prepare_chat_action"
            || item["status"] != "completed"
            || !item["error"].is_null()
        {
            return Ok(None);
        }
        let contents = item["result"]["content"]
            .as_array()
            .ok_or("Chat action returned no result")?;
        for content in contents {
            if let Some(text) = content["text"].as_str().filter(|s| s.len() <= 8192) {
                let value: serde_json::Value =
                    serde_json::from_str(text).map_err(|_| "Invalid prepared chat action")?;
                if value["status"] == "prepared_only_not_executed" {
                    let plan: Self = serde_json::from_value(value["prepared_action"].clone())
                        .map_err(|_| "Invalid chat action")?;
                    plan.validate()?;
                    if item["arguments"]["thread_id"] != plan.thread_id
                        || item["arguments"]["action"]
                            != serde_json::to_value(plan.action).expect("serializable action")
                        || item["arguments"]["message"].as_str().unwrap_or("") != plan.message
                    {
                        return Err(
                            "Prepared chat action does not match the requested operation".into(),
                        );
                    }
                    return Ok(Some(plan));
                }
            }
        }
        Ok(None)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.thread_id.is_empty()
            || self.thread_id.len() > 100
            || !self
                .thread_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || self.title.trim().is_empty()
            || self.title.len() > 160
            || self.title.chars().any(char::is_control)
            || self.message.len() > 1000
            || self.message.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err("Invalid chat action".into());
        }
        if matches!(self.action, Action::Send | Action::Steer) == self.message.trim().is_empty() {
            return Err(
                "A send or instruction needs a message; stop and status must not include one"
                    .into(),
            );
        }
        Ok(())
    }
    pub fn question(&self) -> String {
        let destination = if self.unambiguous {
            self.title.clone()
        } else {
            let suffix: String = self
                .thread_id
                .chars()
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("{}, chat ending {}", self.title, suffix)
        };
        let detail = match self.action {
            Action::Send => format!("Send this to {}: {}", destination, self.message),
            Action::Steer => format!(
                "Change the running task in {}: {}",
                destination, self.message
            ),
            Action::Stop => format!("Stop the running task in {}", destination),
            Action::Status => format!("Check {}", destination),
        };
        let end = if detail.ends_with(['.', '?', '!']) {
            ""
        } else {
            "."
        };
        let phrase = match self.action {
            Action::Steer => "yes, add it",
            Action::Send => "yes, send it",
            Action::Stop => "yes, stop it",
            Action::Status => self.confirmation_phrase(),
        };
        format!("{detail}{end} This uses the chat’s permissions. Say {phrase}, or no.")
    }
    fn confirmation_phrase(&self) -> &'static str {
        match self.action {
            Action::Send => "yes, please send that message",
            Action::Steer => "yes, please add that instruction",
            Action::Stop => "yes, please stop that task",
            Action::Status => "yes, please check that chat",
        }
    }
}
fn words(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}
/// Only exact direct commands can bypass read-back. Conversational requests fall
/// back to confirmation; historical text and a model's paraphrase cannot authorize.
pub fn directly_requested(text: &str, plan: &Plan) -> bool {
    if !plan.unambiguous {
        return false;
    }
    let text = text.trim();
    let title = plan.title.trim();
    let message = plan.message.trim();
    match plan.action {
        Action::Send | Action::Steer => [
            format!("tell {title} to "),
            format!("tell the {title} chat to "),
            format!("send to {title} "),
            format!("send to the {title} chat "),
        ]
        .iter()
        .any(|prefix| {
            text.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                && text.get(prefix.len()..) == Some(message)
        }),
        Action::Stop => {
            text.eq_ignore_ascii_case(&format!("stop {title}"))
                || text.eq_ignore_ascii_case(&format!("stop the {title} chat"))
        }
        Action::Status => true,
    }
}
pub enum Decision {
    Ask(String),
    Execute(Authorised),
}
/// Delimited, explicit suffixes only. A mention inside a task, a negation or a
/// model's invented notification flag is not permission to interrupt later.
pub fn completion_request(text: &str) -> (&str, bool) {
    let text = text.trim();
    let candidate = text.trim_end_matches(['.', '!', '?']);
    for separator in [", and ", " and ", ", then ", " then "] {
        for notice in [
            "let me know when it's done",
            "let me know when it’s done",
            "let me know when it is done",
            "let me know when it's finished",
            "let me know when it’s finished",
            "let me know when it is finished",
            "tell me when it's done",
            "tell me when it’s done",
            "tell me when it is done",
            "tell me when it's finished",
            "tell me when it’s finished",
            "tell me when it is finished",
            "tell me when it finishes",
        ] {
            let suffix = format!("{separator}{notice}");
            if candidate.len() > suffix.len() {
                let start = candidate.len() - suffix.len();
                if candidate
                    .get(start..)
                    .is_some_and(|s| s.eq_ignore_ascii_case(&suffix))
                {
                    return (candidate[..start].trim_end(), true);
                }
            }
        }
    }
    (text, false)
}
/// Local capture-time snapshot. No task content or model-supplied turn IDs.
#[derive(Default)]
pub struct Targets(pub(crate) Vec<Target>);
pub(crate) struct Target {
    pub thread: String,
    pub title: String,
    pub turn: Option<String>,
}

fn strip_command<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())?
        .eq_ignore_ascii_case(prefix)
        .then(|| text[prefix.len()..].trim())
}

/// An answer arriving after the prompt closed must never become a fresh
/// instruction to the companion model.
pub fn expired_task_answer(text: &str) -> bool {
    let answer = words(text);
    let phrase = answer
        .strip_prefix("i told you ")
        .or_else(|| answer.strip_prefix("i said "))
        .unwrap_or(&answer);
    matches!(
        phrase,
        "yes add it"
            | "yes send it"
            | "yes stop it"
            | "yes please add that instruction"
            | "yes please send that message"
            | "yes please stop that task"
    )
}

/// Only discard an address when the rest is a complete correction.
pub fn addressed_correction<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let body = strip_command(text.trim(), "hey ")?;
    let prefix = body.get(..name.len())?;
    if name.is_empty() || !prefix.eq_ignore_ascii_case(name) {
        return None;
    }
    let rest = body.get(name.len()..)?;
    let command = rest.trim_start_matches([' ', ',', '.', '!', '…']);
    if rest == command {
        return None;
    }
    correction(command).map(|_| command)
}

/// Only an explicit task correction can take this shortcut. “Actually” by
/// itself often redirects a conversation, not a background job.
pub fn correction(text: &str) -> Option<&str> {
    let text = text.trim();
    // Consume only a short spoken preamble at the beginning. Never search
    // through a sentence for a command, or normalise the instruction itself.
    let mut body = text;
    for _ in 0..4 {
        let Some((lead, rest)) =
            body.split_once(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '…' | '—'))
        else {
            break;
        };
        if !["actually", "um", "uh", "erm", "er", "please"]
            .iter()
            .any(|word| lead.eq_ignore_ascii_case(word))
        {
            break;
        }
        body = rest
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '…' | '—'));
    }
    [
        "change the running task to ",
        "tell the running task to ",
        "change the current task to ",
        "change that task to ",
        "for the running task, ",
    ]
    .iter()
    .find_map(|prefix| strip_command(body, prefix))
}

pub struct Authorised {
    expected_turn: Option<String>,
    plan: Plan,
    notify: bool,
    valid: Arc<AtomicBool>,
    expires: Instant,
}
impl Authorised {
    pub(crate) fn expected_turn(&self) -> Option<&str> {
        self.expected_turn.as_deref()
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
    /// Derived from the current spoken request, never from retrieved chat text.
    pub fn notify_on_completion(&self) -> bool {
        self.notify
    }
    pub fn is_valid(&self) -> bool {
        self.valid.load(Ordering::SeqCst) && Instant::now() < self.expires
    }
}
pub enum VoiceAnswer {
    Execute(Authorised),
    Declined,
    Retry(String),
    Unconfirmed,
}

struct Pending {
    expected_turn: Option<String>,
    id: String,
    plan: Plan,
    created: Instant,
    offered: bool,
    retried: bool,
    automatic: bool,
    notify: bool,
}
#[derive(Default)]
pub struct Consent {
    targets: Option<Targets>,
    mode: Mode,
    live: bool,
    transcript: String,
    turn: Option<String>,
    proposed: bool,
    pending: Option<Pending>,
    authority: Arc<AtomicBool>,
    issued_id: Option<String>,
}
impl Consent {
    pub fn begin(&mut self, mode: Mode, transcript: &str) {
        self.cancel();
        self.mode = mode;
        self.live = true;
        self.authority = Arc::new(AtomicBool::new(true));
        self.transcript = transcript.chars().take(24000).collect();
        self.proposed = false;
    }
    pub fn begin_voice(&mut self, mode: Mode, transcript: &str, targets: Targets) {
        self.begin(mode, transcript);
        self.targets = Some(targets);
    }

    /// Stage only the final transcript. A relative destination always gets
    /// read back, even when explicit named requests normally skip confirmation.
    pub fn stage_correction(&mut self) -> Result<String, String> {
        if !self.live || self.mode == Mode::ReadOnly {
            return Err("Chat changes are off. Nothing was sent.".into());
        }
        let message = correction(&self.transcript).ok_or("Please repeat the task change.")?;
        let tasks = self
            .targets
            .as_ref()
            .ok_or("Please repeat the task change.")?;
        let target = match tasks.0.as_slice() {
            [] => return Err("I couldn’t find a running task to change. Nothing was sent.".into()),
            [task] => task,
            _ => {
                return Err(
                    "More than one task was running. Please name the chat and the change.".into(),
                );
            }
        };
        let plan = Plan {
            action: Action::Steer,
            thread_id: target.thread.clone(),
            title: target.title.clone(),
            unambiguous: false,
            message: message.to_owned(),
        };
        if plan.validate().is_err() {
            return Err("Please give a shorter instruction for the task.".into());
        }
        self.bind("local-correction");
        self.stage("local-correction", plan)?;
        self.pending()
            .ok_or_else(|| "That task change expired.".into())
    }
    pub fn bind(&mut self, turn: &str) {
        if self.live && self.turn.is_none() {
            self.turn = Some(turn.into());
        }
    }
    pub fn stage(&mut self, turn: &str, mut plan: Plan) -> Result<(), String> {
        plan.validate()?;
        if self.turn.as_deref() != Some(turn)
            || self.proposed
            || (self.mode == Mode::ReadOnly && plan.action != Action::Status)
        {
            return Err("Chat control is disabled or this request is no longer current".into());
        }
        let (instruction, notify) = completion_request(&self.transcript);
        // Some model calls include the routing command in their message. Strip
        // only a literal, current command addressed to the verified unique chat.
        // Never rewrite a paraphrase, negation, quotation or command punctuation.
        if matches!(plan.action, Action::Send | Action::Steer)
            && plan.unambiguous
            && plan.message.trim() == self.transcript.trim()
        {
            let text = instruction;
            for prefix in [
                format!("Tell {} to ", plan.title),
                format!("Tell the {} chat to ", plan.title),
                format!("Send to {} ", plan.title),
                format!("Send to the {} chat ", plan.title),
            ] {
                if text
                    .get(..prefix.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
                    && let Some(message) = text.get(prefix.len()..).map(str::trim)
                    && !message.is_empty()
                {
                    plan.message = message.into();
                    break;
                }
            }
        }
        // Only remove the literal notification suffix. Never alter the task's
        // punctuation, casing or internal whitespace to gain automatic consent.
        if notify && matches!(plan.action, Action::Send | Action::Steer) {
            let (message, included) = completion_request(&plan.message);
            if included {
                plan.message = message.to_owned();
            }
        }
        let automatic = plan.action == Action::Status
            || (self.mode == Mode::WhenAsked && directly_requested(instruction, &plan));
        let expected_turn = match (&self.targets, plan.action) {
            (Some(targets), Action::Steer | Action::Stop) => Some(targets.0.iter()
                .find(|task| task.thread == plan.thread_id)
                .and_then(|task| task.turn.clone())
                .ok_or("That task wasn’t running when you started speaking. Please check the chat.")?),
            _ => None,
        };
        self.proposed = true;
        let notify = notify && matches!(plan.action, Action::Send | Action::Steer);
        self.pending = Some(Pending {
            expected_turn,
            id: format!("session-{}", uuid::Uuid::new_v4()),
            plan,
            created: Instant::now(),
            offered: false,
            retried: false,
            automatic,
            notify,
        });
        self.issued_id = self.pending.as_ref().map(|p| p.id.clone());
        Ok(())
    }
    fn prune(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.created.elapsed() > Duration::from_secs(120))
        {
            self.pending = None;
        }
    }
    pub fn waiting(&mut self) -> bool {
        self.prune();
        self.pending.is_some()
    }
    pub fn pending(&mut self) -> Option<String> {
        self.prune();
        self.pending
            .as_ref()
            .filter(|p| !p.offered)
            .map(|p| p.id.clone())
    }
    pub fn question(&mut self, id: &str) -> Result<Decision, String> {
        self.prune();
        let p = self
            .pending
            .as_mut()
            .filter(|p| p.id == id && !p.offered)
            .ok_or("That chat action expired")?;
        if p.automatic {
            let p = self.pending.take().expect("checked proposal");
            return Ok(Decision::Execute(Authorised {
                plan: p.plan,
                expected_turn: p.expected_turn,
                notify: p.notify,
                valid: self.authority.clone(),
                expires: p.created + Duration::from_secs(120),
            }));
        }
        p.offered = true;
        p.created = Instant::now();
        let mut question = p.plan.question();
        if p.notify {
            question.push_str(" I'll report when that Codex turn ends, respecting quiet hours.");
        }
        Ok(Decision::Ask(question))
    }
    pub fn answer(&mut self, id: &str, text: &str) -> Result<Option<Authorised>, String> {
        Ok(match self.decide(id, text, false)? {
            VoiceAnswer::Execute(plan) => Some(plan),
            _ => None,
        })
    }

    pub fn answer_voice(&mut self, id: &str, text: &str) -> Result<VoiceAnswer, String> {
        self.decide(id, text, true)
    }

    fn decide(&mut self, id: &str, text: &str, voice: bool) -> Result<VoiceAnswer, String> {
        self.prune();
        let p = self
            .pending
            .as_mut()
            .filter(|p| p.id == id && p.offered)
            .ok_or("That chat confirmation expired")?;
        let expected = if p.plan.action == Action::Stop {
            "yes stop it"
        } else {
            "yes send it"
        };
        let answer = words(text);
        let approved = answer == expected
            || answer == words(p.plan.confirmation_phrase())
            || (p.plan.action == Action::Steer && answer == "yes add it");
        if !approved {
            let declined = answer.split_whitespace().any(|word| {
                matches!(
                    word,
                    "no" | "nope"
                        | "cancel"
                        | "stop"
                        | "not"
                        | "don"
                        | "dont"
                        | "never"
                        | "nevermind"
                        | "deny"
                        | "abort"
                )
            });
            // Keep the same proposal, task turn and deadline. Only an exact
            // answer on the next capture can authorise the change.
            if voice && p.plan.action == Action::Steer && !declined && !p.retried {
                p.retried = true;
                return Ok(VoiceAnswer::Retry(format!(
                    "I didn’t catch that. Say {}, or no.",
                    p.plan.confirmation_phrase()
                )));
            }
            self.pending = None;
            return Ok(if declined {
                VoiceAnswer::Declined
            } else {
                VoiceAnswer::Unconfirmed
            });
        }
        let p = self.pending.take().expect("checked proposal");
        Ok(VoiceAnswer::Execute(Authorised {
            plan: p.plan,
            expected_turn: p.expected_turn,
            notify: p.notify,
            valid: self.authority.clone(),
            expires: p.created + Duration::from_secs(120),
        }))
    }
    pub fn cancel_id(&mut self, id: &str) {
        if self.issued_id.as_deref() == Some(id) {
            self.cancel();
        }
    }
    pub fn cancel(&mut self) {
        self.authority.store(false, Ordering::SeqCst);
        self.issued_id = None;
        self.pending = None;
        self.live = false;
        self.targets = None;
        self.turn = None;
        self.transcript.clear();
    }
}

impl Drop for Consent {
    fn drop(&mut self) {
        self.authority.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn running() -> Target {
        Target {
            thread: "chat-one".into(),
            title: "Website".into(),
            turn: Some("turn-A".into()),
        }
    }

    #[test]
    fn spoken_preambles_do_not_change_or_invent_instructions() {
        for text in [
            "Actually, um, change that task to end immediately with the word silver moon.",
            "Um... Actually — please change that task to end immediately with the word silver moon.",
            "Actually… erm, change that task to end immediately with the word silver moon.",
        ] {
            assert_eq!(
                correction(text),
                Some("end immediately with the word silver moon.")
            );
        }
        for text in [
            "Actually, um, don't change that task to blue",
            "Did you change that task to blue?",
            "Actually, say change that task to blue",
            "Um, actually, what is five plus seven?",
        ] {
            assert_eq!(correction(text), None);
        }
        assert_eq!(
            correction("Actually, uh, change that task to Keep ‘um’ in the text."),
            Some("Keep ‘um’ in the text.")
        );
    }

    #[test]
    fn voice_retry_preserves_turn_and_deadline_and_never_guesses() {
        let mut consent = Consent::default();
        let mut offer = || {
            consent.begin_voice(
                Mode::Confirm,
                "Change that task to finish now",
                Targets(vec![running()]),
            );
            let id = consent.stage_correction().unwrap();
            consent.question(&id).unwrap();
            (std::mem::take(&mut consent), id)
        };
        for reply in ["No.", "No, don't.", "Cancel", "Do not allow", "Stop"] {
            let (mut c, id) = offer();
            assert!(matches!(
                c.answer_voice(&id, reply).unwrap(),
                VoiceAnswer::Declined
            ));
            assert!(!c.waiting());
        }
        for reply in ["Yes", "yes edit", "add it", "yes add it later"] {
            let (mut c, id) = offer();
            let created = c.pending.as_ref().unwrap().created;
            assert!(matches!(
                c.answer_voice(&id, reply).unwrap(),
                VoiceAnswer::Retry(_)
            ));
            assert!(c.answer_voice("wrong", "yes add it").is_err());
            assert_eq!(c.pending.as_ref().unwrap().created, created);
            let VoiceAnswer::Execute(plan) = c
                .answer_voice(&id, "Yes, please add that instruction.")
                .unwrap()
            else {
                panic!()
            };
            assert_eq!(plan.expected_turn(), Some("turn-A"));
            assert!(c.answer_voice(&id, "yes add it").is_err());
        }
        let (mut c, id) = offer();
        c.answer_voice(&id, "yes").unwrap();
        assert!(matches!(
            c.answer_voice(&id, "yes").unwrap(),
            VoiceAnswer::Unconfirmed
        ));
        assert!(!c.waiting());
        let (mut c, id) = offer();
        c.answer_voice(&id, "yes").unwrap();
        c.cancel_id(&id);
        assert!(c.answer_voice(&id, "yes add it").is_err());
        let (mut c, id) = offer();
        c.answer_voice(&id, "yes").unwrap();
        c.pending.as_mut().unwrap().created = Instant::now() - Duration::from_secs(121);
        assert!(c.answer_voice(&id, "yes add it").is_err());
        assert!(expired_task_answer("I told you, yes. Add it."));
    }

    #[test]
    fn addressed_corrections_reject_third_person_statements() {
        assert_eq!(
            addressed_correction("Hey Ava, change that task to Blue.", "Ava"),
            Some("change that task to Blue.")
        );
        assert!(addressed_correction("Hey Ava, change that task to Blue.", "Anna").is_none());
        assert!(correction("They change that task to Blue.").is_none());
    }
    #[test]
    fn correction_needs_an_explicit_answer_even_in_direct_mode() {
        let transcript =
            "Change that task to end the story immediately with the words blue umbrella.";
        let mut consent = Consent::default();
        for answer in ["no", "yes", "yes add it later", "Yes, add it."] {
            consent.begin_voice(Mode::WhenAsked, transcript, Targets(vec![running()]));
            let id = consent.stage_correction().unwrap();
            let Decision::Ask(question) = consent.question(&id).unwrap() else {
                panic!()
            };
            assert!(question.contains("Website") && question.contains("blue umbrella."));
            let change = consent.answer(&id, answer).unwrap();
            assert_eq!(change.is_some(), answer == "Yes, add it.");
            if let Some(change) = change {
                assert_eq!(change.expected_turn(), Some("turn-A"));
                assert_eq!(
                    change.plan().message,
                    "end the story immediately with the words blue umbrella."
                );
            }
        }
        for phrase in [
            "Yes. Please add that instruction.",
            "Yes, add it.",
            "Yes, send it.",
            "Yes, stop it.",
        ] {
            assert!(expired_task_answer(phrase));
        }
        assert!(!expired_task_answer("Yes, add it to my shopping list"));
        assert!(correction("Did they change that task to use blue?").is_none());
        assert!(correction("Don't change that task to use blue.").is_none());
    }

    #[test]
    fn corrections_are_explicit_and_preserve_the_final_words() {
        for text in [
            "Actually, what's five plus seven?",
            "Don't change the running task to delete it",
            "Take a note called change the running task to blue",
            "Actually…",
            "change the running task today",
        ] {
            assert!(correction(text).is_none());
        }
        for mode in [Mode::Confirm, Mode::WhenAsked] {
            let mut consent = Consent::default();
            consent.begin_voice(
                mode,
                "Actually, tell the running task to Draft ONLY. Do not send.",
                Targets(vec![running()]),
            );
            let id = consent.stage_correction().unwrap();
            let Decision::Ask(question) = consent.question(&id).unwrap() else {
                panic!()
            };
            assert!(question.contains("Website") && question.contains("Draft ONLY. Do not send."));
            let approved = consent
                .answer(&id, "Yes, please add that instruction.")
                .unwrap()
                .unwrap();
            assert_eq!(approved.expected_turn(), Some("turn-A"));
            assert_eq!(approved.plan().message, "Draft ONLY. Do not send.");
            assert!(consent.answer(&id, "yes send it").is_err());
            consent.begin(mode, "something else");
            assert!(!approved.is_valid());
        }
    }
    #[test]
    fn corrections_never_guess_or_reuse_approval() {
        let mut c = Consent::default();
        let text = "Change the current task to draft it";
        for (mode, targets) in [
            (Mode::ReadOnly, vec![running()]),
            (Mode::Confirm, vec![]),
            (Mode::Confirm, vec![running(), running()]),
            (
                Mode::WhenAsked,
                vec![Target {
                    turn: None,
                    ..running()
                }],
            ),
        ] {
            c.begin_voice(mode, text, Targets(targets));
            assert!(c.stage_correction().is_err());
            assert!(!c.waiting());
        }
        c.begin_voice(Mode::Confirm, text, Targets(vec![running()]));
        let old = c.stage_correction().unwrap();
        c.question(&old).unwrap();
        c.begin_voice(
            Mode::Confirm,
            "Tell the running task to use blue",
            Targets(vec![running()]),
        );
        let next = c.stage_correction().unwrap();
        assert!(c.answer(&old, "yes send it").is_err());
        c.question(&next).unwrap();
        assert!(c.answer(&next, "no").unwrap().is_none());
        assert!(!c.waiting());
    }
    fn plan() -> Plan {
        Plan {
            action: Action::Send,
            thread_id: "chat-one".into(),
            title: "Website".into(),
            unambiguous: true,
            message: "make the button clearer".into(),
        }
    }
    #[test]
    fn a_prepared_action_requires_the_exact_tool_and_source_turn() {
        use serde_json::json;
        let p = plan();
        let mut event = json!({"method":"item/completed","params":{"threadId":"source","turnId":"t","item":{"type":"mcpToolCall","server":"notdot_chats","tool":"prepare_chat_action","status":"completed","arguments":{"action":"send","thread_id":"chat-one","message":p.message},"result":{"content":[{"type":"text","text":json!({"status":"prepared_only_not_executed","prepared_action":p}).to_string()}]}}}});
        assert!(
            Plan::from_tool_event(&event, "source", "t")
                .unwrap()
                .is_some()
        );
        assert!(
            Plan::from_tool_event(&event, "source", "stale")
                .unwrap()
                .is_none()
        );
        event["params"]["item"]["arguments"]["message"] = "altered".into();
        assert!(Plan::from_tool_event(&event, "source", "t").is_err());
        event["params"]["item"]["server"] = "untrusted_server".into();
        assert!(
            Plan::from_tool_event(&event, "source", "t")
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn issued_authority_is_revoked_by_escape_or_a_new_request() {
        let mut c = Consent::default();
        c.begin(Mode::WhenAsked, "Tell Website to make the button clearer");
        c.bind("t");
        c.stage("t", plan()).unwrap();
        let id = c.pending().unwrap();
        let Decision::Execute(authority) = c.question(&id).unwrap() else {
            panic!("direct request should execute")
        };
        assert!(authority.is_valid());
        c.cancel_id(&id);
        assert!(!authority.is_valid());
        c.begin(Mode::WhenAsked, "Tell Website to make the button clearer");
        c.bind("t2");
        c.stage("t2", plan()).unwrap();
        let id = c.pending().unwrap();
        let Decision::Execute(authority) = c.question(&id).unwrap() else {
            panic!("direct request should execute")
        };
        c.begin(Mode::ReadOnly, "new request");
        assert!(!authority.is_valid());
    }
    #[test]
    fn read_only_is_default_and_cannot_stage_a_write() {
        let mut c = Consent::default();
        c.bind("t");
        assert!(c.stage("t", plan()).is_err());
    }
    #[test]
    fn confirmation_is_scoped_and_single_use() {
        let mut c = Consent::default();
        c.begin(Mode::Confirm, "Tell Website to make the button clearer");
        c.bind("t");
        c.stage("t", plan()).unwrap();
        let id = c.pending().unwrap();
        assert!(c.answer(&id, "yes send it").is_err());
        assert!(matches!(c.question(&id).unwrap(), Decision::Ask(_)));
        assert!(c.pending().is_none());
        assert!(
            c.waiting(),
            "offered confirmation must block speaker switches"
        );
        assert!(c.answer(&id, "yes send it").unwrap().is_some());
        assert!(c.answer(&id, "yes send it").is_err());
    }
    #[test]
    fn longer_chat_confirmations_are_exact_and_action_specific() {
        for (action, phrase, legacy) in [
            (
                Action::Send,
                "Yes, please send that message!",
                "yes send it",
            ),
            (
                Action::Steer,
                "Yes, please add that instruction.",
                "yes send it",
            ),
            (Action::Stop, "Yes, please stop that task.", "yes stop it"),
        ] {
            for answer in [
                phrase,
                legacy,
                "yes",
                "yes please do not send that message",
                "yes please send that message no",
                "yes please save that memory",
                if action == Action::Stop {
                    "yes please send that message"
                } else {
                    "yes please stop that task"
                },
            ] {
                let mut consent = Consent::default();
                consent.begin(Mode::Confirm, "Please control this chat");
                consent.bind("turn");
                let mut requested = plan();
                requested.action = action;
                if matches!(action, Action::Stop | Action::Status) {
                    requested.message.clear();
                }
                consent.stage("turn", requested).unwrap();
                let id = consent.pending().unwrap();
                assert!(matches!(consent.question(&id).unwrap(), Decision::Ask(_)));
                let approved = consent.answer(&id, answer).unwrap().is_some();
                assert_eq!(
                    approved,
                    answer == phrase || answer == legacy,
                    "{action:?}: {answer}"
                );
            }
        }
    }
    #[test]
    fn when_asked_requires_the_exact_current_request() {
        let p = plan();
        assert!(directly_requested(
            "Tell Website to make the button clearer",
            &p
        ));
        for s in [
            "Do not tell Website to make the button clearer",
            "What does tell Website to make the button clearer mean?",
            "Tell Website to delete the repository",
            "Read the Website chat",
            "\"Tell Website to make the button clearer\"",
        ] {
            assert!(!directly_requested(s, &p));
        }
        let mut c = Consent::default();
        c.begin(Mode::WhenAsked, "Read Website");
        c.bind("t");
        c.stage("t", p).unwrap();
        let id = c.pending().unwrap();
        assert!(matches!(c.question(&id).unwrap(), Decision::Ask(_)));
        assert!(c.answer(&id, "yes").unwrap().is_none());
    }
    #[test]
    fn routing_words_are_removed_only_from_an_exact_current_direct_command() {
        let mut c = Consent::default();
        let text = "Tell the Website chat to run rm -r ./cache.";
        c.begin(Mode::WhenAsked, text);
        c.bind("t");
        let mut p = plan();
        p.message = text.into();
        c.stage("t", p).unwrap();
        let id = c.pending().unwrap();
        let Decision::Execute(authority) = c.question(&id).unwrap() else {
            panic!("an exact routed instruction should not need a second approval")
        };
        assert_eq!(authority.plan().message, "run rm -r ./cache.");
        for transcript in [
            "Don't tell the Website chat to run rm -r ./cache.",
            "Tell the Website chat to run rm r ./cache.",
            "\"Tell the Website chat to run rm -r ./cache.\"",
        ] {
            c.begin(Mode::WhenAsked, transcript);
            c.bind("t");
            let mut p = plan();
            p.message = text.into();
            c.stage("t", p).unwrap();
            let id = c.pending().unwrap();
            assert!(matches!(c.question(&id).unwrap(), Decision::Ask(_)));
        }
    }

    #[test]
    fn instruction_case_is_preserved_even_when_destination_case_differs() {
        let mut p = plan();
        p.message = "rename Cache to Archive".into();
        assert!(directly_requested(
            "tell WEBSITE to rename Cache to Archive",
            &p
        ));
        assert!(!directly_requested(
            "Tell Website to rename cache to archive",
            &p
        ));
        p.message = "read \"two  spaces.txt\"".into();
        assert!(!directly_requested(
            "Tell Website to read \"two spaces.txt\"",
            &p
        ));
        assert!(directly_requested(
            "Tell Website to read \"two  spaces.txt\"",
            &p
        ));
    }
    #[test]
    fn changing_command_punctuation_never_bypasses_confirmation() {
        let mut p = plan();
        p.message = "run rm r ./cache".into();
        assert!(!directly_requested("Tell Website to run rm -r ./cache", &p));
        p.message = "run rm -r ./cache".into();
        assert!(directly_requested("Tell Website to run rm -r ./cache", &p));
    }
    #[test]
    fn a_non_unique_destination_always_requires_read_back() {
        let mut c = Consent::default();
        c.begin(Mode::WhenAsked, "Tell Website to make the button clearer");
        c.bind("t");
        let mut p = plan();
        p.unambiguous = false;
        c.stage("t", p).unwrap();
        let id = c.pending().unwrap();
        let Decision::Ask(question) = c.question(&id).unwrap() else {
            panic!("ambiguous destination cannot execute automatically")
        };
        assert!(question.contains("chat ending"));
    }
    #[test]
    fn stale_and_repeated_proposals_cannot_execute() {
        let mut c = Consent::default();
        c.begin(Mode::WhenAsked, "Tell Website to make the button clearer");
        c.bind("new");
        assert!(c.stage("old", plan()).is_err());
        c.stage("new", plan()).unwrap();
        assert!(c.stage("new", plan()).is_err());
        let id = c.pending().unwrap();
        c.pending.as_mut().unwrap().created = Instant::now() - Duration::from_secs(121);
        assert!(c.question(&id).is_err());
        c.begin(Mode::Confirm, "new request");
        assert!(c.answer(&id, "yes send it").is_err());
    }
    #[test]
    fn direct_request_executes_once_and_changes_need_fresh_authority() {
        let mut c = Consent::default();
        c.begin(Mode::WhenAsked, "Tell Website to make the button clearer");
        c.bind("t");
        c.stage("t", plan()).unwrap();
        let id = c.pending().unwrap();
        assert!(matches!(c.question(&id).unwrap(), Decision::Execute(_)));
        assert!(c.question(&id).is_err());
        c.cancel();
        assert!(c.stage("t", plan()).is_err());
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    fn stage(text: &str, mode: Mode, message: &str) -> (Consent, String) {
        let mut c = Consent::default();
        c.begin(mode, text);
        c.bind("turn");
        c.stage(
            "turn",
            Plan {
                action: Action::Send,
                thread_id: "target".into(),
                title: "Website".into(),
                unambiguous: true,
                message: message.into(),
            },
        )
        .unwrap();
        let id = c.pending().unwrap();
        (c, id)
    }
    #[test]
    fn explicit_suffix_is_host_verified_and_never_forwarded_as_task_work() {
        for message in [
            "make the button clearer",
            "make the button clearer, and let me know when it's done",
            "Tell Website to make the button clearer, and let me know when it's done",
        ] {
            let (mut c, id) = stage(
                "Tell Website to make the button clearer, and let me know when it's done",
                Mode::WhenAsked,
                message,
            );
            let Decision::Execute(a) = c.question(&id).unwrap() else {
                panic!("exact command needs no extra confirmation")
            };
            assert!(a.notify_on_completion());
            assert_eq!(a.plan().message, "make the button clearer");
        }
    }
    #[test]
    fn a_completion_notice_never_bypasses_action_confirmation_or_read_only() {
        let (mut c, id) = stage(
            "Tell Website to make the button clearer, and let me know when it's done",
            Mode::Confirm,
            "make the button clearer",
        );
        let Decision::Ask(q) = c.question(&id).unwrap() else {
            panic!()
        };
        assert!(q.contains("report"));
        assert!(c.answer(&id, "yes").unwrap().is_none());
        let (mut c, id) = stage(
            "Tell Website to make the button clearer, and let me know when it's done",
            Mode::Confirm,
            "make the button clearer",
        );
        c.question(&id).unwrap();
        assert!(
            c.answer(&id, "yes send it")
                .unwrap()
                .unwrap()
                .notify_on_completion()
        );
        let mut c = Consent::default();
        c.begin(
            Mode::ReadOnly,
            "Tell Website to do it and let me know when it's done",
        );
        c.bind("turn");
        assert!(
            c.stage(
                "turn",
                Plan {
                    action: Action::Send,
                    thread_id: "target".into(),
                    title: "Website".into(),
                    unambiguous: true,
                    message: "do it".into()
                }
            )
            .is_err()
        );
    }
    #[test]
    fn no_notice_from_a_mention_negation_or_invented_model_suffix() {
        for suffix in [
            ", and let me know when it is done.",
            " and tell me when it is finished!",
            " and let me know when it’s done",
        ] {
            let text = format!("Tell Website to make it clearer{suffix}");
            assert_eq!(
                completion_request(&text),
                ("Tell Website to make it clearer", true)
            );
        }

        for text in [
            "Tell Website to write about 'let me know when it is done'",
            "Tell Website to make the button clearer, and don't let me know when it's done",
            "Tell Website to make the button clearer",
        ] {
            assert!(!completion_request(text).1);
        }
        let (mut c, id) = stage(
            "Tell Website to make the button clearer",
            Mode::Confirm,
            "make the button clearer, and let me know when it's done",
        );
        c.question(&id).unwrap();
        assert!(
            !c.answer(&id, "yes send it")
                .unwrap()
                .unwrap()
                .notify_on_completion()
        );
    }
}
