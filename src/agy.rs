//! Parse Antigravity CLI (`agy`) transcripts, aggregate child subagent progress,
//! and synthesize true agent status.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    herdr::{Agent, AgentSession, Source},
    history::{Message, ToolCallSummary},
};

const MAX_TRANSCRIPT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SUBAGENTS: usize = 64;
const MAX_PARENT_RESOLVE_DEPTH: usize = 4;
const PARENT_ACTIVE_STALE_SECS: i64 = 15 * 60;
const CHILD_ACTIVE_STALE_SECS: i64 = 15 * 60;
const BACKGROUND_TASK_STALE_SECS: i64 = 60 * 60;
const CHILD_POST_REPLY_GRACE_SECS: i64 = 60;
const MTIME_FUTURE_SKEW_SECS: i64 = 60;
const MAX_PREVIEW_CHARS: usize = 160;
const MAX_PROMPT_CHARS: usize = 400;
const MAX_SUMMARY_CHARS: usize = 200;
const MAX_TOOL_SUMMARY_CHARS: usize = 80;

/// Summary of a child subagent invoked from a parent `agy` transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentSummary {
    pub conversation_id: String,
    pub role: String,
    pub prompt: String,
    /// `"running"`, `"done"`, or `"error"`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_step: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl SubagentSummary {
    /// Compare meaningful state fields while ignoring wall-clock `elapsed_secs` ticks.
    #[must_use]
    pub fn same_progress(&self, other: &Self) -> bool {
        self.conversation_id == other.conversation_id
            && self.role == other.role
            && self.prompt == other.prompt
            && self.status == other.status
            && self.started_at == other.started_at
            && self.updated_at == other.updated_at
            && self.latest_step == other.latest_step
            && self.latest_tool == other.latest_tool
            && self.summary == other.summary
    }
}

/// Synthesize true agent status with strict priority:
/// `blocked` > `subagent_running` > `working` > `done` > `idle` (fallback: raw status).
#[must_use]
pub fn synthesize_status(
    raw_status: &str,
    has_running_subagent: bool,
    parent_working: bool,
) -> String {
    if raw_status == "blocked" {
        return "blocked".to_owned();
    }
    if has_running_subagent {
        return "subagent_running".to_owned();
    }
    if parent_working {
        return "working".to_owned();
    }
    match raw_status {
        "working" => "working".to_owned(),
        "done" => "done".to_owned(),
        "idle" => "idle".to_owned(),
        other => other.to_owned(),
    }
}

/// Parse one `agy` `transcript.jsonl` JSON line into a structured conversation message.
#[must_use]
pub fn parse_conversation_message(value: &Value, offset: u64) -> Option<Message> {
    let kind = value["type"].as_str()?;
    let timestamp = value["created_at"].as_str().map(str::to_owned);
    match kind {
        "USER_INPUT" => {
            let content = value["content"].as_str()?;
            let text = strip_user_request_tags(content);
            if text.is_empty() {
                return None;
            }
            Some(Message {
                id: format!("{offset}"),
                role: "user".to_owned(),
                text,
                timestamp,
                tool_calls: Vec::new(),
            })
        }
        "PLANNER_RESPONSE" => {
            let tool_calls = parse_tool_call_summaries(&value["tool_calls"]);
            let content = value["content"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let text = match content {
                Some(text) => text,
                None if !tool_calls.is_empty() => format_tool_calls_text(&tool_calls),
                None => return None,
            };
            Some(Message {
                id: format!("{offset}"),
                role: "assistant".to_owned(),
                text,
                timestamp,
                tool_calls,
            })
        }
        _ => None,
    }
}

/// Resolve the validated transcript path for an `agy` session if available on disk.
#[must_use]
pub fn resolve_session_transcript(home: &Path, session: &AgentSession) -> Option<PathBuf> {
    let brain_root = home
        .join(".gemini/antigravity-cli/brain")
        .canonicalize()
        .ok()?;
    let candidate = match session.kind.as_str() {
        "path" => PathBuf::from(&session.value),
        "id" => {
            if !is_valid_conversation_id(&session.value) {
                return None;
            }
            brain_root
                .join(&session.value)
                .join(".system_generated/logs/transcript.jsonl")
        }
        _ => return None,
    };
    let canonical = candidate.canonicalize().ok()?;
    if !canonical.starts_with(&brain_root) || canonical.extension().is_none_or(|ext| ext != "jsonl")
    {
        return None;
    }
    Some(canonical)
}

/// Resolve the validated transcript path for a specific `agy` conversation ID.
#[must_use]
pub fn transcript_path_for_id(home: &Path, id: &str) -> Option<PathBuf> {
    if !is_valid_conversation_id(id) {
        return None;
    }
    let brain_root = home
        .join(".gemini/antigravity-cli/brain")
        .canonicalize()
        .ok()?;
    let canonical = brain_root
        .join(id)
        .join(".system_generated/logs/transcript.jsonl")
        .canonicalize()
        .ok()?;
    if !canonical.starts_with(&brain_root) {
        return None;
    }
    Some(canonical)
}

/// Check whether `id` is a safe single-segment conversation identifier.
#[must_use]
pub fn is_valid_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Parse an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|+HH:MM|-HH:MM)`) into Unix seconds.
#[must_use]
pub fn parse_rfc3339_epoch_secs(timestamp: &str) -> Option<i64> {
    let bytes = timestamp.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = timestamp.get(0..4)?.parse().ok()?;
    let month: u32 = timestamp.get(5..7)?.parse().ok()?;
    let day: u32 = timestamp.get(8..10)?.parse().ok()?;
    let hour: u32 = timestamp.get(11..13)?.parse().ok()?;
    let minute: u32 = timestamp.get(14..16)?.parse().ok()?;
    let second: u32 = timestamp.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut rest = timestamp.get(19..)?;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        rest = after_dot.get(digits..)?;
    }
    let tz_offset_secs: i64 = if rest == "Z" || rest == "z" {
        0
    } else if rest.len() == 6 && rest.as_bytes()[3] == b':' {
        let sign = match rest.as_bytes()[0] {
            b'+' => 1_i64,
            b'-' => -1_i64,
            _ => return None,
        };
        let tz_h: i64 = rest.get(1..3)?.parse().ok()?;
        let tz_m: i64 = rest.get(4..6)?.parse().ok()?;
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        sign * (tz_h * 3600 + tz_m * 60)
    } else {
        return None;
    };
    let days = days_from_civil(year, i64::from(month), i64::from(day));
    let secs = days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
    Some(secs - tz_offset_secs)
}

/// Howard Hinnant's civil-from-days formula returning days since 1970-01-01.
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Enrich an `Agent` in place with `agy` transcript analysis (status, subagents, preview).
/// Missing sessions or transcript files are treated as normal unavailable state without error.
pub fn enrich_agent(agent: &mut Agent, home: &Path, now_secs: i64) {
    if !is_agy_agent(agent) {
        return;
    }
    let Some(session) = agent.agent_session.as_ref() else {
        agent.status = synthesize_status(&agent.herdr_status, false, false);
        agent.subagents.clear();
        agent.preview = None;
        return;
    };
    let Some(session_path) = resolve_session_transcript(home, session) else {
        // Transcript does not exist yet or is invalid; keep terminal fallback cleanly.
        agent.conversation = Source::Terminal;
        agent.status = synthesize_status(&agent.herdr_status, false, false);
        agent.subagents.clear();
        agent.preview = None;
        return;
    };
    let session_id = conversation_id_from_session(session, &session_path);
    let Some(parent) = resolve_and_parse_parent(home, &session_path, session_id.as_deref()) else {
        agent.status = synthesize_status(&agent.herdr_status, false, false);
        agent.subagents.clear();
        agent.preview = None;
        return;
    };
    let subagents = build_subagent_summaries(&parent, home, now_secs);
    let has_running = subagents.iter().any(|child| child.status == "running");
    let parent_working = parent_is_working(&parent, now_secs);
    agent.status = synthesize_status(&agent.herdr_status, has_running, parent_working);
    agent.preview = parent
        .preview
        .or_else(|| fallback_subagent_preview(&subagents));
    agent.subagents = subagents;
}

/// Collect transcript file paths (parent + invoked children) relevant to an `agy` agent
/// so the SSE monitor can watch their metadata for changes.
#[must_use]
pub fn watched_transcript_paths(agent: &Agent, home: &Path) -> Vec<PathBuf> {
    if !is_agy_agent(agent) {
        return Vec::new();
    }
    let Some(session) = agent.agent_session.as_ref() else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    if let Some(session_path) = resolve_session_transcript(home, session) {
        let session_id = conversation_id_from_session(session, &session_path);
        if let Some(parent_path) =
            resolve_root_parent_path(home, &session_path, session_id.as_deref())
            && parent_path != session_path
        {
            paths.push(parent_path);
        }
        paths.push(session_path);
    } else if session.kind == "id" && is_valid_conversation_id(&session.value) {
        // Watch the expected path even before the file appears on disk.
        paths.push(
            home.join(".gemini/antigravity-cli/brain")
                .join(&session.value)
                .join(".system_generated/logs/transcript.jsonl"),
        );
    }
    for subagent in &agent.subagents {
        if is_valid_conversation_id(&subagent.conversation_id) {
            paths.push(
                home.join(".gemini/antigravity-cli/brain")
                    .join(&subagent.conversation_id)
                    .join(".system_generated/logs/transcript.jsonl"),
            );
        }
    }
    paths
}

/// Current Unix epoch seconds.
#[must_use]
pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

fn is_agy_agent(agent: &Agent) -> bool {
    agent.harness == "agy"
        || agent
            .agent_session
            .as_ref()
            .is_some_and(|s| s.source == "herdr:antigravity_cli" || s.agent == "agy")
}

#[derive(Deserialize)]
struct RawToolCall {
    #[serde(default)]
    name: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    step_index: Option<Value>,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<RawToolCall>,
}

impl RawEntry {
    fn step_number(&self) -> Option<u64> {
        let value = self.step_index.as_ref()?;
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
    }
}

struct PendingInvoke {
    role: String,
    prompt: String,
    started_at: Option<String>,
}

struct InvokedSubagent {
    conversation_id: String,
    role: String,
    prompt: String,
    started_at: Option<String>,
    killed: bool,
}

struct ParentReply {
    timestamp: Option<String>,
    summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParentTail {
    Idle,
    Working { ts: Option<i64> },
    RunningGeneric { ts: Option<i64> },
}

struct ParentAnalysis {
    subagents: Vec<InvokedSubagent>,
    replies: HashMap<String, ParentReply>,
    subagent_errors: HashMap<String, ParentReply>,
    active_bg_tasks: HashMap<String, Option<i64>>,
    tail: ParentTail,
    file_mtime_secs: Option<i64>,
    preview: Option<String>,
}

struct ChildAnalysis {
    status: String,
    started_at: Option<String>,
    updated_at: Option<String>,
    updated_secs: Option<i64>,
    file_mtime_secs: Option<i64>,
    has_active_bg_task: bool,
    ended_on_send_message_ack: bool,
    latest_step: Option<u64>,
    latest_tool: Option<String>,
    summary: Option<String>,
}

struct ReadMeta {
    file_mtime_secs: Option<i64>,
}

fn open_regular_readonly(path: &Path) -> Option<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some(file)
}

fn discard_until_newline<R: BufRead>(reader: &mut R) -> bool {
    loop {
        let Ok(available) = reader.fill_buf() else {
            return false;
        };
        if available.is_empty() {
            return true;
        }
        if let Some(pos) = available.iter().position(|&byte| byte == b'\n') {
            reader.consume(pos + 1);
            return true;
        }
        let len = available.len();
        reader.consume(len);
    }
}

/// Read one line up to `max_line_bytes`, draining any excess bytes through `\n`
/// so oversized lines never cause unbounded allocations or break later lines.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_line_bytes: usize,
) -> Option<bool> {
    buf.clear();
    let mut read_any = false;
    let mut oversized = false;
    loop {
        let Ok(available) = reader.fill_buf() else {
            return None;
        };
        if available.is_empty() {
            return if read_any { Some(!oversized) } else { None };
        }
        read_any = true;
        let (chunk, found_newline) =
            if let Some(pos) = available.iter().position(|&byte| byte == b'\n') {
                (&available[..=pos], true)
            } else {
                (available, false)
            };
        let consume_len = chunk.len();
        if !oversized {
            if buf.len().saturating_add(consume_len) > max_line_bytes {
                oversized = true;
                buf.clear();
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(consume_len);
        if found_newline {
            return Some(!oversized);
        }
    }
}

fn read_bounded_lines(path: &Path, on_line: impl FnMut(&str)) -> Option<ReadMeta> {
    read_bounded_lines_with_limits(path, MAX_TRANSCRIPT_BYTES, MAX_LINE_BYTES, on_line)
}

fn read_bounded_lines_with_limits(
    path: &Path,
    max_bytes: u64,
    max_line_bytes: usize,
    mut on_line: impl FnMut(&str),
) -> Option<ReadMeta> {
    let mut file = open_regular_readonly(path)?;
    let metadata = file.metadata().ok()?;
    let file_len = metadata.len();
    let file_mtime_secs = Some(metadata.mtime());
    let truncated_head = file_len > max_bytes;
    if truncated_head {
        file.seek(SeekFrom::Start(file_len - max_bytes)).ok()?;
    }
    let mut reader = BufReader::new(file);
    if truncated_head && !discard_until_newline(&mut reader) {
        return None;
    }
    let mut buf = Vec::new();
    while let Some(within_limit) = read_bounded_line(&mut reader, &mut buf, max_line_bytes) {
        if !within_limit {
            continue;
        }
        if let Ok(line) = std::str::from_utf8(&buf) {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if !trimmed.is_empty() {
                on_line(trimmed);
            }
        }
    }
    Some(ReadMeta { file_mtime_secs })
}

fn read_first_line(path: &Path) -> Option<String> {
    let file = open_regular_readonly(path)?;
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    while let Some(within_limit) = read_bounded_line(&mut reader, &mut buf, MAX_LINE_BYTES) {
        if !within_limit {
            return None;
        }
        if let Ok(line) = std::str::from_utf8(&buf) {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn conversation_id_from_session(session: &AgentSession, path: &Path) -> Option<String> {
    if session.kind == "id" && is_valid_conversation_id(&session.value) {
        return Some(session.value.clone());
    }
    // Expected layout: <brain>/<conversation_id>/.system_generated/logs/transcript.jsonl
    let conv_dir = path.parent()?.parent()?.parent()?;
    let id = conv_dir.file_name()?.to_str()?;
    is_valid_conversation_id(id).then(|| id.to_owned())
}

fn parent_sender_from_child_header(path: &Path) -> Option<String> {
    let first_line = read_first_line(path)?;
    let entry = serde_json::from_str::<RawEntry>(&first_line).ok()?;
    if entry.step_number() != Some(0) || entry.kind != "SYSTEM_MESSAGE" {
        return None;
    }
    let content = entry.content.as_deref()?;
    let (sender, _, _) = parse_system_message_raw(content)?;
    (sender != "system" && is_valid_conversation_id(&sender)).then_some(sender)
}

fn resolve_parent_chain(
    home: &Path,
    session_path: &Path,
    session_id: Option<&str>,
) -> Option<(PathBuf, ParentAnalysis)> {
    let mut cur_path = session_path.to_path_buf();
    let mut cur_id = session_id.map(str::to_owned);
    let mut visited: HashSet<String> = cur_id.iter().cloned().collect();
    let mut resolved: Option<(PathBuf, ParentAnalysis)> = None;

    for _ in 0..MAX_PARENT_RESOLVE_DEPTH {
        let Some(child_id) = cur_id.as_deref() else {
            break;
        };
        let Some(parent_id) = parent_sender_from_child_header(&cur_path) else {
            break;
        };
        if !visited.insert(parent_id.clone()) {
            break;
        }
        let Some(parent_path) = transcript_path_for_id(home, &parent_id) else {
            break;
        };
        let Some(parent) = parse_parent_transcript(&parent_path, Some(&parent_id)) else {
            break;
        };
        if !parent
            .subagents
            .iter()
            .any(|sub| sub.conversation_id == child_id)
        {
            break;
        }
        cur_path.clone_from(&parent_path);
        cur_id = Some(parent_id);
        resolved = Some((parent_path, parent));
    }
    resolved
}

fn resolve_and_parse_parent(
    home: &Path,
    session_path: &Path,
    session_id: Option<&str>,
) -> Option<ParentAnalysis> {
    resolve_parent_chain(home, session_path, session_id)
        .map(|(_, parent)| parent)
        .or_else(|| parse_parent_transcript(session_path, session_id))
}

fn resolve_root_parent_path(
    home: &Path,
    session_path: &Path,
    session_id: Option<&str>,
) -> Option<PathBuf> {
    resolve_parent_chain(home, session_path, session_id).map(|(path, _)| path)
}

fn is_recent(
    entry_secs: Option<i64>,
    file_mtime_secs: Option<i64>,
    now_secs: i64,
    max_age_secs: i64,
) -> bool {
    let effective_mtime =
        file_mtime_secs.filter(|&mtime| mtime <= now_secs.saturating_add(MTIME_FUTURE_SKEW_SECS));
    let activity = match (entry_secs, effective_mtime) {
        (Some(ts), Some(mtime)) => Some(ts.max(mtime)),
        (Some(ts), None) => Some(ts),
        (None, Some(mtime)) => Some(mtime),
        (None, None) => None,
    };
    activity.is_some_and(|ts| now_secs.saturating_sub(ts) <= max_age_secs)
}

fn parent_is_working(parent: &ParentAnalysis, now_secs: i64) -> bool {
    if parent.active_bg_tasks.values().any(|ts| {
        is_recent(
            *ts,
            parent.file_mtime_secs,
            now_secs,
            BACKGROUND_TASK_STALE_SECS,
        )
    }) {
        return true;
    }
    match parent.tail {
        ParentTail::Idle => false,
        ParentTail::Working { ts } => is_recent(
            ts,
            parent.file_mtime_secs,
            now_secs,
            PARENT_ACTIVE_STALE_SECS,
        ),
        ParentTail::RunningGeneric { ts } => is_recent(
            ts,
            parent.file_mtime_secs,
            now_secs,
            BACKGROUND_TASK_STALE_SECS,
        ),
    }
}

fn parse_parent_transcript(path: &Path, self_id: Option<&str>) -> Option<ParentAnalysis> {
    parse_parent_transcript_with_limits(path, self_id, MAX_TRANSCRIPT_BYTES, MAX_LINE_BYTES)
}

struct ParentScanState {
    pending: VecDeque<PendingInvoke>,
    daemon_descriptions: Vec<String>,
    has_non_daemon_bg_call: bool,
    subagents: Vec<InvokedSubagent>,
    seen_ids: HashSet<String>,
    replies: HashMap<String, ParentReply>,
    subagent_errors: HashMap<String, ParentReply>,
    active_bg_tasks: HashMap<String, Option<i64>>,
    preview: Option<String>,
    last_raw_line: Option<String>,
    last_planner_was_finish: bool,
    saw_planner: bool,
}

fn parse_parent_transcript_with_limits(
    path: &Path,
    self_id: Option<&str>,
    max_bytes: u64,
    max_line_bytes: usize,
) -> Option<ParentAnalysis> {
    let mut state = ParentScanState {
        pending: VecDeque::new(),
        daemon_descriptions: Vec::new(),
        has_non_daemon_bg_call: false,
        subagents: Vec::new(),
        seen_ids: HashSet::new(),
        replies: HashMap::new(),
        subagent_errors: HashMap::new(),
        active_bg_tasks: HashMap::new(),
        preview: None,
        last_raw_line: None,
        last_planner_was_finish: false,
        saw_planner: false,
    };

    let meta = read_bounded_lines_with_limits(path, max_bytes, max_line_bytes, |line| {
        state.last_raw_line = Some(line.to_owned());
        if is_generic_line(line) && !is_interesting_parent_generic(line) {
            return;
        }
        let Ok(entry) = serde_json::from_str::<RawEntry>(line) else {
            return;
        };
        process_parent_entry(&entry, self_id, &mut state);
    })?;

    let tail = classify_parent_tail(
        state.last_raw_line.as_deref(),
        state.last_planner_was_finish,
    );
    Some(ParentAnalysis {
        subagents: state.subagents,
        replies: state.replies,
        subagent_errors: state.subagent_errors,
        active_bg_tasks: state.active_bg_tasks,
        tail,
        file_mtime_secs: meta.file_mtime_secs,
        preview: state.preview,
    })
}

fn is_interesting_parent_generic(line: &str) -> bool {
    line.contains("Created the following subagent:")
        || line.contains("Tool is running as a background task with task id:")
        || line.contains("\"status\":\"RUNNING\"")
        || line.contains("\"status\": \"RUNNING\"")
        || line.contains(" cancelled.")
        || line.contains(" canceled.")
}

fn process_parent_entry(entry: &RawEntry, self_id: Option<&str>, state: &mut ParentScanState) {
    match entry.kind.as_str() {
        "USER_INPUT" => {
            state.pending.clear();
            state.daemon_descriptions.clear();
            state.has_non_daemon_bg_call = false;
            state.last_planner_was_finish = false;
            if state.preview.is_none()
                && let Some(content) = entry.content.as_deref()
            {
                let cleaned = strip_user_request_tags(content);
                state.preview = first_line_preview(&cleaned, MAX_PREVIEW_CHARS);
            }
        }
        "PLANNER_RESPONSE" => {
            state.pending.clear();
            state.daemon_descriptions.clear();
            state.has_non_daemon_bg_call = false;
            state.saw_planner = true;
            state.last_planner_was_finish =
                entry.tool_calls.iter().any(|call| call.name == "finish");
            handle_parent_planner_response(entry, state);
        }
        "GENERIC" => {
            handle_parent_generic(entry, self_id, state);
        }
        "SYSTEM_MESSAGE" => {
            state.last_planner_was_finish = false;
            handle_parent_system_message(entry, state);
        }
        "CHECKPOINT" => {
            state.last_planner_was_finish = false;
        }
        _ => {}
    }
}

fn handle_parent_generic(entry: &RawEntry, self_id: Option<&str>, state: &mut ParentScanState) {
    let Some(content) = entry.content.as_deref() else {
        return;
    };
    if let Some(conv_id) = extract_subagent_conversation_id(content)
        && self_id.is_none_or(|pid| pid != conv_id)
        && (!state.saw_planner || !state.pending.is_empty())
    {
        let meta = state.pending.pop_front();
        if state.seen_ids.insert(conv_id.clone()) {
            state.subagents.push(InvokedSubagent {
                conversation_id: conv_id,
                role: meta.as_ref().map_or_else(String::new, |m| m.role.clone()),
                prompt: meta.as_ref().map_or_else(String::new, |m| m.prompt.clone()),
                started_at: meta
                    .and_then(|m| m.started_at)
                    .or_else(|| entry.created_at.clone()),
                killed: false,
            });
        }
    }
    if entry.status.as_deref() == Some("RUNNING")
        && let Some(task_id) = extract_background_task_id(content)
    {
        let is_daemon = !state.daemon_descriptions.is_empty()
            && (!state.has_non_daemon_bg_call
                || state
                    .daemon_descriptions
                    .iter()
                    .any(|desc| !desc.is_empty() && content.contains(desc.as_str())));
        if !is_daemon {
            let ts = entry
                .created_at
                .as_deref()
                .and_then(parse_rfc3339_epoch_secs);
            state.active_bg_tasks.insert(task_id, ts);
        }
    }
    if let Some(task_id) = extract_canceled_task_id(content) {
        state.active_bg_tasks.remove(&task_id);
    }
}

fn handle_parent_system_message(entry: &RawEntry, state: &mut ParentScanState) {
    let Some(content) = entry.content.as_deref() else {
        return;
    };
    let Some((sender, ts, body)) = parse_system_message_raw(content) else {
        return;
    };
    let effective_ts = ts.or_else(|| entry.created_at.clone());
    if sender == "system" {
        if let Some(sub_id) = extract_system_subagent_error(&body)
            && let Some(summary) = first_line_preview(&body, MAX_SUMMARY_CHARS)
        {
            state.subagent_errors.insert(
                sub_id,
                ParentReply {
                    timestamp: effective_ts,
                    summary,
                },
            );
        }
        return;
    }
    if sender.contains('/') {
        if let std::collections::hash_map::Entry::Occupied(mut entry) =
            state.active_bg_tasks.entry(sender)
        {
            if body.contains("is still running") {
                let updated_secs = effective_ts.as_deref().and_then(parse_rfc3339_epoch_secs);
                entry.insert(updated_secs);
            } else {
                entry.remove();
            }
        }
        return;
    }
    if is_valid_conversation_id(&sender)
        && let Some(summary) = first_line_preview(&body, MAX_SUMMARY_CHARS)
    {
        state.replies.insert(
            sender,
            ParentReply {
                timestamp: effective_ts,
                summary,
            },
        );
    }
}

fn classify_parent_tail(last_raw_line: Option<&str>, last_planner_was_finish: bool) -> ParentTail {
    let Some(line) = last_raw_line else {
        return ParentTail::Idle;
    };
    let Ok(entry) = serde_json::from_str::<RawEntry>(line) else {
        return ParentTail::Idle;
    };
    let ts = entry
        .created_at
        .as_deref()
        .and_then(parse_rfc3339_epoch_secs);
    match entry.kind.as_str() {
        "PLANNER_RESPONSE" => match entry.status.as_deref() {
            Some("RUNNING") => ParentTail::Working { ts },
            Some("CANCELED" | "ERROR") => ParentTail::Idle,
            _ if entry.tool_calls.is_empty() => ParentTail::Idle,
            _ if entry
                .tool_calls
                .iter()
                .all(|call| call.name == "ask_question") =>
            {
                ParentTail::Idle
            }
            _ => ParentTail::Working { ts },
        },
        "GENERIC" => {
            if entry.status.as_deref() == Some("RUNNING") {
                ParentTail::RunningGeneric { ts }
            } else if entry.status.as_deref() == Some("CANCELED")
                || last_planner_was_finish
                || entry
                    .content
                    .as_deref()
                    .is_some_and(is_finish_generic_content)
            {
                ParentTail::Idle
            } else {
                ParentTail::Working { ts }
            }
        }
        "USER_INPUT" | "SYSTEM_MESSAGE" => ParentTail::Working { ts },
        // CHECKPOINT (e.g. /compact completion) and unknown entries are idle.
        _ => ParentTail::Idle,
    }
}

fn handle_parent_planner_response(entry: &RawEntry, state: &mut ParentScanState) {
    if let Some(content) = entry.content.as_deref()
        && let Some(line) = first_line_preview(content, MAX_PREVIEW_CHARS)
    {
        state.preview = Some(line);
    } else if !entry.tool_calls.is_empty() && state.preview.is_none() {
        let summaries = summarize_raw_tool_calls(&entry.tool_calls);
        if !summaries.is_empty() {
            state.preview = Some(truncate_chars(
                &format_tool_calls_text(&summaries),
                MAX_PREVIEW_CHARS,
            ));
        }
    }
    for call in &entry.tool_calls {
        match call.name.as_str() {
            "invoke_subagent" => {
                let role = unquote_agy_arg(&call.args["Role"])
                    .or_else(|| unquote_agy_arg(&call.args["TypeName"]))
                    .unwrap_or_default();
                let prompt = unquote_agy_arg(&call.args["Prompt"])
                    .map(|p| collapse_preview(&p, MAX_PROMPT_CHARS))
                    .unwrap_or_default();
                state.pending.push_back(PendingInvoke {
                    role: collapse_preview(&role, 80),
                    prompt,
                    started_at: entry.created_at.clone(),
                });
            }
            "manage_subagents" => {
                apply_manage_subagents(&call.args, &mut state.subagents);
            }
            "run_command" | "schedule" => {
                if is_daemon_arg(&call.args["IsDaemon"]) {
                    let desc = unquote_agy_arg(&call.args["CommandLine"])
                        .or_else(|| unquote_agy_arg(&call.args["Prompt"]))
                        .unwrap_or_default();
                    state.daemon_descriptions.push(desc);
                } else {
                    state.has_non_daemon_bg_call = true;
                }
            }
            "manage_task" => {
                if unquote_agy_arg(&call.args["Action"]).as_deref() == Some("kill")
                    && let Some(task_id) = unquote_agy_arg(&call.args["TaskId"])
                {
                    state.active_bg_tasks.remove(&task_id);
                }
            }
            _ => {}
        }
    }
}

fn is_daemon_arg(value: &Value) -> bool {
    value.as_bool() == Some(true)
        || unquote_agy_arg(value).is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

fn apply_manage_subagents(args: &Value, subagents: &mut [InvokedSubagent]) {
    let Some(action) = unquote_agy_arg(&args["Action"]) else {
        return;
    };
    match action.as_str() {
        "kill_all" => {
            for child in subagents {
                child.killed = true;
            }
        }
        "kill" => {
            let ids = parse_string_list_arg(&args["ConversationIds"]);
            for child in subagents {
                if ids.iter().any(|id| id == &child.conversation_id) {
                    child.killed = true;
                }
            }
        }
        _ => {}
    }
}

fn parse_string_list_arg(value: &Value) -> Vec<String> {
    if let Some(array) = value.as_array() {
        return array
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect();
    }
    if let Some(raw) = value.as_str()
        && let Ok(parsed) = serde_json::from_str::<Vec<String>>(raw)
    {
        return parsed;
    }
    Vec::new()
}

fn build_subagent_summaries(
    parent: &ParentAnalysis,
    home: &Path,
    now_secs: i64,
) -> Vec<SubagentSummary> {
    let mut results: Vec<SubagentSummary> = parent
        .subagents
        .iter()
        .map(|invoked| {
            let child = transcript_path_for_id(home, &invoked.conversation_id)
                .and_then(|path| analyze_child_transcript(&path));
            let parent_reply = parent.replies.get(&invoked.conversation_id);
            let subagent_error = parent.subagent_errors.get(&invoked.conversation_id);
            combine_subagent(
                invoked,
                child.as_ref(),
                parent_reply,
                subagent_error,
                now_secs,
            )
        })
        .collect();
    if results.len() > MAX_SUBAGENTS {
        let mut running: Vec<SubagentSummary> = results
            .iter()
            .filter(|s| s.status == "running")
            .cloned()
            .collect();
        let remaining = MAX_SUBAGENTS.saturating_sub(running.len());
        let mut recent_done: Vec<SubagentSummary> = results
            .into_iter()
            .filter(|s| s.status != "running")
            .collect();
        if recent_done.len() > remaining {
            recent_done = recent_done.split_off(recent_done.len() - remaining);
        }
        recent_done.append(&mut running);
        results = recent_done;
    }
    results
}

fn combine_subagent(
    invoked: &InvokedSubagent,
    child: Option<&ChildAnalysis>,
    parent_reply: Option<&ParentReply>,
    subagent_error: Option<&ParentReply>,
    now_secs: i64,
) -> SubagentSummary {
    let error_applies = subagent_error.is_some_and(|err| {
        let err_ts = err.timestamp.as_deref().and_then(parse_rfc3339_epoch_secs);
        let child_ts = child.and_then(|c| c.updated_secs);
        match (err_ts, child_ts) {
            (Some(e), Some(c)) => c <= e,
            _ => true,
        }
    });
    let status = resolve_child_status(invoked, child, parent_reply, error_applies, now_secs);
    let started_at = invoked
        .started_at
        .clone()
        .or_else(|| child.and_then(|c| c.started_at.clone()));
    let updated_at = child
        .and_then(|c| c.updated_at.clone())
        .or_else(|| {
            error_applies
                .then_some(subagent_error)
                .flatten()
                .and_then(|e| e.timestamp.clone())
        })
        .or_else(|| parent_reply.and_then(|r| r.timestamp.clone()))
        .or_else(|| started_at.clone());
    let elapsed_secs = compute_elapsed_secs(
        started_at.as_deref(),
        updated_at.as_deref(),
        status == "running",
        now_secs,
    );
    let summary = if status == "running" {
        None
    } else if error_applies {
        subagent_error
            .map(|e| e.summary.clone())
            .or_else(|| child.and_then(|c| c.summary.clone()))
    } else {
        child
            .and_then(|c| c.summary.clone())
            .or_else(|| parent_reply.map(|r| r.summary.clone()))
    };
    SubagentSummary {
        conversation_id: invoked.conversation_id.clone(),
        role: invoked.role.clone(),
        prompt: invoked.prompt.clone(),
        status,
        started_at,
        updated_at,
        elapsed_secs,
        latest_step: child.and_then(|c| c.latest_step),
        latest_tool: child.and_then(|c| c.latest_tool.clone()),
        summary,
    }
}

fn resolve_child_status(
    invoked: &InvokedSubagent,
    child: Option<&ChildAnalysis>,
    parent_reply: Option<&ParentReply>,
    error_applies: bool,
    now_secs: i64,
) -> String {
    if invoked.killed {
        return "done".to_owned();
    }
    if error_applies {
        return "error".to_owned();
    }
    let Some(child) = child else {
        if parent_reply.is_some() {
            return "done".to_owned();
        }
        let started_secs = invoked
            .started_at
            .as_deref()
            .and_then(parse_rfc3339_epoch_secs);
        return if is_recent(started_secs, None, now_secs, CHILD_ACTIVE_STALE_SECS) {
            "running".to_owned()
        } else {
            "error".to_owned()
        };
    };
    if child.status != "running" {
        return child.status.clone();
    }
    if let Some(reply) = parent_reply {
        let reply_secs = reply
            .timestamp
            .as_deref()
            .and_then(parse_rfc3339_epoch_secs);
        let no_post_reply_progress = match (child.updated_secs, reply_secs) {
            (Some(c), Some(r)) => c <= r,
            _ => child.ended_on_send_message_ack,
        };
        let grace_elapsed =
            reply_secs.is_some_and(|r| now_secs.saturating_sub(r) > CHILD_POST_REPLY_GRACE_SECS);
        if no_post_reply_progress && (child.ended_on_send_message_ack || grace_elapsed) {
            return "done".to_owned();
        }
    }
    let max_age = if child.has_active_bg_task {
        BACKGROUND_TASK_STALE_SECS
    } else {
        CHILD_ACTIVE_STALE_SECS
    };
    if !is_recent(child.updated_secs, child.file_mtime_secs, now_secs, max_age) {
        return if parent_reply.is_some() {
            "done".to_owned()
        } else {
            "error".to_owned()
        };
    }
    "running".to_owned()
}

fn compute_elapsed_secs(
    started_at: Option<&str>,
    updated_at: Option<&str>,
    is_running: bool,
    now_secs: i64,
) -> Option<u64> {
    let start = parse_rfc3339_epoch_secs(started_at?)?;
    let end = if is_running {
        now_secs
    } else {
        updated_at
            .and_then(parse_rfc3339_epoch_secs)
            .unwrap_or(now_secs)
    };
    u64::try_from(end.saturating_sub(start).max(0)).ok()
}

struct ChildScanState {
    started_at: Option<String>,
    last_step_line: Option<String>,
    latest_step: Option<u64>,
    updated_at: Option<String>,
    latest_tool: Option<String>,
    send_message_summary: Option<String>,
    last_planner_content: Option<String>,
    entry_count: u64,
    last_planner_was_finish: bool,
    last_planner_had_send_message: bool,
    active_bg_tasks: HashSet<String>,
}

fn process_child_entry(entry: &RawEntry, state: &mut ChildScanState) {
    if state.started_at.is_none() {
        state.started_at.clone_from(&entry.created_at);
    }
    if let Some(step) = entry.step_number() {
        state.latest_step = Some(step);
    }
    if entry.created_at.is_some() {
        state.updated_at.clone_from(&entry.created_at);
    }
    match entry.kind.as_str() {
        "PLANNER_RESPONSE" => {
            state.last_planner_was_finish =
                entry.tool_calls.iter().any(|call| call.name == "finish");
            state.last_planner_had_send_message = entry
                .tool_calls
                .iter()
                .any(|call| call.name == "send_message");
            if let Some(content) = entry.content.as_deref()
                && let Some(summary) = first_line_preview(content, MAX_SUMMARY_CHARS)
            {
                state.last_planner_content = Some(summary);
            }
            for call in &entry.tool_calls {
                let summarized = summarize_tool_call(&call.name, &call.args);
                state.latest_tool = Some(format_single_tool(&summarized));
                if call.name == "send_message"
                    && let Some(msg) = unquote_agy_arg(&call.args["Message"])
                    && let Some(summary) = first_line_preview(&msg, MAX_SUMMARY_CHARS)
                {
                    state.send_message_summary = Some(summary);
                } else if call.name == "manage_task"
                    && unquote_agy_arg(&call.args["Action"]).as_deref() == Some("kill")
                    && let Some(task_id) = unquote_agy_arg(&call.args["TaskId"])
                {
                    state.active_bg_tasks.remove(&task_id);
                }
            }
        }
        "GENERIC" => {
            if let Some(content) = entry.content.as_deref() {
                if entry.status.as_deref() == Some("RUNNING")
                    && let Some(task_id) = extract_background_task_id(content)
                {
                    state.active_bg_tasks.insert(task_id);
                }
                if let Some(task_id) = extract_canceled_task_id(content) {
                    state.active_bg_tasks.remove(&task_id);
                }
            }
        }
        "SYSTEM_MESSAGE" => {
            state.last_planner_was_finish = false;
            state.last_planner_had_send_message = false;
            if let Some(content) = entry.content.as_deref()
                && let Some((sender, _, body)) = parse_system_message_raw(content)
                && sender.contains('/')
                && !body.contains("is still running")
            {
                state.active_bg_tasks.remove(&sender);
            }
        }
        _ => {}
    }
}

fn analyze_child_transcript(path: &Path) -> Option<ChildAnalysis> {
    let mut state = ChildScanState {
        started_at: None,
        last_step_line: None,
        latest_step: None,
        updated_at: None,
        latest_tool: None,
        send_message_summary: None,
        last_planner_content: None,
        entry_count: 0,
        last_planner_was_finish: false,
        last_planner_had_send_message: false,
        active_bg_tasks: HashSet::new(),
    };

    let meta = read_bounded_lines(path, |line| {
        if is_checkpoint_line(line) {
            return;
        }
        state.entry_count += 1;
        // Always remember the final non-checkpoint raw line for exact tail status.
        state.last_step_line = Some(line.to_owned());
        if is_generic_line(line) && !is_interesting_child_generic(line) {
            return;
        }
        let Ok(entry) = serde_json::from_str::<RawEntry>(line) else {
            return;
        };
        process_child_entry(&entry, &mut state);
    })?;
    if state.entry_count == 0 {
        return None;
    }

    let tail = state
        .last_step_line
        .as_deref()
        .and_then(|line| serde_json::from_str::<RawEntry>(line).ok());
    if let Some(tail_entry) = &tail {
        if let Some(step) = tail_entry.step_number() {
            state.latest_step = Some(step);
        }
        if tail_entry.created_at.is_some() {
            state.updated_at.clone_from(&tail_entry.created_at);
        }
        if state.started_at.is_none() {
            state.started_at.clone_from(&tail_entry.created_at);
        }
    }

    let status =
        classify_child_tail_status(tail.as_ref(), state.last_planner_was_finish).to_owned();
    let ended_on_send_message_ack = state.last_planner_had_send_message
        && tail.as_ref().is_some_and(|entry| entry.kind == "GENERIC");
    let updated_secs = state
        .updated_at
        .as_deref()
        .and_then(parse_rfc3339_epoch_secs);
    let summary = state.send_message_summary.or(state.last_planner_content);
    Some(ChildAnalysis {
        status,
        started_at: state.started_at,
        updated_at: state.updated_at,
        updated_secs,
        file_mtime_secs: meta.file_mtime_secs,
        has_active_bg_task: !state.active_bg_tasks.is_empty(),
        ended_on_send_message_ack,
        latest_step: state
            .latest_step
            .or(Some(state.entry_count.saturating_sub(1))),
        latest_tool: state.latest_tool,
        summary,
    })
}

fn is_interesting_child_generic(line: &str) -> bool {
    line.contains("Tool is running as a background task with task id:")
        || line.contains("\"status\":\"RUNNING\"")
        || line.contains("\"status\": \"RUNNING\"")
        || line.contains(" cancelled.")
        || line.contains(" canceled.")
}

fn classify_child_tail_status(
    tail: Option<&RawEntry>,
    last_planner_was_finish: bool,
) -> &'static str {
    let Some(entry) = tail else {
        return "running";
    };
    match entry.kind.as_str() {
        "PLANNER_RESPONSE" => match entry.status.as_deref() {
            Some("RUNNING") => "running",
            Some("ERROR") => "error",
            Some("CANCELED") => "done",
            _ if entry.tool_calls.is_empty() => "done",
            _ => "running",
        },
        "GENERIC" => {
            if entry.status.as_deref() == Some("CANCELED")
                || last_planner_was_finish
                || entry
                    .content
                    .as_deref()
                    .is_some_and(is_finish_generic_content)
            {
                "done"
            } else {
                "running"
            }
        }
        _ => match entry.status.as_deref() {
            Some("ERROR") => "error",
            Some("CANCELED") => "done",
            _ => "running",
        },
    }
}

fn fallback_subagent_preview(subagents: &[SubagentSummary]) -> Option<String> {
    let running = subagents.iter().find(|s| s.status == "running")?;
    let label = if running.role.is_empty() {
        "subagent"
    } else {
        running.role.as_str()
    };
    let text = match running.latest_tool.as_deref() {
        Some(tool) => format!("{label}: {tool}"),
        None => format!("{label}: running"),
    };
    Some(truncate_chars(&text, MAX_PREVIEW_CHARS))
}

fn is_generic_line(line: &str) -> bool {
    line.contains("\"type\":\"GENERIC\"") || line.contains("\"type\": \"GENERIC\"")
}

fn is_checkpoint_line(line: &str) -> bool {
    line.contains("\"type\":\"CHECKPOINT\"") || line.contains("\"type\": \"CHECKPOINT\"")
}

fn strip_generic_headers(content: &str) -> &str {
    let mut rest = content.trim_start_matches(['\r', '\n']);
    while let Some(line_end) = rest.find('\n') {
        let line = rest[..line_end].trim_end_matches('\r');
        if line.starts_with("Created At: ") || line.starts_with("Completed At: ") {
            rest = &rest[line_end + 1..];
        } else {
            break;
        }
    }
    rest.trim_start_matches(['\r', '\n'])
}

fn is_finish_generic_content(content: &str) -> bool {
    strip_generic_headers(content).starts_with("Task is complete.")
}

fn extract_subagent_conversation_id(content: &str) -> Option<String> {
    let body = strip_generic_headers(content);
    let after_marker = body.strip_prefix("Created the following subagent:")?;
    let json_part = after_marker.trim_start();
    if !json_part.starts_with('{') {
        return None;
    }
    let mut deserializer = serde_json::Deserializer::from_str(json_part).into_iter::<Value>();
    let obj = deserializer.next()?.ok()?;
    let id = obj["conversationId"].as_str()?;
    is_valid_conversation_id(id).then(|| id.to_owned())
}

fn is_valid_task_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 192
        && id.contains('/')
        && id.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'/'
        })
}

fn extract_background_task_id(content: &str) -> Option<String> {
    let body = strip_generic_headers(content);
    let rest = body.strip_prefix("Tool is running as a background task with task id:")?;
    let line = rest.lines().next()?.trim();
    is_valid_task_id(line).then(|| line.to_owned())
}

fn extract_canceled_task_id(content: &str) -> Option<String> {
    let body = strip_generic_headers(content);
    let rest = body.strip_prefix("Task \"")?;
    let end = rest.find('"')?;
    let task_id = &rest[..end];
    let tail = &rest[end + 1..];
    ((tail.starts_with(" cancelled.") || tail.starts_with(" canceled."))
        && is_valid_task_id(task_id))
    .then(|| task_id.to_owned())
}

fn extract_system_subagent_error(body: &str) -> Option<String> {
    if !body.contains("subagent") {
        return None;
    }
    let indicates_stop = body.contains("encountered an error")
        || body.contains("stopped")
        || body.contains("failed")
        || body.contains("terminated")
        || body.contains("killed")
        || body.contains("exited");
    if !indicates_stop {
        return None;
    }
    let marker = "with id \"";
    let start = body.find(marker)? + marker.len();
    let rest = &body[start..];
    let end = rest.find('"')?;
    let id = &rest[..end];
    is_valid_conversation_id(id).then(|| id.to_owned())
}

fn parse_system_message_raw(content: &str) -> Option<(String, Option<String>, String)> {
    let start = content.find("[Message] ")?;
    let rest = &content[start + "[Message] ".len()..];
    let body_marker = " content=";
    let body_idx = rest.find(body_marker)?;
    let header = &rest[..body_idx];
    let mut body = &rest[body_idx + body_marker.len()..];
    if let Some(end_tag) = body.find("</SYSTEM_MESSAGE>") {
        body = &body[..end_tag];
    }
    let mut sender = None;
    let mut timestamp = None;
    for token in header.split_whitespace() {
        if let Some(value) = token.strip_prefix("sender=") {
            sender = Some(value.to_owned());
        } else if let Some(value) = token.strip_prefix("timestamp=") {
            timestamp = Some(value.to_owned());
        }
    }
    let sender =
        sender.filter(|s| s == "system" || is_valid_conversation_id(s) || is_valid_task_id(s))?;
    Some((sender, timestamp, body.trim().to_owned()))
}

fn strip_trailing_block<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let trimmed = text.trim_end();
    let before_close = trimmed.strip_suffix(close)?;
    let open_idx = before_close.rfind(open)?;
    Some(before_close[..open_idx].trim_end())
}

fn strip_leading_block<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let trimmed = text.trim_start();
    let after_open = trimmed.strip_prefix(open)?;
    let close_idx = after_open.find(close)?;
    Some(after_open[close_idx + close.len()..].trim_start())
}

fn is_harness_system_message(text: &str) -> bool {
    text.ends_with("</SYSTEM_MESSAGE>")
        && (text.starts_with("<SYSTEM_MESSAGE>")
            || text.starts_with("The following is a <SYSTEM_MESSAGE>"))
}

fn strip_user_request_tags(content: &str) -> String {
    let mut rest = content.trim();
    while let Some(stripped) =
        strip_trailing_block(rest, "<USER_SETTINGS_CHANGE>", "</USER_SETTINGS_CHANGE>").or_else(
            || strip_trailing_block(rest, "<ADDITIONAL_METADATA>", "</ADDITIONAL_METADATA>"),
        )
    {
        rest = stripped;
    }
    while let Some(stripped) = strip_leading_block(rest, "<CONTEXT_SUMMARY>", "</CONTEXT_SUMMARY>")
    {
        rest = stripped;
    }
    if let Some(inner) = rest
        .strip_prefix("<USER_REQUEST>")
        .and_then(|s| s.strip_suffix("</USER_REQUEST>"))
    {
        return inner.trim().to_owned();
    }
    if is_harness_system_message(rest) {
        return String::new();
    }
    rest.trim().to_owned()
}

fn unquote_agy_arg(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    if raw.starts_with('"')
        && raw.ends_with('"')
        && raw.len() >= 2
        && let Ok(unwrapped) = serde_json::from_str::<String>(raw)
    {
        return Some(unwrapped);
    }
    Some(raw.to_owned())
}

fn parse_tool_call_summaries(value: &Value) -> Vec<ToolCallSummary> {
    let Some(array) = value.as_array() else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?;
            Some(summarize_tool_call(name, &item["args"]))
        })
        .collect()
}

fn summarize_raw_tool_calls(calls: &[RawToolCall]) -> Vec<ToolCallSummary> {
    calls
        .iter()
        .filter(|c| !c.name.is_empty())
        .map(|c| summarize_tool_call(&c.name, &c.args))
        .collect()
}

fn summarize_tool_call(name: &str, args: &Value) -> ToolCallSummary {
    let detail = match name {
        "invoke_subagent" => {
            unquote_agy_arg(&args["Role"]).or_else(|| unquote_agy_arg(&args["TypeName"]))
        }
        "run_command" => {
            unquote_agy_arg(&args["toolSummary"]).or_else(|| unquote_agy_arg(&args["CommandLine"]))
        }
        "read_file" | "write_file" | "edit_file" => unquote_agy_arg(&args["Path"]).map(|p| {
            let basename = Path::new(&p)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned);
            basename.unwrap_or(p)
        }),
        "call_mcp_tool" => {
            match (
                unquote_agy_arg(&args["ServerName"]),
                unquote_agy_arg(&args["ToolName"]),
            ) {
                (Some(server), Some(tool)) => Some(format!("{server}/{tool}")),
                (_, Some(tool)) => Some(tool),
                _ => None,
            }
        }
        "send_message" => unquote_agy_arg(&args["Recipient"]).map(|r| truncate_chars(&r, 8)),
        "manage_subagents" => unquote_agy_arg(&args["Action"]),
        "search_web" => unquote_agy_arg(&args["query"]),
        _ => None,
    };
    let summary = detail
        .map(|text| collapse_preview(&text, MAX_TOOL_SUMMARY_CHARS))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| name.to_owned());
    ToolCallSummary {
        name: name.to_owned(),
        summary,
    }
}

fn format_single_tool(call: &ToolCallSummary) -> String {
    if call.summary == call.name {
        call.name.clone()
    } else {
        format!("{}: {}", call.name, call.summary)
    }
}

fn format_tool_calls_text(calls: &[ToolCallSummary]) -> String {
    let parts: Vec<String> = calls.iter().map(format_single_tool).collect();
    format!("[tool] {}", parts.join(", "))
}

fn first_line_preview(text: &str, max_chars: usize) -> Option<String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != "---")?;
    Some(truncate_chars(line, max_chars))
}

fn collapse_preview(text: &str, max_chars: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&single, max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn sample_agent(session: Option<AgentSession>, status: &str) -> Agent {
        Agent {
            pane_id: "w1:p2".into(),
            name: "agy".into(),
            workspace: "w1".into(),
            workspace_id: "w1".into(),
            tab_id: "w1:t1".into(),
            cwd: "/work".into(),
            harness: "agy".into(),
            status: status.into(),
            herdr_status: status.into(),
            session_id: "opaque-session".into(),
            conversation: if session.is_some() {
                Source::Native
            } else {
                Source::Terminal
            },
            terminal_id: "term-1".into(),
            agent_session: session,
            subagents: Vec::new(),
            preview: None,
            tasks: None,
        }
    }

    fn agy_session(id: &str) -> AgentSession {
        AgentSession {
            source: "herdr:antigravity_cli".into(),
            agent: "agy".into(),
            kind: "id".into(),
            value: id.into(),
        }
    }

    fn write_transcript(home: &Path, id: &str, lines: &[Value]) -> PathBuf {
        use std::fmt::Write as _;
        let path = home
            .join(".gemini/antigravity-cli/brain")
            .join(id)
            .join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(path.parent().expect("parent")).expect("create transcript dir");
        let mut body = String::new();
        for line in lines {
            let _ = writeln!(body, "{line}");
        }
        fs::write(&path, body).expect("write transcript");
        path
    }

    #[test]
    fn synthesize_status_respects_priority_order() {
        assert_eq!(
            synthesize_status("blocked", true, true),
            "blocked",
            "blocked beats subagent_running and parent_working"
        );
        assert_eq!(
            synthesize_status("blocked", false, true),
            "blocked",
            "blocked beats parent_working"
        );
        assert_eq!(
            synthesize_status("blocked", false, false),
            "blocked",
            "blocked stays blocked"
        );
        assert_eq!(
            synthesize_status("idle", true, false),
            "subagent_running",
            "running child beats idle"
        );
        assert_eq!(
            synthesize_status("done", true, true),
            "subagent_running",
            "running child beats done and parent_working"
        );
        assert_eq!(
            synthesize_status("working", true, false),
            "subagent_running",
            "running child beats working"
        );
        assert_eq!(
            synthesize_status("unknown", true, false),
            "subagent_running",
            "running child beats unknown"
        );
        assert_eq!(
            synthesize_status("idle", false, true),
            "working",
            "parent working overrides Herdr idle"
        );
        assert_eq!(
            synthesize_status("done", false, true),
            "working",
            "parent working overrides Herdr done"
        );
        assert_eq!(
            synthesize_status("unknown", false, true),
            "working",
            "parent working overrides Herdr unknown"
        );
        assert_eq!(
            synthesize_status("working", false, false),
            "working",
            "working preserved"
        );
        assert_eq!(
            synthesize_status("done", false, false),
            "done",
            "done preserved"
        );
        assert_eq!(
            synthesize_status("idle", false, false),
            "idle",
            "idle preserved"
        );
        assert_eq!(
            synthesize_status("unknown", false, false),
            "unknown",
            "unknown preserved"
        );
    }

    #[test]
    fn rfc3339_timestamp_parses_utc_and_offsets() {
        assert_eq!(
            parse_rfc3339_epoch_secs("1970-01-01T00:00:00Z"),
            Some(0),
            "unix epoch"
        );
        assert_eq!(
            parse_rfc3339_epoch_secs("2026-12-06T06:06:54Z"),
            parse_rfc3339_epoch_secs("2026-12-06T15:06:54+09:00"),
            "JST offset matches UTC"
        );
        assert_eq!(
            parse_rfc3339_epoch_secs("2026-12-06T06:06:54.123456Z"),
            parse_rfc3339_epoch_secs("2026-12-06T06:06:54Z"),
            "fractional seconds ignored"
        );
        assert!(
            parse_rfc3339_epoch_secs("not-a-timestamp").is_none(),
            "rejects invalid timestamp"
        );
    }

    #[test]
    fn parse_conversation_message_handles_user_assistant_and_tool_calls() {
        let user = json!({
            "step_index": 0,
            "type": "USER_INPUT",
            "status": "DONE",
            "created_at": "2026-12-06T06:00:00Z",
            "content": "<USER_REQUEST>\nタスクを進めて\n</USER_REQUEST>"
        });
        let msg = parse_conversation_message(&user, 0).expect("user message");
        assert_eq!(msg.role, "user", "user role");
        assert_eq!(msg.text, "タスクを進めて", "stripped user text");
        assert_eq!(
            msg.timestamp.as_deref(),
            Some("2026-12-06T06:00:00Z"),
            "timestamp"
        );
        assert!(msg.tool_calls.is_empty(), "user has no tool calls");

        let tool_only = json!({
            "step_index": 1,
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-12-06T06:00:05Z",
            "thinking": "internal thoughts must stay hidden",
            "tool_calls": [
                {"name": "read_file", "args": {"Path": "\"/repo/src/daemon.rs\""}},
                {"name": "run_command", "args": {"CommandLine": "\"cargo test\"", "toolSummary": "\"Unit tests\""}}
            ]
        });
        let msg = parse_conversation_message(&tool_only, 42).expect("tool summary message");
        assert_eq!(msg.role, "assistant", "assistant role");
        assert_eq!(msg.tool_calls.len(), 2, "two tool calls");
        assert_eq!(msg.tool_calls[0].name, "read_file", "first tool name");
        assert!(
            msg.tool_calls[0].summary.contains("daemon.rs"),
            "basename summary"
        );
        assert_eq!(msg.tool_calls[1].name, "run_command", "second tool name");
        assert!(
            msg.tool_calls[1].summary.contains("Unit tests"),
            "toolSummary used"
        );
        assert!(!msg.text.contains("internal thoughts"), "thinking excluded");
        assert!(!msg.text.is_empty(), "fallback tool summary text present");

        let reply = json!({
            "step_index": 2,
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-12-06T06:01:00Z",
            "thinking": "hidden",
            "content": "完了しました。"
        });
        let msg = parse_conversation_message(&reply, 100).expect("assistant reply");
        assert_eq!(msg.role, "assistant", "reply role");
        assert_eq!(msg.text, "完了しました。", "reply content");

        let generic =
            json!({"step_index": 3, "type": "GENERIC", "status": "DONE", "content": "raw stdout"});
        assert!(
            parse_conversation_message(&generic, 200).is_none(),
            "generic skipped"
        );

        let thinking_only = json!({"step_index": 4, "type": "PLANNER_RESPONSE", "status": "DONE", "thinking": "only thought"});
        assert!(
            parse_conversation_message(&thinking_only, 300).is_none(),
            "thinking-only skipped"
        );
    }

    fn seed_parent_transcript(home: &Path, parent_id: &str, child_running: &str, child_done: &str) {
        write_transcript(
            home,
            parent_id,
            &[
                json!({
                    "step_index": 0,
                    "type": "USER_INPUT",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:00Z",
                    "content": "<USER_REQUEST>\n2件のタスクを進めて\n</USER_REQUEST>"
                }),
                json!({
                    "step_index": 1,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:00Z",
                    "tool_calls": [
                        {"name": "update_steps", "args": {"steps": "[]"}},
                        {"name": "invoke_subagent", "args": {
                            "Role": "\"Task Implementer A\"",
                            "Prompt": "\"タスクAを実装して\"",
                            "TypeName": "\"self\"",
                            "Model": "\"inherit\""
                        }},
                        {"name": "invoke_subagent", "args": {
                            "Role": "\"Task Implementer B\"",
                            "Prompt": "\"タスクBを実装して\"",
                            "TypeName": "\"self\""
                        }}
                    ]
                }),
                json!({
                    "step_index": 2,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:01Z",
                    "content": "OK"
                }),
                json!({
                    "step_index": 3,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:02Z",
                    "content": format!("Created At: 2026-12-06T15:01:02+09:00\nCreated the following subagent:\n{{\n  \"conversationId\": \"{child_running}\"\n}}\nThe subagent will send you a message when done.")
                }),
                json!({
                    "step_index": 4,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:03Z",
                    "content": format!("Created the following subagent:\n{{\n  \"conversationId\": \"{child_done}\"\n}}")
                }),
                json!({
                    "step_index": 5,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:05Z",
                    "content": "2件のサブエージェントを起動しました。\n詳細ログは後でまとめます。"
                }),
            ],
        );
    }

    fn seed_parent_and_children(
        home: &Path,
        parent_id: &str,
        child_running: &str,
        child_done: &str,
    ) {
        seed_parent_transcript(home, parent_id, child_running, child_done);
        write_transcript(
            home,
            child_running,
            &[
                json!({
                    "step_index": 0,
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:02Z",
                    "content": "task A"
                }),
                json!({
                    "step_index": 12,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:02:00Z",
                    "tool_calls": [
                        {"name": "run_command", "args": {"toolSummary": "\"Cargo test\""}}
                    ]
                }),
            ],
        );

        write_transcript(
            home,
            child_done,
            &[
                json!({
                    "step_index": 0,
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:03Z",
                    "content": "task B"
                }),
                json!({
                    "step_index": 8,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:02:30Z",
                    "tool_calls": [
                        {"name": "send_message", "args": {
                            "Recipient": "\"parent-conv-1\"",
                            "Message": "\"タスクB完了しました。commit abc1234\""
                        }}
                    ]
                }),
                json!({
                    "step_index": 9,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:02:31Z",
                    "content": "Message sent"
                }),
                json!({
                    "step_index": 10,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:02:32Z",
                    "content": "Reported to parent."
                }),
            ],
        );
    }

    #[test]
    fn enrich_agent_aggregates_running_and_completed_subagents_and_synthesizes_status() {
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "parent-conv-1";
        let child_running = "child-running-1";
        let child_done = "child-done-2";
        seed_parent_and_children(home.path(), parent_id, child_running, child_done);

        let now = parse_rfc3339_epoch_secs("2026-12-06T06:03:00Z").expect("now");
        let mut agent = sample_agent(Some(agy_session(parent_id)), "done");
        enrich_agent(&mut agent, home.path(), now);

        assert_eq!(agent.herdr_status, "done", "raw Herdr status preserved");
        assert_eq!(
            agent.status, "subagent_running",
            "running child overrides Herdr done/idle"
        );
        assert_eq!(
            agent.preview.as_deref(),
            Some("2件のサブエージェントを起動しました。"),
            "first line of latest assistant reply"
        );
        assert_eq!(agent.subagents.len(), 2, "both children extracted");

        let running = &agent.subagents[0];
        assert_eq!(running.conversation_id, child_running, "child 1 id");
        assert_eq!(running.role, "Task Implementer A", "child 1 role");
        assert_eq!(running.prompt, "タスクAを実装して", "child 1 prompt");
        assert_eq!(running.status, "running", "child 1 running");
        assert_eq!(running.latest_step, Some(12), "child 1 step");
        assert_eq!(
            running.latest_tool.as_deref(),
            Some("run_command: Cargo test"),
            "child 1 latest tool"
        );
        assert_eq!(running.elapsed_secs, Some(120), "child 1 elapsed secs");
        assert!(
            running.summary.is_none(),
            "running child has no completion summary"
        );

        let finished = &agent.subagents[1];
        assert_eq!(finished.conversation_id, child_done, "child 2 id");
        assert_eq!(finished.role, "Task Implementer B", "child 2 role");
        assert_eq!(finished.status, "done", "child 2 done");
        assert_eq!(finished.latest_step, Some(10), "child 2 step");
        assert_eq!(finished.elapsed_secs, Some(92), "child 2 elapsed secs");
        assert_eq!(
            finished.summary.as_deref(),
            Some("タスクB完了しました。commit abc1234"),
            "child 2 completion summary from send_message"
        );

        let mut blocked = sample_agent(Some(agy_session(parent_id)), "blocked");
        enrich_agent(&mut blocked, home.path(), now);
        assert_eq!(blocked.status, "blocked", "blocked beats subagent_running");
        assert_eq!(blocked.herdr_status, "blocked", "raw status stays blocked");
    }

    #[test]
    fn enrich_agent_handles_missing_session_or_transcript_gracefully() {
        let home = tempfile::tempdir().expect("temp home");
        let mut no_session = sample_agent(None, "idle");
        enrich_agent(&mut no_session, home.path(), 1_700_000_000);
        assert_eq!(no_session.status, "idle", "no session keeps raw status");
        assert!(no_session.subagents.is_empty(), "no subagents");
        assert!(no_session.preview.is_none(), "no preview");

        let mut missing_file = sample_agent(Some(agy_session("missing-uuid")), "done");
        enrich_agent(&mut missing_file, home.path(), 1_700_000_000);
        assert_eq!(
            missing_file.status, "done",
            "missing transcript keeps raw status"
        );
        assert_eq!(
            missing_file.conversation,
            Source::Terminal,
            "falls back to terminal"
        );
        assert!(
            missing_file.subagents.is_empty(),
            "no subagents on missing file"
        );
        assert!(missing_file.preview.is_none(), "no preview on missing file");

        let mut traversal = sample_agent(Some(agy_session("../../etc/passwd")), "idle");
        enrich_agent(&mut traversal, home.path(), 1_700_000_000);
        assert_eq!(traversal.status, "idle", "traversal rejected cleanly");
        assert_eq!(
            traversal.conversation,
            Source::Terminal,
            "falls back to terminal"
        );
        assert!(traversal.subagents.is_empty(), "no subagents on traversal");
    }

    #[test]
    fn manage_subagents_kill_marks_child_done() {
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "parent-kill";
        let child_id = "child-killed";
        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:00Z",
                    "tool_calls": [
                        {"name": "invoke_subagent", "args": {"Role": "\"Worker\"", "Prompt": "\"work\""}}
                    ]
                }),
                json!({
                    "step_index": 1,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:01Z",
                    "content": format!("Created the following subagent:\n{{\"conversationId\": \"{child_id}\"}}")
                }),
                json!({
                    "step_index": 2,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:10Z",
                    "tool_calls": [
                        {"name": "manage_subagents", "args": {"Action": "\"kill\"", "ConversationIds": format!("[\"{child_id}\"]")}}
                    ]
                }),
                json!({
                    "step_index": 3,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:12Z",
                    "content": "Stopped the subagent."
                }),
            ],
        );
        write_transcript(
            home.path(),
            child_id,
            &[json!({
                "step_index": 0,
                "type": "SYSTEM_MESSAGE",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:01Z",
                "content": "work"
            })],
        );
        let now = parse_rfc3339_epoch_secs("2026-12-06T06:00:20Z").expect("now");
        let mut agent = sample_agent(Some(agy_session(parent_id)), "idle");
        enrich_agent(&mut agent, home.path(), now);
        assert_eq!(
            agent.status, "idle",
            "killed child no longer holds subagent_running once parent turn finishes"
        );
        assert_eq!(
            agent.subagents[0].status, "done",
            "killed child marked done"
        );
    }

    #[test]
    fn strip_user_request_tags_removes_outer_metadata_context_summary_and_settings() {
        let with_metadata = "<USER_REQUEST>\nタスクを進めて\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-06T13:45:23+09:00.\n</ADDITIONAL_METADATA>";
        assert_eq!(
            strip_user_request_tags(with_metadata),
            "タスクを進めて",
            "strips trailing ADDITIONAL_METADATA and outer USER_REQUEST"
        );

        let with_settings = "<USER_REQUEST>\n一覧を出して\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-06T13:45:23+09:00.\n<PLAN>plan body</PLAN>\n</ADDITIONAL_METADATA>\n<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection`.\n</USER_SETTINGS_CHANGE>";
        assert_eq!(
            strip_user_request_tags(with_settings),
            "一覧を出して",
            "strips trailing USER_SETTINGS_CHANGE and ADDITIONAL_METADATA"
        );

        let with_context_summary = "<CONTEXT_SUMMARY>\n要約テキスト\n</CONTEXT_SUMMARY><USER_REQUEST>\n続きをお願いします\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-06T15:03:36+09:00.\n</ADDITIONAL_METADATA>";
        assert_eq!(
            strip_user_request_tags(with_context_summary),
            "続きをお願いします",
            "strips leading CONTEXT_SUMMARY and trailing ADDITIONAL_METADATA"
        );

        let with_context_summary_newline = "<CONTEXT_SUMMARY>\n要約に<USER_REQUEST>の話が出る\n</CONTEXT_SUMMARY>\n<USER_REQUEST>\n確認して\n</USER_REQUEST>";
        assert_eq!(
            strip_user_request_tags(with_context_summary_newline),
            "確認して",
            "strips leading CONTEXT_SUMMARY separated by newline even if summary mentions tags"
        );
    }

    #[test]
    fn strip_user_request_tags_preserves_inner_quoted_tags() {
        let quoted_block = concat!(
            "<USER_REQUEST>\n",
            "```\n",
            "<USER_REQUEST>\n",
            "/compact\n",
            "</USER_REQUEST>\n",
            "<ADDITIONAL_METADATA>\n",
            "The current local time is: 2026-12-06T21:36:14+09:00.\n",
            "</ADDITIONAL_METADATA>\n",
            "```\n\n",
            "こんな風にタグが表示されるのって意図通りの仕様ですか？/compact\n",
            "</USER_REQUEST>\n",
            "<ADDITIONAL_METADATA>\n",
            "The current local time is: 2026-12-06T21:36:55+09:00.\n",
            "</ADDITIONAL_METADATA>"
        );
        let expected_block = concat!(
            "```\n",
            "<USER_REQUEST>\n",
            "/compact\n",
            "</USER_REQUEST>\n",
            "<ADDITIONAL_METADATA>\n",
            "The current local time is: 2026-12-06T21:36:14+09:00.\n",
            "</ADDITIONAL_METADATA>\n",
            "```\n\n",
            "こんな風にタグが表示されるのって意図通りの仕様ですか？/compact"
        );
        assert_eq!(
            strip_user_request_tags(quoted_block),
            expected_block,
            "inner fenced USER_REQUEST and ADDITIONAL_METADATA stay intact"
        );

        let only_quoted_request = "<USER_REQUEST>\n<USER_REQUEST>quoted</USER_REQUEST>\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>";
        assert_eq!(
            strip_user_request_tags(only_quoted_request),
            "<USER_REQUEST>quoted</USER_REQUEST>",
            "strips only one outermost USER_REQUEST pair"
        );

        let trailing_quoted_metadata = "<USER_REQUEST>\n末尾引用:\n<ADDITIONAL_METADATA>inner</ADDITIONAL_METADATA>\n</USER_REQUEST>";
        assert_eq!(
            strip_user_request_tags(trailing_quoted_metadata),
            "末尾引用:\n<ADDITIONAL_METADATA>inner</ADDITIONAL_METADATA>",
            "inner ADDITIONAL_METADATA before closing USER_REQUEST stays intact"
        );

        let quoted_system_message = "<USER_REQUEST>\nThe following is a <SYSTEM_MESSAGE> not actually sent by the user.\n<SYSTEM_MESSAGE>demo</SYSTEM_MESSAGE>\n</USER_REQUEST>";
        assert_eq!(
            strip_user_request_tags(quoted_system_message),
            "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n<SYSTEM_MESSAGE>demo</SYSTEM_MESSAGE>",
            "user quoting SYSTEM_MESSAGE inside USER_REQUEST is preserved"
        );
    }

    #[test]
    fn system_message_user_input_is_excluded_without_breaking_subagent_detection() {
        use std::io::Write as _;
        let sys_user_input = json!({
            "step_index": 5,
            "type": "USER_INPUT",
            "status": "DONE",
            "created_at": "2026-12-06T12:00:00Z",
            "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-06T12:00:00Z sender=child-1 priority=MESSAGE_PRIORITY_HIGH content=`完了しました`\n</SYSTEM_MESSAGE>"
        });
        assert!(parse_conversation_message(&sys_user_input, 50).is_none());

        let bare_sys_user_input = json!({
            "step_index": 6,
            "type": "USER_INPUT",
            "status": "DONE",
            "created_at": "2026-12-06T12:00:01Z",
            "content": "<SYSTEM_MESSAGE>\nbackground task completed\n</SYSTEM_MESSAGE>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-06T21:00:01+09:00.\n</ADDITIONAL_METADATA>"
        });
        assert!(parse_conversation_message(&bare_sys_user_input, 60).is_none());

        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "parent-sys-msg";
        let child_id = "child-sys-done";
        let path = write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0, "type": "USER_INPUT", "status": "DONE",
                    "created_at": "2026-12-06T06:00:00Z",
                    "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\nnoise\n</SYSTEM_MESSAGE>"
                }),
                json!({
                    "step_index": 1, "type": "USER_INPUT", "status": "DONE",
                    "created_at": "2026-12-06T06:00:01Z",
                    "content": "<USER_REQUEST>\n本来のユーザー発言\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-06T15:00:01+09:00.\n</ADDITIONAL_METADATA>"
                }),
                json!({
                    "step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:00:02Z",
                    "tool_calls": [{"name": "invoke_subagent", "args": {"Role": "\"Worker\"", "Prompt": "\"work\""}}]
                }),
                json!({
                    "step_index": 3, "type": "GENERIC", "status": "DONE",
                    "created_at": "2026-12-06T06:00:03Z",
                    "content": format!("Created the following subagent:\n{{\"conversationId\": \"{child_id}\"}}")
                }),
                json!({
                    "step_index": 4, "type": "SYSTEM_MESSAGE", "status": "DONE",
                    "created_at": "2026-12-06T06:00:10Z",
                    "content": format!("The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-06T06:00:10Z sender={child_id} priority=MESSAGE_PRIORITY_HIGH content=サブエージェント完了報告\n</SYSTEM_MESSAGE>")
                }),
            ],
        );
        let now = parse_rfc3339_epoch_secs("2026-12-06T06:00:20Z").expect("now");
        let mut agent = sample_agent(Some(agy_session(parent_id)), "done");
        enrich_agent(&mut agent, home.path(), now);
        assert_eq!(agent.preview.as_deref(), Some("本来のユーザー発言"));
        assert_eq!(agent.status, "working");
        assert_eq!(agent.subagents.len(), 1);
        assert_eq!(agent.subagents[0].status, "done");
        assert_eq!(
            agent.subagents[0].summary.as_deref(),
            Some("サブエージェント完了報告")
        );

        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open parent");
        writeln!(
            file,
            "{}",
            json!({
                "step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-06T06:00:15Z",
                "content": "完了報告を確認しました。"
            })
        )
        .expect("append final response");
        let mut settled = sample_agent(Some(agy_session(parent_id)), "done");
        enrich_agent(&mut settled, home.path(), now);
        assert_eq!(settled.status, "done");
    }

    #[test]
    fn parent_mid_turn_and_background_task_override_herdr_idle_and_done() {
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "parent-bg-work";
        let now = parse_rfc3339_epoch_secs("2026-12-06T06:05:00Z").expect("now");

        // Mid-turn PLANNER_RESPONSE calling a tool -> working even when Herdr says idle.
        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0, "type": "USER_INPUT", "status": "DONE",
                    "created_at": "2026-12-06T06:04:00Z",
                    "content": "<USER_REQUEST>\nビルドして\n</USER_REQUEST>"
                }),
                json!({
                    "step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:30Z",
                    "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"cargo test\""}}]
                }),
            ],
        );
        let mut agent = sample_agent(Some(agy_session(parent_id)), "idle");
        enrich_agent(&mut agent, home.path(), now);
        assert_eq!(agent.status, "working");

        // Background task started + interim tool-less PLANNER_RESPONSE -> still working.
        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:00Z",
                    "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"cargo test\"", "IsDaemon": false}}]
                }),
                json!({
                    "step_index": 1, "type": "GENERIC", "status": "RUNNING",
                    "created_at": "2026-12-06T06:04:05Z",
                    "content": format!("Created At: 2026-12-06T15:04:05+09:00\nTool is running as a background task with task id: {parent_id}/task-1\nTask Description: cargo test")
                }),
                json!({
                    "step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:10Z",
                    "content": "バックグラウンドでテストを実行中です。"
                }),
            ],
        );
        let mut bg_agent = sample_agent(Some(agy_session(parent_id)), "done");
        enrich_agent(&mut bg_agent, home.path(), now);
        assert_eq!(bg_agent.status, "working");

        // Background task finished + final reply -> settles back to idle.
        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:00Z",
                    "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"cargo test\""}}]
                }),
                json!({
                    "step_index": 1, "type": "GENERIC", "status": "RUNNING",
                    "created_at": "2026-12-06T06:04:05Z",
                    "content": format!("Created At: 2026-12-06T15:04:05+09:00\nTool is running as a background task with task id: {parent_id}/task-1\nTask Description: cargo test")
                }),
                json!({
                    "step_index": 2, "type": "SYSTEM_MESSAGE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:40Z",
                    "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-06T06:04:40Z sender={parent_id}/task-1 priority=MESSAGE_PRIORITY_HIGH content=Task id \"{parent_id}/task-1\" finished with result:\nCommand exited with code 0.\n</SYSTEM_MESSAGE>")
                }),
                json!({
                    "step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:45Z",
                    "content": "テストが完了しました。"
                }),
            ],
        );
        let mut done_agent = sample_agent(Some(agy_session(parent_id)), "idle");
        enrich_agent(&mut done_agent, home.path(), now);
        assert_eq!(done_agent.status, "idle");
    }

    #[test]
    fn daemon_background_task_and_checkpoint_do_not_hold_working_status() {
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "parent-daemon-cp";
        let now = parse_rfc3339_epoch_secs("2026-12-06T06:05:00Z").expect("now");

        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:00Z",
                    "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"npm run dev\"", "IsDaemon": true}}]
                }),
                json!({
                    "step_index": 1, "type": "GENERIC", "status": "RUNNING",
                    "created_at": "2026-12-06T06:04:05Z",
                    "content": format!("Created At: 2026-12-06T15:04:05+09:00\nTool is running as a background task with task id: {parent_id}/task-1\nTask Description: npm run dev")
                }),
                json!({
                    "step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T06:04:10Z",
                    "content": "dev サーバーを起動しました。"
                }),
            ],
        );
        let mut daemon_agent = sample_agent(Some(agy_session(parent_id)), "idle");
        enrich_agent(&mut daemon_agent, home.path(), now);
        assert_eq!(daemon_agent.status, "idle");

        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0, "type": "USER_INPUT", "status": "DONE",
                    "created_at": "2026-12-06T06:04:50Z",
                    "content": "<USER_REQUEST>\n/compact\n</USER_REQUEST>"
                }),
                json!({
                    "step_index": 1, "type": "CHECKPOINT", "status": "DONE",
                    "created_at": "2026-12-06T06:04:51Z",
                    "content": "# Resuming from a compaction"
                }),
            ],
        );
        let mut compacted = sample_agent(Some(agy_session(parent_id)), "done");
        enrich_agent(&mut compacted, home.path(), now);
        assert_eq!(compacted.status, "done");
    }

    #[test]
    fn extract_subagent_ignores_metadata_list_output_and_self_conversation_id() {
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "a2153f3e-f217-49ed-8bce-20a954d751e7";
        let real_child = "323496a8-ee9e-450b-9128-f44349b20c92";
        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:00Z",
                    "tool_calls": [
                        {"name": "run_command", "args": {"CommandLine": "\"env\""}},
                        {"name": "manage_subagents", "args": {"Action": "\"list\""}},
                        {"name": "read_file", "args": {"Path": "\"/repo/src/agy.rs\""}}
                    ]
                }),
                // Real-world moca bug: ANTIGRAVITY_SOURCE_METADATA contains parent's own conversationId.
                json!({
                    "step_index": 1,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:01Z",
                    "content": format!("Created At: 2026-12-06T15:00:01+09:00\nCompleted At: 2026-12-06T15:00:02+09:00\nCommand exited with code 0.\n\nCommand output:\nANTIGRAVITY_SOURCE_METADATA={{\"conversationId\":\"{parent_id}\"}}")
                }),
                // Real-world voice-desk manage_subagents(list) output.
                json!({
                    "step_index": 2,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:02Z",
                    "content": "Created At: 2026-12-06T15:00:02+09:00\nYou have 1 active subagent(s):\n[{\"role\":\"Worker\",\"conversationId\":\"fake-from-list-1\"}]"
                }),
                // read_file quoting the marker string inside source code.
                json!({
                    "step_index": 3,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:03Z",
                    "content": "Showing lines 1-10 of 10\n1: Created the following subagent:\n2: {\"conversationId\": \"fake-from-read-1\"}"
                }),
                // Legitimate invoke_subagent call and response.
                json!({
                    "step_index": 4,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:04Z",
                    "tool_calls": [
                        {"name": "invoke_subagent", "args": {"Role": "\"Real Worker\"", "Prompt": "\"do real work\""}}
                    ]
                }),
                json!({
                    "step_index": 5,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:05Z",
                    "content": format!("Created At: 2026-12-06T15:00:05+09:00\nCompleted At: 2026-12-06T15:00:05+09:00\nCreated the following subagent:\n{{\n  \"conversationId\": \"{real_child}\"\n}}")
                }),
                json!({
                    "step_index": 6,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:06Z",
                    "content": "サブエージェントを起動しました。"
                }),
            ],
        );
        write_transcript(
            home.path(),
            real_child,
            &[json!({
                "step_index": 0,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:10Z",
                "content": "Done."
            })],
        );

        let now = parse_rfc3339_epoch_secs("2026-12-06T06:01:00Z").expect("now");
        let mut agent = sample_agent(Some(agy_session(parent_id)), "idle");
        enrich_agent(&mut agent, home.path(), now);

        assert_eq!(
            agent.subagents.len(),
            1,
            "only the real child is registered"
        );
        assert_eq!(agent.subagents[0].conversation_id, real_child);
        assert_eq!(agent.status, "idle", "no phantom running subagent");
    }

    fn seed_crashed_and_stale_children(
        home: &Path,
        parent_id: &str,
        crashed_child: &str,
        stale_child: &str,
        finish_child: &str,
    ) {
        write_transcript(
            home,
            parent_id,
            &[
                json!({
                    "step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T10:55:00Z",
                    "tool_calls": [
                        {"name": "invoke_subagent", "args": {"Role": "\"Crashed\"", "Prompt": "\"p1\""}},
                        {"name": "invoke_subagent", "args": {"Role": "\"Stale\"", "Prompt": "\"p2\""}},
                        {"name": "invoke_subagent", "args": {"Role": "\"Finished\"", "Prompt": "\"p3\""}}
                    ]
                }),
                json!({
                    "step_index": 1, "type": "GENERIC", "status": "DONE",
                    "created_at": "2026-12-06T10:55:01Z",
                    "content": format!("Created the following subagent:\n{{\"conversationId\": \"{crashed_child}\"}}")
                }),
                json!({
                    "step_index": 2, "type": "GENERIC", "status": "DONE",
                    "created_at": "2026-12-06T10:55:02Z",
                    "content": format!("Created the following subagent:\n{{\"conversationId\": \"{stale_child}\"}}")
                }),
                json!({
                    "step_index": 3, "type": "GENERIC", "status": "DONE",
                    "created_at": "2026-12-06T10:55:03Z",
                    "content": format!("Created the following subagent:\n{{\"conversationId\": \"{finish_child}\"}}")
                }),
                json!({
                    "step_index": 4, "type": "SYSTEM_MESSAGE", "status": "DONE",
                    "created_at": "2026-12-06T10:57:49Z",
                    "content": format!("The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-06T10:57:49Z sender=system priority=MESSAGE_PRIORITY_HIGH content=The subagent Task Implementer (self) with id \"{crashed_child}\" encountered an error and has either stopped or failed to start execution: NOT_FOUND (code 404)\n</SYSTEM_MESSAGE>")
                }),
                json!({
                    "step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T10:58:00Z",
                    "content": "完了しました。"
                }),
            ],
        );
        write_transcript(
            home,
            crashed_child,
            &[json!({
                "step_index": 50, "type": "GENERIC", "status": "DONE",
                "created_at": "2026-12-06T10:57:41Z",
                "content": "Command exited with code 0."
            })],
        );
        write_transcript(
            home,
            stale_child,
            &[json!({
                "step_index": 12, "type": "GENERIC", "status": "DONE",
                "created_at": "2026-12-06T10:56:00Z",
                "content": "Command exited with code 0."
            })],
        );
        write_transcript(
            home,
            finish_child,
            &[
                json!({
                    "step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
                    "created_at": "2026-12-06T10:55:10Z",
                    "tool_calls": [{"name": "finish", "args": {}}]
                }),
                json!({
                    "step_index": 2, "type": "GENERIC", "status": "DONE",
                    "created_at": "2026-12-06T10:55:11Z",
                    "content": "Created At: 2026-12-06T19:55:11+09:00\nCompleted At: 2026-12-06T19:55:11+09:00\nTask is complete. Summarize what you did."
                }),
            ],
        );
    }

    #[test]
    fn crashed_and_stale_child_subagents_never_stick_as_running() {
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "voice-desk-parent";
        seed_crashed_and_stale_children(
            home.path(),
            parent_id,
            "17a97e43-b128-4722-b41c-689bd256d761",
            "stale-child-9999",
            "finish-tool-child",
        );

        let shortly_after = parse_rfc3339_epoch_secs("2026-12-06T10:58:10Z").expect("ts");
        let mut agent_soon = sample_agent(Some(agy_session(parent_id)), "done");
        enrich_agent(&mut agent_soon, home.path(), shortly_after);
        assert_eq!(agent_soon.subagents[0].status, "error");
        assert_eq!(agent_soon.subagents[1].status, "running");
        assert_eq!(agent_soon.subagents[2].status, "done");

        let later = parse_rfc3339_epoch_secs("2026-12-06T12:00:00Z").expect("ts");
        let mut agent_later = sample_agent(Some(agy_session(parent_id)), "done");
        enrich_agent(&mut agent_later, home.path(), later);
        assert_eq!(agent_later.subagents[0].status, "error");
        assert_eq!(agent_later.subagents[1].status, "error");
        assert_eq!(agent_later.subagents[2].status, "done");
        assert_eq!(agent_later.status, "done");
    }

    #[test]
    fn enrich_agent_resolves_parent_when_herdr_reports_running_child_session() {
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "parent-live-1";
        let child_id = "child-live-1";
        write_transcript(
            home.path(),
            parent_id,
            &[
                json!({
                    "step_index": 0,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:00Z",
                    "tool_calls": [
                        {"name": "invoke_subagent", "args": {"Role": "\"Task Implementer\"", "Prompt": "\"fix bug\""}}
                    ]
                }),
                json!({
                    "step_index": 1,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:01Z",
                    "content": format!("Created the following subagent:\n{{\"conversationId\": \"{child_id}\"}}")
                }),
                json!({
                    "step_index": 2,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:02Z",
                    "content": "サブエージェントへ委譲しました。"
                }),
            ],
        );
        write_transcript(
            home.path(),
            child_id,
            &[
                json!({
                    "step_index": 0,
                    "type": "SYSTEM_MESSAGE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:00:01Z",
                    "content": format!("The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-06T06:00:01Z sender={parent_id} priority=MESSAGE_PRIORITY_HIGH content=fix bug\n</SYSTEM_MESSAGE>")
                }),
                json!({
                    "step_index": 5,
                    "type": "PLANNER_RESPONSE",
                    "status": "DONE",
                    "created_at": "2026-12-06T06:01:00Z",
                    "tool_calls": [
                        {"name": "run_command", "args": {"toolSummary": "\"Running tests\""}}
                    ]
                }),
            ],
        );

        let now = parse_rfc3339_epoch_secs("2026-12-06T06:01:30Z").expect("now");
        // Herdr reports the active child's conversation ID AND herdr_status="idle".
        let mut agent = sample_agent(Some(agy_session(child_id)), "idle");
        enrich_agent(&mut agent, home.path(), now);

        assert_eq!(
            agent.status, "subagent_running",
            "resolving parent turns Herdr child-session idle into subagent_running"
        );
        assert_eq!(agent.subagents.len(), 1, "parent subagents populated");
        assert_eq!(agent.subagents[0].conversation_id, child_id);
        assert_eq!(agent.subagents[0].status, "running");
        assert_eq!(
            agent.preview.as_deref(),
            Some("サブエージェントへ委譲しました。"),
            "parent preview preserved"
        );

        let watched = watched_transcript_paths(&agent, home.path());
        assert!(
            watched
                .iter()
                .any(|p| p.to_string_lossy().contains(parent_id)),
            "watches resolved parent transcript: {watched:?}"
        );
        assert!(
            watched
                .iter()
                .any(|p| p.to_string_lossy().contains(child_id)),
            "watches reported child transcript: {watched:?}"
        );
    }

    #[test]
    fn bloated_transcript_reads_tail_and_survives_oversized_and_invalid_lines() {
        use std::fmt::Write as _;
        let home = tempfile::tempdir().expect("temp home");
        let parent_id = "bloated-parent";
        let path = home
            .path()
            .join(".gemini/antigravity-cli/brain")
            .join(parent_id)
            .join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(path.parent().expect("parent")).expect("create dir");

        let mut content = String::new();
        for idx in 0..80 {
            let _ = writeln!(
                content,
                "{}",
                json!({
                    "step_index": idx,
                    "type": "GENERIC",
                    "status": "DONE",
                    "created_at": "2026-12-06T05:00:00Z",
                    "content": "x".repeat(200)
                })
            );
        }
        let _ = writeln!(
            content,
            "{{\"step_index\":81,\"type\":\"GENERIC\",\"content\":\"{}\"}}",
            "y".repeat(700)
        );
        content.push_str("{broken-json-line\n");
        let _ = writeln!(
            content,
            "{}",
            json!({
                "step_index": 82,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-06T06:04:50Z",
                "tool_calls": [
                    {"name": "run_command", "args": {"toolSummary": "\"Tail command\""}}
                ]
            })
        );
        fs::write(&path, content).expect("write bloated transcript");

        let analysis = parse_parent_transcript_with_limits(&path, Some(parent_id), 4096, 512)
            .expect("tail parsed");
        let now = parse_rfc3339_epoch_secs("2026-12-06T06:05:00Z").expect("now");
        assert!(
            parent_is_working(&analysis, now),
            "tail active tool call is still detected past max_bytes, oversized line, and invalid JSON"
        );
    }
}
