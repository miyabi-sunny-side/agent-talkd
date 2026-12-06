//! Optional Streamable HTTP MCP client for `task-server` and binding/summary aggregation.
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, StatusCode, Uri, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::Mutex};

use crate::{
    herdr::{Agent, Heading},
    store::Binding,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
const CACHE_TTL: Duration = Duration::from_secs(5);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_PAGES: usize = 10;
const PAGE_LIMIT: usize = 200;
const MAX_AGENT_READY_PREVIEW: usize = 5;
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Endpoint {
    connect_addr: String,
    host_header: String,
    path_and_query: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCounts {
    #[serde(default)]
    pub ideas: usize,
    #[serde(default)]
    pub draft: usize,
    #[serde(default)]
    pub ready: usize,
    #[serde(default)]
    pub wip: usize,
    #[serde(default)]
    pub blocked: usize,
    #[serde(default)]
    pub done: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteTask {
    pub id: String,
    pub status: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub unresolved_depends_on: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub updated_at: String,
}

impl RemoteTask {
    #[must_use]
    pub fn is_runnable_ready(&self) -> bool {
        self.status.eq_ignore_ascii_case("ready") && self.unresolved_depends_on.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskSummaryItem {
    pub id: String,
    pub status: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub priority: i64,
    pub tags: Vec<String>,
    pub runnable: bool,
    pub unresolved_depends_on: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LabelCount {
    pub name: String,
    /// Runnable `ready` tasks (no unresolved dependencies).
    pub ready: usize,
    /// All tasks currently in the `ready` folder.
    pub ready_total: usize,
    pub wip: usize,
    pub blocked: usize,
    pub draft: usize,
    pub active: usize,
}

impl LabelCount {
    fn new(name: String) -> Self {
        Self {
            name,
            ready: 0,
            ready_total: 0,
            wip: 0,
            blocked: 0,
            draft: 0,
            active: 0,
        }
    }

    fn record(&mut self, task: &RemoteTask) {
        self.active += 1;
        match task.status.to_ascii_lowercase().as_str() {
            "ready" => {
                self.ready_total += 1;
                if task.is_runnable_ready() {
                    self.ready += 1;
                }
            }
            "wip" => self.wip += 1,
            "blocked" => self.blocked += 1,
            "draft" => self.draft += 1,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskSummaryResponse {
    pub configured: bool,
    pub available: bool,
    pub counts: StatusCounts,
    pub projects: Vec<LabelCount>,
    pub tags: Vec<LabelCount>,
    pub tasks: Vec<TaskSummaryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBrief {
    pub id: String,
    pub title: String,
    pub priority: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTaskInfo {
    /// Matched binding target key (`pane_id` or pane/tab name).
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Whether `task-server` is currently configured and reachable.
    pub linked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ready_tasks: Vec<TaskBrief>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSnapshot {
    pub counts: StatusCounts,
    pub tasks: Vec<RemoteTask>,
}

#[derive(Debug, Deserialize)]
struct RemoteListPage {
    #[serde(default)]
    tasks: Vec<RemoteTask>,
    #[serde(default)]
    counts: StatusCounts,
    #[serde(default)]
    next_offset: Option<usize>,
}

struct CachedSnapshot {
    fetched_at: Instant,
    snapshot: Option<TaskSnapshot>,
}

pub struct TaskServerClient {
    configured: bool,
    endpoint: Option<Endpoint>,
    session_id: Mutex<Option<String>>,
    cache: Mutex<Option<CachedSnapshot>>,
}

struct HttpReply {
    status: StatusCode,
    session_id: Option<String>,
    content_type: Option<String>,
    body: Bytes,
}

fn parse_endpoint(raw: &str) -> Result<Endpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("TASK_SERVER_URL is empty");
    }
    let uri: Uri = trimmed.parse().context("invalid TASK_SERVER_URL")?;
    if uri.scheme_str() != Some("http") {
        bail!("TASK_SERVER_URL must use http://");
    }
    let authority = uri
        .authority()
        .context("TASK_SERVER_URL must include a host")?;
    let host = uri.host().context("TASK_SERVER_URL must include a host")?;
    if host.is_empty() {
        bail!("TASK_SERVER_URL host is empty");
    }
    let port = uri.port_u16().unwrap_or(80);
    let connect_addr = format!("{host}:{port}");
    let host_header = authority.as_str().to_owned();
    let path_and_query = match uri
        .path_and_query()
        .map(hyper::http::uri::PathAndQuery::as_str)
    {
        None | Some("" | "/") => "/mcp".to_owned(),
        Some(pq) => pq.to_owned(),
    };
    Ok(Endpoint {
        connect_addr,
        host_header,
        path_and_query,
    })
}

fn parse_mcp_payload(content_type: Option<&str>, body: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(body).context("MCP response is not UTF-8")?;
    let is_json = content_type.is_some_and(|ct| {
        ct.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
    });
    if is_json && let Ok(value) = serde_json::from_str::<Value>(text) {
        return Ok(value);
    }
    for line in text.lines() {
        if let Some(payload) = line.strip_prefix("data:") {
            let trimmed = payload.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(value) = serde_json::from_str::<Value>(trimmed)
                && (value.get("result").is_some() || value.get("error").is_some())
            {
                return Ok(value);
            }
        }
    }
    serde_json::from_str::<Value>(text).context("MCP response did not contain JSON-RPC payload")
}

fn extract_tool_content(rpc_reply: &Value) -> Result<Value> {
    if let Some(error) = rpc_reply.get("error") {
        bail!("MCP JSON-RPC error: {error}");
    }
    let result = rpc_reply
        .get("result")
        .context("MCP response missing result")?;
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        bail!("MCP tool call returned isError=true");
    }
    if let Some(structured) = result.get("structuredContent")
        && !structured.is_null()
    {
        return Ok(structured.clone());
    }
    if let Some(text) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
    {
        return serde_json::from_str::<Value>(text)
            .context("MCP content[0].text was not valid JSON");
    }
    bail!("MCP tool result had neither structuredContent nor JSON text content")
}

fn matches_filter(task: &RemoteTask, project: Option<&str>, tag: Option<&str>) -> bool {
    if let Some(expected_project) = project {
        let matched = task
            .project
            .as_deref()
            .is_some_and(|actual| actual.eq_ignore_ascii_case(expected_project));
        if !matched {
            return false;
        }
    }
    if let Some(expected_tag) = tag {
        let matched = task
            .tags
            .iter()
            .any(|actual| actual.eq_ignore_ascii_case(expected_tag));
        if !matched {
            return false;
        }
    }
    true
}

fn sort_label_counts(items: &mut [LabelCount]) {
    items.sort_by(|a, b| {
        b.ready
            .cmp(&a.ready)
            .then_with(|| b.active.cmp(&a.active))
            .then_with(|| a.name.cmp(&b.name))
    });
}

#[must_use]
pub fn build_summary(
    snapshot: Option<&TaskSnapshot>,
    configured: bool,
    project: Option<&str>,
    tag: Option<&str>,
    ready_only: bool,
) -> TaskSummaryResponse {
    let Some(snapshot) = snapshot else {
        return TaskSummaryResponse {
            configured,
            available: false,
            counts: StatusCounts::default(),
            projects: Vec::new(),
            tags: Vec::new(),
            tasks: Vec::new(),
        };
    };

    let mut projects_map: BTreeMap<String, LabelCount> = BTreeMap::new();
    let mut tags_map: BTreeMap<String, LabelCount> = BTreeMap::new();

    for task in &snapshot.tasks {
        if let Some(project_name) = task.project.as_deref().filter(|p| !p.is_empty()) {
            let key = project_name.to_ascii_lowercase();
            projects_map
                .entry(key)
                .or_insert_with(|| LabelCount::new(project_name.to_owned()))
                .record(task);
        }
        for tag_name in &task.tags {
            if tag_name.is_empty() {
                continue;
            }
            let key = tag_name.to_ascii_lowercase();
            tags_map
                .entry(key)
                .or_insert_with(|| LabelCount::new(tag_name.clone()))
                .record(task);
        }
    }

    let mut projects: Vec<LabelCount> = projects_map.into_values().collect();
    sort_label_counts(&mut projects);
    let mut tags: Vec<LabelCount> = tags_map.into_values().collect();
    sort_label_counts(&mut tags);

    let project_filter = project.map(str::trim).filter(|s| !s.is_empty());
    let tag_filter = tag.map(str::trim).filter(|s| !s.is_empty());

    let tasks = snapshot
        .tasks
        .iter()
        .filter(|task| matches_filter(task, project_filter, tag_filter))
        .filter(|task| !ready_only || task.is_runnable_ready())
        .map(|task| TaskSummaryItem {
            id: task.id.clone(),
            status: task.status.clone(),
            title: task.title.clone(),
            project: task.project.clone(),
            priority: task.priority,
            tags: task.tags.clone(),
            runnable: task.is_runnable_ready(),
            unresolved_depends_on: task.unresolved_depends_on.clone(),
            updated_at: task.updated_at.clone(),
        })
        .collect();

    TaskSummaryResponse {
        configured,
        available: true,
        counts: snapshot.counts.clone(),
        projects,
        tags,
        tasks,
    }
}

fn find_binding<'a>(
    agent: &Agent,
    tabs: &[Heading],
    bindings: &'a [Binding],
) -> Option<&'a Binding> {
    if let Some(found) = bindings.iter().find(|b| b.target == agent.pane_id) {
        return Some(found);
    }
    if !agent.name.is_empty() {
        if let Some(found) = bindings.iter().find(|b| b.target == agent.name) {
            return Some(found);
        }
        if let Some(found) = bindings
            .iter()
            .find(|b| b.target.eq_ignore_ascii_case(&agent.name))
        {
            return Some(found);
        }
    }
    let tab_label = tabs
        .iter()
        .find(|tab| tab.id == agent.tab_id)
        .map(|tab| tab.label.as_str())
        .filter(|label| !label.is_empty());
    if let Some(label) = tab_label {
        if let Some(found) = bindings.iter().find(|b| b.target == label) {
            return Some(found);
        }
        if let Some(found) = bindings
            .iter()
            .find(|b| b.target.eq_ignore_ascii_case(label))
        {
            return Some(found);
        }
    }
    None
}

#[must_use]
pub fn resolve_agent_tasks(
    agent: &Agent,
    tabs: &[Heading],
    bindings: &[Binding],
    snapshot: Option<&TaskSnapshot>,
) -> Option<AgentTaskInfo> {
    let binding = find_binding(agent, tabs, bindings)?;
    let Some(snapshot) = snapshot else {
        return Some(AgentTaskInfo {
            target: binding.target.clone(),
            project: binding.project.clone(),
            tag: binding.tag.clone(),
            linked: false,
            ready_count: None,
            active_count: None,
            ready_tasks: Vec::new(),
        });
    };

    let matched: Vec<&RemoteTask> = snapshot
        .tasks
        .iter()
        .filter(|task| matches_filter(task, binding.project.as_deref(), binding.tag.as_deref()))
        .collect();

    let active_count = matched.len();
    let runnable: Vec<&RemoteTask> = matched
        .into_iter()
        .filter(|task| task.is_runnable_ready())
        .collect();
    let ready_count = runnable.len();
    let ready_tasks = runnable
        .into_iter()
        .take(MAX_AGENT_READY_PREVIEW)
        .map(|task| TaskBrief {
            id: task.id.clone(),
            title: task.title.clone(),
            priority: task.priority,
            project: task.project.clone(),
            tags: task.tags.clone(),
        })
        .collect();

    Some(AgentTaskInfo {
        target: binding.target.clone(),
        project: binding.project.clone(),
        tag: binding.tag.clone(),
        linked: true,
        ready_count: Some(ready_count),
        active_count: Some(active_count),
        ready_tasks,
    })
}

async fn post_json(
    endpoint: &Endpoint,
    session_id: Option<&str>,
    payload: &Value,
) -> Result<HttpReply> {
    let body_bytes = Bytes::from(serde_json::to_vec(payload)?);
    tokio::time::timeout(REQUEST_TIMEOUT, async {
        let stream = TcpStream::connect(&endpoint.connect_addr)
            .await
            .with_context(|| {
                format!("cannot connect to task-server at {}", endpoint.connect_addr)
            })?;
        let (mut sender, conn) = http1::handshake(TokioIo::new(stream))
            .await
            .context("HTTP handshake with task-server failed")?;
        tokio::spawn(async move {
            if let Err(error) = conn.await {
                tracing::debug!(%error, "task-server HTTP connection ended");
            }
        });

        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(&endpoint.path_and_query)
            .header(header::HOST, &endpoint.host_header)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream");
        if let Some(session_id) = session_id {
            builder = builder.header("mcp-session-id", session_id);
        }
        let request = builder
            .body(Full::new(body_bytes))
            .context("cannot build MCP HTTP request")?;
        let response = sender
            .send_request(request)
            .await
            .context("MCP HTTP request failed")?;
        let status = response.status();
        let next_session = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let collected = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
            .collect()
            .await
            .map_err(|err| anyhow::anyhow!("MCP response read failed: {err}"))?;
        Ok(HttpReply {
            status,
            session_id: next_session,
            content_type,
            body: collected.to_bytes(),
        })
    })
    .await
    .context("task-server request timed out")?
}

impl TaskServerClient {
    #[must_use]
    pub fn new(url: Option<String>) -> Self {
        let trimmed = url
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let configured = trimmed.is_some();
        let endpoint = match trimmed {
            Some(raw) => match parse_endpoint(&raw) {
                Ok(ep) => Some(ep),
                Err(error) => {
                    tracing::warn!(%error, "TASK_SERVER_URL is invalid; task-server integration disabled");
                    None
                }
            },
            None => None,
        };
        Self {
            configured,
            endpoint,
            session_id: Mutex::new(None),
            cache: Mutex::new(None),
        }
    }

    async fn ensure_session(&self, endpoint: &Endpoint, force_new: bool) -> Result<Option<String>> {
        let mut guard = self.session_id.lock().await;
        if !force_new && guard.is_some() {
            return Ok(guard.clone());
        }
        *guard = None;
        let init_reply = post_json(
            endpoint,
            None,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "agent-talk",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
        )
        .await?;
        if !init_reply.status.is_success() {
            bail!("MCP initialize returned HTTP {}", init_reply.status);
        }
        let session = init_reply.session_id;
        if let Some(ref sid) = session {
            let notif_reply = post_json(
                endpoint,
                Some(sid),
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            )
            .await?;
            if !notif_reply.status.is_success() {
                bail!(
                    "MCP notifications/initialized returned HTTP {}",
                    notif_reply.status
                );
            }
        }
        (*guard).clone_from(&session);
        Ok(session)
    }

    async fn call_task_list(&self, endpoint: &Endpoint, offset: usize) -> Result<RemoteListPage> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "task_list",
                "arguments": {
                    "status": "active",
                    "limit": PAGE_LIMIT,
                    "offset": offset
                }
            }
        });
        let mut session = self.ensure_session(endpoint, false).await?;
        let mut reply = post_json(endpoint, session.as_deref(), &payload).await?;
        if matches!(
            reply.status,
            StatusCode::BAD_REQUEST
                | StatusCode::UNAUTHORIZED
                | StatusCode::NOT_FOUND
                | StatusCode::GONE
        ) {
            session = self.ensure_session(endpoint, true).await?;
            reply = post_json(endpoint, session.as_deref(), &payload).await?;
        }
        if !reply.status.is_success() {
            bail!("MCP task_list returned HTTP {}", reply.status);
        }
        let rpc = parse_mcp_payload(reply.content_type.as_deref(), &reply.body)?;
        let content = extract_tool_content(&rpc)?;
        serde_json::from_value::<RemoteListPage>(content)
            .context("task_list response did not match expected schema")
    }

    async fn fetch_snapshot(&self, endpoint: &Endpoint) -> Result<TaskSnapshot> {
        let mut offset = 0;
        let mut tasks = Vec::new();
        let mut counts = StatusCounts::default();
        for page_index in 0..MAX_PAGES {
            let page = self.call_task_list(endpoint, offset).await?;
            if page_index == 0 {
                counts = page.counts;
            }
            tasks.extend(page.tasks);
            match page.next_offset {
                Some(next) if next > offset => offset = next,
                _ => break,
            }
        }
        Ok(TaskSnapshot { counts, tasks })
    }

    pub async fn snapshot_fresh(&self) -> Option<TaskSnapshot> {
        let endpoint = self.endpoint.as_ref()?;
        let snapshot = match self.fetch_snapshot(endpoint).await {
            Ok(snapshot) => Some(snapshot),
            Err(error) => {
                tracing::debug!(%error, "task-server unavailable");
                None
            }
        };
        let mut cache = self.cache.lock().await;
        *cache = Some(CachedSnapshot {
            fetched_at: Instant::now(),
            snapshot: snapshot.clone(),
        });
        snapshot
    }

    pub async fn snapshot_cached(&self) -> Option<TaskSnapshot> {
        self.endpoint.as_ref()?;
        {
            let cache = self.cache.lock().await;
            if let Some(cached) = cache.as_ref()
                && cached.fetched_at.elapsed() < CACHE_TTL
            {
                return cached.snapshot.clone();
            }
        }
        self.snapshot_fresh().await
    }

    pub async fn summary(
        &self,
        project: Option<&str>,
        tag: Option<&str>,
        ready_only: bool,
    ) -> TaskSummaryResponse {
        let snapshot = self.snapshot_fresh().await;
        build_summary(snapshot.as_ref(), self.configured, project, tag, ready_only)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::herdr::Source;

    fn sample_task(
        id: &str,
        status: &str,
        project: Option<&str>,
        tags: &[&str],
        unresolved: &[&str],
        priority: i64,
    ) -> RemoteTask {
        RemoteTask {
            id: id.into(),
            status: status.into(),
            title: format!("Title {id}"),
            project: project.map(str::to_owned),
            priority,
            depends_on: unresolved.iter().map(|s| (*s).to_owned()).collect(),
            unresolved_depends_on: unresolved.iter().map(|s| (*s).to_owned()).collect(),
            tags: tags.iter().map(|s| (*s).to_owned()).collect(),
            updated_at: "2026-12-06T06:00:00Z".into(),
        }
    }

    fn sample_agent(pane_id: &str, name: &str, tab_id: &str) -> Agent {
        Agent {
            pane_id: pane_id.into(),
            name: name.into(),
            workspace: "w1".into(),
            workspace_id: "w1".into(),
            tab_id: tab_id.into(),
            cwd: "/work".into(),
            harness: "agy".into(),
            status: "idle".into(),
            herdr_status: "idle".into(),
            session_id: "sess-1".into(),
            conversation: Source::Terminal,
            terminal_id: "term-1".into(),
            agent_session: None,
            subagents: Vec::new(),
            preview: None,
            tasks: None,
        }
    }

    #[test]
    fn parse_endpoint_accepts_http_urls_and_defaults_mcp_path() {
        let ep = parse_endpoint("http://127.0.0.1:5005/mcp").unwrap();
        assert_eq!(ep.connect_addr, "127.0.0.1:5005", "connect addr");
        assert_eq!(ep.host_header, "127.0.0.1:5005", "host header");
        assert_eq!(ep.path_and_query, "/mcp", "preserves /mcp path");

        let defaulted = parse_endpoint("http://127.0.0.1:5005").unwrap();
        assert_eq!(
            defaulted.path_and_query, "/mcp",
            "defaults empty path to /mcp"
        );

        let root_defaulted = parse_endpoint("http://localhost:5005/").unwrap();
        assert_eq!(
            root_defaulted.path_and_query, "/mcp",
            "defaults root path to /mcp"
        );

        let ipv6 = parse_endpoint("http://[::1]:5005/mcp").unwrap();
        assert_eq!(ipv6.connect_addr, "[::1]:5005", "preserves IPv6 brackets");

        assert!(
            parse_endpoint("https://example.com/mcp").is_err(),
            "rejects unsupported scheme"
        );
        assert!(
            parse_endpoint("not a url").is_err(),
            "rejects malformed url"
        );
    }

    #[test]
    fn parse_mcp_payload_handles_json_and_sse_frames() {
        let json_body = br#"{"jsonrpc":"2.0","id":2,"result":{"structuredContent":{"total":1}}}"#;
        let parsed = parse_mcp_payload(Some("application/json"), json_body).unwrap();
        assert_eq!(
            extract_tool_content(&parsed).unwrap()["total"],
            1,
            "parses plain JSON structuredContent"
        );

        let sse_body = b"id: 0\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"{\\\"total\\\":3}\"}],\"isError\":false}}\n\n";
        let parsed_sse = parse_mcp_payload(Some("text/event-stream"), sse_body).unwrap();
        assert_eq!(
            extract_tool_content(&parsed_sse).unwrap()["total"],
            3,
            "parses SSE frame with text fallback"
        );

        let error_reply = json!({"jsonrpc":"2.0","id":2,"result":{"isError":true,"structuredContent":{"error":"boom"}}});
        assert!(
            extract_tool_content(&error_reply).is_err(),
            "rejects MCP tool error responses"
        );
    }

    fn sample_snapshot() -> TaskSnapshot {
        TaskSnapshot {
            counts: StatusCounts {
                ideas: 2,
                draft: 1,
                ready: 3,
                wip: 1,
                blocked: 0,
                done: 10,
            },
            tasks: vec![
                sample_task(
                    "t1",
                    "ready",
                    Some("sunny-side/agent-talkd"),
                    &["agent-talk"],
                    &[],
                    20,
                ),
                sample_task(
                    "t2",
                    "ready",
                    Some("sunny-side/agent-talkd"),
                    &["agent-talk", "ui"],
                    &["t1"],
                    15,
                ),
                sample_task(
                    "t3",
                    "wip",
                    Some("sunny-side/agent-talkd"),
                    &["agent-talk"],
                    &[],
                    10,
                ),
                sample_task(
                    "t4",
                    "ready",
                    Some("sunny-side/home-server"),
                    &["infra"],
                    &[],
                    5,
                ),
            ],
        }
    }

    #[test]
    fn build_summary_aggregates_candidates_and_filters_tasks() {
        let snapshot = sample_snapshot();

        let all = build_summary(Some(&snapshot), true, None, None, false);
        assert!(all.configured && all.available, "linked summary");
        assert_eq!(all.projects.len(), 2, "lists both project candidates");
        assert_eq!(
            all.projects[0].name, "sunny-side/agent-talkd",
            "sorts by ready/active counts"
        );
        assert_eq!(
            all.projects[0].ready, 1,
            "only runnable ready counted in ready"
        );
        assert_eq!(
            all.projects[0].ready_total, 2,
            "ready_total includes dependency-blocked ready"
        );
        assert_eq!(all.projects[0].wip, 1, "counts wip per project");

        let filtered = build_summary(
            Some(&snapshot),
            true,
            Some("SUNNY-SIDE/AGENT-TALKD"),
            Some("UI"),
            false,
        );
        assert_eq!(
            filtered.tasks.len(),
            1,
            "case-insensitive project+tag filter"
        );
        assert_eq!(filtered.tasks[0].id, "t2", "matched expected task");
        assert!(
            !filtered.tasks[0].runnable,
            "marks dependency-blocked task not runnable"
        );
        assert_eq!(
            filtered.projects.len(),
            2,
            "candidate lists remain full even when tasks are filtered"
        );

        let runnable_only = build_summary(
            Some(&snapshot),
            true,
            Some("sunny-side/agent-talkd"),
            None,
            true,
        );
        assert_eq!(
            runnable_only.tasks.len(),
            1,
            "ready_only excludes wip and dependency-blocked tasks"
        );
        assert_eq!(runnable_only.tasks[0].id, "t1", "returns runnable task");

        let unlinked = build_summary(None, false, None, None, false);
        assert!(
            !unlinked.configured && !unlinked.available,
            "unlinked status"
        );
        assert!(
            unlinked.projects.is_empty() && unlinked.tasks.is_empty(),
            "empty lists when unlinked"
        );
    }

    #[test]
    fn resolve_agent_tasks_matches_pane_id_then_name_then_tab_label() {
        let snapshot = TaskSnapshot {
            counts: StatusCounts::default(),
            tasks: vec![
                sample_task(
                    "t1",
                    "ready",
                    Some("sunny-side/agent-talkd"),
                    &["agent-talk"],
                    &[],
                    20,
                ),
                sample_task(
                    "t2",
                    "ready",
                    Some("sunny-side/agent-talkd"),
                    &["ui"],
                    &["t1"],
                    10,
                ),
                sample_task(
                    "t3",
                    "wip",
                    Some("sunny-side/agent-talkd"),
                    &["agent-talk"],
                    &[],
                    5,
                ),
                sample_task(
                    "t4",
                    "ready",
                    Some("sunny-side/home-server"),
                    &["infra"],
                    &[],
                    10,
                ),
            ],
        };
        let tabs = vec![Heading {
            id: "w1:t1".into(),
            workspace_id: "w1".into(),
            label: "infra-tab".into(),
        }];
        let bindings = vec![
            Binding {
                target: "w1:p2".into(),
                project: Some("sunny-side/agent-talkd".into()),
                tag: None,
            },
            Binding {
                target: "infra-tab".into(),
                project: Some("sunny-side/home-server".into()),
                tag: None,
            },
        ];

        let pane_bound = resolve_agent_tasks(
            &sample_agent("w1:p2", "worker", "w1:t1"),
            &tabs,
            &bindings,
            Some(&snapshot),
        )
        .expect("pane_id match wins over tab label");
        assert_eq!(pane_bound.target, "w1:p2", "matched by pane_id");
        assert!(pane_bound.linked, "linked when snapshot present");
        assert_eq!(
            pane_bound.ready_count,
            Some(1),
            "counts runnable ready tasks"
        );
        assert_eq!(pane_bound.active_count, Some(3), "counts active tasks");
        assert_eq!(
            pane_bound.ready_tasks.len(),
            1,
            "includes ready task preview"
        );

        let tab_bound = resolve_agent_tasks(
            &sample_agent("w1:p9", "shell", "w1:t1"),
            &tabs,
            &bindings,
            None,
        )
        .expect("falls back to tab label");
        assert_eq!(tab_bound.target, "infra-tab", "matched by tab label");
        assert!(!tab_bound.linked, "unlinked when snapshot is None");
        assert_eq!(tab_bound.ready_count, None, "no ready count when unlinked");

        let unbound = resolve_agent_tasks(
            &sample_agent("w2:p1", "other", "w2:t1"),
            &tabs,
            &bindings,
            Some(&snapshot),
        );
        assert!(unbound.is_none(), "unbound pane returns None");
    }
}
