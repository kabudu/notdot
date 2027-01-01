//! Private per-profile SQLite files. No model, webview or provider chooses a path.
//! Separate files let reset and backup recovery keep their existing boundaries.
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const ERROR: &str =
    "Could not open or update your private local data. Check disk space and permissions.";
const HISTORY: &str = "conversation.sqlite3";
fn sql(_: rusqlite::Error) -> String {
    ERROR.into()
}
fn open(path: &Path, kind: &str) -> Result<Connection, String> {
    // macOS routes /var and /tmp through /private. Resolve the system
    // prefix only, so SQLite still refuses links inside a profile.
    #[cfg(target_os = "macos")]
    let resolved = if path.starts_with("/var") || path.starts_with("/tmp") {
        Path::new("/private").join(path.strip_prefix("/").map_err(|_| ERROR)?)
    } else {
        path.to_owned()
    };
    #[cfg(target_os = "macos")]
    let path = resolved.as_path();
    if path
        .parent()
        .and_then(|d| d.symlink_metadata().ok())
        .is_none_or(|m| !m.is_dir())
    {
        return Err(ERROR.into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta = path.symlink_metadata().map_err(|_| ERROR)?;
            if !meta.is_file() {
                return Err(ERROR.into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() != 1 {
                    return Err(ERROR.into());
                }
            }
        }
        Err(_) => return Err(ERROR.into()),
    }
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(sql)?;
    db.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(sql)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON; PRAGMA synchronous=FULL;",
    )
    .map_err(sql)?;
    let v: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(sql)?;
    if v == 0 {
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sql)?;
        tx.execute_batch(
            "CREATE TABLE identity(kind TEXT PRIMARY KEY) STRICT;
        PRAGMA user_version=1;",
        )
        .map_err(sql)?;
        tx.execute("INSERT INTO identity VALUES(?)", [kind])
            .map_err(sql)?;
        tx.execute_batch(if kind=="conversation"{
            "CREATE TABLE exchanges(seq INTEGER PRIMARY KEY, request TEXT UNIQUE NOT NULL, backend TEXT NOT NULL, model TEXT NOT NULL, question TEXT NOT NULL, answer TEXT NOT NULL, saved INTEGER NOT NULL DEFAULT(unixepoch())) STRICT;"
        }else{
            "CREATE TABLE document(id INTEGER PRIMARY KEY CHECK(id=1), body BLOB NOT NULL) STRICT;"
        }).map_err(sql)?;
        tx.commit().map_err(sql)?;
    } else if (v != 1 && !(kind == "conversation" && v == 2))
        || db
            .query_row("SELECT kind FROM identity", [], |r| r.get::<_, String>(0))
            .map_err(sql)?
            != kind
    {
        return Err("Unexpected local data format. Nothing was replaced.".into());
    }
    if kind == "conversation" && v < 2 {
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(sql)?;
        if tx
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .map_err(sql)?
            == 1
        {
            tx.execute_batch("
                ALTER TABLE exchanges ADD COLUMN summary TEXT;
                CREATE INDEX saved_time ON exchanges(saved);
                CREATE INDEX awaiting_summary ON exchanges(seq) WHERE summary IS NULL;
                CREATE VIRTUAL TABLE lookup USING fts5(question,answer,content='exchanges',content_rowid='seq');
                INSERT INTO lookup(lookup,rank) VALUES('secure-delete',1);
                INSERT INTO lookup(lookup) VALUES('rebuild');
                CREATE TRIGGER index_exchange AFTER INSERT ON exchanges BEGIN
                    INSERT INTO lookup(rowid,question,answer) VALUES(new.seq,new.question,new.answer);
                END;
                CREATE TRIGGER unindex_exchange AFTER DELETE ON exchanges BEGIN
                    INSERT INTO lookup(lookup,rowid,question,answer) VALUES('delete',old.seq,old.question,old.answer);
                END;
                PRAGMA user_version=2;
            ").map_err(sql)?;
        }
        tx.commit().map_err(sql)?;
    }
    Ok(db)
}
pub fn read(path: &Path, kind: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
    if !path.try_exists().map_err(|_| ERROR)? {
        return Ok(None);
    }
    open(path, kind)?
        .query_row(
            "SELECT CASE WHEN length(body)<=? THEN body END FROM document WHERE id=1",
            [i64::try_from(max).map_err(|_| ERROR)?],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)
}
pub fn write(path: &Path, kind: &str, bytes: &[u8]) -> Result<(), String> {
    open(path, kind)?
        .execute(
            "INSERT INTO document VALUES(1,?) ON CONFLICT(id) DO UPDATE SET body=excluded.body",
            [bytes],
        )
        .map_err(sql)?;
    Ok(())
}
/// Retire legacy JSON only after validation, durable commit and a byte-for-byte
/// readback. If interrupted between commit and unlink, the next open resumes.
pub fn migrate(
    legacy: &Path,
    kind: &str,
    max: u64,
    validate: impl Fn(&[u8]) -> Result<(), String>,
) -> Result<Option<Vec<u8>>, String> {
    let path = legacy.with_extension("sqlite3");
    let current = read(&path, kind, max)?;
    match legacy.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(current),
        Ok(m) if m.is_file() && m.len() <= max => (),
        _ => {
            return Err(
                "The previous data file could not be opened. It was left unchanged.".into(),
            );
        }
    }
    let bytes = crate::file_dialog::read_bounded(legacy, max).map_err(|_| ERROR)?;
    validate(&bytes)?;
    if current.is_none() {
        write(&path, kind, &bytes)?;
    }
    if read(&path, kind, max)?.as_ref() != Some(&bytes)
        || crate::file_dialog::read_bounded(legacy, max).map_err(|_| ERROR)? != bytes
    {
        return Err("Two different copies of your data were found. Both were kept.".into());
    }
    #[cfg(unix)]
    std::fs::File::open(path.parent().ok_or(ERROR)?)
        .and_then(|f| f.sync_all())
        .map_err(|_| ERROR)?;
    std::fs::remove_file(legacy).map_err(|_| ERROR)?;
    Ok(Some(bytes))
}

#[derive(Clone)]
pub struct Exchange {
    pub request: String,
    pub backend: String,
    pub model: String,
    pub question: String,
    pub turn: Option<String>,
}
#[derive(Clone)]
pub struct History(PathBuf);
impl History {
    pub fn new(dir: &Path) -> Self {
        Self(dir.join(HISTORY))
    }
    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let path = self.0.clone();
        tokio::task::spawn_blocking(move || f(&mut open(&path, "conversation")?))
            .await
            .map_err(|_| ERROR)?
    }
    pub async fn clear(&self) -> Result<(), String> {
        if !self.0.try_exists().map_err(|_| ERROR)? {
            return Ok(());
        }
        self.run(|db| {
            db.execute("DELETE FROM exchanges", [])
                .map(|_| ())
                .map_err(sql)
        })
        .await
    }
    pub async fn record(&self, e: Exchange, answer: String) -> Result<(), String> {
        if answer.trim().is_empty() || e.question.trim().is_empty() {
            return Ok(());
        }
        self.run(move |db| {
            db.execute(
                "INSERT INTO exchanges(request,backend,model,question,answer) VALUES(?,?,?,?,?)
                 ON CONFLICT(request) DO NOTHING",
                params![e.request, e.backend, e.model, e.question, answer],
            )
            .map_err(sql)?;
            Ok(())
        })
        .await
    }

    // Compact older answers locally in small batches. One derived excerpt per
    // source row means erasure and expiry need no second cleanup protocol.
    pub async fn maintain(&self, days: u16, idle: bool) -> Result<(), String> {
        if !self.0.try_exists().map_err(|_| ERROR)? {
            return Ok(());
        }
        self.run(move |db| {
            prune(db, days)?;
            if idle {
                let tx = db.transaction().map_err(sql)?;
                {
                    let mut stmt = tx
                        .prepare(
                            "SELECT seq,answer FROM exchanges WHERE summary IS NULL ORDER BY seq LIMIT 32",
                        )
                        .map_err(sql)?;
                    let mut rows = stmt.query([]).map_err(sql)?;
                    let mut updates = Vec::new();
                    while let Some(row) = rows.next().map_err(sql)? {
                        let answer: String = row.get(1).map_err(sql)?;
                        updates.push((row.get::<_, i64>(0).map_err(sql)?, summary(&answer)));
                    }
                    drop(rows);
                    for (id, short) in updates {
                        tx.execute(
                            "UPDATE exchanges SET summary=? WHERE seq=?",
                            params![short, id],
                        )
                        .map_err(sql)?;
                    }
                }
                tx.commit().map_err(sql)?;
            }
            Ok(())
        }).await
    }

    pub async fn page(
        &self,
        days: u16,
        query: String,
        before: Option<i64>,
    ) -> Result<Value, String> {
        if query.len() > 512 {
            return Err("Please shorten your search.".into());
        }
        let filter = terms(&query, false);
        if !query.trim().is_empty() && filter.is_empty() {
            return Err("Search using words or numbers.".into());
        }
        self.run(move |db| {
            prune(db, days)?;
            let mut stmt=db.prepare(if filter.is_empty(){
                        "SELECT seq,request,exchanges.question,exchanges.answer,datetime(saved,'unixepoch','localtime'),model FROM exchanges
                         WHERE seq<?1 ORDER BY seq DESC LIMIT 11"
                    }else{
                        "SELECT seq,request,exchanges.question,exchanges.answer,datetime(saved,'unixepoch','localtime'),model
                         FROM exchanges JOIN lookup ON lookup.rowid=seq
                         WHERE seq<?1 AND lookup MATCH ?2 ORDER BY seq DESC LIMIT 11"
                    }).map_err(sql)?;
            let cursor = before.unwrap_or(i64::MAX);
            let mut rows = if filter.is_empty() {
                stmt.query([cursor])
            } else {
                stmt.query(params![cursor, filter])
            }
            .map_err(sql)?;
            let mut items = Vec::new();
            let mut next = None;
            let mut last = cursor;
            while let Some(row) = rows.next().map_err(sql)? {
                if items.len() == 10 {
                    next = Some(last);
                    break;
                }
                last = row.get(0).map_err(sql)?;
                let field = |i: usize| row.get::<_, String>(i).map_err(sql);
                items.push(json!({"id":field(1)?,"question":field(2)?,"answer":field(3)?,"when":field(4)?,"model":field(5)?}));
            }
            Ok(json!({"items":items,"next":next}))
        }).await
    }
    async fn remove(&self, request: String) -> Result<(), String> {
        self.run(move |db| {
            if db
                .execute("DELETE FROM exchanges WHERE request=?", [request])
                .map_err(sql)?
                != 1
            {
                return Err("That exchange is no longer available.".into());
            }
            Ok(())
        })
        .await
    }

    #[cfg(test)]
    pub async fn recent(&self, thread: Option<(String, String)>) -> Result<Vec<Value>, String> {
        self.context(thread, 0, String::new()).await
    }
    pub async fn context(
        &self,
        live: Option<(String, String)>,
        days: u16,
        query: String,
    ) -> Result<Vec<Value>, String> {
        let filter = terms(&query, true);
        self.run(move |db| {
            prune(db, days)?;
            let mut chosen = std::collections::BTreeMap::new();
            let mut budget = CONTEXT_BYTES;
            let mut stmt = db
                .prepare(
                    "SELECT seq,backend,model,question,answer,summary FROM exchanges ORDER BY seq DESC",
                )
                .map_err(sql)?;
            let mut rows = stmt.query([]).map_err(sql)?;
            let mut resumed = false;
            let mut abbreviated = std::collections::BTreeSet::new();
            while budget > 512 {
                let Some(row) = rows.next().map_err(sql)? else {
                    break;
                };
                let seq: i64 = row.get(0).map_err(sql)?;
                if chosen.is_empty()
                    && let Some((backend, model)) = &live
                    && row.get::<_, String>(1).map_err(sql)? == *backend
                    && row.get::<_, String>(2).map_err(sql)? == *model
                {
                    resumed = true;
                    break;
                }
                let question: String = row.get(3).map_err(sql)?;
                let answer: String = row.get(4).map_err(sql)?;
                let full_len = question.len() + answer.len();
                let answer = if question.len() + answer.len() > budget / 2 && !chosen.is_empty() {
                    row.get::<_, Option<String>>(5)
                        .map_err(sql)?
                        .unwrap_or_else(|| summary(&answer))
                } else {
                    answer
                };
                let available = if filter.is_empty() {
                    budget
                } else {
                    budget.saturating_sub(2048)
                };
                if available < 512 {
                    break;
                }
                let pair = fit(&question, &answer, available);
                budget -= pair.0.len() + pair.1.len() + 64;
                if pair.0.len() + pair.1.len() != full_len {
                    abbreviated.insert(seq);
                }
                chosen.insert(seq, pair);
            }
            // An existing Codex chat already knows the recent turns. Only
            // offer older matches on an explicit look-back in that case.
            if !filter.is_empty() && (!resumed || recall_request(&query)) {
                let mut stmt=db.prepare("SELECT seq,exchanges.question,exchanges.answer,snippet(lookup,1,'','','…',40),snippet(lookup,0,'','','…',30) FROM lookup JOIN exchanges ON lookup.rowid=seq WHERE lookup MATCH ? ORDER BY rank LIMIT 12").map_err(sql)?;
                let mut rows = stmt.query([filter]).map_err(sql)?;
                let mut matches = 0;
                while budget >= 512 && matches < 3 {
                    let Some(row) = rows.next().map_err(sql)? else {
                        break;
                    };
                    let seq = row.get::<_, i64>(0).map_err(sql)?;
                    if let Some((q, a)) = chosen.get(&seq) {
                        if !abbreviated.contains(&seq) {
                            continue;
                        }
                        budget += q.len() + a.len() + 64;
                    }
                    matches += 1;
                    let q: String = row.get(1).map_err(sql)?;
                    let a: String = row.get(2).map_err(sql)?;
                    let excerpt = if a.len() > budget.min(2048) / 2 {
                        row.get::<_, String>(3).map_err(sql)?
                    } else {
                        a
                    };
                    let q = if q.len() > budget.min(2048) / 2 {
                        row.get::<_, String>(4).map_err(sql)?
                    } else {
                        q
                    };
                    let pair = fit(&q, &excerpt, budget.min(2048));
                    budget -= pair.0.len() + pair.1.len() + 64;
                    chosen.insert(seq, pair);
                }
            }
            Ok(chosen
                .into_values()
                .flat_map(|(q, a)| {
                    [
                        json!({"role":"user","content":q}),
                        json!({"role":"assistant","content":a}),
                    ]
                })
                .collect())
        }).await
    }
}

// UTF-8 byte ceiling is a conservative token estimate for byte-level models.
// Reserve space per message pair for roles and framing, independently of storage.
pub const CONTEXT_BYTES: usize = 8192;
fn clip(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.into();
    }
    format!("{}…", &s[..s.floor_char_boundary(n.saturating_sub(3))])
}
pub(crate) fn fit(q: &str, a: &str, n: usize) -> (String, String) {
    let room = n - 64;
    let question = clip(q, room - a.len().clamp(3, room / 2));
    let answer = clip(a, room - question.len());
    (question, answer)
}
fn summary(text: &str) -> String {
    if text.len() <= 512 {
        return text.into();
    }
    let mut parts = text
        .split_inclusive(['.', '!', '?', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let first = parts.next().unwrap_or(text);
    let last = parts.next_back().unwrap_or("");
    if last.is_empty() {
        clip(first, 512)
    } else {
        format!("{} … {}", clip(first, 300), clip(last, 200))
    }
}
fn recall_request(s: &str) -> bool {
    let lower = s.to_lowercase();
    [
        "remember",
        "last ",
        "ago",
        "earlier",
        "previous",
        "discuss",
        "talked",
        "mentioned",
        "yesterday",
        "remind me",
        "did we",
        "did i",
    ]
    .iter()
    .any(|k| lower.contains(k))
}
fn terms(query: &str, auto: bool) -> String {
    let lower = query.to_lowercase();
    let mut words = Vec::new();
    for word in lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        if auto
            && (word.len() < 4
                || matches!(
                    word,
                    "when"
                        | "that"
                        | "what"
                        | "with"
                        | "from"
                        | "which"
                        | "would"
                        | "about"
                        | "this"
                        | "there"
                        | "earlier"
                        | "yesterday"
                        | "remember"
                        | "discussed"
                        | "months"
                        | "last"
                        | "tell"
                        | "please"
                        | "have"
                        | "were"
                        | "where"
                        | "they"
                        | "your"
                        | "said"
                        | "talked"
                        | "could"
                        | "mentioned"
                        | "remind"
                ))
        {
            continue;
        }
        let term = format!("\"{word}\"");
        if !words.contains(&term) {
            words.push(term)
        }
        if words.len() >= if auto { 6 } else { 32 } {
            break;
        }
    }
    words.join(if auto { " OR " } else { " AND " })
}
fn prune(db: &Connection, days: u16) -> Result<(), String> {
    match days {
        0 => Ok(()),
        7 | 30 | 90 => db
            .execute(
                "DELETE FROM exchanges WHERE saved<=unixepoch()-?1*86400",
                [days],
            )
            .map(|_| ())
            .map_err(sql),
        _ => Err("Choose a valid history period.".into()),
    }
}
use crate::{AppState, backup::Admitted};
use std::sync::Arc;

fn admit(state: &AppState, profile: &str) -> Result<Admitted, String> {
    let identity = state.current_identity()?;
    if identity.profile.as_str() != profile
        || (identity.open_fallback && state.speakers.needs_identification())
    {
        return Err("Please use your enrolled voice before opening history.".into());
    }
    let who = Admitted::capture(state)?;
    if who.context().id != identity.profile {
        return Err("The active person changed.".into());
    }
    Ok(who)
}
async fn enabled(state: &AppState) -> Result<u16, String> {
    let snap = state.snapshot.lock().await;
    if !snap.settings.conversation_history {
        return Err(
            "History is off. Choose how long to keep conversations and save Settings first.".into(),
        );
    }
    Ok(snap.settings.history_days)
}
#[tauri::command]
pub async fn history_search(
    state: tauri::State<'_, Arc<AppState>>,
    profile: String,
    query: String,
    before: Option<i64>,
) -> Result<Value, String> {
    search(&state, &profile, query, before).await
}
async fn search(
    state: &AppState,
    profile: &str,
    query: String,
    before: Option<i64>,
) -> Result<Value, String> {
    let who = admit(state, profile)?;
    let _policy = state.history_policy.lock().await;
    let days = enabled(state).await?;
    let page = who.context().history.page(days, query, before).await?;
    if enabled(state).await? != days {
        return Err("History settings changed. Search again.".into());
    }
    who.check(state)?;
    admit(state, profile)?;
    Ok(page)
}
#[tauri::command]
pub async fn history_delete(
    state: tauri::State<'_, Arc<AppState>>,
    profile: String,
    id: String,
) -> Result<(), String> {
    delete(&state, &profile, id).await
}
async fn delete(state: &AppState, profile: &str, id: String) -> Result<(), String> {
    let who = admit(state, profile)?;
    let _turn = who.context().turn_lock.lock().await;
    let _gate = state.send_gate.lock().await;
    enabled(state).await?;
    who.check(state)?;
    admit(state, profile)?;
    who.context().history.remove(id).await
}

pub fn stores(state: &AppState) -> Result<Vec<History>, String> {
    let root = state.path.parent().ok_or("Missing data directory")?;
    let roster = state.speakers.roster()?;
    roster
        .profiles()
        .iter()
        .map(|person| {
            let ns = roster
                .namespace(root, &person.id)
                .ok_or("Unknown profile")?;
            Ok(History::new(&ns.state_dir))
        })
        .collect()
}

pub fn spawn(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(120));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let Ok(_policy) = state.history_policy.try_lock() else {
                continue;
            };
            let (enabled, days) = {
                let snap = state.snapshot.lock().await;
                if snap.active_turn.is_some() || snap.phase != "idle" {
                    continue;
                }
                (
                    snap.settings.conversation_history,
                    snap.settings.history_days,
                )
            };
            let idle = state
                .visual
                .lock()
                .await
                .idle_since
                .is_some_and(|t| t.elapsed().as_secs() >= 60);
            let Ok(all) = stores(&state) else { continue };
            for history in all {
                let result = if enabled {
                    history.maintain(days, idle).await
                } else {
                    history.clear().await
                };
                if let Err(e) = result {
                    state.snapshot.lock().await.error =
                        Some(format!("Couldn’t maintain local conversation history. {e}"));
                }
            }
        }
    });
}
impl Exchange {
    pub fn completed_by(&self, event: &Value) -> bool {
        let turn = &event["params"]["turn"];
        turn["status"] == "completed" && self.turn.as_deref().is_some_and(|id| turn["id"] == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn exchange(n: usize) -> Exchange {
        Exchange {
            request: format!("req-{n}"),
            backend: "chatgpt".into(),
            model: "astra".into(),
            question: format!("question {n}"),
            turn: Some(format!("turn-{n}")),
        }
    }

    #[tokio::test]
    async fn complete_turn_survives_process_restart_and_provider_switch() {
        const ROOT: &str = "NOTDOT_DISPOSABLE_RESTART_TEST";
        if let Some(root) = std::env::var_os(ROOT) {
            let history = History::new(Path::new(&root));
            let current = history.recent(None).await.unwrap();
            assert_eq!(
                current,
                vec![
                    json!({"role":"user","content":"question 1"}),
                    json!({"role":"assistant","content":"violet"})
                ]
            );
            let mut next = exchange(2);
            next.backend = "codex:thread".into();
            next.model = "second".into();
            history.record(next, "lavender".into()).await.unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let history = History::new(dir.path());
        history.record(exchange(1), "violet".into()).await.unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "persistence::tests::complete_turn_survives_process_restart_and_provider_switch",
            ])
            .env(ROOT, dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        let resumed = History::new(dir.path());
        assert!(
            resumed
                .recent(Some(("codex:thread".into(), "second".into())))
                .await
                .unwrap()
                .is_empty()
        );
        let switched = resumed
            .recent(Some(("codex:thread".into(), "third".into())))
            .await
            .unwrap();
        assert_eq!(switched.len(), 4);
        assert_eq!(switched[3]["content"], "lavender");
        assert_eq!(switched, resumed.recent(None).await.unwrap());
    }

    #[tokio::test]
    async fn listener_only_saves_completed_turns_when_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::test_support::state(dir.path());
        let identity =
            crate::test_support::admit(&state, notdot_core::profiles::SpeakerOutcome::Disabled)
                .await
                .unwrap();
        let ctx = state.context();
        let (tx, rx) = tokio::sync::broadcast::channel(50);
        crate::listen_for_replies(
            state.clone(),
            ctx.clone(),
            identity,
            state.generation.load(std::sync::atomic::Ordering::SeqCst),
            "test".into(),
            rx,
        )
        .unwrap();
        for (n, status) in ["failed", "interrupted", "completed", "completed"]
            .iter()
            .enumerate()
        {
            let turn = format!("turn-{n}");
            {
                let mut s = state.snapshot.lock().await;
                s.settings.conversation_history = n != 2;
                s.request_id = Some(format!("req-{n}"));
                s.pending_exchange = Some(exchange(n));
                s.phase = "thinking".into();
                s.active_turn = Some(turn.clone());
            }
            for (method, mut params) in [
                ("turn/started", json!({"turn":{"id":turn}})),
                (
                    "item/completed",
                    json!({"item":{"id":turn,"type":"agentMessage","phase":"final_answer","text":"violet"}}),
                ),
                (
                    "turn/completed",
                    json!({"turn":{"id":turn,"status":status}}),
                ),
            ] {
                params["threadId"] = json!("test");
                params["turnId"] = json!(turn);
                tx.send(json!({"method":method,"params":params})).unwrap();
            }
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while state.snapshot.lock().await.active_turn.is_some() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                ctx.history.recent(None).await.unwrap().len(),
                if n == 3 { 2 } else { 0 }
            );
        }
    }

    #[tokio::test]
    async fn retries_and_retention_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let h = History::new(dir.path());
        for i in 0..10 {
            h.record(exchange(i), "abc".into()).await.unwrap();
            h.record(exchange(i), "replayed".into()).await.unwrap();
        }
        let messages = h.recent(None).await.unwrap();
        assert_eq!(messages.len(), 20);
        assert_eq!(messages[0]["content"], "question 0");
        assert_eq!(messages[19]["content"], "abc");
        h.clear().await.unwrap();
        assert!(h.recent(None).await.unwrap().is_empty());
    }
    #[test]
    fn migration_is_restartable_and_refuses_divergence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.json");
        let db = path.with_extension("sqlite3");
        let bytes = br#"{"version":1,"notes":[],"revision":4}"#;
        std::fs::write(&path, bytes).unwrap();
        let migrate_notes = || migrate(&path, "notes", 1024, |_| Ok(())).unwrap().unwrap();
        assert_eq!(migrate_notes(), bytes);
        assert!(!path.exists());
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(migrate_notes(), bytes);
        std::fs::write(&path, b"different").unwrap();
        assert!(migrate(&path, "notes", 1024, |_| Ok(())).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"different");
        assert_eq!(read(&db, "notes", 1024).unwrap().unwrap(), bytes);
        assert!(read(&db, "followups", 1024).is_err());
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn linked_history_never_crosses_profiles() {
        let root = tempfile::tempdir().unwrap();
        let peer = tempfile::tempdir().unwrap();
        let h = History::new(root.path());
        h.record(exchange(1), "private".into()).await.unwrap();
        std::os::unix::fs::symlink(&h.0, peer.path().join(HISTORY)).unwrap();
        let other = History::new(peer.path());
        assert!(other.recent(None).await.is_err());
        assert!(other.clear().await.is_err());
        assert_eq!(h.recent(None).await.unwrap().len(), 2);
    }
    #[tokio::test]
    async fn old_database_is_indexed_without_dropping_rows() {
        let dir = tempfile::tempdir().unwrap();
        let h = History::new(dir.path());
        let db = Connection::open(&h.0).unwrap();
        db.execute_batch("CREATE TABLE identity(kind TEXT PRIMARY KEY) STRICT;
        INSERT INTO identity VALUES('conversation');
        CREATE TABLE exchanges(seq INTEGER PRIMARY KEY, request TEXT UNIQUE NOT NULL, backend TEXT NOT NULL, model TEXT NOT NULL, question TEXT NOT NULL, answer TEXT NOT NULL, saved INTEGER NOT NULL DEFAULT(unixepoch())) STRICT;
        INSERT INTO exchanges(request,backend,model,question,answer) VALUES ('old','codex','test','café','violet');
        PRAGMA user_version=1;").unwrap();
        drop(db);
        let results = h.page(0, "cafe violet".into(), None).await.unwrap();
        assert_eq!(results["items"][0]["id"], "old");
        h.remove("old".into()).await.unwrap();
        assert!(
            h.page(0, "violet".into(), None).await.unwrap()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(h.recent(None).await.unwrap().is_empty());
    }

    #[test]
    fn oversized_question_leaves_room_for_multibyte_reply() {
        let (q, a) = fit(&"a".repeat(20000), "é", CONTEXT_BYTES);
        assert_eq!(a, "é");
        assert!(q.len() + a.len() + 64 <= CONTEXT_BYTES);
    }

    #[tokio::test]
    async fn older_matches_survive_budget_and_delete_with_source() {
        let dir = tempfile::tempdir().unwrap();
        let h = History::new(dir.path());
        let long = format!(
            "{}Saffron Café serves tea. {}",
            "x ".repeat(13000),
            "🎉".repeat(6100)
        );
        h.record(exchange(0), long.clone()).await.unwrap();
        let latest = h
            .context(None, 0, "Remember Saffron?".into())
            .await
            .unwrap();
        assert_eq!(latest.len(), 2);
        assert!(
            latest[1]["content"]
                .as_str()
                .unwrap()
                .contains("Saffron Café")
        );
        for i in 1..25 {
            h.record(exchange(i), "unrelated conversation. ".repeat(60))
                .await
                .unwrap();
        }
        h.maintain(0, true).await.unwrap();
        let first = h.page(0, String::new(), None).await.unwrap();
        assert_eq!(first["items"].as_array().unwrap().len(), 10);
        let second = h
            .page(0, String::new(), first["next"].as_i64())
            .await
            .unwrap();
        assert_eq!(second["items"][0]["id"], "req-14");
        let hit = h.page(0, "saffron".into(), None).await.unwrap();
        assert_eq!(hit["items"][0]["answer"], long);
        let query = "What was the Saffron café we discussed?".to_string();
        let context = h.context(None, 0, query.clone()).await.unwrap();
        assert!(
            context
                .iter()
                .any(|m| m["content"].as_str().unwrap().contains("Saffron Café"))
        );
        assert!(
            context
                .iter()
                .map(|m| m["content"].as_str().unwrap().len() + 32)
                .sum::<usize>()
                <= CONTEXT_BYTES
        );
        assert_eq!(context[context.len() - 2]["content"], "question 24");
        h.remove("req-0".into()).await.unwrap();
        assert!(
            !h.context(None, 0, query)
                .await
                .unwrap()
                .iter()
                .any(|m| m["content"].as_str().unwrap().contains("Saffron"))
        );
    }
    #[tokio::test]
    async fn rolling_expiry_prunes_every_view() {
        for days in [7u16, 30, 90] {
            let dir = tempfile::tempdir().unwrap();
            let h = History::new(dir.path());
            h.record(exchange(1), "expired".into()).await.unwrap();
            h.record(exchange(2), "retained".into()).await.unwrap();
            h.run(move |db| {
                db.execute(
                    "UPDATE exchanges SET saved=unixepoch()-?*86400 WHERE request='req-1'",
                    [days],
                )
                .map_err(sql)
            })
            .await
            .unwrap();
            h.maintain(0, true).await.unwrap();
            assert_eq!(h.recent(None).await.unwrap().len(), 4);
            assert_eq!(
                h.page(days, "expired".into(), None).await.unwrap()["items"],
                json!([])
            );
            assert_eq!(h.recent(None).await.unwrap().len(), 2);
            assert_eq!(
                h.page(0, "retained".into(), None).await.unwrap()["items"][0]["answer"],
                "retained"
            );
        }
    }
    #[tokio::test]
    async fn history_commands_refuse_stale_or_unknown_people() {
        use notdot_core::profiles::{Actor, SpeakerOutcome};
        let dir = tempfile::tempdir().unwrap();
        let state = crate::test_support::state(dir.path());
        let who = crate::test_support::admit(&state, SpeakerOutcome::Disabled)
            .await
            .unwrap();
        let owner = who.profile.as_str();
        let h = state.context().history.clone();
        h.record(exchange(1), "private".into()).await.unwrap();
        assert!(search(&state, owner, String::new(), None).await.is_err());
        state.snapshot.lock().await.settings.conversation_history = true;
        assert_eq!(
            search(&state, owner, "private".into(), None).await.unwrap()["items"][0]["id"],
            "req-1"
        );
        let mut roster = state.speakers.roster().unwrap();
        let member = roster.add_member(&Actor::LocalDevice, "Member").unwrap();
        for person in [roster.owner().clone(), member.clone()] {
            roster
                .set_voice_enrolled(&Actor::LocalDevice, &person, true)
                .unwrap();
        }
        state.speakers.save_roster(roster).unwrap();
        crate::test_support::admit(&state, SpeakerOutcome::Unknown)
            .await
            .unwrap();
        assert!(search(&state, owner, String::new(), None).await.is_err());
        crate::test_support::admit(
            &state,
            SpeakerOutcome::Recognised {
                profile: member.clone(),
                score: 0.99,
            },
        )
        .await
        .unwrap();
        assert!(search(&state, owner, String::new(), None).await.is_err());
        assert!(delete(&state, owner, "req-1".into()).await.is_err());
        let m = member.as_str();
        assert_eq!(
            search(&state, m, "private".into(), None).await.unwrap()["items"],
            json!([])
        );
        state
            .context()
            .history
            .record(exchange(1), "member".into())
            .await
            .unwrap();
        delete(&state, m, "req-1".into()).await.unwrap();
        assert_eq!(h.recent(None).await.unwrap()[1]["content"], "private");
    }
}
