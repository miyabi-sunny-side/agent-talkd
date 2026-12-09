//! Real-time Server-Sent Events (SSE) hub combining Herdr `events.subscribe`
//! and lightweight `agy` transcript metadata monitoring.
use std::{
    collections::{BTreeSet, HashMap},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Result;
use bytes::Bytes;
use serde_json::json;
use tokio::sync::{Mutex, Notify, broadcast};

use crate::{
    agy::{self, SubagentSummary},
    herdr::{Agent, Herdr, HerdrEventStream, Overview},
    store::Store,
    tasks::{self, TaskServerClient},
};

const BROADCAST_CAPACITY: usize = 256;
const TRANSCRIPT_CHECK_INTERVAL: Duration = Duration::from_millis(200);
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(400);
const SAFETY_SYNC_INTERVAL: Duration = Duration::from_secs(2);
const RECONNECT_BACKOFF: Duration = Duration::from_millis(500);

/// Single SSE frame ready to serialize onto `text/event-stream`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: &'static str,
    pub data: String,
}

impl SseEvent {
    #[must_use]
    pub fn format_sse(&self) -> Bytes {
        Bytes::from(format!("event: {}\ndata: {}\n\n", self.event, self.data))
    }
}

/// Build an initial `snapshot` SSE event from an enriched `Overview`.
#[must_use]
pub fn snapshot_event(overview: &Overview) -> SseEvent {
    SseEvent {
        event: "snapshot",
        data: serde_json::to_string(overview).expect("overview serializes"),
    }
}

/// Diff two consecutive enriched `Overview` snapshots into semantic SSE events.
#[must_use]
pub fn diff_overviews(prev: &Overview, next: &Overview) -> Vec<SseEvent> {
    let mut events = Vec::new();
    let prev_map: HashMap<&str, &Agent> = prev
        .agents
        .iter()
        .map(|agent| (agent.pane_id.as_str(), agent))
        .collect();
    let next_map: HashMap<&str, &Agent> = next
        .agents
        .iter()
        .map(|agent| (agent.pane_id.as_str(), agent))
        .collect();

    let added: Vec<&str> = next
        .agents
        .iter()
        .filter(|agent| !prev_map.contains_key(agent.pane_id.as_str()))
        .map(|agent| agent.pane_id.as_str())
        .collect();
    let removed: Vec<&str> = prev
        .agents
        .iter()
        .filter(|agent| !next_map.contains_key(agent.pane_id.as_str()))
        .map(|agent| agent.pane_id.as_str())
        .collect();

    if !added.is_empty()
        || !removed.is_empty()
        || prev.workspaces != next.workspaces
        || prev.tabs != next.tabs
    {
        events.push(SseEvent {
            event: "agents_changed",
            data: serde_json::to_string(&json!({
                "agents": next.agents,
                "workspaces": next.workspaces,
                "tabs": next.tabs,
                "added": added,
                "removed": removed,
            }))
            .expect("agents_changed serializes"),
        });
    }

    for next_agent in &next.agents {
        let Some(prev_agent) = prev_map.get(next_agent.pane_id.as_str()) else {
            continue;
        };
        let subagents_changed = !same_subagents(&prev_agent.subagents, &next_agent.subagents);
        if subagents_changed {
            events.push(SseEvent {
                event: "subagent_updated",
                data: serde_json::to_string(&json!({
                    "pane_id": next_agent.pane_id,
                    "session_id": next_agent.session_id,
                    "status": next_agent.status,
                    "herdr_status": next_agent.herdr_status,
                    "subagents": next_agent.subagents,
                    "preview": next_agent.preview,
                }))
                .expect("subagent_updated serializes"),
            });
        }
        let status_changed = prev_agent.status != next_agent.status
            || prev_agent.herdr_status != next_agent.herdr_status;
        if status_changed {
            events.push(SseEvent {
                event: "agent_status",
                data: serde_json::to_string(&json!({
                    "pane_id": next_agent.pane_id,
                    "session_id": next_agent.session_id,
                    "previous_status": prev_agent.status,
                    "status": next_agent.status,
                    "previous_herdr_status": prev_agent.herdr_status,
                    "herdr_status": next_agent.herdr_status,
                    "preview": next_agent.preview,
                    "agent": next_agent,
                }))
                .expect("agent_status serializes"),
            });
        } else if (!subagents_changed && agent_metadata_changed(prev_agent, next_agent))
            || (subagents_changed && agent_non_preview_metadata_changed(prev_agent, next_agent))
        {
            events.push(SseEvent {
                event: "agent_updated",
                data: serde_json::to_string(&json!({
                    "pane_id": next_agent.pane_id,
                    "session_id": next_agent.session_id,
                    "agent": next_agent,
                }))
                .expect("agent_updated serializes"),
            });
        }
    }

    events
}

fn same_subagents(left: &[SubagentSummary], right: &[SubagentSummary]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(a, b)| a.same_progress(b))
}

fn agent_non_preview_metadata_changed(prev: &Agent, next: &Agent) -> bool {
    prev.name != next.name
        || prev.workspace != next.workspace
        || prev.cwd != next.cwd
        || prev.harness != next.harness
        || prev.session_id != next.session_id
        || prev.conversation != next.conversation
        || prev.agent_session != next.agent_session
        || prev.tasks != next.tasks
}

fn agent_metadata_changed(prev: &Agent, next: &Agent) -> bool {
    agent_non_preview_metadata_changed(prev, next) || prev.preview != next.preview
}

/// Fetch a Herdr overview and enrich every `agy` agent from its local transcript
/// plus optional `task-server` binding counts.
/// # Errors
/// Returns an error if Herdr cannot supply a session snapshot.
pub async fn fetch_enriched_overview(
    herdr: &Herdr,
    home: &Path,
    store: &Store,
    task_client: &TaskServerClient,
    fresh_tasks: bool,
) -> Result<Overview> {
    let mut overview = herdr.list().await?;
    let home = home.to_path_buf();
    let now_secs = agy::now_epoch_secs();
    let mut enriched = tokio::task::spawn_blocking(move || {
        for agent in &mut overview.agents {
            agy::enrich_agent(agent, &home, now_secs);
        }
        overview
    })
    .await?;
    let bindings = store.list_bindings();
    if !bindings.is_empty() {
        let snapshot = if fresh_tasks {
            task_client.snapshot_fresh().await
        } else {
            task_client.snapshot_cached().await
        };
        let tabs = enriched.tabs.clone();
        for agent in &mut enriched.agents {
            agent.tasks = tasks::resolve_agent_tasks(agent, &tabs, &bindings, snapshot.as_ref());
        }
    }
    Ok(enriched)
}

enum HubState {
    Idle,
    Ready(Overview),
    Error,
}

/// Shared SSE event broadcaster driven by Herdr events and transcript file changes.
pub struct EventHub {
    herdr: Arc<Herdr>,
    home: PathBuf,
    store: Arc<Store>,
    tasks: Arc<TaskServerClient>,
    tx: broadcast::Sender<Bytes>,
    wake: Arc<Notify>,
    refresh: Arc<Notify>,
    ready: Arc<Notify>,
    state: Arc<Mutex<HubState>>,
}

impl EventHub {
    #[must_use]
    pub fn start(
        herdr: Arc<Herdr>,
        home: PathBuf,
        store: Arc<Store>,
        tasks: Arc<TaskServerClient>,
    ) -> Self {
        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let wake = Arc::new(Notify::new());
        let refresh = Arc::new(Notify::new());
        let ready = Arc::new(Notify::new());
        let state = Arc::new(Mutex::new(HubState::Idle));
        let ctx = MonitorContext {
            herdr: Arc::clone(&herdr),
            home: home.clone(),
            store: Arc::clone(&store),
            tasks: Arc::clone(&tasks),
            tx: tx.clone(),
            refresh: Arc::clone(&refresh),
            ready: Arc::clone(&ready),
            state: Arc::clone(&state),
        };
        let task_wake = Arc::clone(&wake);
        tokio::spawn(async move {
            monitor_loop(ctx, task_wake).await;
        });
        Self {
            herdr,
            home,
            store,
            tasks,
            tx,
            wake,
            refresh,
            ready,
            state,
        }
    }

    pub fn notify_changed(&self) {
        self.refresh.notify_one();
    }

    /// Subscribe to live SSE frames and return the exact baseline `Overview` that
    /// the monitor loop will diff subsequent changes against.
    /// # Errors
    /// Returns an error if Herdr cannot provide an initial snapshot.
    pub async fn subscribe_snapshot(&self) -> Result<(Overview, broadcast::Receiver<Bytes>)> {
        let rx = self.tx.subscribe();
        loop {
            let notified = self.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let current = {
                let guard = self.state.lock().await;
                match &*guard {
                    HubState::Ready(overview) => Some(Ok(overview.clone())),
                    HubState::Error => Some(Err(())),
                    HubState::Idle => None,
                }
            };
            match current {
                Some(Ok(overview)) => return Ok((overview, rx)),
                Some(Err(())) => {
                    let overview = fetch_enriched_overview(
                        &self.herdr,
                        &self.home,
                        &self.store,
                        &self.tasks,
                        false,
                    )
                    .await?;
                    return Ok((overview, rx));
                }
                None => {
                    self.wake.notify_one();
                    notified.await;
                }
            }
        }
    }
}

type FileStamp = Option<(u64, i64, i64)>;

struct MonitorContext {
    herdr: Arc<Herdr>,
    home: PathBuf,
    store: Arc<Store>,
    tasks: Arc<TaskServerClient>,
    tx: broadcast::Sender<Bytes>,
    refresh: Arc<Notify>,
    ready: Arc<Notify>,
    state: Arc<Mutex<HubState>>,
}

async fn monitor_loop(ctx: MonitorContext, wake: Arc<Notify>) {
    loop {
        if ctx.tx.receiver_count() == 0 {
            let notified = wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut guard = ctx.state.lock().await;
                if ctx.tx.receiver_count() > 0 {
                    continue;
                }
                *guard = HubState::Idle;
            }
            notified.await;
            continue;
        }
        let Ok(current) =
            fetch_enriched_overview(&ctx.herdr, &ctx.home, &ctx.store, &ctx.tasks, false).await
        else {
            *ctx.state.lock().await = HubState::Error;
            ctx.ready.notify_waiters();
            tokio::time::sleep(RECONNECT_BACKOFF).await;
            continue;
        };
        run_active_monitor(&ctx, current).await;
    }
}

async fn run_active_monitor(ctx: &MonitorContext, mut current: Overview) {
    let mut watched_panes = pane_id_set(&current);
    let mut file_stamps = collect_file_stamps(&current, &ctx.home).await;
    let mut stream = connect_stream(&ctx.herdr, &current).await;
    let recovered_from_error = {
        let mut guard = ctx.state.lock().await;
        let was_error = matches!(*guard, HubState::Error);
        *guard = HubState::Ready(current.clone());
        was_error
    };
    ctx.ready.notify_waiters();
    if recovered_from_error && ctx.tx.receiver_count() > 0 {
        // Resync clients that subscribed during an earlier Herdr outage.
        let _ = ctx.tx.send(snapshot_event(&current).format_sse());
    }
    let mut last_sync = Instant::now();
    let mut last_reconnect = Instant::now();
    let mut tick = tokio::time::interval(TRANSCRIPT_CHECK_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    while ctx.tx.receiver_count() > 0 {
        let mut should_refresh = false;
        let mut reconnect_needed = false;

        tokio::select! {
            herdr_event = next_herdr_event(&mut stream) => {
                match herdr_event {
                    StreamStep::Event => should_refresh = true,
                    StreamStep::Disconnected => {
                        stream = None;
                        should_refresh = true;
                    }
                    StreamStep::Idle => {}
                }
            }
            () = ctx.refresh.notified() => {
                should_refresh = true;
            }
            _ = tick.tick() => {
                let next_stamps = collect_file_stamps(&current, &ctx.home).await;
                if next_stamps != file_stamps {
                    file_stamps = next_stamps;
                    should_refresh = true;
                } else if (stream.is_none() && last_sync.elapsed() >= FALLBACK_POLL_INTERVAL)
                    || last_sync.elapsed() >= SAFETY_SYNC_INTERVAL
                {
                    should_refresh = true;
                }
                if stream.is_none() && last_reconnect.elapsed() >= RECONNECT_BACKOFF {
                    reconnect_needed = true;
                }
            }
        }

        if should_refresh {
            last_sync = Instant::now();
            if let Ok(next) =
                fetch_enriched_overview(&ctx.herdr, &ctx.home, &ctx.store, &ctx.tasks, false).await
            {
                let events = diff_overviews(&current, &next);
                *ctx.state.lock().await = HubState::Ready(next.clone());
                for event in events {
                    let _ = ctx.tx.send(event.format_sse());
                }
                let next_panes = pane_id_set(&next);
                if next_panes != watched_panes {
                    watched_panes = next_panes;
                    reconnect_needed = true;
                }
                file_stamps = collect_file_stamps(&next, &ctx.home).await;
                current = next;
            }
        }

        if reconnect_needed {
            let was_disconnected = stream.is_none();
            last_reconnect = Instant::now();
            stream = connect_stream(&ctx.herdr, &current).await;
            if was_disconnected && stream.is_some() {
                ctx.refresh.notify_one();
            }
        }
    }
}

enum StreamStep {
    Event,
    Disconnected,
    Idle,
}

async fn next_herdr_event(stream: &mut Option<HerdrEventStream>) -> StreamStep {
    let Some(active) = stream.as_mut() else {
        std::future::pending::<()>().await;
        return StreamStep::Idle;
    };
    match active.next_event().await {
        Ok(Some(_)) => StreamStep::Event,
        Ok(None) | Err(_) => StreamStep::Disconnected,
    }
}

async fn connect_stream(herdr: &Herdr, overview: &Overview) -> Option<HerdrEventStream> {
    let pane_ids: Vec<String> = overview
        .agents
        .iter()
        .map(|agent| agent.pane_id.clone())
        .collect();
    match herdr.subscribe_events(&pane_ids).await {
        Ok(stream) => Some(stream),
        Err(error) => {
            tracing::debug!(%error, "Herdr events.subscribe unavailable; falling back to polling");
            None
        }
    }
}

fn pane_id_set(overview: &Overview) -> BTreeSet<String> {
    overview
        .agents
        .iter()
        .map(|agent| agent.pane_id.clone())
        .collect()
}

async fn collect_file_stamps(overview: &Overview, home: &Path) -> HashMap<PathBuf, FileStamp> {
    let mut paths = BTreeSet::new();
    for agent in &overview.agents {
        for path in agy::watched_transcript_paths(agent, home) {
            paths.insert(path);
        }
    }
    let mut stamps = HashMap::with_capacity(paths.len());
    for path in paths {
        let stamp = tokio::fs::metadata(&path)
            .await
            .ok()
            .map(|meta| (meta.len(), meta.mtime(), meta.mtime_nsec()));
        stamps.insert(path, stamp);
    }
    stamps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::herdr::Source;
    use serde_json::Value;

    fn agent(pane: &str, status: &str, herdr_status: &str) -> Agent {
        Agent {
            pane_id: pane.into(),
            name: "agy".into(),
            workspace: "w1".into(),
            workspace_id: "w1".into(),
            tab_id: "w1:t1".into(),
            cwd: "/work".into(),
            harness: "agy".into(),
            status: status.into(),
            herdr_status: herdr_status.into(),
            session_id: format!("sess-{pane}"),
            conversation: Source::Native,
            terminal_id: format!("term-{pane}"),
            agent_session: None,
            subagents: Vec::new(),
            preview: None,
            tasks: None,
        }
    }

    fn subagent(
        id: &str,
        status: &str,
        step: u64,
        elapsed: u64,
        summary: Option<&str>,
    ) -> SubagentSummary {
        SubagentSummary {
            conversation_id: id.into(),
            role: "Task Implementer".into(),
            prompt: "implement".into(),
            status: status.into(),
            started_at: Some("2026-12-06T06:00:00Z".into()),
            updated_at: Some("2026-12-06T06:01:00Z".into()),
            elapsed_secs: Some(elapsed),
            latest_step: Some(step),
            latest_tool: Some("run_command: cargo test".into()),
            summary: summary.map(str::to_owned),
        }
    }

    fn overview(agents: Vec<Agent>) -> Overview {
        Overview {
            agents,
            workspaces: Vec::new(),
            tabs: Vec::new(),
        }
    }

    #[test]
    fn diff_emits_subagent_updated_and_true_done_transition() {
        let mut prev_agent = agent("w1:p1", "subagent_running", "done");
        prev_agent.subagents = vec![subagent("child-1", "running", 5, 30, None)];

        let mut next_agent = agent("w1:p1", "done", "done");
        next_agent.subagents = vec![subagent("child-1", "done", 9, 45, Some("完了"))];

        let events = diff_overviews(&overview(vec![prev_agent]), &overview(vec![next_agent]));
        let names: Vec<&str> = events.iter().map(|e| e.event).collect();
        assert_eq!(
            names,
            vec!["subagent_updated", "agent_status"],
            "subagent completion triggers subagent_updated and agent_status"
        );
        let status_payload: Value =
            serde_json::from_str(&events[1].data).expect("valid status JSON");
        assert_eq!(
            status_payload["previous_status"], "subagent_running",
            "prev status"
        );
        assert_eq!(status_payload["status"], "done", "true done");
    }

    #[test]
    fn diff_emits_blocked_transition_and_ignores_elapsed_ticks() {
        let mut prev_agent = agent("w1:p1", "subagent_running", "idle");
        prev_agent.subagents = vec![subagent("child-1", "running", 5, 30, None)];

        let mut tick_only = prev_agent.clone();
        tick_only.subagents[0].elapsed_secs = Some(35);
        assert!(
            diff_overviews(
                &overview(vec![prev_agent.clone()]),
                &overview(vec![tick_only])
            )
            .is_empty(),
            "wall-clock elapsed_secs tick alone emits no SSE noise"
        );

        let mut blocked = prev_agent.clone();
        blocked.status = "blocked".into();
        blocked.herdr_status = "blocked".into();
        let events = diff_overviews(&overview(vec![prev_agent]), &overview(vec![blocked]));
        assert_eq!(events.len(), 1, "one agent_status event");
        assert_eq!(events[0].event, "agent_status", "event name");
        let payload: Value = serde_json::from_str(&events[0].data).expect("valid JSON");
        assert_eq!(payload["status"], "blocked", "new status blocked");
    }

    #[test]
    fn diff_emits_agents_changed_on_pane_addition_or_removal() {
        let prev = overview(vec![agent("w1:p1", "idle", "idle")]);
        let next = overview(vec![
            agent("w1:p1", "idle", "idle"),
            agent("w1:p2", "working", "working"),
        ]);
        let events = diff_overviews(&prev, &next);
        assert_eq!(events.len(), 1, "one agents_changed event");
        assert_eq!(events[0].event, "agents_changed", "event type");
        let payload: Value = serde_json::from_str(&events[0].data).expect("valid JSON");
        assert_eq!(payload["added"], json!(["w1:p2"]), "added list");
        assert_eq!(payload["removed"], json!([]), "removed list");
    }

    #[test]
    fn diff_emits_agent_updated_when_metadata_changes_alongside_subagents() {
        let mut prev_agent = agent("w1:p1", "subagent_running", "idle");
        prev_agent.subagents = vec![subagent("child-1", "running", 1, 10, None)];

        let mut next_agent = prev_agent.clone();
        next_agent.name = "moca".into();
        next_agent.subagents = vec![subagent("child-1", "running", 2, 15, None)];

        let events = diff_overviews(&overview(vec![prev_agent]), &overview(vec![next_agent]));
        let names: Vec<&str> = events.iter().map(|e| e.event).collect();
        assert_eq!(
            names,
            vec!["subagent_updated", "agent_updated"],
            "non-preview metadata changes are not suppressed by subagent_updated"
        );
    }

    #[test]
    fn format_sse_produces_valid_event_stream_frame() {
        let frame = SseEvent {
            event: "agent_status",
            data: "{\"status\":\"blocked\"}".into(),
        }
        .format_sse();
        assert_eq!(
            frame.as_ref(),
            b"event: agent_status\ndata: {\"status\":\"blocked\"}\n\n",
            "standard SSE wire framing"
        );
    }
}
