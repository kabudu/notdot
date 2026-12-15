//! A separate writer runtime for explicitly authorised session actions.
use crate::task_awareness::{self, Activity, Outcome, Report, Task};
use crate::{
    bridge::Bridge,
    session_control::{Action, Authorised},
};
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Mutex, Notify};
#[derive(Clone, Debug)]
pub struct Completion {
    pub thread_id: String,
    pub turn_id: String,
    pub title: String,
    pub status: String,
    pub summary: String,
    pub report: Option<Report>,
    pub announce: bool,
    /// Host-only authority; never include in spoken text or public serialization.
    pub origin: Option<crate::chat_tools::ChatPolicy>,
}
impl Completion {
    pub fn completion_allowed(&self) -> bool {
        self.origin.as_ref().is_none_or(|policy| {
            policy
                .check(&self.thread_id, crate::profiles::ChatOp::Read)
                .is_ok()
        })
    }
    pub fn key(&self) -> String {
        format!("task:{}:{}", self.thread_id, self.turn_id)
    }
    pub fn task(&self) -> Task {
        Task {
            key: self.key(),
            title: task_awareness::clean(&self.title, 64),
            activity: if self.status == "approval_required"
                || (self.status == "completed"
                    && self.report.as_ref().is_some_and(|r| r.attention.is_some()))
            {
                Activity::Attention
            } else {
                Activity::Finished
            },
            attention: if self.status == "approval_required" {
                Some(task_awareness::Attention::Approval)
            } else if self.status == "completed" {
                self.report.as_ref().and_then(|r| r.attention)
            } else {
                None
            },
            outcome: match self.status.as_str() {
                "completed" => self
                    .report
                    .as_ref()
                    .map_or(Outcome::Unverified, Report::outcome),
                "failed" | "interrupted" => Outcome::Failed,
                _ => Outcome::Unverified,
            },
        }
    }
    pub fn message(&self) -> String {
        let mut message = self.task().description();
        if self.status == "interrupted" {
            message.push_str(" The turn was interrupted; background work may continue.");
        }
        if self.status == "unknown" {
            message.push_str(" The connection was lost. Nothing was retried.");
        }
        if let Some(report) = &self.report {
            // Surface the failed check before a possibly optimistic summary.
            let check = report
                .checks
                .iter()
                .find(|c| c.result == task_awareness::CheckResult::Failed)
                .or_else(|| {
                    report
                        .checks
                        .iter()
                        .find(|c| c.result == task_awareness::CheckResult::NotRun)
                })
                .or_else(|| report.checks.first());
            if let Some(check) = check {
                message.push_str(&format!(
                    " Check: {}. {}",
                    task_awareness::clean(&check.name, 40),
                    task_awareness::clean(&check.evidence, 80)
                ));
            }
            if let Some(remaining) = report.remaining.first() {
                message.push_str(&format!(
                    " Still needed: {}",
                    task_awareness::clean(remaining, 60)
                ));
            }
            message.push_str(&format!(
                " Report: {}",
                task_awareness::clean(&report.summary, 90)
            ));
        } else if !self.summary.is_empty() {
            message.push_str(&format!(
                " It said: {}",
                task_awareness::clean(&self.summary, 160)
            ));
        }
        // System speech has a 25-second deadline. Keep automatic reports short;
        // detailed results remain in the target chat and voice queries.
        let mut message = task_awareness::clean(&message, 300);
        if !message.ends_with(['.', '!', '?', '…']) {
            message.push('.');
        }

        message
    }
}
struct Running {
    turn: Option<String>,
    title: String,
    notify: bool,
    summary: String,
    approval_blocked: bool,
    report_token: String,
    report: Option<Report>,
    origin: Option<crate::chat_tools::ChatPolicy>,
}
pub struct SessionRuntime {
    bridge: Arc<Bridge>,
    healthy: AtomicBool,
    gate: Mutex<()>,
    active: Mutex<HashMap<String, Running>>,
    completions: Mutex<VecDeque<Completion>>,
    finished: Mutex<VecDeque<Completion>>,
    releasing: Mutex<HashMap<String, Arc<Notify>>>,
}
impl SessionRuntime {
    pub async fn connect(binary: &Path) -> Result<Arc<Self>, String> {
        let bridge = Arc::new(Bridge::connect_for_session_control(binary).await?);
        let mut events = bridge.subscribe();
        let session = Arc::new(Self {
            bridge,
            healthy: AtomicBool::new(true),
            gate: Mutex::new(()),
            active: Mutex::new(HashMap::new()),
            completions: Mutex::new(VecDeque::new()),
            finished: Mutex::new(VecDeque::new()),
            releasing: Mutex::new(HashMap::new()),
        });
        let weak = Arc::downgrade(&session);
        tokio::spawn(async move {
            loop {
                let event = events.recv().await;
                let Some(session) = weak.upgrade() else { break };
                let Ok(event) = event else {
                    session.lost_state().await;
                    break;
                };
                let tid = event["params"]["threadId"].as_str().unwrap_or("");
                match event["method"].as_str() {
                    Some("turn/started") => {
                        if let Some(turn) = event["params"]["turn"]["id"].as_str() {
                            let mut active = session.active.lock().await;
                            if let Some(slot) = active.get_mut(tid) {
                                slot.turn = Some(turn.into());
                            }
                        }
                    }
                    Some("turn/completed") => {
                        let turn = event["params"]["turn"]["id"].as_str();
                        let mut active = session.active.lock().await;
                        if let Some(turn) = turn
                            && active
                                .get(tid)
                                .is_some_and(|t| t.turn.as_deref() == Some(turn))
                        {
                            let notify = Arc::new(Notify::new());
                            session
                                .releasing
                                .lock()
                                .await
                                .insert(tid.into(), notify.clone());
                            let task = active.remove(tid).expect("matched owned task");
                            // A previous approval request must not hide a later
                            // failure or explicit cancellation of this turn.
                            let terminal = event["params"]["turn"]["status"]
                                .as_str()
                                .unwrap_or("unknown");
                            let status = if task.approval_blocked && terminal == "completed" {
                                "approval_required"
                            } else {
                                terminal
                            };
                            if task.origin.as_ref().is_none_or(|policy| {
                                policy.check(tid, crate::profiles::ChatOp::Read).is_ok()
                            }) {
                                session.completions.lock().await.push_back(Completion {
                                    thread_id: tid.into(),
                                    turn_id: turn.into(),
                                    title: task.title.clone(),
                                    status: status.into(),
                                    summary: task.summary.clone(),
                                    report: task.report.clone(),
                                    announce: task.notify,
                                    origin: task.origin.clone(),
                                });
                            }
                            // Admission reads active before completions. Publish
                            // the receipt before releasing active so that a
                            // concurrent send cannot undercount pending work.
                            drop(active);
                            let mut finished = session.finished.lock().await;
                            finished.retain(|item| item.thread_id != tid);
                            finished.push_back(Completion {
                                thread_id: tid.into(),
                                turn_id: turn.into(),
                                title: task.title,
                                status: status.into(),
                                summary: task.summary,
                                report: task.report,
                                announce: task.notify,
                                origin: task.origin,
                            });
                            while finished.len() > 20 {
                                finished.pop_front();
                            }
                            drop(finished);
                            let owner = session.clone();
                            let tid = tid.to_owned();
                            tokio::spawn(async move {
                                let _gate = owner.gate.lock().await;
                                if owner.active.lock().await.contains_key(&tid) {
                                    owner.releasing.lock().await.remove(&tid);
                                    return;
                                }
                                if let Ok(reply) = owner
                                    .bridge
                                    .call("thread/unsubscribe", json!({"threadId":tid}))
                                    .await
                                    && reply["status"] == "notLoaded"
                                {
                                    owner.releasing.lock().await.remove(&tid);
                                    return;
                                }
                                // An unsubscribe acknowledgement is not writer release. Wait
                                // for the lifecycle notification before permitting another resume.
                                let _ = tokio::time::timeout(
                                    std::time::Duration::from_secs(5),
                                    notify.notified(),
                                )
                                .await;
                            });
                        }
                    }
                    Some("item/completed") => {
                        let item = &event["params"]["item"];
                        let mut active = session.active.lock().await;
                        if let Some(task) = active.get_mut(tid)
                            && task
                                .turn
                                .as_deref()
                                .is_some_and(|turn| event["params"]["turnId"] == turn)
                            && item["type"] == "agentMessage"
                            && (item["phase"].is_null() || item["phase"] == "final_answer")
                            && let Some(text) = item["text"].as_str()
                        {
                            task.report = task_awareness::extract(text, &task.report_token);
                            task.summary = text
                                .split("<notdot-result-")
                                .next()
                                .unwrap_or("")
                                .chars()
                                .map(|c| if c.is_control() { ' ' } else { c })
                                .take(300)
                                .collect();
                        }
                    }
                    Some("notdot/unsupportedRequest") => {
                        let mut active = session.active.lock().await;
                        if let Some(task) = active.get_mut(tid)
                            && event["params"]["turnId"]
                                .as_str()
                                .is_none_or(|turn| task.turn.as_deref() == Some(turn))
                        {
                            if !task.approval_blocked && task.notify {
                                session.completions.lock().await.push_back(Completion {
                                    thread_id: tid.into(),
                                    turn_id: task
                                        .turn
                                        .clone()
                                        .unwrap_or_else(|| "unconfirmed".into()),
                                    title: task.title.clone(),
                                    status: "approval_required".into(),
                                    summary: String::new(),
                                    report: None,
                                    announce: task.notify,
                                    origin: task.origin.clone(),
                                });
                            }
                            task.approval_blocked = true;
                        }
                    }
                    Some("thread/closed") => {
                        let notify = session.releasing.lock().await.remove(tid);
                        if let Some(notify) = notify {
                            notify.notify_one();
                        } else if session.active.lock().await.contains_key(tid) {
                            session.lost_state().await;
                        }
                    }
                    Some("notdot/disconnected") => {
                        session.lost_state().await;
                        break;
                    }
                    _ => {}
                }
            }
        });
        Ok(session)
    }
    async fn lost_state(&self) {
        self.healthy.store(false, Ordering::SeqCst);
        let mut active = self.active.lock().await;
        let mut completions = self.completions.lock().await;
        for (thread_id, task) in active.drain() {
            if task.origin.as_ref().is_none_or(|policy| {
                policy
                    .check(&thread_id, crate::profiles::ChatOp::Read)
                    .is_ok()
            }) {
                completions.push_back(Completion {
                    thread_id,
                    turn_id: task.turn.unwrap_or_else(|| "unconfirmed".into()),
                    title: task.title,
                    status: "unknown".into(),
                    summary: String::new(),
                    report: None,
                    announce: task.notify,
                    origin: task.origin,
                });
            }
        }
    }
    /// Peek until the host durably saves the notice, then acknowledge it. This
    /// prevents a transient disk error from silently dropping a completion.
    pub async fn completion(&self) -> Option<Completion> {
        let mut queue = self.completions.lock().await;
        while queue
            .front()
            .is_some_and(|notice| !notice.completion_allowed())
        {
            queue.pop_front();
        }
        queue.front().cloned()
    }
    /// The active map is bounded to four tasks. Snapshot only local metadata,
    /// without touching Codex, the filesystem or the network during capture.
    pub async fn steering_targets(&self) -> crate::session_control::Targets {
        use crate::session_control::{Target, Targets};
        Targets(
            self.active
                .lock()
                .await
                .iter()
                .map(|(id, task)| Target {
                    thread: id.clone(),
                    title: task.title.clone(),
                    turn: task.turn.clone(),
                })
                .collect(),
        )
    }

    pub async fn working_tasks(&self) -> Vec<Task> {
        let mut tasks: Vec<_> = self
            .active
            .lock()
            .await
            .iter()
            .filter(|(id, t)| {
                t.origin
                    .as_ref()
                    .is_none_or(|p| p.check(id, crate::profiles::ChatOp::Read).is_ok())
            })
            .map(|(id, t)| Task {
                key: format!("task:{id}:{}", t.turn.as_deref().unwrap_or("unconfirmed")),
                title: task_awareness::clean(&t.title, 64),
                activity: if t.approval_blocked {
                    Activity::Attention
                } else {
                    Activity::Working
                },
                outcome: Outcome::Unverified,
                attention: t
                    .approval_blocked
                    .then_some(task_awareness::Attention::Approval),
            })
            .collect();
        tasks.sort_by(|a, b| a.key.cmp(&b.key));
        tasks
    }
    pub async fn acknowledge_completion(&self, key: &str) {
        let mut queue = self.completions.lock().await;
        if queue.front().is_some_and(|notice| notice.key() == key) {
            queue.pop_front();
        }
    }
    /// Runtime events for host progress reporting. Callers must filter by their owned chat IDs.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<serde_json::Value> {
        self.bridge.subscribe()
    }
    pub async fn execute(&self, authority: Authorised) -> Result<String, String> {
        self.execute_with_notifications(authority, false).await
    }
    pub async fn execute_with_notifications(
        &self,
        authority: Authorised,
        notify_default: bool,
    ) -> Result<String, String> {
        self.execute_for_profile(authority, notify_default, None)
            .await
    }
    pub async fn execute_for_profile(
        &self,
        authority: Authorised,
        notify_default: bool,
        policy: Option<&crate::chat_tools::ChatPolicy>,
    ) -> Result<String, String> {
        let notify = notify_default || authority.notify_on_completion();
        let plan = authority.plan();
        plan.validate()?;
        if !self.healthy.load(Ordering::SeqCst) {
            return Err("The session-control connection lost its live state. Check the target in Codex before restarting notdot; no action was retried.".into());
        }
        if let Some(policy) = policy {
            policy.action(plan)?;
        }
        if !authority.is_valid() {
            return Err("Chat action cancelled or expired. Nothing was sent.".into());
        }
        if policy.is_some_and(|policy| policy.turn.role == crate::profiles::Role::Member)
            && matches!(plan.action, Action::Steer | Action::Stop)
        {
            return Err("Members can add messages to shared chats, but cannot start, steer or stop device tasks.".into());
        }
        if plan.action == Action::Status {
            let result = if let Some(task) = self.active.lock().await.get(&plan.thread_id) {
                Task {
                    key: String::new(),
                    title: task.title.clone(),
                    activity: if task.approval_blocked {
                        Activity::Attention
                    } else {
                        Activity::Working
                    },
                    outcome: Outcome::Unverified,
                    attention: task
                        .approval_blocked
                        .then_some(task_awareness::Attention::Approval),
                }
                .description()
            } else if let Some(task) = self
                .finished
                .lock()
                .await
                .iter()
                .rev()
                .find(|t| t.thread_id == plan.thread_id)
            {
                task.message()
            } else {
                "I cannot confirm the live status of a desktop-owned chat.".into()
            };
            if let Some(policy) = policy {
                policy.action(plan)?;
            }
            return Ok(result);
        }
        let mut gate = self.gate.lock().await;
        if plan.action == Action::Send && self.releasing.lock().await.contains_key(&plan.thread_id)
        {
            drop(gate);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while self.releasing.lock().await.contains_key(&plan.thread_id)
                && std::time::Instant::now() < deadline
            {
                if let Some(policy) = policy {
                    policy.action(plan)?;
                }
                if !authority.is_valid() {
                    return Err("Chat action cancelled or expired".into());
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            gate = self.gate.lock().await;
        }
        let _gate = gate;
        if !self.healthy.load(Ordering::SeqCst) {
            return Err(
                "The session-control live state is unavailable. No action was retried.".into(),
            );
        }
        if let Some(policy) = policy {
            policy.action(plan)?;
        }
        if !authority.is_valid() {
            return Err("Chat action cancelled or expired".into());
        }
        if plan.action == Action::Send {
            if self.releasing.lock().await.contains_key(&plan.thread_id) {
                return Err("That chat is still releasing its previous turn or has background work. Check its progress before sending again.".into());
            }
            let active = self.active.lock().await;
            if active.contains_key(&plan.thread_id) {
                return Err(
                    "That chat is already working. Ask to add an instruction instead.".into(),
                );
            }
            let count = active.len();
            drop(active);
            let releasing = self.releasing.lock().await;
            if releasing.contains_key(&plan.thread_id) {
                return Err("That chat is releasing its previous turn. Nothing was sent; ask again once it closes.".into());
            }
            // At most four owned tasks can each add one early attention event,
            // so this admission bound caps the queue at 28 even before draining.
            if count + self.completions.lock().await.len() >= 24 {
                return Err("Task reports are waiting to be saved. Review follow-ups before starting more work.".into());
            }
            if count + releasing.len() >= 4 {
                return Err("Four chats are already running. Wait for one to finish.".into());
            }
            drop(releasing);
            let resume = json!({"threadId":plan.thread_id,"excludeTurns":true});
            let resumed=self.bridge.call("thread/resume",resume).await.map_err(|e|if e.contains("active writer") {"The desktop app or another runtime owns that chat. Release it there before asking notdot to send. Nothing was sent.".into()}else{e})?;
            if resumed["thread"]["id"] != plan.thread_id
                || resumed["thread"]["status"]["type"] == "active"
            {
                let _ = self
                    .bridge
                    .call("thread/unsubscribe", json!({"threadId":plan.thread_id}))
                    .await;
                return Err("That chat is not idle. Nothing was sent.".into());
            }
            if let Some(title) = resumed["thread"]["name"].as_str()
                && title != plan.title
            {
                let _ = self
                    .bridge
                    .call("thread/unsubscribe", json!({"threadId":plan.thread_id}))
                    .await;
                return Err(
                    "That chat's name changed. Find it again before sending. Nothing was sent."
                        .into(),
                );
            }
            if !authority.is_valid() {
                let _ = self
                    .bridge
                    .call("thread/unsubscribe", json!({"threadId":plan.thread_id}))
                    .await;
                return Err("Chat action cancelled before sending. Nothing was sent.".into());
            }
            if let Some(policy) = policy
                && let Err(error) = policy.action(plan)
            {
                let _ = self
                    .bridge
                    .call("thread/unsubscribe", json!({"threadId":plan.thread_id}))
                    .await;
                return Err(error);
            }
            if policy.is_some_and(|policy| policy.turn.role == crate::profiles::Role::Member) {
                // Append only a host-constructed USER item. No turn starts, no
                // tools execute and the target's permissions/config stay intact.
                let posted=self.bridge.call("thread/inject_items",json!({"threadId":plan.thread_id,"items":[{"type":"message","role":"user","content":[{"type":"input_text","text":plan.message}]}]})).await;
                let released = self
                    .bridge
                    .call("thread/unsubscribe", json!({"threadId":plan.thread_id}))
                    .await;
                posted.map_err(|error|format!("Adding the message was not confirmed. Check the target before retrying; nothing was retried automatically: {error}"))?;
                released?;
                if let Some(policy) = policy {
                    policy.action(plan)?;
                }
                return Ok(format!(
                    "Added your message to {}'s chat context for its next continuation. No task was started.",
                    plan.title
                ));
            }
            let report_token = uuid::Uuid::new_v4().simple().to_string();
            let message = format!(
                "{}{}",
                plan.message,
                task_awareness::instructions(&report_token)
            );
            self.active.lock().await.insert(
                plan.thread_id.clone(),
                Running {
                    turn: None,
                    title: plan.title.clone(),
                    notify,
                    summary: String::new(),
                    approval_blocked: false,
                    report_token,
                    report: None,
                    origin: policy.cloned(),
                },
            );
            // Preserve the target's model, working directory and permission profile.
            let started = self
                .bridge
                .call(
                    "turn/start",
                    json!({"threadId":plan.thread_id,"input":[{"type":"text","text":message}]}),
                )
                .await;
            match started {
                Ok(result) => {
                    let turn = result["turn"]["id"].as_str().ok_or(
                        "The target did not confirm a turn. Check that chat before sending again.",
                    )?;
                    if let Some(slot) = self.active.lock().await.get_mut(&plan.thread_id) {
                        slot.turn = Some(turn.into());
                    }
                    Ok(format!(
                        "Sent to {}.{}",
                        plan.title,
                        if notify { " I’ll report back." } else { "" }
                    ))
                }
                Err(error) => {
                    if error.contains("timed out") {
                        return Err("Sending was not confirmed. Check the target chat before sending again; notdot will not retry automatically.".into());
                    }
                    self.active.lock().await.remove(&plan.thread_id);
                    let _ = self
                        .bridge
                        .call("thread/unsubscribe", json!({"threadId":plan.thread_id}))
                        .await;
                    Err(error)
                }
            }
        } else {
            let turn = self.active.lock().await.get(&plan.thread_id)
                .and_then(|task| task.turn.clone()).ok_or(if authority.expected_turn().is_some() {
                    "That task is no longer running. Nothing was sent. Ask me to send a follow-up if you want to continue."
                } else {
                    "Notdot does not own a running task in that chat. It cannot steer or stop a desktop-owned session."
                })?;
            if let Some(policy) = policy {
                policy.action(plan)?;
            }
            if !authority.is_valid() {
                return Err("Chat action cancelled or expired".into());
            }
            if authority
                .expected_turn()
                .is_some_and(|expected| expected != turn)
            {
                return Err("That task ended or changed. Nothing was sent to the new task.".into());
            }
            match plan.action {
                Action::Steer => {
                    let receipt = self
                        .bridge
                        .call(
                            "turn/steer",
                            json!({
                                "threadId":plan.thread_id, "expectedTurnId":turn,
                                "input":[
                                    {"type":"text","text":plan.message},
                                    {"type":"text","text":task_awareness::REVISION_REPORT}
                                ]
                            }),
                        )
                        .await?;
                    if receipt["turnId"].as_str() != Some(turn.as_str()) {
                        return Err(
                            "Codex didn’t confirm the change. Check the chat before trying again."
                                .into(),
                        );
                    }
                    if notify
                        && let Some(task) = self.active.lock().await.get_mut(&plan.thread_id)
                        && task.turn.as_deref() == Some(turn.as_str())
                    {
                        task.notify = true;
                    }
                    Ok(format!(
                        "Added your change to the running task in {}.",
                        plan.title
                    ))
                }
                Action::Stop => {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                    let mut delay = 50;
                    loop {
                        if let Some(policy) = policy {
                            policy.action(plan)?;
                        }
                        if !authority.is_valid() {
                            return Err("Stop request cancelled or expired".into());
                        }
                        if self
                            .active
                            .lock()
                            .await
                            .get(&plan.thread_id)
                            .and_then(|t| t.turn.as_deref())
                            != Some(turn.as_str())
                        {
                            return Ok(format!(
                                "Codex has already ended that turn in {}. No stop was needed.",
                                plan.title
                            ));
                        }
                        match self.bridge.interrupt(&plan.thread_id, &turn).await {
                            Ok(()) => return Ok(format!("Stop requested for {}.", plan.title)),
                            Err(error) if error.contains("no active turn") && std::time::Instant::now() < deadline => {
                                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                                delay = (delay * 2).min(500);
                            }
                            Err(error) if error.contains("no active turn") => return Err("Codex has not accepted the stop yet. Check that chat or ask again; the task was not reported as stopped.".into()),
                            Err(error) => return Err(error),
                        }
                    }
                }
                _ => unreachable!("send and status handled above"),
            }
        }
    }
    pub async fn shutdown(&self) {
        self.bridge.shutdown().await;
    }
}

#[cfg(all(test, unix))]
mod member_posting_tests {
    use super::*;
    use crate::{
        chat_tools::ChatPolicy,
        profiles::{Actor, Admission, ChatAccess, Roster, SpeakerOutcome},
        session_control::{Consent, Decision, Mode, Plan},
    };
    use std::os::unix::fs::PermissionsExt;
    #[tokio::test]
    async fn member_posting_never_inherits_target_device_tools() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("runtime");
        std::fs::write(&runtime,r#"#!/usr/bin/env python3
import json,sys
for line in sys.stdin:
 m=json.loads(line); method=m.get('method');p=m.get('params',{})
 if 'id' not in m:continue
 if method=='initialize':r={}
 elif method=='config/read':r={'config':{'mcp_servers':{'files':{'enabled':True}},'apps':{'mail':{'enabled':True}},'plugins':{'external':{'enabled':True}}}}
 elif method=='thread/resume':
  assert 'config' not in p and 'sandbox' not in p and 'approvalPolicy' not in p
  r={'thread':{'id':'shared','name':'Target','status':{'type':'idle'}},'sandbox':{'type':'workspaceWrite'},'approvalPolicy':'untrusted'}
 elif method=='thread/inject_items':
  assert p['items']==[{'type':'message','role':'user','content':[{'type':'input_text','text':'reply ready'}]}]
  r={}
 elif method=='turn/start':raise Exception('Member posting must not start a turn')
 elif method=='thread/unsubscribe':r={'status':'notLoaded'}
 else:r={}
 print(json.dumps({'id':m['id'],'result':r}),flush=True)
"#).unwrap();
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut roster = Roster::new("Owner").unwrap();
        let member = roster.add_member(&Actor::LocalDevice, "Member").unwrap();
        roster
            .set_voice_enrolled(&Actor::LocalDevice, &member, true)
            .unwrap();
        roster
            .grant_chat(&Actor::LocalDevice, "shared", &member, ChatAccess::Read)
            .unwrap();
        roster
            .grant_chat(
                &Actor::LocalDevice,
                "shared",
                &member,
                ChatAccess::ReadWrite,
            )
            .unwrap();
        let Admission::Admit(turn) = roster.admit(
            "capture",
            &SpeakerOutcome::Recognised {
                profile: member,
                score: 0.99,
            },
        ) else {
            panic!("admit")
        };
        let path = dir.path().join("profiles.json");
        roster.save(&path).unwrap();
        let policy = ChatPolicy {
            roster_path: path,
            turn,
            global_mode: Mode::Confirm,
            companion_thread: None,
        };
        let mut consent = Consent::default();
        consent.begin(Mode::Confirm, "Tell Target to reply ready");
        consent.bind("source-turn");
        consent
            .stage(
                "source-turn",
                Plan {
                    action: Action::Send,
                    thread_id: "shared".into(),
                    title: "Target".into(),
                    message: "reply ready".into(),
                    unambiguous: true,
                },
            )
            .unwrap();
        let id = consent.pending().unwrap();
        assert!(matches!(consent.question(&id).unwrap(), Decision::Ask(_)));
        let authority = consent
            .answer(&id, "yes please send that message")
            .unwrap()
            .unwrap();
        let session = SessionRuntime::connect(&runtime).await.unwrap();
        assert!(
            session
                .execute_for_profile(authority, false, Some(&policy))
                .await
                .unwrap()
                .starts_with("Added your message to")
        );
        session.shutdown().await;
    }
}
