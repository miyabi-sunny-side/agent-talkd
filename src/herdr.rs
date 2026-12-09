//! Thin, bounded adapter for the Herdr socket API. Herdr identifiers are checked before input.
use std::{
    fmt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::Mutex,
};

const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SCREEN_BYTES: usize = 256 * 1024;
/// Colour escapes multiply a screen's size; keep the bound proportional.
const MAX_ANSI_SCREEN_BYTES: usize = 1024 * 1024;
const MAX_KEYS: usize = 32;
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long Herdr may wait for a started CLI to become ready.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `send` retries when Herdr refuses a newly-started agent with `agent_not_ready`.
const READY_WAIT: Duration = Duration::from_secs(8);
const READY_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Herdr returns at most this many rows from its recent scrollback sources.
const RECENT_ROWS: u64 = 1000;
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024;

#[derive(Debug)]
pub struct RemoteError {
    pub code: &'static str,
    pub message: String,
}
impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for RemoteError {}
pub fn error(code: &'static str, message: impl Into<String>) -> anyhow::Error {
    RemoteError {
        code,
        message: message.into(),
    }
    .into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSession {
    pub source: String,
    pub agent: String,
    pub kind: String,
    pub value: String,
}

/// Where replies are read: the CLI's native transcript, or Herdr's terminal output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Native,
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    pub pane_id: String,
    pub name: String,
    /// Workspace label for display; `workspace_id` addresses it.
    pub workspace: String,
    pub workspace_id: String,
    pub tab_id: String,
    pub cwd: String,
    /// Agent kind Herdr detected in the pane; empty for a pane without an agent.
    pub harness: String,
    /// Synthesized true status (`blocked` > `subagent_running` > `working` > `done` > `idle`).
    pub status: String,
    /// Raw status reported by Herdr before transcript synthesis.
    pub herdr_status: String,
    /// Opaque identity of the agent occupying the terminal, derived from Herdr identifiers.
    pub session_id: String,
    pub conversation: Source,
    pub terminal_id: String,
    // Keep the native Herdr field name in the observation API.
    #[allow(clippy::struct_field_names)]
    pub agent_session: Option<AgentSession>,
    /// Child subagents aggregated from the native `agy` transcript, when available.
    #[serde(default)]
    pub subagents: Vec<crate::agy::SubagentSummary>,
    /// Latest one-line summary preview extracted from the native `agy` transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Optional `task-server` binding and ready-task summary for this pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<crate::tasks::AgentTaskInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Heading {
    pub id: String,
    pub workspace_id: String,
    pub label: String,
}

/// Every pane Herdr reports, with the workspaces and tabs that head them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Overview {
    pub agents: Vec<Agent>,
    pub workspaces: Vec<Heading>,
    pub tabs: Vec<Heading>,
}

/// Where a new agent's pane is made.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Placement {
    Workspace,
    Tab { workspace_id: String },
    Split { pane_id: String, direction: String },
}

#[derive(Debug, Serialize)]
pub struct Launch {
    pub pane_id: String,
    pub started: bool,
    /// Herdr's reason when the pane was made but the agent did not start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What to rename. Panes and agents are addressed with their checked session.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rename {
    Agent {
        pane_id: String,
        session_id: String,
        name: String,
    },
    Pane {
        pane_id: String,
        session_id: String,
        label: String,
    },
    Tab {
        tab_id: String,
        label: String,
    },
    Workspace {
        workspace_id: String,
        label: String,
    },
}

#[derive(Debug, Serialize)]
pub struct Screen {
    pub pane_id: String,
    pub terminal_id: String,
    pub session_id: Option<String>,
    pub text: String,
    /// Unix epoch milliseconds at completion of the pane read.
    pub captured_at: u64,
    pub format: &'static str,
}

/// How a letter reached the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    /// Herdr's agent prompt.
    Prompt,
    /// Terminal input with Enter, because Herdr refused to prompt a blocked agent.
    Input,
}

/// Screen text as plain text, or with Herdr's colour escapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Ansi,
}
impl Format {
    const fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Ansi => "ansi",
        }
    }
}

/// Which rendered terminal rows to read. Rows count from the oldest retained row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    /// The most recent rows Herdr returns.
    Latest,
    /// From this row to the bottom, for polling.
    From(u64),
    /// The page of rows that ends before this row, for reading back.
    Before(u64),
}

#[derive(Debug, Serialize)]
pub struct TerminalRows {
    pub pane_id: String,
    pub terminal_id: String,
    pub session_id: String,
    /// Row number of `rows[0]`.
    pub start: u64,
    pub rows: Vec<String>,
    /// First row of the viewport; rows above it no longer change.
    pub live: u64,
    pub captured_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Geometry {
    offset: u64,
    max_offset: u64,
    viewport: u64,
}
impl Geometry {
    fn parse(result: &Value) -> Result<Self> {
        let scroll = &result["pane"]["scroll"];
        let field = |key: &str| {
            scroll[key]
                .as_u64()
                .with_context(|| format!("Herdr pane lacks scroll.{key}"))
        };
        Ok(Self {
            offset: field("offset_from_bottom")?,
            max_offset: field("max_offset_from_bottom")?,
            viewport: field("viewport_rows")?,
        })
    }
    const fn total(self) -> u64 {
        self.max_offset + self.viewport
    }
}

pub struct Herdr {
    socket: PathBuf,
    // Reading back moves the pane's shared scroll position; one reader at a time.
    scrolling: Mutex<()>,
}
impl Herdr {
    #[must_use]
    pub fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            scrolling: Mutex::new(()),
        }
    }

    #[must_use]
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// # Errors
    /// Returns an error if Herdr cannot provide a valid session snapshot.
    pub async fn list(&self) -> Result<Overview> {
        let result = self.call("session.snapshot", json!({}), false).await?;
        let snapshot = &result["snapshot"];
        let panes = snapshot["panes"]
            .as_array()
            .context("Herdr snapshot has no panes")?;
        if panes.len() > 256 {
            bail!("Herdr returned too many panes");
        }
        let empty = Vec::new();
        let reported = snapshot["agents"].as_array().unwrap_or(&empty);
        let mut agents = Vec::with_capacity(panes.len());
        for pane in panes {
            // The agent entry adds what a pane omits, such as the agent's name.
            let mut row = pane.clone();
            if let (Some(row), Some(agent)) = (
                row.as_object_mut(),
                reported
                    .iter()
                    .find(|agent| agent["pane_id"] == pane["pane_id"])
                    .and_then(Value::as_object),
            ) {
                for (key, value) in agent {
                    let missing_or_null = row.get(key).is_none_or(Value::is_null);
                    if missing_or_null && !value.is_null() {
                        row.insert(key.clone(), value.clone());
                    }
                }
            }
            let row = &row;
            let mut agent = parse_agent(row)?;
            let tab = snapshot["tabs"]
                .as_array()
                .and_then(|tabs| tabs.iter().find(|tab| tab["tab_id"] == row["tab_id"]));
            agent.name = agent_name(row, tab);
            agents.push(agent);
        }
        distinguish_agent_names(&mut agents);
        let labels = |key: &str, id: &str| -> Vec<Heading> {
            snapshot[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| {
                    Some(Heading {
                        id: row[id].as_str()?.to_owned(),
                        workspace_id: row["workspace_id"].as_str()?.to_owned(),
                        label: row["label"].as_str().unwrap_or_default().to_owned(),
                    })
                })
                .collect()
        };
        let workspaces = labels("workspaces", "workspace_id");
        for agent in &mut agents {
            if let Some(workspace) = workspaces
                .iter()
                .find(|w| w.id == agent.workspace_id && !w.label.is_empty())
            {
                workspace.label.clone_into(&mut agent.workspace);
            }
        }
        Ok(Overview {
            agents,
            workspaces,
            tabs: labels("tabs", "tab_id"),
        })
    }

    /// # Errors
    /// Returns an error for invalid, absent, or unreachable targets.
    pub async fn get(&self, pane: &str) -> Result<Agent> {
        validate_pane(pane)?;
        let result = self
            .call("pane.get", json!({"pane_id":pane}), false)
            .await?;
        let row = result.get("pane").context("Herdr pane.get has no pane")?;
        if row["pane_id"].as_str() != Some(pane) {
            return Err(error("session_changed", "Herdr returned a different pane"));
        }
        parse_agent(row)
    }

    /// Read the visible terminal without accepting output from a changed session.
    /// # Errors
    /// Rejects stale identities, malformed output, oversized screens, and unavailable panes.
    pub async fn screen(
        &self,
        pane: &str,
        expected_terminal: &str,
        expected_session: Option<&str>,
        format: Format,
    ) -> Result<Screen> {
        validate_identity(expected_terminal, expected_session)?;
        let before = self.get(pane).await?;
        validate_screen_session(&before, expected_terminal, expected_session)?;
        let text = self
            .read(pane, json!({"source":"visible","format":format.name()}))
            .await?;
        let limit = match format {
            Format::Text => MAX_SCREEN_BYTES,
            Format::Ansi => MAX_ANSI_SCREEN_BYTES,
        };
        if text.len() > limit {
            return Err(error("unavailable", "Herdr screen is too large"));
        }
        let captured_at = now_millis()?;
        let after = self.get(pane).await?;
        validate_unchanged(&before, &after, expected_terminal, expected_session)?;
        Ok(Screen {
            pane_id: pane.into(),
            terminal_id: expected_terminal.into(),
            session_id: Some(after.session_id),
            text,
            captured_at,
            format: format.name(),
        })
    }

    /// Read rendered terminal rows, so replies of any CLI can be read back.
    /// # Errors
    /// Rejects stale identities and panes whose output cannot be read consistently.
    pub async fn terminal(
        &self,
        pane: &str,
        expected_terminal: &str,
        expected_session: &str,
        rows: Rows,
    ) -> Result<TerminalRows> {
        validate_identity(expected_terminal, Some(expected_session))?;
        let before = self.get(pane).await?;
        validate_screen_session(&before, expected_terminal, Some(expected_session))?;
        let (start, lines, geometry) = self.read_rows(pane, rows).await?;
        let captured_at = now_millis()?;
        let after = self.get(pane).await?;
        validate_unchanged(&before, &after, expected_terminal, Some(expected_session))?;
        Ok(TerminalRows {
            pane_id: pane.into(),
            terminal_id: expected_terminal.into(),
            session_id: after.session_id,
            start,
            rows: lines,
            live: geometry.max_offset,
            captured_at,
        })
    }

    async fn read_rows(&self, pane: &str, rows: Rows) -> Result<(u64, Vec<String>, Geometry)> {
        // Output may arrive between measuring and reading; retry until both agree.
        for _ in 0..3 {
            let geometry = self.geometry(pane).await?;
            let total = geometry.total();
            let latest = total.min(RECENT_ROWS);
            let (start, end) = match rows {
                Rows::From(from) if from <= total && total - from <= RECENT_ROWS => (from, total),
                Rows::Before(end) if end <= total && end > 0 => {
                    (end.saturating_sub(RECENT_ROWS), end)
                }
                _ => (total - latest, total),
            };
            if start < total - latest {
                return self.read_back(pane, start, end).await;
            }
            let count = total - start;
            let text = self
                .read(pane, json!({"source":"recent","lines":count}))
                .await?;
            if self.geometry(pane).await?.total() == total {
                let mut lines = text_rows(&text, usize::try_from(count)?)?;
                lines.truncate(usize::try_from(end - start)?);
                return Ok((start, lines, geometry));
            }
        }
        Err(error(
            "cursor_changed",
            "Terminal output changed while reading; try again",
        ))
    }

    /// Rows older than Herdr's recent sources are only reachable through the viewport.
    async fn read_back(
        &self,
        pane: &str,
        start: u64,
        end: u64,
    ) -> Result<(u64, Vec<String>, Geometry)> {
        let _guard = self.scrolling.lock().await;
        let original = self.geometry(pane).await?;
        let mut collected = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(10), async {
            let mut bottom = end;
            let mut moved = 0;
            while bottom > start {
                let geometry = self.geometry(pane).await?;
                let offset = geometry
                    .total()
                    .saturating_sub(bottom)
                    .min(geometry.max_offset);
                let shown = Geometry::parse(
                    &self
                        .call(
                            "pane.scroll",
                            json!({"pane_id":pane,"offset_from_bottom":offset}),
                            false,
                        )
                        .await?,
                )?;
                if shown.total() != geometry.total() || shown.offset != offset {
                    moved += 1;
                    if moved > 3 {
                        return Err(error(
                            "cursor_changed",
                            "Terminal output changed while reading back; try again",
                        ));
                    }
                    continue;
                }
                let text = self.read(pane, json!({"source":"visible"})).await?;
                let top = shown.total() - offset - shown.viewport;
                let viewport = text_rows(&text, usize::try_from(shown.viewport)?)?;
                let first = start.max(top);
                let keep = viewport
                    .into_iter()
                    .skip(usize::try_from(first - top)?)
                    .take(usize::try_from(bottom.min(top + shown.viewport) - first)?);
                collected.splice(0..0, keep);
                bottom = first;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await;
        // Return the shared view to where its users left it, following new output.
        let restored = self.geometry(pane).await.map(|now| {
            if original.offset == 0 {
                0
            } else {
                original.offset + now.total().saturating_sub(original.total())
            }
        });
        if let Ok(offset) = restored {
            self.call(
                "pane.scroll",
                json!({"pane_id":pane,"offset_from_bottom":offset}),
                false,
            )
            .await?;
        }
        read.map_err(|_| error("unavailable", "Herdr terminal read timed out"))??;
        Ok((start, collected, self.geometry(pane).await?))
    }

    async fn geometry(&self, pane: &str) -> Result<Geometry> {
        Geometry::parse(
            &self
                .call("pane.get", json!({"pane_id":pane}), false)
                .await?,
        )
    }

    async fn read(&self, pane: &str, mut params: Value) -> Result<String> {
        params["pane_id"] = json!(pane);
        if params.get("format").is_none() {
            params["format"] = json!("text");
        }
        let result = self.call("pane.read", params, false).await?;
        result["read"]["text"]
            .as_str()
            .map(str::to_owned)
            .context("Herdr pane.read has no text")
    }

    /// A failed prompt acknowledgement is indeterminate and must never be retried automatically.
    /// # Errors
    /// Rejects changed sessions, invalid text, Herdr refusals, and failed acknowledgements.
    pub async fn send(&self, pane: &str, expected_session: &str, text: &str) -> Result<Delivery> {
        self.send_within_ready_wait(
            pane,
            expected_session,
            text,
            READY_WAIT,
            READY_POLL_INTERVAL,
        )
        .await
    }

    async fn send_within_ready_wait(
        &self,
        pane: &str,
        expected_session: &str,
        text: &str,
        ready_wait: Duration,
        poll_interval: Duration,
    ) -> Result<Delivery> {
        validate_message(text)?;
        let deadline = tokio::time::Instant::now() + ready_wait;
        loop {
            let agent = self.get(pane).await?;
            validate_destination(&agent, expected_session)?;
            if agent.harness.is_empty() {
                self.write(
                    "pane.send_input",
                    json!({"pane_id":agent.pane_id,"text":text,"keys":["enter"]}),
                )
                .await?;
                return Ok(Delivery::Input);
            }
            // Herdr resolves the live agent of this pane. It refuses a blocked or
            // still-starting (`agent_not_ready`) agent before writing anything.
            let response = match self
                .call(
                    "agent.prompt",
                    json!({"target":agent.pane_id,"text":text}),
                    true,
                )
                .await
            {
                Err(err) if is_code(&err, "blocked") => {
                    self.write(
                        "pane.send_input",
                        json!({"pane_id":agent.pane_id,"text":text,"keys":["enter"]}),
                    )
                    .await?;
                    return Ok(Delivery::Input);
                }
                Err(err) if is_code(&err, "agent_not_ready") => {
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        return Err(err);
                    }
                    tokio::time::sleep(poll_interval.min(deadline - now)).await;
                    continue;
                }
                response => response?,
            };
            if response["type"] != "agent_prompted"
                || response["agent"]["terminal_id"] != agent.terminal_id
            {
                return Err(error(
                    "delivery_unknown",
                    "Herdr did not acknowledge input to the selected terminal",
                ));
            }
            return Ok(Delivery::Prompt);
        }
    }

    /// Press keys in the pane, in any agent state.
    /// # Errors
    /// Rejects changed sessions, invalid key lists, and failed acknowledgements.
    pub async fn keys(&self, pane: &str, expected_session: &str, keys: &[String]) -> Result<()> {
        validate_keys(keys)?;
        let agent = self.get(pane).await?;
        validate_destination(&agent, expected_session)?;
        self.write(
            "pane.send_keys",
            json!({"pane_id":agent.pane_id,"keys":keys}),
        )
        .await
    }

    /// Type text into the pane, optionally followed by Enter, in any agent state.
    /// # Errors
    /// Rejects changed sessions, invalid text, and failed acknowledgements.
    pub async fn input(
        &self,
        pane: &str,
        expected_session: &str,
        text: &str,
        enter: bool,
    ) -> Result<()> {
        validate_message(text)?;
        let agent = self.get(pane).await?;
        validate_destination(&agent, expected_session)?;
        if enter {
            self.write(
                "pane.send_input",
                json!({"pane_id":agent.pane_id,"text":text,"keys":["enter"]}),
            )
            .await
        } else {
            self.write(
                "pane.send_text",
                json!({"pane_id":agent.pane_id,"text":text}),
            )
            .await
        }
    }

    async fn write(&self, method: &str, params: Value) -> Result<()> {
        self.call(method, params, true).await.map(drop)
    }

    /// Agent kinds Herdr ships detection for; `agent.start` may accept more names.
    /// # Errors
    /// Returns an error when Herdr cannot list its agent manifests.
    pub async fn kinds(&self) -> Result<Vec<String>> {
        let result = self
            .call("server.agent_manifests", json!({}), false)
            .await?;
        Ok(result["manifests"]
            .as_array()
            .context("Herdr returned no agent manifests")?
            .iter()
            .filter_map(|manifest| manifest["agent"].as_str().map(str::to_owned))
            .collect())
    }

    /// Make a pane and start an agent of `kind` in it.
    /// # Errors
    /// Rejects invalid requests and reports when Herdr could not make the pane.
    pub async fn start(
        &self,
        placement: &Placement,
        cwd: &str,
        kind: &str,
        args: &[String],
        name: Option<&str>,
    ) -> Result<Launch> {
        validate_name(kind, false)?;
        validate_args(args)?;
        if let Some(name) = name {
            validate_name(name, false)?;
        }
        if !cwd.starts_with('/') || cwd.len() > 4096 || cwd.chars().any(char::is_control) {
            return Err(error(
                "invalid_input",
                "Working directory must be an absolute path",
            ));
        }
        let pane = match placement {
            Placement::Workspace => self
                .call("workspace.create", json!({"cwd":cwd}), true)
                .await?["root_pane"]["pane_id"]
                .clone(),
            Placement::Tab { workspace_id } => self
                .call(
                    "tab.create",
                    json!({"workspace_id":workspace_id,"cwd":cwd}),
                    true,
                )
                .await?["root_pane"]["pane_id"]
                .clone(),
            Placement::Split { pane_id, direction } => {
                validate_pane(pane_id)?;
                if !matches!(direction.as_str(), "right" | "down") {
                    return Err(error("invalid_input", "Split right or down"));
                }
                self.call(
                    "pane.split",
                    json!({"target_pane_id":pane_id,"direction":direction,"cwd":cwd}),
                    true,
                )
                .await?["pane"]["pane_id"]
                    .clone()
            }
        };
        let pane_id = pane
            .as_str()
            .context("Herdr did not report the new pane")?
            .to_owned();
        let number = pane_id.split_once(":p").map_or("", |(_, n)| n);
        let name = name.map_or_else(|| format!("{kind}-{number}"), str::to_owned);
        let mut start_params = json!({
            "name": name,
            "kind": kind,
            "pane_id": pane_id,
            "timeout_ms": START_TIMEOUT.as_millis()
        });
        if !args.is_empty() {
            start_params["args"] = json!(args);
        }
        // Herdr waits until the CLI is ready for input; a start prompt shows as blocked.
        let started = self
            .call_within(
                "agent.start",
                start_params,
                true,
                START_TIMEOUT + CALL_TIMEOUT,
            )
            .await;
        Ok(match started {
            Ok(_) => Launch {
                pane_id,
                started: true,
                message: None,
            },
            Err(err) => Launch {
                pane_id,
                started: false,
                message: Some(
                    err.downcast_ref::<RemoteError>()
                        .map_or_else(|| err.to_string(), |err| err.message.clone()),
                ),
            },
        })
    }

    /// Close a pane while it still holds the expected occupant.
    /// # Errors
    /// Rejects changed sessions and failed acknowledgements.
    pub async fn close(&self, pane: &str, expected_session: &str) -> Result<()> {
        let agent = self.get(pane).await?;
        validate_destination(&agent, expected_session)?;
        self.write("pane.close", json!({"pane_id":agent.pane_id}))
            .await
    }

    /// Close a workspace while it still holds exactly the terminals the person saw.
    /// # Errors
    /// Rejects a workspace whose panes changed, and failed acknowledgements.
    pub async fn close_workspace(&self, workspace: &str, terminals: &[String]) -> Result<()> {
        let overview = self.list().await?;
        let mut current: Vec<&str> = overview
            .agents
            .iter()
            .filter(|agent| agent.workspace_id == workspace)
            .map(|agent| agent.terminal_id.as_str())
            .collect();
        let mut expected: Vec<&str> = terminals.iter().map(String::as_str).collect();
        current.sort_unstable();
        expected.sort_unstable();
        if current.is_empty() || current != expected {
            return Err(error(
                "session_changed",
                "The workspace's panes changed; refresh before closing it",
            ));
        }
        self.write("workspace.close", json!({"workspace_id":workspace}))
            .await
    }

    /// # Errors
    /// Rejects invalid names, changed sessions, and failed acknowledgements.
    pub async fn rename(&self, rename: &Rename) -> Result<()> {
        match rename {
            Rename::Agent {
                pane_id,
                session_id,
                name,
            } => {
                validate_name(name, true)?;
                let agent = self.get(pane_id).await?;
                validate_destination(&agent, session_id)?;
                let name = (!name.is_empty()).then_some(name);
                self.write("agent.rename", json!({"target":agent.pane_id,"name":name}))
                    .await
            }
            Rename::Pane {
                pane_id,
                session_id,
                label,
            } => {
                validate_name(label, true)?;
                let agent = self.get(pane_id).await?;
                validate_destination(&agent, session_id)?;
                let label = (!label.is_empty()).then_some(label);
                self.write(
                    "pane.rename",
                    json!({"pane_id":agent.pane_id,"label":label}),
                )
                .await
            }
            Rename::Tab { tab_id, label } => {
                validate_name(label, false)?;
                self.write("tab.rename", json!({"tab_id":tab_id,"label":label}))
                    .await
            }
            Rename::Workspace {
                workspace_id,
                label,
            } => {
                validate_name(label, false)?;
                self.write(
                    "workspace.rename",
                    json!({"workspace_id":workspace_id,"label":label}),
                )
                .await
            }
        }
    }

    /// Open a streaming `events.subscribe` connection to Herdr for global lifecycle
    /// events and per-pane agent status transitions.
    /// # Errors
    /// Returns an error if Herdr cannot be reached or rejects the subscription.
    pub async fn subscribe_events(&self, pane_ids: &[String]) -> Result<HerdrEventStream> {
        let mut stream = tokio::time::timeout(CALL_TIMEOUT, UnixStream::connect(&self.socket))
            .await
            .map_err(|_| error("unavailable", "Herdr did not accept the connection"))?
            .map_err(|err| {
                error(
                    "unavailable",
                    format!(
                        "Cannot connect to Herdr at {}: {err}",
                        self.socket.display()
                    ),
                )
            })?;
        let mut subscriptions = vec![
            json!({"type":"workspace.created"}),
            json!({"type":"workspace.closed"}),
            json!({"type":"workspace.renamed"}),
            json!({"type":"tab.created"}),
            json!({"type":"tab.closed"}),
            json!({"type":"tab.renamed"}),
            json!({"type":"pane.created"}),
            json!({"type":"pane.closed"}),
            json!({"type":"pane.updated"}),
            json!({"type":"pane.exited"}),
            json!({"type":"pane.agent_detected"}),
        ];
        for pane_id in pane_ids {
            subscriptions.push(json!({"type":"pane.agent_status_changed","pane_id":pane_id}));
        }
        let request = json!({
            "id": "agent-talk-events",
            "method": "events.subscribe",
            "params": {"subscriptions": subscriptions}
        });
        let reader = tokio::time::timeout(CALL_TIMEOUT, async {
            stream.write_all(format!("{request}\n").as_bytes()).await?;
            let mut reader = BufReader::new(stream);
            let mut ack = Vec::new();
            (&mut reader)
                .take(MAX_RESPONSE_BYTES + 1)
                .read_until(b'\n', &mut ack)
                .await?;
            if ack.len() as u64 > MAX_RESPONSE_BYTES || !ack.ends_with(b"\n") {
                bail!("Herdr subscription acknowledgement was incomplete");
            }
            let response: Value = serde_json::from_slice(&ack)
                .context("Herdr returned invalid JSON for events.subscribe")?;
            if let Some(err) = response.get("error") {
                return Err(api_error(err, false));
            }
            if response["result"]["type"] != "subscription_started" {
                bail!("Herdr did not confirm events.subscribe");
            }
            Ok(reader)
        })
        .await
        .map_err(|_| error("unavailable", "Herdr events.subscribe timed out"))??;
        Ok(HerdrEventStream { reader })
    }

    async fn call(&self, method: &str, params: Value, mutating: bool) -> Result<Value> {
        self.call_within(method, params, mutating, CALL_TIMEOUT)
            .await
    }

    async fn call_within(
        &self,
        method: &str,
        params: Value,
        mutating: bool,
        limit: Duration,
    ) -> Result<Value> {
        let mut stream = tokio::time::timeout(CALL_TIMEOUT, UnixStream::connect(&self.socket))
            .await
            .map_err(|_| error("unavailable", "Herdr did not accept the connection"))?
            .map_err(|err| {
                error(
                    "unavailable",
                    format!(
                        "Cannot connect to Herdr at {}: {err}",
                        self.socket.display()
                    ),
                )
            })?;
        // Nothing reached Herdr until the request is written; failures after that are
        // indeterminate for input and must never be retried.
        let exchange = async {
            let request = json!({"id":"agent-talk","method":method,"params":params});
            stream.write_all(format!("{request}\n").as_bytes()).await?;
            let mut line = Vec::new();
            BufReader::new(stream)
                .take(MAX_RESPONSE_BYTES + 1)
                .read_until(b'\n', &mut line)
                .await?;
            if line.len() as u64 > MAX_RESPONSE_BYTES {
                bail!("Herdr response is too large");
            }
            if !line.ends_with(b"\n") {
                bail!("Herdr closed the connection without a response");
            }
            Ok(line)
        };
        let line = tokio::time::timeout(limit, exchange)
            .await
            .map_err(|_| error(failure_code(mutating), "Herdr API timed out"))?
            .map_err(|err| error(failure_code(mutating), err.to_string()))?;
        let response: Value = serde_json::from_slice(&line)
            .map_err(|_| error(failure_code(mutating), "Herdr returned invalid JSON"))?;
        if let Some(err) = response.get("error") {
            return Err(api_error(err, mutating));
        }
        response
            .get("result")
            .cloned()
            .ok_or_else(|| error(failure_code(mutating), "Herdr response has no result"))
    }
}

/// Active Herdr `events.subscribe` stream producing newline-delimited JSON event envelopes.
pub struct HerdrEventStream {
    reader: BufReader<UnixStream>,
}

impl HerdrEventStream {
    /// Read the next Herdr event envelope, returning `Ok(None)` when the socket closes.
    /// # Errors
    /// Returns an error on I/O failure, oversized frame, or malformed JSON.
    pub async fn next_event(&mut self) -> Result<Option<Value>> {
        let mut line = Vec::new();
        let read = (&mut self.reader)
            .take(MAX_RESPONSE_BYTES + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if read == 0 {
            return Ok(None);
        }
        if line.len() as u64 > MAX_RESPONSE_BYTES {
            bail!("Herdr event is too large");
        }
        if !line.ends_with(b"\n") {
            return Ok(None);
        }
        let value: Value = serde_json::from_slice(&line)?;
        Ok(Some(value))
    }
}

const fn failure_code(mutating: bool) -> &'static str {
    if mutating {
        "delivery_unknown"
    } else {
        "unavailable"
    }
}

fn api_error(err: &Value, mutating: bool) -> anyhow::Error {
    let code = match err["code"].as_str() {
        Some("agent_blocked") => "blocked",
        Some("agent_not_ready") => "agent_not_ready",
        Some("agent_not_found" | "pane_not_found" | "target_not_found") => "unavailable",
        _ => failure_code(mutating),
    };
    error(
        code,
        err["message"]
            .as_str()
            .unwrap_or("Herdr rejected the request"),
    )
}

fn is_code(err: &anyhow::Error, code: &str) -> bool {
    err.downcast_ref::<RemoteError>()
        .is_some_and(|err| err.code == code)
}

/// # Errors
/// Rejects empty, oversized, or non-printable key lists. Herdr interprets the names.
pub fn validate_keys(keys: &[String]) -> Result<()> {
    if keys.is_empty()
        || keys.len() > MAX_KEYS
        || keys.iter().any(|key| {
            key.is_empty() || key.len() > 32 || !key.bytes().all(|b| b.is_ascii_graphic())
        })
    {
        return Err(error(
            "invalid_input",
            "Keys must be 1 to 32 names without spaces or control characters",
        ));
    }
    Ok(())
}

/// Names and labels are short, single-line text; `optional` allows clearing with "".
/// # Errors
/// Rejects empty (unless optional), overly long, or control-character names.
pub fn validate_name(name: &str, optional: bool) -> Result<()> {
    if (!optional && name.trim().is_empty())
        || name.chars().count() > 64
        || name.chars().any(char::is_control)
    {
        return Err(error(
            "invalid_input",
            "Names must be one line of at most 64 characters",
        ));
    }
    Ok(())
}

/// Validate extra CLI arguments passed to `agent.start`.
/// # Errors
/// Rejects too many arguments, empty/oversized arguments, or control characters.
pub fn validate_args(args: &[String]) -> Result<()> {
    if args.len() > 64
        || args
            .iter()
            .any(|arg| arg.is_empty() || arg.len() > 1024 || arg.chars().any(char::is_control))
    {
        return Err(error(
            "invalid_input",
            "Launch arguments must be at most 64 single-line strings",
        ));
    }
    Ok(())
}

fn now_millis() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

/// Split Herdr read text into exactly `count` rows. Herdr omits trailing blank rows.
fn text_rows(text: &str, count: usize) -> Result<Vec<String>> {
    let mut rows: Vec<String> = text
        .strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .map(str::to_owned)
        .collect();
    if text.is_empty() {
        rows.clear();
    }
    if rows.len() > count {
        bail!("Herdr returned more rows than requested");
    }
    rows.resize(count, String::new());
    Ok(rows)
}

pub fn validate_pane(pane: &str) -> Result<()> {
    // Herdr v0.7.5 src/workspace.rs uses this alphabet for both public numbers.
    const PUBLIC_ID_ALPHABET: &[u8] = b"123456789ABCDEFGHJKMNPQRSTVWXYZ0";
    let valid_number = |number: &str| {
        !number.is_empty() && number.bytes().all(|b| PUBLIC_ID_ALPHABET.contains(&b))
    };
    let valid = pane
        .split_once(":p")
        .is_some_and(|(w, p)| w.strip_prefix('w').is_some_and(valid_number) && valid_number(p));
    if !valid || pane.len() > 64 {
        return Err(error("invalid_input", "Invalid pane ID"));
    }
    Ok(())
}

/// # Errors
/// Rejects empty, oversized, or terminal-control input.
pub fn validate_message(text: &str) -> Result<()> {
    if text.trim().is_empty()
        || text.len() > MAX_MESSAGE_BYTES
        || text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(error(
            "invalid_input",
            "Message must contain text, at most 32 KiB, without terminal control characters",
        ));
    }
    Ok(())
}

fn parse_agent(row: &Value) -> Result<Agent> {
    let required = |key: &str| {
        row[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .with_context(|| format!("Herdr agent lacks {key}"))
            .map(str::to_owned)
    };
    let pane_id = required("pane_id")?;
    validate_pane(&pane_id)?;
    let terminal_id = required("terminal_id")?;
    let harness = row["agent"].as_str().unwrap_or("").to_owned();
    let status = row["agent_status"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_owned();
    let agent_session: Option<AgentSession> = row
        .get("agent_session")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?;
    // A native transcript is read only where the CLI reported which one it writes.
    let transcript =
        crate::history::native_transcript_harness(&harness, agent_session.as_ref()).is_some();
    Ok(Agent {
        session_id: session_token(&terminal_id, &harness),
        pane_id,
        terminal_id,
        name: agent_name(row, None),
        workspace: required("workspace_id")?,
        workspace_id: required("workspace_id")?,
        tab_id: row["tab_id"].as_str().unwrap_or_default().to_owned(),
        cwd: row["foreground_cwd"]
            .as_str()
            .or_else(|| row["cwd"].as_str())
            .unwrap_or("")
            .into(),
        harness,
        herdr_status: status.clone(),
        status,
        conversation: if transcript {
            Source::Native
        } else {
            Source::Terminal
        },
        agent_session,
        subagents: Vec::new(),
        preview: None,
        tasks: None,
    })
}

fn distinguish_agent_names(agents: &mut [Agent]) {
    let mut groups = std::collections::BTreeMap::<_, Vec<usize>>::new();
    for (index, agent) in agents.iter().enumerate() {
        groups
            .entry((agent.workspace.clone(), agent.name.clone()))
            .or_default()
            .push(index);
    }
    for ((_, name), indices) in groups {
        if indices.len() < 2 {
            continue;
        }
        // Keep the pane's own number: neighboring panes may appear or disappear.
        for index in indices {
            if let Some((_, number)) = agents[index].pane_id.split_once(":p") {
                agents[index].name = format!("{name} · 端末 {number}");
            }
        }
    }
}

fn agent_name(row: &Value, tab: Option<&Value>) -> String {
    if let Some(name) = [&row["name"], &row["label"]]
        .into_iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|name| !name.is_empty())
    {
        return name.into();
    }
    if let Some(label) = tab.and_then(|tab| {
        let label = tab["label"].as_str()?.trim();
        (!label.is_empty()
            && tab["number"]
                .as_u64()
                .is_none_or(|number| label != number.to_string()))
        .then_some(label)
    }) {
        return label.into();
    }
    let directory = row["foreground_cwd"]
        .as_str()
        .filter(|cwd| !cwd.is_empty())
        .or_else(|| row["cwd"].as_str())
        .and_then(|cwd| Path::new(cwd).file_name())
        .and_then(|name| name.to_str());
    let base = directory
        .or_else(|| row["agent"].as_str().filter(|name| !name.is_empty()))
        .unwrap_or("セッション");
    let number = tab.and_then(|tab| tab["number"].as_u64()).or_else(|| {
        row["tab_id"]
            .as_str()?
            .split_once(":t")?
            .1
            .parse::<u64>()
            .ok()
    });
    number.map_or_else(|| base.into(), |number| format!("{base} · タブ {number}"))
}

fn validate_identity(terminal: &str, session: Option<&str>) -> Result<()> {
    if terminal.is_empty()
        || terminal.len() > 256
        || session.is_some_and(|session| session.is_empty() || session.len() > 4096)
    {
        return Err(error("invalid_input", "Invalid terminal or session ID"));
    }
    Ok(())
}

fn validate_screen_session(agent: &Agent, terminal: &str, session: Option<&str>) -> Result<()> {
    if agent.terminal_id != terminal || session.is_some_and(|session| agent.session_id != session) {
        return Err(error(
            "session_changed",
            "The selected session ended or restarted; refresh the target",
        ));
    }
    Ok(())
}

fn validate_unchanged(
    before: &Agent,
    after: &Agent,
    terminal: &str,
    session: Option<&str>,
) -> Result<()> {
    validate_screen_session(after, terminal, session)?;
    if before.session_id != after.session_id {
        return Err(error(
            "session_changed",
            "The selected session changed while reading the screen",
        ));
    }
    Ok(())
}

/// Herdr identifies the occupant of a pane by its terminal and the agent kind running there.
fn session_token(terminal: &str, harness: &str) -> String {
    let value = json!([terminal, harness]);
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

/// # Errors
/// Rejects stale session identities.
pub fn validate_destination(agent: &Agent, expected: &str) -> Result<()> {
    if agent.session_id != expected {
        return Err(error(
            "session_changed",
            "The selected session ended or restarted; refresh the target",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Value {
        json!({"pane_id":"w1:p2","terminal_id":"stable-terminal","workspace_id":"w1","agent":"codex","agent_status":"working","agent_session":{"source":"herdr:codex","agent":"codex","kind":"id","value":"session-a"}})
    }
    fn code(error: &anyhow::Error) -> &'static str {
        error
            .downcast_ref::<RemoteError>()
            .unwrap_or_else(|| panic!("not a remote error: {error:#}"))
            .code
    }
    #[test]
    fn identity_follows_the_terminal_and_agent_kind_only() {
        let agent = parse_agent(&row()).unwrap();
        validate_destination(&agent, &agent.session_id).unwrap();
        let mut value = row();
        value["agent_session"]["value"] = json!("session-b");
        value["agent_status"] = json!("blocked");
        assert_eq!(
            parse_agent(&value).unwrap().session_id,
            agent.session_id,
            "native session and state are not part of the identity"
        );
        for (key, other) in [("terminal_id", "terminal-2"), ("agent", "claude")] {
            let mut value = row();
            value[key] = json!(other);
            let changed = parse_agent(&value).unwrap();
            assert_eq!(
                code(&validate_destination(&changed, &agent.session_id).unwrap_err()),
                "session_changed",
                "{key}"
            );
        }
    }
    #[test]
    fn every_agent_kind_is_a_destination_and_reads_native_history_only_when_reported() {
        for (harness, session, expected) in [
            ("codex", true, Source::Native),
            ("claude", true, Source::Native),
            ("codex", false, Source::Terminal),
            ("agy", false, Source::Terminal),
            ("grok", false, Source::Terminal),
            ("agy", true, Source::Native),
        ] {
            let mut value = row();
            value["agent"] = json!(harness);
            value["agent_session"] = if session {
                json!({"source":format!("herdr:{harness}"),"agent":harness,"kind":"id","value":"s"})
            } else {
                Value::Null
            };
            value["agent_status"] = json!("new-herdr-state");
            let agent = parse_agent(&value).unwrap();
            assert_eq!(agent.conversation, expected, "{harness} {session}");
            assert_eq!(agent.status, "new-herdr-state", "Herdr's state is kept");
            validate_destination(&agent, &agent.session_id).unwrap();
        }
    }
    #[test]
    fn rejects_control_sequences_but_preserves_message_text() {
        validate_message("日本語\n$(echo nope)\t`literal`").unwrap();
        assert!(validate_message("\u{1b}[A").is_err());
        assert!(validate_message("\r").is_err());
        assert!(validate_pane("w1:p2;exit").is_err());
    }
    #[test]
    fn accepts_herdr_public_pane_ids() {
        for pane in [
            "w1:p2",
            "w10:p1",
            "w2N:p3",
            "w2J:p9",
            "w2E:p6",
            "w10:p2N",
            "w2N:p3J",
            "w123456789ABCDEFGHJKMNPQRSTVWXYZ0:p0",
            "w0:p123456789ABCDEFGHJKMNPQRSTVWXYZ0",
        ] {
            validate_pane(pane).unwrap_or_else(|error| panic!("{pane}: {error}"));
        }
    }

    #[test]
    fn rejects_malformed_public_pane_ids() {
        for pane in [
            "",
            "w:p1",
            "w1:p",
            "w1p2",
            "w1::p2",
            "w1:p2:p3",
            "w1:t2",
            "W1:p2",
            "w1:P2",
            "w2n:p3",
            "w1:p2n",
            "wI:p1",
            "w1:pI",
            "wL:p1",
            "w1:pL",
            "wO:p1",
            "w1:pO",
            "wU:p1",
            "w1:pU",
            " w1:p2",
            "w1:p2 ",
            "w1:p2\n",
            "w1:p2;exit",
            "wé:p1",
            "w1:p２",
        ] {
            assert!(validate_pane(pane).is_err(), "{pane:?}");
        }
        assert!(validate_pane(&format!("w{}:p1", "1".repeat(61))).is_err());
    }

    #[test]
    fn read_text_becomes_exact_rows_with_trailing_blank_rows_restored() {
        assert_eq!(text_rows("a\n\nb\n", 5).unwrap(), ["a", "", "b", "", ""]);
        assert_eq!(text_rows("", 2).unwrap(), ["", ""]);
        assert_eq!(text_rows("a\nb", 2).unwrap(), ["a", "b"]);
        assert!(text_rows("a\nb\nc\n", 2).is_err());
    }

    #[tokio::test]
    async fn sends_verbatim_only_after_live_identity_check() {
        let fixture = support::HerdrFixture::new(&row());
        let herdr = Herdr::new(fixture.socket());
        let text = "--wait\n原文 $(echo untouched) `literal` ";
        let expected = parse_agent(&row()).unwrap().session_id;
        herdr.send("w1:p2", &expected, text).await.unwrap();
        assert_eq!(
            fixture.prompts(),
            vec![json!({"target":"w1:p2","text":text})]
        );
    }

    #[tokio::test]
    async fn never_prompts_a_changed_occupant() {
        for (key, value, pane, reason, prompts) in [
            (
                "terminal_id",
                json!("terminal-2"),
                "w1:p2",
                "session_changed",
                0,
            ),
            ("agent", json!("claude"), "w1:p2", "session_changed", 0),
            (
                "agent_status",
                json!("working"),
                "w1:p9",
                "session_changed",
                0,
            ),
        ] {
            let fixture = support::HerdrFixture::new(&row());
            fixture.update(|state| {
                state["row"][key] = value;
                state["get_pane_id"] = json!(pane);
            });
            let herdr = Herdr::new(fixture.socket());
            let expected = parse_agent(&row()).unwrap().session_id;
            let error = herdr.send("w1:p2", &expected, "text").await.unwrap_err();
            assert_eq!(code(&error), reason, "{key}");
            assert_eq!(fixture.prompts().len(), prompts, "{key}");
        }
    }

    #[tokio::test]
    async fn a_blocked_agent_receives_the_letter_as_terminal_input() {
        let mut value = row();
        value["agent_status"] = json!("blocked");
        let fixture = support::HerdrFixture::new(&value);
        let herdr = Herdr::new(fixture.socket());
        let expected = parse_agent(&row()).unwrap().session_id;
        let via = herdr
            .send("w1:p2", &expected, "はい\n続けて")
            .await
            .unwrap();
        assert_eq!(via, Delivery::Input);
        let methods: Vec<Value> = fixture.calls().into_iter().map(|c| c[0].clone()).collect();
        assert_eq!(
            methods,
            ["pane.get", "agent.prompt", "pane.send_input"],
            "Herdr refused the prompt before writing, so input is sent once"
        );
        assert_eq!(
            fixture.calls()[2][1],
            json!({"pane_id":"w1:p2","text":"はい\n続けて","keys":["enter"]})
        );
    }

    #[tokio::test]
    async fn keys_and_text_reach_the_pane_whatever_the_state() {
        for status in ["blocked", "working", "unknown"] {
            let mut value = row();
            value["agent_status"] = json!(status);
            value["launch_pending"] = json!(true);
            let fixture = support::HerdrFixture::new(&value);
            let herdr = Herdr::new(fixture.socket());
            let expected = parse_agent(&row()).unwrap().session_id;
            let keys = vec!["down".to_owned(), "enter".to_owned()];
            herdr.keys("w1:p2", &expected, &keys).await.unwrap();
            herdr.input("w1:p2", &expected, "y", false).await.unwrap();
            herdr.input("w1:p2", &expected, "続き", true).await.unwrap();
            let calls: Vec<Value> = fixture
                .calls()
                .into_iter()
                .filter(|c| c[0] != "pane.get")
                .collect();
            assert_eq!(
                calls,
                [
                    json!(["pane.send_keys", {"pane_id":"w1:p2","keys":["down","enter"]}]),
                    json!(["pane.send_text", {"pane_id":"w1:p2","text":"y"}]),
                    json!(["pane.send_input", {"pane_id":"w1:p2","text":"続き","keys":["enter"]}]),
                ],
                "{status}"
            );
            let other = parse_agent(&json!({"pane_id":"w1:p2","terminal_id":"other","workspace_id":"w1","agent":"codex"})).unwrap();
            assert_eq!(
                code(
                    &herdr
                        .keys("w1:p2", &other.session_id, &keys)
                        .await
                        .unwrap_err()
                ),
                "session_changed",
                "{status}: another occupant receives no keys"
            );
        }
    }

    #[test]
    fn key_names_are_bounded_and_left_to_herdr_to_interpret() {
        for keys in [
            vec!["enter"],
            vec!["ctrl+c"],
            vec!["shift+tab", "f1", "alt+x"],
        ] {
            let keys: Vec<String> = keys.into_iter().map(str::to_owned).collect();
            validate_keys(&keys).unwrap();
        }
        for keys in [vec![], vec![""], vec!["two words"], vec!["\u{1b}"]] {
            let keys: Vec<String> = keys.into_iter().map(str::to_owned).collect();
            assert!(validate_keys(&keys).is_err(), "{keys:?}");
        }
        assert!(validate_keys(&vec!["a".to_owned(); 33]).is_err());
    }

    #[tokio::test]
    async fn failed_acknowledgements_are_bounded_and_never_retried() {
        for mode in [
            "timeout",
            "oversized",
            "invalid-json",
            "closed",
            "wrong-terminal",
        ] {
            let fixture = support::HerdrFixture::new(&row());
            fixture.update(|state| state["mode"] = json!(mode));
            let herdr = Herdr::new(fixture.socket());
            let expected = parse_agent(&row()).unwrap().session_id;
            let started = std::time::Instant::now();
            let error = herdr.send("w1:p2", &expected, "text").await.unwrap_err();
            assert_eq!(code(&error), "delivery_unknown", "{mode}: {error}");
            assert!(started.elapsed() < Duration::from_secs(7));
            assert_eq!(fixture.prompts().len(), 1, "{mode}");
        }
    }

    #[tokio::test]
    async fn an_absent_herdr_receives_nothing_and_is_not_indeterminate() {
        let directory = tempfile::tempdir().unwrap();
        let herdr = Herdr::new(directory.path().join("missing.sock"));
        let expected = parse_agent(&row()).unwrap().session_id;
        let error = herdr.send("w1:p2", &expected, "text").await.unwrap_err();
        assert_eq!(code(&error), "unavailable");
    }

    #[tokio::test]
    async fn terminal_rows_poll_recent_output_and_read_back_beyond_it() {
        let mut value = row();
        value["agent"] = json!("agy");
        value["agent_session"] = Value::Null;
        let fixture = support::HerdrFixture::new(&value);
        let rows: Vec<String> = (0..1203).map(|n| format!("row {n}")).collect();
        fixture.update(|state| {
            state["rows"] = json!(rows);
            state["offset"] = json!(7);
        });
        let herdr = Herdr::new(fixture.socket());
        let agent = parse_agent(&value).unwrap();
        let read = |rows| herdr.terminal("w1:p2", "stable-terminal", &agent.session_id, rows);
        let latest = read(Rows::Latest).await.unwrap();
        assert_eq!((latest.start, latest.rows.len()), (203, 1000));
        assert_eq!(latest.rows[0], "row 203");
        assert_eq!(latest.live, 1199, "the 4-row viewport starts here");
        let tail = read(Rows::From(1198)).await.unwrap();
        assert_eq!((tail.start, tail.rows.as_slice()), (1198, &rows[1198..]));
        let older = read(Rows::Before(203)).await.unwrap();
        assert_eq!((older.start, older.rows.as_slice()), (0, &rows[..203]));
        assert_eq!(
            fixture.state()["offset"],
            7,
            "reading back restores the pane's scroll position"
        );
        let behind = read(Rows::From(5)).await.unwrap();
        assert_eq!(
            behind.start, 203,
            "a far stale cursor restarts at the latest rows"
        );
        let other = support::HerdrFixture::new(&row());
        let herdr = Herdr::new(other.socket());
        assert_eq!(
            code(
                &herdr
                    .terminal("w1:p2", "stable-terminal", &agent.session_id, Rows::Latest)
                    .await
                    .unwrap_err()
            ),
            "session_changed",
            "a token of another occupant reads nothing"
        );
    }

    #[test]
    fn display_name_prefers_registered_name_then_custom_tab_then_directory_and_tab() {
        let mut value = row();
        value["tab_id"] = json!("w1:t2");
        let custom = json!({"tab_id":"w1:t2","label":"backend delivery","number":2});
        assert_eq!(agent_name(&value, Some(&custom)), "backend delivery");
        value["name"] = json!("named agent");
        assert_eq!(agent_name(&value, Some(&custom)), "named agent");
        value["name"] = Value::Null;
        let numbered = json!({"tab_id":"w1:t2","label":"2","number":2});
        value["cwd"] = json!("/home/user/project");
        assert_eq!(agent_name(&value, Some(&numbered)), "project · タブ 2");
        assert_eq!(agent_name(&value, None), "project · タブ 2");
        value["foreground_cwd"] = json!("/home/user/other");
        assert_eq!(agent_name(&value, Some(&numbered)), "other · タブ 2");
        value["tab_id"] = json!("w1:t3");
        assert_eq!(agent_name(&value, None), "other · タブ 3");
        value["cwd"] = Value::Null;
        value["foreground_cwd"] = Value::Null;
        assert_eq!(agent_name(&value, None), "codex · タブ 3");
    }
    #[test]
    fn split_panes_with_matching_labels_are_distinguished_only_within_their_workspace() {
        for explicit in [None, Some("review")] {
            let mut agents = Vec::new();
            for (workspace, pane, tab) in [
                ("w1", "w1:p9", "w1:t2"),
                ("w1", "w1:p2", "w1:t2"),
                ("w2", "w2:p1", "w2:t2"),
                ("w1", "w1:p7", "w1:t3"),
                ("w1", "w1:p8", "w1:t2"),
            ] {
                let mut value = row();
                value["pane_id"] = json!(pane);
                value["workspace_id"] = json!(workspace);
                value["tab_id"] = json!(tab);
                value["cwd"] = json!("/home/user/project");
                if tab.ends_with("t2") {
                    value["name"] = json!(explicit);
                }
                agents.push(parse_agent(&value).unwrap());
            }
            let mut after_exit = agents.clone();
            after_exit.retain(|agent| agent.pane_id != "w1:p2");
            distinguish_agent_names(&mut after_exit);
            distinguish_agent_names(&mut agents);
            let base = explicit.unwrap_or("project · タブ 2");
            assert_eq!(agents[0].name, format!("{base} · 端末 9"));
            assert_eq!(agents[1].name, format!("{base} · 端末 2"));
            assert_eq!(agents[2].name, base);
            assert_eq!(agents[3].name, "project · タブ 3");
            assert_eq!(after_exit[0].name, agents[0].name);
            assert_eq!(after_exit[3].name, agents[4].name);
        }
    }

    #[tokio::test]
    async fn retries_agent_not_ready_until_prompt_succeeds() {
        let mut value = row();
        value["agent"] = json!("agy");
        value["agent_status"] = json!("unknown");
        let fixture = support::HerdrFixture::new(&value);
        fixture.update(|state| {
            state["not_ready_remaining"] = json!(2);
            state["status_after_ready"] = json!("idle");
        });
        let herdr = Herdr::new(fixture.socket());
        let expected = parse_agent(&value).unwrap().session_id;
        let via = herdr
            .send_within_ready_wait(
                "w1:p2",
                &expected,
                "起動直後の指示",
                Duration::from_secs(2),
                Duration::from_millis(20),
            )
            .await
            .unwrap();
        assert_eq!(via, Delivery::Prompt);
        assert_eq!(
            fixture.prompts(),
            vec![
                json!({"target":"w1:p2","text":"起動直後の指示"}),
                json!({"target":"w1:p2","text":"起動直後の指示"}),
                json!({"target":"w1:p2","text":"起動直後の指示"}),
            ]
        );
    }

    #[tokio::test]
    async fn falls_back_to_terminal_input_if_agent_becomes_blocked_after_not_ready() {
        let mut value = row();
        value["agent"] = json!("agy");
        value["agent_status"] = json!("unknown");
        let fixture = support::HerdrFixture::new(&value);
        fixture.update(|state| {
            state["not_ready_remaining"] = json!(2);
            state["status_after_ready"] = json!("blocked");
        });
        let herdr = Herdr::new(fixture.socket());
        let expected = parse_agent(&value).unwrap().session_id;
        let via = herdr
            .send_within_ready_wait(
                "w1:p2",
                &expected,
                "はい",
                Duration::from_secs(2),
                Duration::from_millis(20),
            )
            .await
            .unwrap();
        assert_eq!(via, Delivery::Input);
        let methods: Vec<Value> = fixture.calls().into_iter().map(|c| c[0].clone()).collect();
        assert_eq!(
            methods,
            [
                "pane.get",
                "agent.prompt",
                "pane.get",
                "agent.prompt",
                "pane.get",
                "agent.prompt",
                "pane.send_input",
            ]
        );
    }

    #[tokio::test]
    async fn returns_agent_not_ready_code_after_ready_wait_expires() {
        let mut value = row();
        value["agent"] = json!("agy");
        value["agent_status"] = json!("unknown");
        let fixture = support::HerdrFixture::new(&value);
        fixture.update(|state| state["mode"] = json!("not-ready"));
        let herdr = Herdr::new(fixture.socket());
        let expected = parse_agent(&value).unwrap().session_id;
        let err = herdr
            .send_within_ready_wait(
                "w1:p2",
                &expected,
                "まだ起動中",
                Duration::from_millis(60),
                Duration::from_millis(20),
            )
            .await
            .unwrap_err();
        assert_eq!(code(&err), "agent_not_ready");
    }

    #[tokio::test]
    async fn aborts_not_ready_retry_if_occupant_changes() {
        let mut value = row();
        value["agent"] = json!("agy");
        value["agent_status"] = json!("unknown");
        let fixture = support::HerdrFixture::new(&value);
        fixture.update(|state| {
            state["not_ready_remaining"] = json!(1);
            state["terminal_after_not_ready"] = json!("terminal-replaced");
        });
        let herdr = Herdr::new(fixture.socket());
        let expected = parse_agent(&value).unwrap().session_id;
        let err = herdr
            .send_within_ready_wait(
                "w1:p2",
                &expected,
                "別端末へ誤爆しない",
                Duration::from_secs(2),
                Duration::from_millis(20),
            )
            .await
            .unwrap_err();
        assert_eq!(code(&err), "session_changed");
        assert_eq!(fixture.prompts().len(), 1);
    }
}
