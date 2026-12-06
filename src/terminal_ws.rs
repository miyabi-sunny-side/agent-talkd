//! Real-time Herdr raw terminal streaming over WebSocket with safe `observe` <-> `control` switching.
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use hyper::{HeaderMap, header, upgrade::Upgraded};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message as WsMessage,
        handshake::derive_accept_key,
        protocol::{Role, WebSocketConfig},
    },
};

const MAX_DIMENSION: u16 = 500;
const MAX_SCROLL_LINES: u16 = 1000;
const DEFAULT_SCROLL_LINES: u16 = 3;
const MAX_INPUT_TEXT_BYTES: usize = 32 * 1024;
const MAX_INPUT_BASE64_BYTES: usize = 48 * 1024;
const MAX_WS_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_HERDR_LINE_BYTES: usize = 4 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const SWITCH_TIMEOUT: Duration = Duration::from_secs(3);
const RELEASE_GRACE: Duration = Duration::from_millis(500);
const WS_PING_INTERVAL: Duration = Duration::from_secs(20);

/// Active mode of a terminal WebSocket session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Observe,
    Control,
}

/// Optional terminal viewport size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dimensions {
    pub cols: u16,
    pub rows: u16,
}

/// Validated query parameters for `GET /api/agents/{id}/terminal/ws`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WsQuery {
    pub session: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
}

/// Scroll direction accepted by `herdr terminal session control`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrollDirection {
    Up,
    Down,
}

/// Mouse action accepted by `herdr terminal session control`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseAction {
    Down,
    Up,
    Drag,
    Move,
}

/// Mouse button accepted by `herdr terminal session control`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Client-to-server WebSocket JSON commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum ClientMessage {
    #[serde(rename = "terminal.mode")]
    SetMode {
        mode: Mode,
        #[serde(default)]
        cols: Option<u16>,
        #[serde(default)]
        rows: Option<u16>,
    },
    #[serde(rename = "terminal.release")]
    Release,
    #[serde(rename = "terminal.input")]
    Input {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        bytes: Option<String>,
    },
    #[serde(rename = "terminal.resize")]
    Resize { cols: u16, rows: u16 },
    #[serde(rename = "terminal.scroll")]
    Scroll {
        direction: ScrollDirection,
        #[serde(default)]
        lines: Option<u16>,
    },
    #[serde(rename = "terminal.mouse")]
    Mouse {
        action: MouseAction,
        #[serde(default)]
        button: Option<MouseButton>,
        column: u16,
        row: u16,
        #[serde(default)]
        modifiers: Option<u8>,
    },
}

/// Parsed outbound message from `herdr terminal session`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HerdrLine {
    Frame {
        raw: String,
        size: Option<Dimensions>,
    },
    Closed {
        reason: String,
    },
    Other(String),
}

/// Error returned when another WebSocket connection already holds control for a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlBusy;

/// Tracks single-slot in-process control ownership per pane.
#[derive(Debug, Default)]
pub struct ControlRegistry {
    held: Mutex<HashSet<String>>,
}

/// RAII lease releasing in-process control ownership on drop.
#[derive(Debug)]
pub struct ControlLease {
    registry: Arc<ControlRegistry>,
    pane_id: String,
}

impl ControlRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquire exclusive in-process control ownership for `pane_id`.
    /// # Errors
    /// Returns `ControlBusy` if another WebSocket connection holds control for this pane.
    pub fn try_acquire(self: &Arc<Self>, pane_id: &str) -> Result<ControlLease, ControlBusy> {
        let mut guard = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.insert(pane_id.to_owned()) {
            return Err(ControlBusy);
        }
        Ok(ControlLease {
            registry: Arc::clone(self),
            pane_id: pane_id.to_owned(),
        })
    }
}

impl Drop for ControlLease {
    fn drop(&mut self) {
        let mut guard = self
            .registry
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(&self.pane_id);
    }
}

fn validate_dimension(value: u16, name: &str) -> Result<u16> {
    anyhow::ensure!(
        (1..=MAX_DIMENSION).contains(&value),
        "{name} must be between 1 and {MAX_DIMENSION}"
    );
    Ok(value)
}

/// Validate and parse WebSocket query parameters (`session`, `cols`, `rows`).
/// # Errors
/// Returns an error on unknown, duplicate, empty, or out-of-range parameters.
pub fn parse_ws_query(query: &str) -> Result<WsQuery> {
    anyhow::ensure!(query.len() <= 16 * 1024, "query too long");
    let mut fields = BTreeMap::new();
    for field in query.split('&').filter(|field| !field.is_empty()) {
        let (key, value) = field.split_once('=').context("query field has no value")?;
        let key = crate::daemon::decode(key)?;
        anyhow::ensure!(
            matches!(key.as_str(), "session" | "cols" | "rows"),
            "unknown query field"
        );
        let value = crate::daemon::decode(value)?;
        anyhow::ensure!(!value.is_empty(), "empty query field");
        anyhow::ensure!(fields.insert(key, value).is_none(), "duplicate query field");
    }
    let session = match fields.remove("session") {
        Some(value) => {
            anyhow::ensure!(value.len() <= 4096, "session too long");
            Some(value)
        }
        None => None,
    };
    let parse_dim = |raw: Option<String>, name: &str| -> Result<Option<u16>> {
        let Some(raw) = raw else {
            return Ok(None);
        };
        anyhow::ensure!(
            raw.bytes().all(|byte| byte.is_ascii_digit()),
            "{name} must be digits"
        );
        let parsed = raw
            .parse::<u16>()
            .with_context(|| format!("invalid {name}"))?;
        validate_dimension(parsed, name).map(Some)
    };
    Ok(WsQuery {
        session,
        cols: parse_dim(fields.remove("cols"), "cols")?,
        rows: parse_dim(fields.remove("rows"), "rows")?,
    })
}

fn header_contains_token(headers: &HeaderMap, name: header::HeaderName, token: &str) -> bool {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|part| part.trim().eq_ignore_ascii_case(token))
}

/// Validate RFC 6455 upgrade headers and return the computed `Sec-WebSocket-Accept` value.
/// # Errors
/// Returns an error if required WebSocket upgrade headers are missing or invalid.
pub fn validate_upgrade_headers(headers: &HeaderMap) -> Result<String> {
    anyhow::ensure!(
        header_contains_token(headers, header::UPGRADE, "websocket"),
        "missing Upgrade: websocket header"
    );
    anyhow::ensure!(
        header_contains_token(headers, header::CONNECTION, "upgrade"),
        "missing Connection: Upgrade header"
    );
    let version = headers
        .get("sec-websocket-version")
        .and_then(|value| value.to_str().ok())
        .map(str::trim);
    anyhow::ensure!(version == Some("13"), "Sec-WebSocket-Version must be 13");
    let key = headers
        .get("sec-websocket-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 128 && value.is_ascii())
        .context("missing or invalid Sec-WebSocket-Key")?;
    Ok(derive_accept_key(key.as_bytes()))
}

fn is_valid_base64_ascii(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_INPUT_BASE64_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
}

/// Parse and validate a client WebSocket JSON command.
/// # Errors
/// Returns an error if JSON is malformed or violates field bounds.
pub fn parse_client_message(raw: &str) -> Result<ClientMessage> {
    let message: ClientMessage =
        serde_json::from_str(raw).context("invalid terminal WebSocket JSON command")?;
    match &message {
        ClientMessage::SetMode { cols, rows, .. } => {
            if let Some(cols) = *cols {
                validate_dimension(cols, "cols")?;
            }
            if let Some(rows) = *rows {
                validate_dimension(rows, "rows")?;
            }
        }
        ClientMessage::Release => {}
        ClientMessage::Input { text, bytes } => match (text, bytes) {
            (Some(text), None) => {
                anyhow::ensure!(
                    !text.is_empty() && text.len() <= MAX_INPUT_TEXT_BYTES,
                    "input text must be 1..={MAX_INPUT_TEXT_BYTES} bytes"
                );
            }
            (None, Some(bytes)) => {
                anyhow::ensure!(
                    is_valid_base64_ascii(bytes),
                    "input bytes must be non-empty base64"
                );
            }
            _ => bail!("terminal.input requires exactly one of text or bytes"),
        },
        ClientMessage::Resize { cols, rows } => {
            validate_dimension(*cols, "cols")?;
            validate_dimension(*rows, "rows")?;
        }
        ClientMessage::Scroll { lines, .. } => {
            if let Some(lines) = *lines {
                anyhow::ensure!(
                    (1..=MAX_SCROLL_LINES).contains(&lines),
                    "scroll lines must be between 1 and {MAX_SCROLL_LINES}"
                );
            }
        }
        ClientMessage::Mouse { action, button, .. } => {
            if *action != MouseAction::Move {
                anyhow::ensure!(
                    button.is_some(),
                    "terminal.mouse requires button for non-move actions"
                );
            }
        }
    }
    Ok(message)
}

/// Serialize a validated control command into the NDJSON payload expected by Herdr.
/// # Errors
/// Returns an error if the message is not a control-plane Herdr command.
pub fn serialize_herdr_command(message: &ClientMessage) -> Result<String> {
    let payload = match message {
        ClientMessage::Input {
            text: Some(text),
            bytes: None,
        } => json!({ "type": "terminal.input", "text": text }),
        ClientMessage::Input {
            text: None,
            bytes: Some(bytes),
        } => json!({ "type": "terminal.input", "bytes": bytes }),
        ClientMessage::Resize { cols, rows } => {
            json!({ "type": "terminal.resize", "cols": cols, "rows": rows })
        }
        ClientMessage::Scroll { direction, lines } => {
            json!({
                "type": "terminal.scroll",
                "direction": direction,
                "lines": lines.unwrap_or(DEFAULT_SCROLL_LINES),
            })
        }
        ClientMessage::Mouse {
            action,
            button,
            column,
            row,
            modifiers,
        } => {
            let mut object = serde_json::Map::new();
            object.insert("type".into(), json!("terminal.mouse"));
            object.insert("action".into(), json!(action));
            if let Some(button) = button {
                object.insert("button".into(), json!(button));
            }
            object.insert("column".into(), json!(column));
            object.insert("row".into(), json!(row));
            if let Some(modifiers) = modifiers {
                object.insert("modifiers".into(), json!(modifiers));
            }
            Value::Object(object)
        }
        ClientMessage::SetMode { .. } | ClientMessage::Release | ClientMessage::Input { .. } => {
            bail!("message is not a Herdr control command")
        }
    };
    serde_json::to_string(&payload).context("cannot serialize Herdr command")
}

/// Parse one NDJSON line emitted by `herdr terminal session`.
/// # Errors
/// Returns an error if the line is not valid JSON or lacks a string `type`.
pub fn parse_herdr_line(line: &str) -> Result<HerdrLine> {
    let value: Value = serde_json::from_str(line).context("Herdr emitted invalid JSON")?;
    let kind = value["type"]
        .as_str()
        .context("Herdr terminal message lacks type")?;
    match kind {
        "terminal.frame" => {
            let width = value["width"].as_u64().and_then(|n| u16::try_from(n).ok());
            let height = value["height"].as_u64().and_then(|n| u16::try_from(n).ok());
            let size = width
                .zip(height)
                .map(|(cols, rows)| Dimensions { cols, rows });
            Ok(HerdrLine::Frame {
                raw: line.to_owned(),
                size,
            })
        }
        "terminal.closed" => {
            let reason = value["reason"]
                .as_str()
                .filter(|text| !text.is_empty())
                .unwrap_or("terminal stream closed")
                .to_owned();
            Ok(HerdrLine::Closed { reason })
        }
        _ => Ok(HerdrLine::Other(line.to_owned())),
    }
}

/// Classify a Herdr `terminal.closed` reason during a `control` attach attempt.
#[must_use]
pub fn classify_control_failure(reason: &str) -> &'static str {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("already has an attached client")
        || lower.contains("takeover")
        || lower.contains("attached")
    {
        "control_conflict"
    } else {
        "control_failed"
    }
}

/// Build CLI arguments for `herdr terminal session observe|control`.
#[must_use]
pub fn build_herdr_args(
    mode: Mode,
    pane_id: &str,
    cols: Option<u16>,
    rows: Option<u16>,
) -> Vec<String> {
    let subcommand = match mode {
        Mode::Observe => "observe",
        Mode::Control => "control",
    };
    let mut args = vec![
        "terminal".into(),
        "session".into(),
        subcommand.into(),
        pane_id.into(),
    ];
    if let Some(cols) = cols {
        args.push("--cols".into());
        args.push(cols.to_string());
    }
    if let Some(rows) = rows {
        args.push("--rows".into());
        args.push(rows.to_string());
    }
    args
}

async fn read_bounded_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    max_bytes: usize,
) -> Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(newline) = available.iter().position(|&byte| byte == b'\n') {
            let chunk = &available[..newline];
            anyhow::ensure!(
                buf.len() + chunk.len() <= max_bytes,
                "Herdr terminal line exceeded {max_bytes} bytes"
            );
            buf.extend_from_slice(chunk);
            reader.consume(newline + 1);
            break;
        }
        let len = available.len();
        anyhow::ensure!(
            buf.len() + len <= max_bytes,
            "Herdr terminal line exceeded {max_bytes} bytes"
        );
        buf.extend_from_slice(available);
        reader.consume(len);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    String::from_utf8(buf)
        .context("Herdr emitted non-UTF-8 output")
        .map(Some)
}

struct SessionProcess {
    mode: Mode,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

enum StartOutcome {
    Ready {
        process: Box<SessionProcess>,
        first_frame: String,
        size: Option<Dimensions>,
    },
    Closed {
        reason: String,
    },
}

impl SessionProcess {
    fn spawn(
        socket: &Path,
        mode: Mode,
        pane_id: &str,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<Self> {
        let mut command = Command::new("herdr");
        command
            .args(build_herdr_args(mode, pane_id, cols, rows))
            .env("HERDR_SOCKET_PATH", socket)
            .env_remove("HERDR_SESSION")
            .stdin(if mode == Mode::Control {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .context("failed to spawn `herdr terminal session`")?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .context("herdr terminal session lacks stdout")?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr);
                while let Ok(Some(line)) = read_bounded_line(&mut reader, 16 * 1024).await {
                    if !line.is_empty() {
                        tracing::debug!(herdr_stderr = %line, "herdr terminal session stderr");
                    }
                }
            });
        }
        Ok(Self {
            mode,
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    async fn read_line(&mut self) -> Result<Option<HerdrLine>> {
        let Some(raw) = read_bounded_line(&mut self.stdout, MAX_HERDR_LINE_BYTES).await? else {
            return Ok(None);
        };
        parse_herdr_line(&raw).map(Some)
    }

    async fn send_command(&mut self, json_line: &str) -> Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .context("terminal session is not writable")?;
        stdin.write_all(json_line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    /// Gracefully release control (if writable), then terminate and reap the child process
    /// so no zombie processes remain.
    async fn shutdown(mut self) {
        if self.mode == Mode::Control {
            if let Some(mut stdin) = self.stdin.take() {
                let _ = stdin.write_all(b"{\"type\":\"terminal.release\"}\n").await;
                let _ = stdin.flush().await;
                let _ = stdin.shutdown().await;
            }
            if timeout(RELEASE_GRACE, self.child.wait()).await.is_ok() {
                return;
            }
        } else {
            self.stdin = None;
        }
        // `Child::kill` sends SIGKILL and awaits `wait()`, reaping the child completely.
        let _ = self.child.kill().await;
    }
}

async fn spawn_and_await_ready(
    socket: &Path,
    mode: Mode,
    pane_id: &str,
    cols: Option<u16>,
    rows: Option<u16>,
    wait_limit: Duration,
) -> Result<StartOutcome> {
    let mut process = SessionProcess::spawn(socket, mode, pane_id, cols, rows)?;
    match timeout(wait_limit, process.read_line()).await {
        Ok(Ok(Some(HerdrLine::Frame { raw, size }))) => Ok(StartOutcome::Ready {
            process: Box::new(process),
            first_frame: raw,
            size,
        }),
        Ok(Ok(Some(HerdrLine::Closed { reason }))) => {
            process.shutdown().await;
            Ok(StartOutcome::Closed { reason })
        }
        Ok(Ok(Some(HerdrLine::Other(_)))) => {
            // Wait for the initial frame if Herdr emits a preface message first.
            match timeout(wait_limit, process.read_line()).await {
                Ok(Ok(Some(HerdrLine::Frame { raw, size }))) => Ok(StartOutcome::Ready {
                    process: Box::new(process),
                    first_frame: raw,
                    size,
                }),
                Ok(Ok(Some(HerdrLine::Closed { reason }))) => {
                    process.shutdown().await;
                    Ok(StartOutcome::Closed { reason })
                }
                _ => {
                    process.shutdown().await;
                    Ok(StartOutcome::Closed {
                        reason: "terminal stream ended before initial frame".into(),
                    })
                }
            }
        }
        Ok(Ok(None)) => {
            process.shutdown().await;
            Ok(StartOutcome::Closed {
                reason: "terminal stream closed before initial frame".into(),
            })
        }
        Ok(Err(error)) => {
            process.shutdown().await;
            Err(error)
        }
        Err(_) => {
            process.shutdown().await;
            Ok(StartOutcome::Closed {
                reason: "timed out waiting for terminal stream".into(),
            })
        }
    }
}

fn mode_payload(
    pane_id: &str,
    mode: Mode,
    size: Option<Dimensions>,
    code: Option<&str>,
    reason: Option<&str>,
) -> String {
    let mut object = serde_json::Map::new();
    object.insert("type".into(), json!("terminal.mode"));
    object.insert("pane_id".into(), json!(pane_id));
    object.insert("mode".into(), json!(mode));
    if let Some(size) = size {
        object.insert("cols".into(), json!(size.cols));
        object.insert("rows".into(), json!(size.rows));
    }
    if let Some(code) = code {
        object.insert("code".into(), json!(code));
    }
    if let Some(reason) = reason {
        object.insert("reason".into(), json!(reason));
    }
    Value::Object(object).to_string()
}

fn error_payload(code: &str, message: &str) -> String {
    json!({
        "type": "terminal.error",
        "code": code,
        "message": message,
    })
    .to_string()
}

fn closed_payload(pane_id: &str, reason: &str) -> String {
    json!({
        "type": "terminal.closed",
        "pane_id": pane_id,
        "reason": reason,
    })
    .to_string()
}

type WsStream = WebSocketStream<TokioIo<Upgraded>>;

struct ConnectionState {
    socket: PathBuf,
    pane_id: String,
    controls: Arc<ControlRegistry>,
    ws: WsStream,
    active: Option<Box<SessionProcess>>,
    lease: Option<ControlLease>,
    requested_cols: Option<u16>,
    requested_rows: Option<u16>,
    last_size: Option<Dimensions>,
}

impl ConnectionState {
    async fn send_text(&mut self, text: String) -> bool {
        self.ws.send(WsMessage::Text(text.into())).await.is_ok()
    }

    async fn send_mode(&mut self, mode: Mode, code: Option<&str>, reason: Option<&str>) -> bool {
        let payload = mode_payload(&self.pane_id, mode, self.last_size, code, reason);
        self.send_text(payload).await
    }

    async fn shutdown_active(&mut self) {
        if let Some(process) = self.active.take() {
            process.shutdown().await;
        }
        self.lease = None;
    }

    async fn switch_to_control(&mut self, cols: Option<u16>, rows: Option<u16>) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|p| p.mode == Mode::Control)
        {
            if let (Some(cols), Some(rows)) = (cols, rows)
                && let Ok(cmd) = serialize_herdr_command(&ClientMessage::Resize { cols, rows })
                && let Some(active) = self.active.as_mut()
                && active.send_command(&cmd).await.is_err()
            {
                return self
                    .recover_from_control_loss("control stream disconnected")
                    .await;
            }
            return self.send_mode(Mode::Control, None, None).await;
        }

        let lease = match self.controls.try_acquire(&self.pane_id) {
            Ok(lease) => lease,
            Err(ControlBusy) => {
                return self
                    .send_mode(
                        Mode::Observe,
                        Some("control_conflict"),
                        Some("別のクライアントが control を保持しています"),
                    )
                    .await;
            }
        };

        let target_cols = cols.or(self.requested_cols);
        let target_rows = rows.or(self.requested_rows);
        match spawn_and_await_ready(
            &self.socket,
            Mode::Control,
            &self.pane_id,
            target_cols,
            target_rows,
            SWITCH_TIMEOUT,
        )
        .await
        {
            Ok(StartOutcome::Ready {
                process,
                first_frame,
                size,
            }) => {
                if let Some(previous) = self.active.replace(process) {
                    previous.shutdown().await;
                }
                self.lease = Some(lease);
                if cols.is_some() {
                    self.requested_cols = cols;
                }
                if rows.is_some() {
                    self.requested_rows = rows;
                }
                if size.is_some() {
                    self.last_size = size;
                }
                self.send_mode(Mode::Control, None, None).await && self.send_text(first_frame).await
            }
            Ok(StartOutcome::Closed { reason }) => {
                drop(lease);
                let code = classify_control_failure(&reason);
                self.send_mode(Mode::Observe, Some(code), Some(&reason))
                    .await
            }
            Err(error) => {
                drop(lease);
                let reason = error.to_string();
                self.send_mode(Mode::Observe, Some("control_failed"), Some(&reason))
                    .await
            }
        }
    }

    async fn switch_to_observe(&mut self, cols: Option<u16>, rows: Option<u16>) -> bool {
        let was_control = self
            .active
            .as_ref()
            .is_some_and(|p| p.mode == Mode::Control);
        if !was_control {
            return self.send_mode(Mode::Observe, None, None).await;
        }
        // Release and reap the control process first so control is already free when confirmed.
        self.shutdown_active().await;
        if cols.is_some() {
            self.requested_cols = cols;
        }
        if rows.is_some() {
            self.requested_rows = rows;
        }
        match spawn_and_await_ready(
            &self.socket,
            Mode::Observe,
            &self.pane_id,
            self.requested_cols,
            self.requested_rows,
            SWITCH_TIMEOUT,
        )
        .await
        {
            Ok(StartOutcome::Ready {
                process,
                first_frame,
                size,
            }) => {
                self.active = Some(process);
                if size.is_some() {
                    self.last_size = size;
                }
                self.send_mode(Mode::Observe, None, Some("released")).await
                    && self.send_text(first_frame).await
            }
            Ok(StartOutcome::Closed { reason }) => {
                let _ = self.send_text(closed_payload(&self.pane_id, &reason)).await;
                false
            }
            Err(error) => {
                let _ = self
                    .send_text(closed_payload(&self.pane_id, &error.to_string()))
                    .await;
                false
            }
        }
    }

    async fn recover_from_control_loss(&mut self, reason: &str) -> bool {
        self.shutdown_active().await;
        match spawn_and_await_ready(
            &self.socket,
            Mode::Observe,
            &self.pane_id,
            self.requested_cols,
            self.requested_rows,
            SWITCH_TIMEOUT,
        )
        .await
        {
            Ok(StartOutcome::Ready {
                process,
                first_frame,
                size,
            }) => {
                self.active = Some(process);
                if size.is_some() {
                    self.last_size = size;
                }
                self.send_mode(Mode::Observe, Some("control_lost"), Some(reason))
                    .await
                    && self.send_text(first_frame).await
            }
            Ok(StartOutcome::Closed {
                reason: close_reason,
            }) => {
                let _ = self
                    .send_text(closed_payload(&self.pane_id, &close_reason))
                    .await;
                false
            }
            Err(_) => {
                let _ = self.send_text(closed_payload(&self.pane_id, reason)).await;
                false
            }
        }
    }

    async fn handle_client_text(&mut self, raw: &str) -> bool {
        let command = match parse_client_message(raw) {
            Ok(command) => command,
            Err(error) => {
                return self
                    .send_text(error_payload("invalid_message", &error.to_string()))
                    .await;
            }
        };
        match command {
            ClientMessage::SetMode {
                mode: Mode::Control,
                cols,
                rows,
            } => self.switch_to_control(cols, rows).await,
            ClientMessage::SetMode {
                mode: Mode::Observe,
                cols,
                rows,
            } => self.switch_to_observe(cols, rows).await,
            ClientMessage::Release => self.switch_to_observe(None, None).await,
            control_command => {
                let is_control = self
                    .active
                    .as_ref()
                    .is_some_and(|p| p.mode == Mode::Control);
                if !is_control {
                    return self
                        .send_text(error_payload(
                            "control_required",
                            "control モードへ切り替えてから操作してください",
                        ))
                        .await;
                }
                let Ok(serialized) = serialize_herdr_command(&control_command) else {
                    return self
                        .send_text(error_payload("invalid_message", "不正な制御コマンドです"))
                        .await;
                };
                if let Some(active) = self.active.as_mut()
                    && active.send_command(&serialized).await.is_err()
                {
                    return self
                        .recover_from_control_loss("control stream disconnected")
                        .await;
                }
                true
            }
        }
    }

    async fn handle_herdr_step(&mut self, step: Result<Option<HerdrLine>>) -> bool {
        match step {
            Ok(Some(HerdrLine::Frame { raw, size })) => {
                if size.is_some() {
                    self.last_size = size;
                }
                self.send_text(raw).await
            }
            Ok(Some(HerdrLine::Other(raw))) => self.send_text(raw).await,
            Ok(Some(HerdrLine::Closed { reason })) => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|p| p.mode == Mode::Control)
                {
                    self.recover_from_control_loss(&reason).await
                } else {
                    self.shutdown_active().await;
                    let _ = self.send_text(closed_payload(&self.pane_id, &reason)).await;
                    false
                }
            }
            Ok(None) | Err(_) => {
                let reason = "terminal stream disconnected";
                if self
                    .active
                    .as_ref()
                    .is_some_and(|p| p.mode == Mode::Control)
                {
                    self.recover_from_control_loss(reason).await
                } else {
                    self.shutdown_active().await;
                    let _ = self.send_text(closed_payload(&self.pane_id, reason)).await;
                    false
                }
            }
        }
    }
}

/// Serve one upgraded WebSocket connection for a Herdr pane's raw terminal stream.
pub async fn serve(
    upgraded: Upgraded,
    herdr_socket: PathBuf,
    pane_id: String,
    query: WsQuery,
    controls: Arc<ControlRegistry>,
) {
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_WS_MESSAGE_BYTES);
    config.max_frame_size = Some(MAX_WS_MESSAGE_BYTES);
    let ws =
        WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(config)).await;
    let mut state = ConnectionState {
        socket: herdr_socket,
        pane_id,
        controls,
        ws,
        active: None,
        lease: None,
        requested_cols: query.cols,
        requested_rows: query.rows,
        last_size: None,
    };

    match spawn_and_await_ready(
        &state.socket,
        Mode::Observe,
        &state.pane_id,
        state.requested_cols,
        state.requested_rows,
        STARTUP_TIMEOUT,
    )
    .await
    {
        Ok(StartOutcome::Ready {
            process,
            first_frame,
            size,
        }) => {
            state.active = Some(process);
            state.last_size = size;
            if !state.send_mode(Mode::Observe, None, None).await
                || !state.send_text(first_frame).await
            {
                state.shutdown_active().await;
                return;
            }
        }
        Ok(StartOutcome::Closed { reason }) => {
            let _ = state
                .send_text(closed_payload(&state.pane_id, &reason))
                .await;
            let _ = state.ws.close(None).await;
            return;
        }
        Err(error) => {
            let _ = state
                .send_text(closed_payload(&state.pane_id, &error.to_string()))
                .await;
            let _ = state.ws.close(None).await;
            return;
        }
    }

    let mut ping = tokio::time::interval(WS_PING_INTERVAL);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ping.tick().await;

    loop {
        let keep_going = tokio::select! {
            step = async {
                match state.active.as_mut() {
                    Some(active) => active.read_line().await,
                    None => Ok(None),
                }
            } => state.handle_herdr_step(step).await,
            incoming = state.ws.next() => match incoming {
                Some(Ok(WsMessage::Text(text))) => state.handle_client_text(&text).await,
                Some(Ok(WsMessage::Ping(payload))) => {
                    state.ws.send(WsMessage::Pong(payload)).await.is_ok()
                }
                Some(Ok(WsMessage::Pong(_))) => true,
                Some(Ok(WsMessage::Binary(_))) => {
                    state
                        .send_text(error_payload(
                            "invalid_message",
                            "JSON テキストフレームで送信してください",
                        ))
                        .await
                }
                Some(Ok(WsMessage::Close(_) | WsMessage::Frame(_)) | Err(_)) | None => false,
            },
            _ = ping.tick() => state.ws.send(WsMessage::Ping(Bytes::new())).await.is_ok(),
        };
        if !keep_going {
            break;
        }
    }

    state.shutdown_active().await;
    let _ = state.ws.close(None).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_query_accepts_optional_session_and_dimensions_and_rejects_invalid() {
        assert_eq!(
            parse_ws_query("").expect("empty query succeeds"),
            WsQuery::default(),
            "empty query defaults to None fields"
        );
        assert_eq!(
            parse_ws_query("session=tok%2F1&cols=120&rows=40").expect("full query succeeds"),
            WsQuery {
                session: Some("tok/1".into()),
                cols: Some(120),
                rows: Some(40),
            },
            "valid session and dimensions parse cleanly"
        );
        for invalid in [
            "cols=0",
            "rows=0",
            "cols=501",
            "rows=501",
            "cols=abc",
            "cols=80&cols=90",
            "mode=control",
            "pane=w1:p1",
            "session=",
            "cols=",
            "session=%ZZ",
        ] {
            assert!(
                parse_ws_query(invalid).is_err(),
                "invalid query `{invalid}` must be rejected"
            );
        }
    }

    #[test]
    fn upgrade_headers_validate_rfc6455_and_compute_accept_key() {
        let mut headers = HeaderMap::new();
        headers.insert(header::UPGRADE, "websocket".parse().expect("header"));
        headers.insert(
            header::CONNECTION,
            "keep-alive, Upgrade".parse().expect("header"),
        );
        headers.insert("sec-websocket-version", "13".parse().expect("header"));
        headers.insert(
            "sec-websocket-key",
            "dGhlIHNhbXBsZSBub25jZQ==".parse().expect("header"),
        );
        let accept = validate_upgrade_headers(&headers).expect("valid RFC 6455 handshake");
        assert_eq!(
            accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
            "RFC 6455 Section 1.3 test vector"
        );

        let mut missing_key = headers.clone();
        missing_key.remove("sec-websocket-key");
        assert!(
            validate_upgrade_headers(&missing_key).is_err(),
            "missing Sec-WebSocket-Key rejected"
        );

        let mut wrong_version = headers.clone();
        wrong_version.insert("sec-websocket-version", "8".parse().expect("header"));
        assert!(
            validate_upgrade_headers(&wrong_version).is_err(),
            "unsupported WebSocket version rejected"
        );

        let mut wrong_upgrade = headers.clone();
        wrong_upgrade.insert(header::UPGRADE, "h2c".parse().expect("header"));
        assert!(
            validate_upgrade_headers(&wrong_upgrade).is_err(),
            "non-websocket Upgrade rejected"
        );

        let mut missing_conn = headers;
        missing_conn.insert(header::CONNECTION, "keep-alive".parse().expect("header"));
        assert!(
            validate_upgrade_headers(&missing_conn).is_err(),
            "Connection without Upgrade token rejected"
        );
    }

    #[test]
    fn client_messages_validate_modes_input_resize_scroll_and_mouse() {
        assert_eq!(
            parse_client_message(
                r#"{"type":"terminal.mode","mode":"control","cols":100,"rows":30}"#
            )
            .expect("mode control"),
            ClientMessage::SetMode {
                mode: Mode::Control,
                cols: Some(100),
                rows: Some(30),
            },
            "mode switch with dimensions"
        );
        assert_eq!(
            parse_client_message(r#"{"type":"terminal.release"}"#).expect("release"),
            ClientMessage::Release,
            "release alias"
        );
        let input = parse_client_message(r#"{"type":"terminal.input","text":"\u001b[A"}"#)
            .expect("escape key input");
        assert_eq!(
            serde_json::from_str::<Value>(&serialize_herdr_command(&input).expect("serialize"))
                .expect("json"),
            json!({"type": "terminal.input", "text": "\u{1b}[A"}),
            "input text forwards verbatim including escape sequences"
        );
        let bytes_input = parse_client_message(r#"{"type":"terminal.input","bytes":"G1tB"}"#)
            .expect("base64 input");
        assert_eq!(
            serde_json::from_str::<Value>(
                &serialize_herdr_command(&bytes_input).expect("serialize")
            )
            .expect("json"),
            json!({"type": "terminal.input", "bytes": "G1tB"}),
            "input bytes forwards verbatim"
        );
        let scroll = parse_client_message(r#"{"type":"terminal.scroll","direction":"up"}"#)
            .expect("scroll without lines");
        assert_eq!(
            serde_json::from_str::<Value>(&serialize_herdr_command(&scroll).expect("serialize"))
                .expect("json"),
            json!({"type": "terminal.scroll", "direction": "up", "lines": 3}),
            "scroll fills default lines when omitted"
        );
        let mouse = parse_client_message(
            r#"{"type":"terminal.mouse","action":"down","button":"left","column":12,"row":4,"modifiers":1}"#,
        )
        .expect("mouse down");
        assert_eq!(
            serde_json::from_str::<Value>(&serialize_herdr_command(&mouse).expect("serialize"))
                .expect("json"),
            json!({"type":"terminal.mouse","action":"down","button":"left","column":12,"row":4,"modifiers":1}),
            "mouse command serializes cleanly"
        );
        let mouse_move =
            parse_client_message(r#"{"type":"terminal.mouse","action":"move","column":5,"row":2}"#)
                .expect("mouse move without button");
        assert_eq!(
            serde_json::from_str::<Value>(
                &serialize_herdr_command(&mouse_move).expect("serialize")
            )
            .expect("json"),
            json!({"type":"terminal.mouse","action":"move","column":5,"row":2}),
            "mouse move omits absent optional fields"
        );

        for invalid in [
            r"{}",
            r#"{"type":"terminal.unknown"}"#,
            r#"{"type":"terminal.mode","mode":"control","cols":0}"#,
            r#"{"type":"terminal.mode","mode":"control","takeover":true}"#,
            r#"{"type":"terminal.input"}"#,
            r#"{"type":"terminal.input","text":""}"#,
            r#"{"type":"terminal.input","bytes":""}"#,
            r#"{"type":"terminal.input","text":"a","bytes":"YQ=="}"#,
            r#"{"type":"terminal.resize","cols":0,"rows":24}"#,
            r#"{"type":"terminal.resize","cols":80,"rows":501}"#,
            r#"{"type":"terminal.scroll","direction":"left","lines":1}"#,
            r#"{"type":"terminal.scroll","direction":"up","lines":0}"#,
            r#"{"type":"terminal.scroll","direction":"up","lines":1001}"#,
            r#"{"type":"terminal.mouse","action":"down","column":1,"row":1}"#,
            r#"{"type":"terminal.mouse","action":"press","button":"left","column":1,"row":1}"#,
        ] {
            assert!(
                parse_client_message(invalid).is_err(),
                "invalid client message `{invalid}` must be rejected"
            );
        }
    }

    #[test]
    fn herdr_line_parser_handles_frames_closed_and_conflict_classification() {
        let frame = r#"{"type":"terminal.frame","seq":1,"full":true,"width":80,"height":24,"encoding":"ansi","bytes":"SGVsbG8="}"#;
        assert_eq!(
            parse_herdr_line(frame).expect("frame parses"),
            HerdrLine::Frame {
                raw: frame.into(),
                size: Some(Dimensions { cols: 80, rows: 24 }),
            },
            "terminal.frame extracts dimensions and preserves raw JSON"
        );

        let closed = r#"{"type":"terminal.closed","reason":"terminal attach failed: terminal term_1 already has an attached client; retry with --takeover"}"#;
        match parse_herdr_line(closed).expect("closed parses") {
            HerdrLine::Closed { reason } => {
                assert_eq!(
                    classify_control_failure(&reason),
                    "control_conflict",
                    "already-attached error classifies as control_conflict"
                );
            }
            other => panic!("expected HerdrLine::Closed, got {other:?}"),
        }
        assert_eq!(
            classify_control_failure("pane not found"),
            "control_failed",
            "generic failure classifies as control_failed"
        );
    }

    #[test]
    fn control_registry_enforces_single_slot_per_pane_and_releases_on_drop() {
        let registry = Arc::new(ControlRegistry::new());
        let lease_a = registry.try_acquire("w1:p1").expect("first acquire wins");
        assert_eq!(
            registry.try_acquire("w1:p1").unwrap_err(),
            ControlBusy,
            "second acquire on same pane is rejected"
        );
        let _lease_b = registry
            .try_acquire("w1:p2")
            .expect("different pane can be controlled concurrently");
        drop(lease_a);
        assert!(
            registry.try_acquire("w1:p1").is_ok(),
            "dropping lease frees pane control immediately"
        );
    }

    #[test]
    fn herdr_args_never_pass_takeover_and_include_optional_dimensions() {
        assert_eq!(
            build_herdr_args(Mode::Observe, "w1:p2", None, None),
            vec!["terminal", "session", "observe", "w1:p2"],
            "observe without dimensions"
        );
        assert_eq!(
            build_herdr_args(Mode::Control, "w1:p2", Some(100), Some(30)),
            vec![
                "terminal", "session", "control", "w1:p2", "--cols", "100", "--rows", "30"
            ],
            "control with dimensions never passes --takeover"
        );
    }
}
