//! Codex owns the summary. Keep its maintenance turn out of speech, learning,
//! approval and task state. A foreground turn always has priority.
use crate::{AppState, profile_context::ProfileContext};
use notdot_core::{bridge::Bridge, profiles::TurnLock};
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, time::Duration};
use tokio::{sync::broadcast, time::Instant};

const THRESHOLD: u64 = 49_152;
const IDLE: Duration = Duration::from_secs(120);
#[derive(Default)]
pub(super) struct Schedule {
    due: Option<Instant>,
    turn: Option<String>,
    tokens: u64,
    cooldown: Option<Instant>,
}
impl Schedule {
    pub fn event(&mut self, event: &Value) {
        let p = &event["params"];
        match event["method"].as_str() {
            Some("turn/started") => {
                self.due = None;
                self.turn = p["turn"]["id"].as_str().map(str::to_owned);
                self.tokens = 0;
            }
            Some("thread/tokenUsage/updated")
                if self.turn.is_some() && p["turnId"].as_str() == self.turn.as_deref() =>
            {
                self.tokens = p["tokenUsage"]["last"]["inputTokens"].as_u64().unwrap_or(0);
            }
            Some("turn/completed")
                if self.turn.is_some() && p["turn"]["id"].as_str() == self.turn.as_deref() =>
            {
                self.turn = None;
                if self.tokens >= THRESHOLD
                    && p["turn"]["status"] == "completed"
                    && self.cooldown.is_none_or(|at| Instant::now() >= at)
                {
                    self.due = Some(Instant::now() + IDLE);
                }
            }
            _ => {}
        }
    }
    pub async fn wait(&self) {
        match self.due {
            Some(at) => tokio::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    }
    pub async fn run(
        &mut self,
        state: &AppState,
        ctx: &ProfileContext,
        identity: &TurnLock,
        generation: u64,
        tid: &str,
        events: &mut broadcast::Receiver<Value>,
    ) {
        self.due = None;
        let foreground = ctx.foreground.notified();
        let Ok(_turn) = ctx.turn_lock.try_lock() else {
            return;
        };
        let Ok(gate) = state.send_gate.try_lock() else {
            return;
        };
        if state.generation.load(Ordering::SeqCst) != generation
            || state.context().id != ctx.id
            || state.speakers.validate(identity).is_err()
            || ctx.thread_id.lock().await.as_deref() != Some(tid)
            || ctx
                .session_consent
                .lock()
                .expect("session consent")
                .waiting()
            || ctx
                .settings_consent
                .lock()
                .expect("settings consent")
                .waiting()
            || ctx.learning.confirmations.waiting(&ctx.memory)
            || ctx.notes.waiting().await
        {
            return;
        }
        let Some(bridge) = ctx.bridge.lock().await.clone() else {
            return;
        };
        {
            let s = state.snapshot.lock().await;
            if s.phase != "idle" || s.active_turn.is_some() || s.host_confirmation.is_some() {
                return;
            }
        }
        let visual = state.visual.lock().await;
        if visual.current["mode"] != "idle"
            || visual.idle_since.is_none_or(|t| t.elapsed() < IDLE)
            || state.wake.status().phase == "capturing"
        {
            let delay = visual
                .idle_since
                .map(|start| IDLE.saturating_sub(start.elapsed()))
                .unwrap_or(IDLE);
            self.due = Some(Instant::now() + delay.max(Duration::from_secs(1)));
            return;
        }
        drop(visual);
        drop(gate);
        self.cooldown = Some(Instant::now() + Duration::from_secs(3600));
        // Only this profile's turn lock is held across the RPC. Never compete
        // with the user's next turn for the same thread.
        let result = tokio::time::timeout(
            Duration::from_secs(90),
            compact(&bridge, tid, events, foreground),
        )
        .await;
        if !matches!(result, Ok(Ok(()))) {
            // Never reuse a thread connection with an unknown active turn.
            let mut slot = ctx.bridge.lock().await;
            if slot
                .as_ref()
                .is_some_and(|b| std::sync::Arc::ptr_eq(b, &bridge))
            {
                slot.take();
                drop(slot);
                bridge.shutdown().await;
            }
        }
    }
}

async fn interrupt_summary(bridge: &Bridge, tid: &str, id: &str) {
    let _ = tokio::time::timeout(Duration::from_secs(2), bridge.interrupt(tid, id)).await;
}

async fn compact(
    bridge: &Bridge,
    tid: &str,
    events: &mut broadcast::Receiver<Value>,
    foreground: impl Future<Output = ()>,
) -> Result<(), ()> {
    if let Err(e) = tokio::time::timeout(
        Duration::from_secs(3),
        bridge.call("thread/compact/start", json!({"threadId":tid})),
    )
    .await
    .map_err(|_| ())?
    {
        // Older runtimes can reject this optional method without starting work.
        return if e.contains("timed out") || e.contains("disconnected") {
            Err(())
        } else {
            Ok(())
        };
    }
    tokio::pin!(foreground);
    let mut turn = None;
    let mut deadline = None;
    loop {
        tokio::select! {
            _=&mut foreground,if deadline.is_none()=>{
                deadline=Some(Instant::now()+Duration::from_secs(3));
                if let Some(id)=turn.as_deref(){ interrupt_summary(bridge,tid,id).await; }
            }
            _=async{if let Some(at)=deadline{tokio::time::sleep_until(at).await}},if deadline.is_some()=>return Err(()),
            event=events.recv()=>{
                let event=event.map_err(|_|())?;
                let p=&event["params"];
                if event["method"]=="notdot/disconnected"{return Err(());}
                if p["threadId"]!=tid {continue;}
                match event["method"].as_str(){
                    Some("turn/started") if turn.is_none()=>{
                        let id=p["turn"]["id"].as_str().ok_or(())?;
                        turn=Some(id.to_owned());
                        if deadline.is_some(){ interrupt_summary(bridge,tid,id).await; }
                    },
                    Some("turn/completed") if turn.is_some() && p["turn"]["id"].as_str()==turn.as_deref()=>return Ok(()),
                    _=>{}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_large_completed_turns_arm_idle_work() {
        for (tokens, id, status, eligible) in [
            (THRESHOLD - 1, "a", "completed", false),
            (THRESHOLD, "b", "completed", false),
            (THRESHOLD, "a", "interrupted", false),
            (THRESHOLD, "a", "completed", true),
        ] {
            let mut s = Schedule::default();
            let start = json!({"method":"turn/started","params":{"turn":{"id":"a"}}});
            let end =
                json!({"method":"turn/completed","params":{"turn":{"id":"a","status":status}}});
            let usage = json!({"method":"thread/tokenUsage/updated","params":{"turnId":id,"tokenUsage":{"last":{"inputTokens":tokens}}}});
            s.event(&start);
            s.event(&usage);
            assert!(s.due.is_none());
            s.event(&end);
            assert_eq!(s.due.is_some(), eligible);
            s.event(&start);
            assert!(s.due.is_none());
            s.cooldown = Some(Instant::now() + IDLE);
            s.event(&usage);
            s.event(&end);
            assert!(s.due.is_none());
        }
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn foreground_cancels_only_the_summary_and_drains_its_events() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().join("runtime");
    std::fs::write(
        &runtime,
        r#"#!/usr/bin/env python3
import json,sys
def emit(**msg): print(json.dumps(msg),flush=True)
def turn(method,tid,turn):
 emit(method=method,params=dict(threadId=tid,turn=dict(id=turn)))
for line in sys.stdin:
 m=json.loads(line)
 if 'id' not in m: continue
 emit(id=m['id'],result={})
 if m['method']=='thread/compact/start':
  turn('turn/started','other','foreign')
  turn('turn/started','local','maintenance')
 if m['method']=='turn/interrupt':
  assert m['params']==dict(threadId='local',turnId='maintenance')
  turn('turn/completed','local','maintenance')
  turn('turn/started','local','next')
"#,
    )
    .unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bridge = Bridge::connect(&runtime).await.unwrap();
    let mut events = bridge.subscribe();
    tokio::time::timeout(Duration::from_secs(5), async {
        compact(&bridge, "local", &mut events, std::future::ready(()))
            .await
            .unwrap();
        assert_eq!(events.recv().await.unwrap()["params"]["turn"]["id"], "next");
    })
    .await
    .unwrap();
    bridge.shutdown().await;
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn idle_summary_respects_activity_and_keeps_maintenance_out_of_replies() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let state = crate::test_support::state(dir.path());
    let identity =
        crate::test_support::admit(&state, notdot_core::profiles::SpeakerOutcome::Disabled)
            .await
            .unwrap();
    let ctx = state.context();
    let runtime = dir.path().join("runtime");
    std::fs::write(&runtime,r#"#!/usr/bin/env python3
import json,sys
for line in sys.stdin:
 m=json.loads(line)
 if 'id' not in m: continue
 print(json.dumps(dict(id=m['id'],result={})),flush=True)
 if m['method']=='thread/compact/start':
  assert m['params']==dict(threadId='own')
  for event in ['turn/started','turn/completed','test/done']:
   print(json.dumps(dict(method=event,params=dict(threadId='own',turn=dict(id='maintenance',status='completed')))),flush=True)
"#).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bridge = std::sync::Arc::new(Bridge::connect(&runtime).await.unwrap());
    let mut events = bridge.subscribe();
    *ctx.thread_id.lock().await = Some("own".into());
    *ctx.bridge.lock().await = Some(bridge.clone());
    let mut schedule = Schedule::default();
    let generation = state.generation.load(Ordering::SeqCst);
    state.visual.lock().await.current = json!({"mode":"speaking"});
    schedule
        .run(&state, &ctx, &identity, generation, "own", &mut events)
        .await;
    assert!(schedule.due.is_some());
    {
        let mut visual = state.visual.lock().await;
        visual.current = json!({"mode":"idle"});
        visual.idle_since = Some(std::time::Instant::now() - IDLE);
    }
    state.snapshot.lock().await.active_turn = Some("busy".into());
    schedule
        .run(&state, &ctx, &identity, generation, "own", &mut events)
        .await;
    state.snapshot.lock().await.active_turn = None;
    schedule
        .run(&state, &ctx, &identity, generation, "other", &mut events)
        .await;
    assert!(schedule.cooldown.is_none());
    tokio::time::timeout(Duration::from_secs(5), async {
        schedule
            .run(&state, &ctx, &identity, generation, "own", &mut events)
            .await;
        assert_eq!(events.recv().await.unwrap()["method"], "test/done");
    })
    .await
    .unwrap();
    assert!(schedule.cooldown.is_some());
    assert!(state.snapshot.lock().await.speech.turn.is_empty());
    bridge.shutdown().await;
}
