use super::AppState;
use chrono::{Local, TimeZone, Timelike};
use notdot_core::initiative::{Behaviour, Entry, Journal};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::State;
use tokio::sync::Mutex;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Clone, Default, Serialize)]
pub struct Status {
    pub available: usize,
    pub announce: Option<String>,
    pub task_report: bool,
    pub error: Option<String>,
    pub tasks: notdot_core::task_awareness::Awareness,
}
fn visible_to(entry: &Entry, profile: &notdot_core::profiles::ProfileId) -> bool {
    entry.origin_allowed()
        && entry
            .profile_origin
            .as_ref()
            .is_none_or(|origin| &origin.turn.profile == profile)
}
pub struct Initiative {
    journal: Mutex<Journal>,
    path: PathBuf,
    error: Mutex<Option<String>>,
    refresh: Mutex<()>,
    cancellation: AtomicU64,
}
impl Initiative {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
            return Err("Follow-up journal is too large".into());
        }
        let journal = match std::fs::read(&path) {
            Ok(bytes) if bytes.len() <= 1024 * 1024 => serde_json::from_slice::<Journal>(&bytes)
                .map_err(|e| format!("Read follow-ups: {e}"))?,
            Ok(_) => return Err("Follow-up journal is too large".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Journal::default(),
            Err(e) => return Err(format!("Read follow-ups: {e}")),
        };
        if journal.entries.len() > 256 {
            return Err("Too many follow-ups in journal".into());
        }
        Ok(Self {
            journal: Mutex::new(journal),
            path,
            error: Mutex::new(None),
            refresh: Mutex::new(()),
            cancellation: AtomicU64::new(0),
        })
    }
    async fn save(&self, journal: &Journal) -> Result<(), String> {
        let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let temp = path.with_extension("tmp");
            let mut o = std::fs::OpenOptions::new();
            o.write(true).truncate(true).create(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            let mut f = o.open(&temp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            std::fs::rename(temp, path)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("Save follow-ups: {e}"))
    }
    pub fn cancel(&self) {
        self.cancellation.fetch_add(1, Ordering::Relaxed);
    }
    pub async fn remove_inferred(&self, id: Option<&str>) -> Result<(), String> {
        let mut j = self.journal.lock().await;
        let mut updated = j.clone();
        updated.entries.retain(|e| {
            !e.source.starts_with("memory:")
                || id.is_some_and(|id| e.source != format!("memory:{id}"))
        });
        if updated != *j {
            self.save(&updated).await?;
            *j = updated;
        }
        Ok(())
    }
    pub async fn status(
        &self,
        policy: &notdot_core::initiative::Policy,
        profile: &notdot_core::profiles::ProfileId,
    ) -> Status {
        let j = self.journal.lock().await;

        let filtered;
        let j = if j.entries.iter().all(|entry| visible_to(entry, profile)) {
            &*j
        } else {
            filtered = Journal {
                entries: j
                    .entries
                    .iter()
                    .filter(|entry| visible_to(entry, profile))
                    .cloned()
                    .collect(),
                day: j.day.clone(),
                delivered_today: j.delivered_today,
                last_delivery: j.last_delivery,
                last_entry: j.last_entry.clone(),
                standing_instruction: None,
            };
            &filtered
        };
        let date = Local::now();
        let next = j.next(
            policy,
            now(),
            &date.format("%Y-%m-%d").to_string(),
            (date.hour() * 60 + date.minute()) as u16,
        );
        Status {
            available: j.available(policy, now()).len(),
            announce: next.map(|e| e.id.clone()),
            task_report: next.is_some_and(|e| e.task_report()),
            error: self.error.lock().await.clone(),
            tasks: notdot_core::task_awareness::Awareness::new(
                j.entries
                    .iter()
                    .filter(|entry| visible_to(entry, profile))
                    .filter_map(|entry| entry.task_cue(now()).cloned())
                    .collect(),
            ),
        }
    }
    async fn add(&self, entry: Entry) -> Result<(), String> {
        let mut j = self.journal.lock().await;
        let mut updated = j.clone();
        updated.insert(entry, now())?;
        if updated != *j {
            self.save(&updated).await?;
            *j = updated;
        }
        Ok(())
    }
    pub async fn task_completed(
        &self,
        completion: &notdot_core::session_runtime::Completion,
    ) -> Result<(), String> {
        let time = now();
        let entry = Entry {
            id: uuid::Uuid::new_v4().to_string(), key: completion.key(),
            message: completion.message(), source: completion.key(),
            evidence: "Status from the exact Codex turn started by notdot. A completed turn does not independently verify external work.".into(),
            created: time, due: time, expires: time + 7 * 86400,
            permitted: completion.announce, delivered: false, dismissed: false,
            profile_origin: completion.origin.clone(),
            task: Some(completion.task()),
        };
        let mut journal = self.journal.lock().await;
        let mut updated = journal.clone();
        let mut entry = entry;
        if entry
            .task
            .as_ref()
            .is_some_and(|t| t.activity == notdot_core::task_awareness::Activity::Finished)
        {
            for watch in updated.entries.iter_mut().filter(|watch| {
                !watch.dismissed
                    && watch.expires > time
                    && watch.source.strip_prefix("watch:") == Some(entry.key.as_str())
            }) {
                entry.permitted = true;
                watch.dismissed = true;
            }
        }
        if let Some(previous) = updated.entries.iter_mut().find(|e| {
            e.key == entry.key
                && e.expires > time
                && e.task.as_ref().is_some_and(|t| {
                    t.activity == notdot_core::task_awareness::Activity::Working
                        || t.activity == notdot_core::task_awareness::Activity::Attention
                            && entry.task.as_ref().is_some_and(|next| {
                                next.activity == notdot_core::task_awareness::Activity::Finished
                            })
                })
        }) {
            // A terminal result replaces the earlier attention notice. Preserve
            // acknowledgement and identity; duplicate terminal events remain no-ops.
            let id = previous.id.clone();
            let dismissed = previous.dismissed;
            *previous = entry;
            previous.id = id;
            previous.dismissed = dismissed;
        } else {
            updated.insert(entry, time)?;
        }
        if updated != *journal {
            self.save(&updated).await?;
            *journal = updated;
        }
        Ok(())
    }

    pub async fn record_accepted(
        &self,
        task: notdot_core::task_awareness::Task,
        origin: notdot_core::chat_tools::ChatPolicy,
    ) -> Result<(), String> {
        let mut journal = self.journal.lock().await;
        let time = now();
        let mut changed = journal.clone();
        changed.insert(
            Entry {
                id: uuid::Uuid::new_v4().to_string(),
                key: task.key.clone(),
                source: task.key.clone(),
                evidence: "Codex accepted this turn.".into(),
                message: task.description(),
                created: time,
                due: time,
                expires: time + 7 * 86400,
                permitted: false,
                delivered: true,
                dismissed: false,
                profile_origin: Some(origin),
                task: Some(task),
            },
            time,
        )?;
        if changed != *journal {
            self.save(&changed).await?;
            *journal = changed;
        }
        Ok(())
    }

    #[cfg(feature = "phones")]
    pub async fn phone_tasks(
        &self,
        profile: &notdot_core::profiles::ProfileId,
        roster: &notdot_core::profiles::Roster,
        live: Vec<notdot_core::task_awareness::Task>,
    ) -> (
        notdot_core::task_awareness::Awareness,
        Vec<serde_json::Value>,
        Vec<serde_json::Value>,
    ) {
        use notdot_core::task_awareness::Activity;
        let journal = self.journal.lock().await;
        let time = now();
        let mut entries: Vec<_> = journal
            .entries
            .iter()
            .rev()
            .filter(|e| {
                !e.dismissed
                    && e.expires > time
                    && e.profile_origin
                        .as_ref()
                        .is_none_or(|origin| &origin.turn.profile == profile)
                    && e.origin_allowed_with(roster)
            })
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.created));
        let mut tasks = live.clone();
        let mut rows: Vec<_> = live
            .iter()
            .map(|task| {
                let entry = entries.iter().copied().find(|entry| entry.key == task.key);
                (task, entry, true)
            })
            .collect();
        for entry in &entries {
            let Some(task) = entry.task.as_ref() else {
                continue;
            };
            if !live.iter().any(|known| known.key == task.key) {
                if entry.task_cue(time).is_some()
                    || (task.activity == Activity::Finished
                        && task.outcome == Outcome::Success
                        && time < entry.created.saturating_add(30))
                {
                    tasks.push(task.clone());
                }
                rows.push((task, Some(*entry), false));
            }
        }
        use notdot_core::task_awareness::Outcome;
        rows.sort_by_key(
            |(task, _, live)| match (&task.activity, task.outcome, live) {
                (Activity::Attention, _, _) => 0,
                (Activity::Working, _, true) => 1,
                (Activity::Working, _, false) => 2,
                (Activity::Finished, Outcome::Success, _) => 4,
                (Activity::Finished, _, _) => 3,
            },
        );
        let receipts = rows
            .into_iter()
            .take(20)
            .map(|(task, entry, live)| task_receipt(task, entry, live))
            .collect();
        let checkins = entries
            .iter()
            .filter(|entry| {
                !entry.delivered
                    && (entry.source.starts_with("watch:")
                        || entry.source == "Explicit spoken reminder")
            })
            .take(12)
            .map(|entry| {
                let watch = entry.source.strip_prefix("watch:");
                let detail = if watch.is_some_and(|key| !live.iter().any(|task| task.key == key)) {
                    format!("{} · Waiting for a status update from Codex", entry.message)
                } else {
                    entry.message.clone()
                };
                serde_json::json!({
                    "message": notdot_core::task_awareness::clean(&detail, 300),
                    "due": if watch.is_some() { None } else { Some(entry.due) },
                })
            })
            .collect();
        (
            notdot_core::task_awareness::Awareness::new(tasks),
            receipts,
            checkins,
        )
    }

    #[cfg(feature = "phones")]
    pub async fn task_chat(
        &self,
        profile: &notdot_core::profiles::ProfileId,
        key: &str,
        live: &[notdot_core::task_awareness::Task],
    ) -> Option<uuid::Uuid> {
        let j = self.journal.lock().await;
        let known = live.iter().any(|task| task.key == key)
            || j.entries.iter().any(|entry| {
                entry.key == key
                    && !entry.dismissed
                    && entry.task.is_some()
                    && entry.expires > now()
                    && visible_to(entry, profile)
            });
        if !known {
            return None;
        }
        let (thread, _) = key.strip_prefix("task:")?.split_once(':')?;
        uuid::Uuid::parse_str(thread).ok()
    }

    pub async fn standing_instruction(&self) -> Option<String> {
        self.journal.lock().await.standing_instruction.clone()
    }

    pub async fn standing_command(&self, text: &str, can_edit: bool) -> Option<String> {
        let text = text.trim();
        let command = text.trim_end_matches(['.', '?']).to_ascii_lowercase();
        if command == "read my standing instruction" {
            if !can_edit {
                return Some("Use your own profile to read standing instructions.".into());
            }
            return Some(
                self.standing_instruction()
                    .await
                    .unwrap_or_else(|| "You have no standing instruction.".into()),
            );
        }
        let new = if command == "clear my standing instruction" {
            None
        } else {
            let prefix = "save my standing instruction";
            let rest = command.strip_prefix(prefix)?;
            if !rest.is_empty() && !rest.starts_with([' ', ':', ',', '.']) {
                return None;
            }
            let value = text[prefix.len()..]
                .trim_start_matches([' ', ':', ',', '.'])
                .trim();
            let value = if value
                .get(..3)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("to "))
            {
                value[3..].trim_start()
            } else {
                value
            };
            if value.is_empty() || value.len() > 500 || value.chars().any(char::is_control) {
                return Some(
                    "Say save my standing instruction, followed by one short instruction.".into(),
                );
            }
            Some(value.to_owned())
        };
        if !can_edit {
            return Some("Use your own profile to change standing instructions.".into());
        }
        let mut j = self.journal.lock().await;
        let mut changed = j.clone();
        changed.standing_instruction = new.clone();
        if let Err(error) = self.save(&changed).await {
            return Some(error);
        }
        *j = changed;
        Some(new.map_or_else(
            || "Standing instruction cleared.".into(),
            |value| format!("Saved for your conversations: {value}"),
        ))
    }

    pub async fn task_command(
        &self,
        text: &str,
        live: impl std::future::Future<Output = Vec<notdot_core::task_awareness::Task>>,
        policy: Option<&notdot_core::chat_tools::ChatPolicy>,
    ) -> Option<String> {
        let request = text
            .trim()
            .trim_end_matches(['.', '?'])
            .to_lowercase()
            .replace('’', "'");
        let request = request.strip_prefix("please ").unwrap_or(&request);
        let task_only = request == "stop my task check-ins";
        if task_only || matches!(request, "cancel my check-ins" | "stop my check-ins") {
            let mut journal = self.journal.lock().await;
            let mut changed = journal.clone();
            for entry in &mut changed.entries {
                if !entry.delivered
                    && (entry.source.starts_with("watch:")
                        || (!task_only && entry.source == "Explicit spoken reminder"))
                {
                    entry.dismissed = true;
                }
            }
            if changed != *journal {
                if let Err(error) = self.save(&changed).await {
                    return Some(error);
                }
                *journal = changed;
            }
            return Some(
                if task_only {
                    "Task check-ins stopped."
                } else {
                    "Pending check-ins and reminders cancelled."
                }
                .into(),
            );
        }
        if let Some(target) = request.strip_prefix("tell me when ").and_then(|text| {
            [" finishes", " is done", " finish"]
                .iter()
                .find_map(|suffix| text.strip_suffix(suffix))
        }) {
            use notdot_core::task_awareness::Activity;
            let live = live.await;
            let mut matched = live.iter().filter(|task| {
                !target.trim().is_empty()
                    && task.activity != Activity::Finished
                    && !task.key.ends_with(":unconfirmed")
                    && (target == "this task" || task.title.to_lowercase().contains(target))
            });
            let Some(task) = matched.next().filter(|_| matched.next().is_none()) else {
                return Some("Name one running Codex chat for the check-in.".into());
            };
            if let Some(policy) = policy {
                let thread = task
                    .key
                    .strip_prefix("task:")
                    .and_then(|key| key.split_once(':'))
                    .map(|(id, _)| id);
                if thread.is_none_or(|id| {
                    policy
                        .check(id, notdot_core::profiles::ChatOp::Read)
                        .is_err()
                }) {
                    return Some("That chat is unavailable for a check-in.".into());
                }
            }
            let time = now();
            let source = format!("watch:{}", task.key);
            let mut journal = self.journal.lock().await;
            if journal.entries.iter().any(|entry| {
                entry.key == task.key
                    && entry.expires > time
                    && entry
                        .task
                        .as_ref()
                        .is_some_and(|task| task.activity == Activity::Finished)
            }) {
                return Some(
                    "That task has already finished. Ask for your task updates to hear the result."
                        .into(),
                );
            }
            if journal
                .entries
                .iter()
                .any(|entry| entry.source == source && !entry.dismissed && entry.expires > time)
            {
                return Some(format!("I’m already watching {}.", task.title));
            }
            let mut changed = journal.clone();
            let id = uuid::Uuid::new_v4().to_string();
            let result = async {
                changed.insert(
                    Entry {
                        key: id.clone(),
                        id,
                        source,
                        message: format!("When {} finishes", task.title),
                        evidence: "Explicit task check-in".into(),
                        created: time,
                        due: time + 7 * 86400,
                        expires: time + 8 * 86400,
                        permitted: false,
                        delivered: false,
                        dismissed: false,
                        profile_origin: policy.cloned(),
                        task: None,
                    },
                    time,
                )?;
                self.save(&changed).await?;
                *journal = changed;
                Ok(())
            }
            .await;
            return Some(result.map_or_else(
                |error| error,
                |()| {
                    format!(
                        "I’ll check in when {} finishes, respecting quiet hours.",
                        task.title
                    )
                },
            ));
        }
        let filter = match request {
            "what needs me" | "what needs my attention" | "which tasks need me" => 1,
            "what's still running"
            | "what is still running"
            | "what's running"
            | "which tasks are still running" => 2,
            "what are my task updates"
            | "read my task updates"
            | "any task updates"
            | "how are my tasks doing" => 0,
            "clear task updates"
            | "dismiss task updates"
            | "clear my task updates"
            | "dismiss my task updates" => 3,
            _ => return None,
        };
        if filter == 3 {
            let mut journal = self.journal.lock().await;
            let mut updated = journal.clone();
            for entry in &mut updated.entries {
                if entry.task.is_some() {
                    entry.dismissed = true;
                }
            }
            return Some(match self.save(&updated).await {
                Ok(()) => {
                    *journal = updated;
                    "Cleared saved task updates. Running tasks are unchanged.".into()
                }
                Err(e) => e,
            });
        }
        let mut tasks = live.await;
        let journal = self.journal.lock().await;
        for task in journal
            .entries
            .iter()
            .filter(|e| !e.dismissed && e.expires > now() && e.origin_allowed())
            .filter_map(|e| e.task.clone())
        {
            if task.activity != notdot_core::task_awareness::Activity::Working
                && !tasks.iter().any(|t| t.key == task.key)
            {
                tasks.push(task);
            }
        }
        if filter == 2 {
            tasks.retain(|t| t.activity != notdot_core::task_awareness::Activity::Finished);
        }
        let messages: Vec<_> = tasks
            .iter()
            .filter(|task| {
                filter != 1
                    || task.activity == notdot_core::task_awareness::Activity::Attention
                    || (task.activity == notdot_core::task_awareness::Activity::Finished
                        && task.outcome != notdot_core::task_awareness::Outcome::Success)
            })
            .take(8)
            .map(|task| {
                journal
                    .entries
                    .iter()
                    .find(|entry| {
                        entry.key == task.key
                            && !entry.dismissed
                            && entry.expires > now()
                            && entry.origin_allowed()
                            && entry
                                .task
                                .as_ref()
                                .is_some_and(|saved| saved.activity == task.activity)
                    })
                    .map_or_else(|| task.description(), |entry| entry.message.clone())
            })
            .collect();
        Some(if messages.is_empty() {
            notdot_core::task_awareness::Awareness::new(tasks).answer(filter == 1)
        } else {
            messages.join(" ")
        })
    }
    pub async fn command(&self, text: &str, behaviour: Behaviour) -> Option<String> {
        {
            let mut journal = self.journal.lock().await;
            let mut changed = journal.clone();
            if let Some(answer) = changed.respond(text, now()) {
                if changed != *journal {
                    if let Err(error) = self.save(&changed).await {
                        return Some(error);
                    }
                    *journal = changed;
                }
                return Some(answer);
            }
        }
        if [
            "what are my reminders",
            "what are my suggestions",
            "read my follow-ups",
            "read my reminders",
        ]
        .contains(
            &text
                .trim()
                .trim_end_matches(['.', '?'])
                .to_lowercase()
                .as_str(),
        ) {
            let j = self.journal.lock().await;
            let messages: Vec<_> = j
                .entries
                .iter()
                .filter(|e| !e.dismissed && !e.delivered && e.expires > now() && e.origin_allowed())
                .take(5)
                .map(|e| e.message.as_str())
                .collect();
            return Some(if messages.is_empty() {
                "You have no pending reminders or follow-ups.".into()
            } else {
                messages.join(". ")
            });
        }
        let trimmed = text.trim();
        let tomorrow = [
            "check in tomorrow morning about ",
            "remind me tomorrow morning to ",
        ]
        .iter()
        .find_map(|prefix| {
            trimmed
                .to_ascii_lowercase()
                .starts_with(prefix)
                .then(|| &trimmed[prefix.len()..])
        });
        let result = if let Some(subject) = tomorrow {
            let local = Local::now();
            local
                .date_naive()
                .succ_opt()
                .and_then(|date| date.and_hms_opt(9, 0, 0))
                .and_then(|time| Local.from_local_datetime(&time).single())
                .and_then(|time| u64::try_from(time.timestamp()).ok())
                .filter(|_| !subject.trim().is_empty() && subject.len() <= 900)
                .map(|due| (format!("Reminder: {}", subject.trim()), due))
                .ok_or_else(|| "Say what to remind you about tomorrow morning.".into())
        } else {
            notdot_core::initiative::reminder(text, now())?
        };
        let (message, due) = match result {
            Ok(r) => r,
            Err(e) => return Some(e),
        };
        let time = now();
        let result = self
            .add(Entry {
                id: uuid::Uuid::new_v4().to_string(),
                key: uuid::Uuid::new_v4().to_string(),
                message,
                source: "Explicit spoken reminder".into(),
                evidence: text.into(),
                created: time,
                due,
                expires: due + 7 * 86400,
                permitted: true,
                delivered: false,
                dismissed: false,
                profile_origin: None,
                task: None,
            })
            .await;
        let saved = if tomorrow.is_some() {
            "Reminder saved for tomorrow at 9 am."
        } else {
            "Reminder saved."
        };
        let delivery = match behaviour {
            Behaviour::Reactive => "Automatic announcements are off in Reactive mode.",
            Behaviour::Suggestions => "It will appear silently on the orb when due.",
            Behaviour::Proactive => "I’ll announce it when you’re idle, respecting quiet hours.",
        };
        Some(result.map_or_else(|error| error, |()| format!("{saved} {delivery}")))
    }
}
#[cfg(feature = "phones")]
fn task_receipt(
    task: &notdot_core::task_awareness::Task,
    entry: Option<&Entry>,
    live: bool,
) -> serde_json::Value {
    use notdot_core::task_awareness::{Activity, Outcome};
    let (status, detail) = match (&task.activity, task.outcome) {
        (Activity::Working, _) if !live || task.key.ends_with(":unconfirmed") => (
            "Needs checking",
            "The current state could not be confirmed. Check the chat before sending again.".into(),
        ),
        (Activity::Working, _) => ("Working", "Codex accepted this task.".into()),
        (Activity::Attention, _) => ("Needs you", task.description()),
        (Activity::Finished, Outcome::Success) => ("Reported complete", task.description()),
        (Activity::Finished, Outcome::Partial) => ("Partly complete", task.description()),
        (Activity::Finished, Outcome::Failed) => ("Failed", task.description()),
        (Activity::Finished, Outcome::Unverified) => ("Unverified", task.description()),
    };
    serde_json::json!({
        "key":task.key,"title":task.title,"status":status,
        "detail":entry.filter(|e| task.activity != Activity::Working && e.task.as_ref().is_some_and(|saved| saved.activity == task.activity)).map_or(detail, |e| e.message.clone()),
        "shareable": task.activity == Activity::Finished,
        "openable": task.key.strip_prefix("task:").and_then(|key| key.split_once(':'))
            .is_some_and(|(thread, _)| uuid::Uuid::parse_str(thread).is_ok()),
    })
}

#[tauri::command]
pub async fn followups(state: State<'_, Arc<AppState>>) -> Result<Vec<Entry>, String> {
    let context = state.context();
    Ok(context
        .initiative
        .journal
        .lock()
        .await
        .entries
        .iter()
        .filter(|e| !e.dismissed && e.expires > now() && visible_to(e, &context.id))
        .cloned()
        .collect())
}
#[tauri::command]
pub fn cancel_followup_speech(state: State<'_, Arc<AppState>>) {
    let context = state.context();
    context.initiative.cancel();
}
#[tauri::command]
pub async fn followup_action(
    state: State<'_, Arc<AppState>>,
    id: String,
    action: String,
) -> Result<(), String> {
    let context = state.context();
    let mut j = context.initiative.journal.lock().await;
    let mut updated = j.clone();
    updated.action(&id, &action, now())?;
    context.initiative.save(&updated).await?;
    *j = updated;
    Ok(())
}
#[tauri::command]
pub async fn announce_followup(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<(), String> {
    let context = state.context();
    if !state.can_announce_private() {
        return Err("Please speak to notdot before hearing a private follow-up".into());
    }
    let generation = context.initiative.cancellation.load(Ordering::Relaxed);
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return Err("Show notdot to hear a follow-up".into());
    }
    let _turn = state
        .send_gate
        .try_lock()
        .map_err(|_| "Wait for the current submission")?;
    let _voice = state
        .voice_gate
        .try_acquire_many(4)
        .map_err(|_| "Wait for voice processing")?;
    let policy = {
        let s = state.snapshot.lock().await;
        if s.phase != "idle"
            || s.active_turn.is_some()
            || s.settings.microphone_muted
            || !s.window_visible
            || state.wake.status().phase == "capturing"
        {
            return Err("Wait for the current turn".into());
        }
        s.settings.initiative.clone()
    };
    let source = context
        .initiative
        .journal
        .lock()
        .await
        .entries
        .iter()
        .find(|e| e.id == id)
        .and_then(|e| e.source.strip_prefix("memory:").map(str::to_owned));
    let memory_ticket = context.memory.learning_ticket();
    if let Some(source) = &source
        && (memory_ticket.is_none()
            || !context.memory.review("").await?.iter().any(|n| {
                n.id == *source
                    && !n
                        .metadata
                        .get("learning_state")
                        .is_some_and(|s| s == "provisional")
            }))
    {
        context.initiative.remove_inferred(Some(source)).await?;
        return Err("The source for this follow-up is no longer available".into());
    }
    let date = Local::now();
    let time = now();
    let message = {
        let mut j = context.initiative.journal.lock().await;
        let mut updated = j.clone();
        let entry = updated
            .entries
            .iter()
            .find(|e| e.id == id)
            .ok_or("Follow-up unavailable")?;
        if !visible_to(entry, &context.id) {
            return Err("Follow-up permission changed".into());
        }
        if !state.can_announce_private() {
            return Err("Private follow-up permission expired".into());
        }
        let message = updated.claim(
            &id,
            &policy,
            time,
            &date.format("%Y-%m-%d").to_string(),
            (date.hour() * 60 + date.minute()) as u16,
        )?;
        // Persist before audio. A crash can lose an alert but cannot repeat it.
        context.initiative.save(&updated).await?;
        *j = updated;
        message
    };
    state.wake.ready(false);
    if !state.can_announce_private()
        || state.context().id != context.id
        || context.initiative.cancellation.load(Ordering::Relaxed) != generation
    {
        return Err("Follow-up cancelled".into());
    }
    let task_report = source.is_none()
        && context
            .initiative
            .journal
            .lock()
            .await
            .entries
            .iter()
            .any(|entry| entry.id == id && entry.task_report());
    let interrupt = async {
        let mut ticks = tokio::time::interval(std::time::Duration::from_millis(100));
        loop {
            ticks.tick().await;
            if !state.can_announce_private()
                || state.context().id != context.id
                || !window.is_visible().unwrap_or(false)
                || window.is_minimized().unwrap_or(true)
                || (source.is_some() && context.memory.learning_ticket() != memory_ticket)
                || context.initiative.cancellation.load(Ordering::Relaxed) != generation
            {
                break;
            }
            let s = state.snapshot.lock().await;
            if s.settings.microphone_muted
                || !s.window_visible
                || (!task_report && s.settings.initiative.behaviour != Behaviour::Proactive)
            {
                break;
            }
            let j = context.initiative.journal.lock().await;
            if j.entries.iter().find(|e| e.id == id).is_none_or(|e| {
                e.dismissed
                    || !visible_to(e, &context.id)
                    || (e.source.starts_with("memory:") && !s.settings.memory_enabled)
            }) {
                break;
            }
        }
    };
    let result = tokio::select! {
        r = super::system_speech::speak(&message) => r,
        _ = interrupt => return Err("Follow-up cancelled".into()),
    };
    if let Err(ref e) = result {
        *context.initiative.error.lock().await =
            Some(format!("Spoken follow-up failed; read it in Settings: {e}"));
    }
    result
}
/// Bounded, event-driven runtime queue; polling only moves completed receipts to
/// the existing durable journal. It never polls Codex or starts another turn.
pub fn spawn_task_reports(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut ticks = tokio::time::interval(std::time::Duration::from_millis(500));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticks.tick().await;
            let Ok(contexts) = state.profiles.all() else {
                continue;
            };
            for context in contexts {
                let runtime = context.session_runtime.lock().await.clone();
                let Some(runtime) = runtime else { continue };
                let Some(completion) = runtime.completion().await else {
                    continue;
                };
                match context.initiative.task_completed(&completion).await {
                    Ok(()) => {
                        let mut outcomes = context.session_outcomes.lock().await;
                        outcomes.push_back(format!(
                            "Task report for chat {}: {}",
                            completion.thread_id,
                            completion.message()
                        ));
                        while outcomes.len() > 8 {
                            outcomes.pop_front();
                        }
                        drop(outcomes);
                        runtime.acknowledge_completion(&completion.key()).await;
                    }
                    Err(error) => {
                        *context.initiative.error.lock().await =
                            Some(format!("Could not save a task report: {error}"));
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    }
                }
            }
        }
    });
}
/// Discover only source-grounded ongoing goals/projects. Discovery grants no
/// interruption permission; each inferred check-in requires an explicit Allow.
fn ongoing_key(key: &str) -> bool {
    key.split(['_', '.'])
        .any(|word| matches!(word, "project" | "goal" | "commitment" | "ongoing"))
}
pub fn spawn(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut ticks = tokio::time::interval(std::time::Duration::from_secs(30));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticks.tick().await;
            let context = state.context();
            let _refresh = context.initiative.refresh.lock().await;
            let enabled = {
                let s = state.snapshot.lock().await;
                s.settings.memory_enabled && s.settings.initiative.behaviour != Behaviour::Reactive
            };
            if !enabled {
                continue;
            }
            let Some(ticket) = context.memory.learning_ticket() else {
                continue;
            };
            let result = async {
                let notes = context.memory.review("").await?;
                let ids: std::collections::BTreeSet<_> =
                    notes.iter().map(|n| n.id.clone()).collect();
                // Forget/correct/disable must not leave an inferred reminder behind.
                let mut j = context.initiative.journal.lock().await;
                let mut updated = j.clone();
                updated.entries.retain(|e| {
                    !e.source.starts_with("memory:")
                        || ids.contains(e.source.trim_start_matches("memory:"))
                });
                for note in notes {
                    let key = note
                        .metadata
                        .get("semantic_key")
                        .map(String::as_str)
                        .unwrap_or("");
                    if !ongoing_key(key) {
                        continue;
                    }
                    if note
                        .metadata
                        .get("learning_state")
                        .is_some_and(|s| s == "provisional")
                    {
                        continue;
                    }
                    let time = now();
                    let expires = note.updated_at_unix_ms / 1000 + 7 * 86400;
                    if expires <= time || note.content.len() > 950 {
                        continue;
                    }
                    updated.insert(
                        Entry {
                            id: uuid::Uuid::new_v4().to_string(),
                            key: format!("memory:{}", note.id),
                            message: format!(
                                "Would you like to follow up on this? {}",
                                note.content
                            ),
                            source: format!("memory:{}", note.id),
                            evidence: note.metadata.get("evidence").cloned().unwrap_or_default(),
                            created: time,
                            due: time,
                            expires,
                            permitted: false,
                            delivered: false,
                            dismissed: false,
                            profile_origin: None,
                            task: None,
                        },
                        time,
                    )?;
                }
                if state.context().id != context.id
                    || context.memory.learning_ticket() != Some(ticket)
                {
                    return Ok::<_, String>(());
                }
                if updated != *j {
                    context.initiative.save(&updated).await?;
                    *j = updated;
                }
                Ok(())
            }
            .await;
            if let Err(e) = result {
                *context.initiative.error.lock().await = Some(e);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_report_is_hidden_from_another_profile_even_with_valid_origin() {
        use notdot_core::{
            chat_tools::ChatPolicy,
            profiles::{ProfileId, Role, Roster, TurnLock},
        };
        let directory = tempfile::tempdir().unwrap();
        let roster = Roster::new("Owner").unwrap();
        let path = directory.path().join("profiles.json");
        roster.save(&path).unwrap();
        let owner = roster.owner().clone();
        let entry = Entry {
            id: "private".into(),
            key: "private".into(),
            message: "Private reminder".into(),
            source: "reminder".into(),
            evidence: String::new(),
            created: 1,
            due: 1,
            expires: u64::MAX,
            permitted: true,
            delivered: false,
            dismissed: false,
            profile_origin: Some(ChatPolicy {
                roster_path: path,
                turn: TurnLock {
                    capture_token: "test-capture".into(),
                    profile: owner.clone(),
                    role: Role::Owner,
                    epoch: 0,
                    open_fallback: false,
                },
                global_mode: notdot_core::session_control::Mode::ReadOnly,
                companion_thread: None,
            }),
            task: None,
        };
        assert!(visible_to(&entry, &owner));
        assert!(!visible_to(&entry, &ProfileId::random()));
    }

    #[cfg(feature = "phones")]
    #[tokio::test]
    async fn a_phone_check_in_stops_exposing_a_chat_after_access_is_revoked() {
        use notdot_core::{
            chat_tools::ChatPolicy,
            profiles::{Actor, ChatAccess, Role, Roster, TurnLock},
            task_awareness::{Activity, Outcome, Task},
        };
        let dir = tempfile::tempdir().unwrap();
        let roster_path = dir.path().join("profiles.json");
        let mut roster = Roster::new("Owner").unwrap();
        let member = roster.add_member(&Actor::LocalDevice, "Member").unwrap();
        let thread = uuid::Uuid::new_v4().to_string();
        roster
            .grant_chat(&Actor::LocalDevice, &thread, &member, ChatAccess::Read)
            .unwrap();
        roster.save(&roster_path).unwrap();
        let service = Initiative::open(dir.path().join("updates.json")).unwrap();
        let policy = ChatPolicy {
            roster_path: roster_path.clone(),
            turn: TurnLock {
                capture_token: "test".into(),
                profile: member.clone(),
                role: Role::Member,
                epoch: roster.profile(&member).unwrap().epoch,
                open_fallback: false,
            },
            global_mode: notdot_core::session_control::Mode::ReadOnly,
            companion_thread: None,
        };
        let active = Task {
            key: format!("task:{thread}:1"),
            title: "Private chat".into(),
            activity: Activity::Working,
            outcome: Outcome::Unverified,
            attention: None,
        };
        let reply = service
            .task_command(
                "Tell me when private chat finishes",
                std::future::ready(vec![active]),
                Some(&policy),
            )
            .await;
        assert!(reply.unwrap().contains("quiet hours"));
        assert_eq!(
            service.phone_tasks(&member, &roster, vec![]).await.2.len(),
            1
        );
        roster
            .revoke_chat(&Actor::LocalDevice, &thread, &member)
            .unwrap();
        roster.save(&roster_path).unwrap();
        assert!(
            service
                .phone_tasks(&member, &roster, vec![])
                .await
                .2
                .is_empty()
        );
    }

    #[tokio::test]
    async fn ordinary_conversation_does_not_load_task_state() {
        let dir = tempfile::tempdir().unwrap();
        let service = Initiative::open(dir.path().join("updates.json")).unwrap();
        assert!(
            service
                .task_command(
                    "What is the weather like?",
                    async { panic!("task state loaded") },
                    None
                )
                .await
                .is_none()
        );
        assert!(
            service
                .standing_command("Save my standing instructional document", true)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn watched_result_survives_restart_and_waits_for_quiet_hours() {
        use notdot_core::{session_runtime::Completion, task_awareness::Activity};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owner.json");
        let journal = Initiative::open(path.clone()).unwrap();
        let mut completion = Completion {
            thread_id: uuid::Uuid::new_v4().to_string(),
            turn_id: "1".into(),
            title: "Garden plan".into(),
            status: "completed".into(),
            summary: "Drafted the plans.".into(),
            report: None,
            announce: false,
            origin: None,
        };
        let active = notdot_core::task_awareness::Task {
            activity: Activity::Working,
            ..completion.task()
        };
        let watch = journal
            .task_command(
                "Tell me when Garden plan finishes",
                std::future::ready(vec![active.clone()]),
                None,
            )
            .await;
        assert!(watch.unwrap().contains("quiet hours"));
        let duplicate = journal
            .task_command(
                "Tell me when Garden plan finishes",
                std::future::ready(vec![active]),
                None,
            )
            .await;
        assert!(duplicate.unwrap().contains("already watching"));
        drop(journal);

        let journal = Initiative::open(path).unwrap();
        let other = Completion {
            turn_id: "2".into(),
            ..completion.clone()
        };
        journal.task_completed(&other).await.unwrap();
        completion.status = "approval_required".into();
        journal.task_completed(&completion).await.unwrap();
        assert!(
            journal
                .journal
                .lock()
                .await
                .entries
                .iter()
                .any(|entry| entry.source.starts_with("watch:") && !entry.dismissed)
        );
        completion.status = "completed".into();
        journal.task_completed(&completion).await.unwrap();
        journal.task_completed(&completion).await.unwrap();
        let saved = journal.journal.lock().await;
        let key = completion.key();
        assert_eq!(
            saved
                .entries
                .iter()
                .filter(|entry| entry.key == key)
                .count(),
            1
        );
        let policy = notdot_core::initiative::Policy {
            quiet_start: 60,
            quiet_end: 120,
            ..Default::default()
        };
        let time = now();
        assert!(saved.next(&policy, time, "today", 90).is_none());
        assert_eq!(saved.next(&policy, time, "today", 150).unwrap().key, key);
    }

    #[cfg(feature = "phones")]
    #[tokio::test]
    async fn stale_receipt_survives_restart_without_a_live_cue_or_cross_profile_handoff() {
        use notdot_core::{
            chat_tools::ChatPolicy,
            profiles::{Role, Roster, TurnLock},
            task_awareness::{Activity, Outcome, Task},
        };
        let dir = tempfile::tempdir().unwrap();
        let roster_path = dir.path().join("profiles.json");
        let roster = Roster::new("Owner").unwrap();
        roster.save(&roster_path).unwrap();
        let profile = roster.owner().clone();
        let journal_path = dir.path().join("updates.json");
        let service = Initiative::open(journal_path.clone()).unwrap();
        let thread = uuid::Uuid::new_v4();
        let key = format!("task:{thread}:1");
        service
            .record_accepted(
                Task {
                    key: key.clone(),
                    title: "Garden plan".into(),
                    activity: Activity::Working,
                    outcome: Outcome::Unverified,
                    attention: None,
                },
                ChatPolicy {
                    roster_path,
                    turn: TurnLock {
                        capture_token: "test".into(),
                        profile: profile.clone(),
                        role: Role::Owner,
                        epoch: 0,
                        open_fallback: false,
                    },
                    global_mode: notdot_core::session_control::Mode::ReadOnly,
                    companion_thread: None,
                },
            )
            .await
            .unwrap();
        drop(service);
        let service = Initiative::open(journal_path).unwrap();
        let (summary, receipts, _) = service.phone_tasks(&profile, &roster, vec![]).await;
        assert_eq!(summary.cue, "none");
        assert_eq!(receipts[0]["status"], "Needs checking");
        assert_eq!(service.task_chat(&profile, &key, &[]).await, Some(thread));
        let another = notdot_core::profiles::ProfileId::random();
        assert!(
            service
                .phone_tasks(&another, &roster, vec![])
                .await
                .1
                .is_empty()
        );
        assert!(service.task_chat(&another, &key, &[]).await.is_none());
    }

    #[tokio::test]
    async fn standing_instruction_is_private_editable_and_durable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owner.json");
        let journal = Initiative::open(path.clone()).unwrap();
        journal
            .standing_command("Save my standing instruction to keep answers brief", true)
            .await
            .unwrap();
        journal
            .standing_command("Clear my standing instruction", false)
            .await
            .unwrap();
        drop(journal);
        let journal = Initiative::open(path).unwrap();
        assert_eq!(
            journal.standing_instruction().await.as_deref(),
            Some("keep answers brief")
        );
        let member = Initiative::open(dir.path().join("member.json")).unwrap();
        assert!(member.standing_instruction().await.is_none());
        journal
            .standing_command("Clear my standing instruction", true)
            .await
            .unwrap();
        assert!(journal.standing_instruction().await.is_none());
    }

    #[test]
    fn ongoing_category_matches_complete_words_in_any_key_position() {
        for key in [
            "project_birdhouse",
            "garden_birdhouse_project",
            "garden.project.birdhouse",
            "goal_fitness",
            "fitness_goal",
            "commitment_call",
            "ongoing_task",
        ] {
            assert!(ongoing_key(key), "{key}");
        }
        for key in [
            "",
            "preferred_drink",
            "projection",
            "goalkeeper",
            "commitmentphobia",
            "ongoingly",
        ] {
            assert!(!ongoing_key(key), "{key}");
        }
    }
    #[tokio::test]
    async fn spoken_reminder_and_inferred_permission_survive_restart_without_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("followups.json");
        let service = Initiative::open(path.clone()).unwrap();
        let response = service
            .command(
                "Remind me in two minutes to drink water",
                Behaviour::Suggestions,
            )
            .await
            .unwrap();
        assert!(response.contains("silently"));
        assert!(
            service
                .command("ordinary conversation", Behaviour::Reactive)
                .await
                .is_none()
        );
        let list = service.journal.lock().await.clone();
        assert_eq!(list.entries.len(), 1);
        assert!(list.entries[0].permitted);
        assert!(list.entries[0].evidence.contains("two minutes"));
        drop(service);
        let restored = Initiative::open(path).unwrap();
        assert_eq!(
            restored.journal.lock().await.entries[0].id,
            list.entries[0].id
        );
        let time = now();
        restored
            .add(Entry {
                id: "inferred".into(),
                key: "inferred".into(),
                message: "Follow up?".into(),
                source: "memory:note".into(),
                evidence: "I am building a companion".into(),
                created: time,
                due: time,
                expires: time + 86400,
                permitted: false,
                delivered: false,
                dismissed: false,
                profile_origin: None,
                task: None,
            })
            .await
            .unwrap();
        let p = notdot_core::initiative::Policy {
            behaviour: Behaviour::Proactive,
            quiet_start: 0,
            quiet_end: 0,
            ..Default::default()
        };
        assert_eq!(
            restored
                .status(&p, &notdot_core::profiles::ProfileId::random())
                .await
                .available,
            1
        );
        assert!(
            restored
                .status(&p, &notdot_core::profiles::ProfileId::random())
                .await
                .announce
                .is_none()
        );
        restored.remove_inferred(None).await.unwrap();
        assert_eq!(restored.journal.lock().await.entries.len(), 1);
        assert!(
            restored
                .command("what are my reminders?", Behaviour::Reactive)
                .await
                .unwrap()
                .contains("drink water")
        );
    }
    #[tokio::test]
    async fn persistence_failure_never_reports_a_scheduled_reminder() {
        let dir = tempfile::tempdir().unwrap();
        let service = Initiative::open(dir.path().join("missing").join("journal.json")).unwrap();
        let response = service
            .command("Remind me in ten minutes to rest", Behaviour::Proactive)
            .await
            .unwrap();
        assert!(response.contains("Save follow-ups"));
        assert!(service.journal.lock().await.entries.is_empty());
    }
}

#[cfg(test)]
mod task_completion_tests {
    use super::*;
    #[tokio::test]
    #[ignore = "Plays four short task reports through the computer's system voice"]
    async fn task_reports_play_through_system_speech_without_provider_keys() {
        use notdot_core::task_awareness::{Check, CheckResult, Outcome, Report};
        for (title, outcome, result, reason) in [
            (
                "Draft",
                Outcome::Success,
                CheckResult::Passed,
                "The requested draft is prepared.",
            ),
            (
                "Website",
                Outcome::Failed,
                CheckResult::Failed,
                "Two tests failed.",
            ),
            (
                "Research",
                Outcome::Partial,
                CheckResult::Passed,
                "Two of three prices were checked.",
            ),
            (
                "Booking",
                Outcome::Unverified,
                CheckResult::NotRun,
                "No booking receipt is available.",
            ),
        ] {
            let completion = notdot_core::session_runtime::Completion {
                thread_id: "synthetic".into(),
                turn_id: title.into(),
                title: title.into(),
                status: "completed".into(),
                summary: String::new(),
                report: Some(Report {
                    attention: None,
                    outcome,
                    summary: reason.into(),
                    checks: vec![Check {
                        name: "Requested result".into(),
                        result,
                        evidence: reason.into(),
                    }],
                    remaining: if outcome == Outcome::Partial {
                        vec!["One price still needs checking".into()]
                    } else {
                        vec![]
                    },
                }),
                announce: true,
                origin: None,
            };
            let message = completion.message();
            assert!(message.chars().count() <= 301);
            super::super::system_speech::speak(&message).await.unwrap();
        }
    }
    #[tokio::test]
    async fn task_outcomes_persist_without_granting_speech_and_acknowledgement_is_durable() {
        use notdot_core::task_awareness::{Check, CheckResult, Outcome, Report};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.json");
        let initiative = Initiative::open(path.clone()).unwrap();
        let completion = notdot_core::session_runtime::Completion {
            thread_id: "draft".into(),
            turn_id: "one".into(),
            title: "Draft".into(),
            status: "completed".into(),
            summary: String::new(),
            report: Some(Report {
                attention: None,
                outcome: Outcome::Partial,
                summary: "Draft prepared, delivery not requested".into(),
                checks: vec![Check {
                    name: "Draft".into(),
                    result: CheckResult::Passed,
                    evidence: "Prepared document".into(),
                }],
                remaining: vec!["Review the draft".into()],
            }),
            announce: false,
            origin: None,
        };
        initiative.task_completed(&completion).await.unwrap();
        let restored = Initiative::open(path.clone()).unwrap();
        let policy = notdot_core::initiative::Policy {
            quiet_start: 0,
            quiet_end: 0,
            ..Default::default()
        };
        let profile = notdot_core::profiles::ProfileId::random();
        let status = restored.status(&policy, &profile).await;
        assert_eq!(status.tasks.cue, "review");
        assert!(status.announce.is_none());
        let waiting = notdot_core::task_awareness::Task {
            key: "live-task".into(),
            title: "Appointment".into(),
            activity: notdot_core::task_awareness::Activity::Attention,
            outcome: Outcome::Unverified,
            attention: Some(notdot_core::task_awareness::Attention::Approval),
        };
        let running = restored
            .task_command(
                "Please what's still running?",
                std::future::ready(vec![waiting]),
                None,
            )
            .await
            .unwrap();
        assert!(running.contains("Appointment needs attention"));
        assert!(!running.contains("Draft"));
        assert!(
            restored
                .task_command("What needs me?", std::future::ready(vec![]), None)
                .await
                .unwrap()
                .contains("partly complete")
        );
        restored
            .task_command("clear task updates", std::future::ready(vec![]), None)
            .await
            .unwrap();
        let restarted = Initiative::open(path).unwrap();
        assert_eq!(restarted.status(&policy, &profile).await.tasks.cue, "none");
        restarted.task_completed(&completion).await.unwrap();
        assert_eq!(
            restarted.status(&policy, &profile).await.tasks.cue,
            "none",
            "duplicate cannot resurrect an acknowledged report"
        );
    }
    #[tokio::test]
    async fn cancelling_an_attention_task_updates_its_saved_result_without_resurrection() {
        use notdot_core::task_awareness::{Activity, Outcome};
        for dismissed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("tasks.json");
            let initiative = Initiative::open(path.clone()).unwrap();
            let mut completion = notdot_core::session_runtime::Completion {
                thread_id: "synthetic".into(),
                turn_id: "owned".into(),
                title: "Draft".into(),
                status: "approval_required".into(),
                summary: String::new(),
                report: None,
                announce: true,
                origin: None,
            };
            initiative.task_completed(&completion).await.unwrap();
            {
                let mut journal = initiative.journal.lock().await;
                journal.entries[0].delivered = true;
                journal.entries[0].dismissed = dismissed;
                initiative.save(&journal).await.unwrap();
            }
            let restored = Initiative::open(path.clone()).unwrap();
            completion.status = "interrupted".into();
            restored.task_completed(&completion).await.unwrap();
            restored.task_completed(&completion).await.unwrap();
            let restarted = Initiative::open(path).unwrap();
            let journal = restarted.journal.lock().await;
            assert_eq!(journal.entries.len(), 1);
            let entry = &journal.entries[0];
            assert_eq!(entry.task.as_ref().unwrap().activity, Activity::Finished);
            assert_eq!(entry.task.as_ref().unwrap().outcome, Outcome::Failed);
            assert_eq!(entry.dismissed, dismissed);
            assert!(entry.message.contains("interrupted"));
            assert!(!entry.message.contains("needs attention"));
            drop(journal);
            {
                let mut journal = restarted.journal.lock().await;
                journal.entries[0].delivered = true;
                restarted.save(&journal).await.unwrap();
            }
            restarted.task_completed(&completion).await.unwrap();
            assert!(
                restarted.journal.lock().await.entries[0].delivered,
                "duplicate terminal events cannot requeue speech"
            );
        }
    }
    #[tokio::test]
    async fn completed_report_survives_restart_and_duplicate_events_without_redelivery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("followups.json");
        let initiative = Initiative::open(path.clone()).unwrap();
        let completion = notdot_core::session_runtime::Completion {
            thread_id: "synthetic".into(),
            turn_id: "owned-turn".into(),
            title: "Synthetic task".into(),
            status: "completed".into(),
            summary: "The synthetic result is ready.".into(),
            report: None,
            announce: true,
            origin: None,
        };
        initiative.task_completed(&completion).await.unwrap();
        initiative.task_completed(&completion).await.unwrap();
        let restored = Initiative::open(path.clone()).unwrap();
        let mut journal = restored.journal.lock().await;
        assert_eq!(journal.entries.len(), 1);
        let id = journal.entries[0].id.clone();
        let policy = notdot_core::initiative::Policy {
            quiet_start: 0,
            quiet_end: 0,
            ..Default::default()
        };
        let time = now();
        assert!(
            journal
                .claim(&id, &policy, time, "today", 720)
                .unwrap()
                .contains("synthetic result")
        );
        restored.save(&journal).await.unwrap();
        drop(journal);
        let restarted = Initiative::open(path).unwrap();
        restarted.task_completed(&completion).await.unwrap();
        let journal = restarted.journal.lock().await;
        assert_eq!(journal.entries.len(), 1);
        assert!(journal.next(&policy, time + 10, "today", 720).is_none());
    }
}
