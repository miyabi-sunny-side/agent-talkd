//! In-process Herdr socket API modelling only the methods agent-talk calls.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

const VIEWPORT_ROWS: usize = 4;

type Subscribers = Arc<Mutex<Vec<mpsc::Sender<Value>>>>;

pub struct HerdrFixture {
    pub directory: tempfile::TempDir,
    state: Arc<Mutex<Value>>,
    subscribers: Subscribers,
}
impl HerdrFixture {
    pub fn new(row: &Value) -> Self {
        let directory = tempfile::tempdir().expect("create fixture directory");
        let listener =
            UnixListener::bind(directory.path().join("herdr.sock")).expect("bind fixture socket");
        let state = Arc::new(Mutex::new(json!({"row":row,"calls":[],"offset":0})));
        let subscribers: Subscribers = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&state);
        let shared_subs = Arc::clone(&subscribers);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = Arc::clone(&shared);
                let subs = Arc::clone(&shared_subs);
                thread::spawn(move || serve(stream, &state, &subs));
            }
        });
        Self {
            directory,
            state,
            subscribers,
        }
    }
    pub fn socket(&self) -> PathBuf {
        self.directory.path().join("herdr.sock")
    }
    pub fn update(&self, update: impl FnOnce(&mut Value)) {
        update(&mut self.state.lock().expect("fixture state lock"));
        self.notify_subscribers(&json!({"event":"pane.updated","data":{"type":"pane_updated"}}));
    }
    pub fn notify_subscribers(&self, event: &Value) {
        let mut subs = self.subscribers.lock().expect("fixture subscribers lock");
        subs.retain(|tx| tx.send(event.clone()).is_ok());
    }
    pub fn state(&self) -> Value {
        self.state.lock().expect("fixture state lock").clone()
    }
    pub fn calls(&self) -> Vec<Value> {
        self.state()["calls"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
    pub fn prompts(&self) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|call| call[0] == "agent.prompt")
            .map(|call| json!({"target":call[1]["target"],"text":call[1]["text"]}))
            .collect()
    }
}

fn serve(stream: UnixStream, state: &Mutex<Value>, subscribers: &Subscribers) {
    let mut line = String::new();
    let mut reader = BufReader::new(stream.try_clone().expect("clone fixture stream"));
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let request: Value =
        serde_json::from_str(&line).expect("agent-talk sends one JSON request per line");
    if request["method"] == "events.subscribe" {
        let mut stream = stream;
        let id = &request["id"];
        let ack = json!({"id":id,"result":{"type":"subscription_started"}});
        if writeln!(stream, "{ack}").is_err() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        subscribers
            .lock()
            .expect("fixture subscribers lock")
            .push(tx);
        for event in rx {
            if writeln!(stream, "{event}").is_err() {
                break;
            }
        }
        return;
    }
    let reply = respond(&mut state.lock().expect("fixture state lock"), &request);
    let mut stream = stream;
    match reply {
        Reply::Line(value) => {
            let _ = writeln!(stream, "{value}");
        }
        Reply::Raw(bytes) => {
            let _ = stream.write_all(&bytes);
        }
        Reply::Hang => thread::sleep(Duration::from_secs(30)),
        Reply::Close => {}
    }
}

enum Reply {
    Line(Value),
    Raw(Vec<u8>),
    Hang,
    Close,
}

fn ok(id: &Value, result: &Value) -> Reply {
    Reply::Line(json!({"id":id,"result":result}))
}
fn fail(id: &Value, code: &str) -> Reply {
    Reply::Line(json!({"id":id,"error":{"code":code,"message":format!("fixture {code}")}}))
}

/// Terminal rows rendered by the fixture pane; trailing blank rows are not part of reads.
fn rows(state: &Value) -> Vec<String> {
    state["rows"].as_array().map_or_else(
        || vec!["確認してください".into(), "[許可] [拒否]".into()],
        |rows| {
            rows.iter()
                .map(|row| row.as_str().unwrap_or_default().to_owned())
                .collect()
        },
    )
}
fn read_text(rows: &[String]) -> String {
    let end = rows
        .iter()
        .rposition(|row| !row.is_empty())
        .map_or(0, |i| i + 1);
    rows[..end]
        .iter()
        .flat_map(|row| [row.as_str(), "\n"])
        .collect()
}
/// Herdr's `visible` follows the scroll position; `recent` always reads to the bottom.
fn read_rows(state: &Value, params: &Value) -> String {
    let rows = rows(state);
    let total = rows.len().max(VIEWPORT_ROWS);
    let padded: Vec<String> = rows
        .iter()
        .cloned()
        .chain(std::iter::repeat_n(String::new(), total - rows.len()))
        .collect();
    match params["source"].as_str() {
        Some("visible") => {
            let offset = usize::try_from(state["offset"].as_u64().unwrap_or(0))
                .expect("fixture offsets fit usize");
            let end = total - offset;
            read_text(&padded[end - VIEWPORT_ROWS..end])
        }
        Some("recent") => {
            let lines = usize::try_from(params["lines"].as_u64().unwrap_or(80))
                .expect("fixture line counts fit usize")
                .min(1000);
            read_text(&padded[total.saturating_sub(lines)..])
        }
        source => panic!("fixture has no read source {source:?}"),
    }
}
fn pane_info(state: &Value, row: &Value) -> Value {
    let total = rows(state).len().max(VIEWPORT_ROWS);
    let mut pane = row.clone();
    pane["scroll"] = json!({"offset_from_bottom":state["offset"],"max_offset_from_bottom":total - VIEWPORT_ROWS,"viewport_rows":VIEWPORT_ROWS});
    json!({"type":"pane_info","pane":pane})
}

/// Panes are `row` and `extra_rows`; closed ones stay in place, marked, so indexes hold.
fn update_row(state: &mut Value, index: usize, row: Value) {
    if index == 0 {
        state["row"] = row;
    } else {
        state["extra_rows"][index - 1] = row;
    }
}
fn new_pane(state: &mut Value, workspace: &str, tab: &str, cwd: &Value) -> Value {
    let count = state["extra_rows"].as_array().map_or(0, Vec::len) + 1;
    let row = json!({"pane_id":format!("{workspace}:p{}", count + 1),"terminal_id":format!("terminal-new-{count}"),"workspace_id":workspace,"tab_id":tab,"cwd":cwd,"agent_status":"unknown"});
    if state["extra_rows"].as_array().is_none() {
        state["extra_rows"] = json!([]);
    }
    state["extra_rows"]
        .as_array_mut()
        .expect("extra rows are an array")
        .push(row.clone());
    row
}

/// Methods that make, start, close or rename panes and their groups.
fn manage(
    state: &mut Value,
    id: &Value,
    method: &str,
    params: &Value,
    index: usize,
    row: &Value,
) -> Option<Reply> {
    Some(match method {
        "server.agent_manifests" => ok(
            id,
            &json!({"type":"agent_manifest_status","manifests":[{"agent":"claude"},{"agent":"agy"},{"agent":"grok"}]}),
        ),
        "workspace.create" => {
            let pane = new_pane(state, "w9", "w9:t1", &params["cwd"]);
            ok(id, &json!({"type":"workspace_created","root_pane":pane}))
        }
        "tab.create" => {
            let workspace = params["workspace_id"].as_str().unwrap_or("w1").to_owned();
            let pane = new_pane(
                state,
                &workspace,
                &format!("{workspace}:t8"),
                &params["cwd"],
            );
            ok(id, &json!({"type":"tab_created","root_pane":pane}))
        }
        "pane.split" => {
            let pane = new_pane(state, "w1", "w1:t1", &params["cwd"]);
            ok(id, &json!({"type":"pane_info","pane":pane}))
        }
        "agent.start" => {
            if state["mode"] == "start-error" {
                return Some(fail(id, "agent_start_timeout"));
            }
            let mut started = row.clone();
            started["agent"] = params["kind"].clone();
            started["name"] = params["name"].clone();
            started["agent_status"] = json!("blocked");
            update_row(state, index, started.clone());
            ok(id, &json!({"type":"agent_started","agent":started}))
        }
        "pane.close" => {
            let mut closed = row.clone();
            closed["closed"] = json!(true);
            update_row(state, index, closed);
            ok(id, &json!({"type":"ok"}))
        }
        "workspace.close" => {
            for index in 0..=state["extra_rows"].as_array().map_or(0, Vec::len) {
                let pointer = if index == 0 {
                    "/row".to_owned()
                } else {
                    format!("/extra_rows/{}", index - 1)
                };
                if let Some(row) = state.pointer_mut(&pointer)
                    && row["workspace_id"] == params["workspace_id"]
                {
                    row["closed"] = json!(true);
                }
            }
            ok(id, &json!({"type":"ok"}))
        }
        "agent.rename" | "pane.rename" => {
            let mut renamed = row.clone();
            let key = if method == "agent.rename" {
                "name"
            } else {
                "label"
            };
            renamed[key] = params[key].clone();
            update_row(state, index, renamed);
            ok(id, &json!({"type":"ok"}))
        }
        "tab.rename" | "workspace.rename" => ok(id, &json!({"type":"ok"})),
        _ => return None,
    })
}

fn prompt_reply(state: &mut Value, id: &Value, mode: &str, index: usize, row: Value) -> Reply {
    if let Some(remaining) = state["not_ready_remaining"].as_u64()
        && remaining > 0
    {
        let next = remaining - 1;
        state["not_ready_remaining"] = json!(next);
        if next == 0 {
            let mut updated = row;
            if let Some(status) = state["status_after_ready"].as_str() {
                updated["agent_status"] = json!(status);
            }
            if let Some(terminal) = state["terminal_after_not_ready"].as_str() {
                updated["terminal_id"] = json!(terminal);
            }
            update_row(state, index, updated);
        }
        return fail(id, "agent_not_ready");
    }
    match mode {
        "timeout" => Reply::Hang,
        "oversized" => Reply::Raw(vec![b'x'; 4 * 1024 * 1024 + 1]),
        "invalid-json" => Reply::Raw(b"not json\n".to_vec()),
        "closed" => Reply::Close,
        "not-ready" => fail(id, "agent_not_ready"),
        _ if row["agent_status"] == "blocked" || mode == "blocked" => fail(id, "agent_blocked"),
        "wrong-terminal" => {
            let mut row = row;
            row["terminal_id"] = json!("other-terminal");
            ok(id, &json!({"type":"agent_prompted","agent":row}))
        }
        _ => ok(id, &json!({"type":"agent_prompted","agent":row})),
    }
}

fn respond(state: &mut Value, request: &Value) -> Reply {
    let id = &request["id"];
    let method = request["method"].as_str().unwrap_or_default().to_owned();
    let params = request["params"].clone();
    state["calls"]
        .as_array_mut()
        .expect("fixture calls are an array")
        .push(json!([method, params]));
    let mut agents = vec![state["row"].clone()];
    agents.extend(
        state["extra_rows"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned(),
    );
    let target = params["target"].as_str().or(params["pane_id"].as_str());
    let index = target.and_then(|target| {
        agents
            .iter()
            .position(|row| row["pane_id"] == target && row["closed"] != true)
    });
    if target.is_some() && index.is_none() {
        return fail(id, "pane_not_found");
    }
    let index = index.unwrap_or(0);
    let row = agents[index].clone();
    let mode = state["mode"].as_str().unwrap_or_default().to_owned();
    if let Some(reply) = manage(state, id, &method, &params, index, &row) {
        return reply;
    }
    match method.as_str() {
        "session.snapshot" => {
            let panes: Vec<Value> = agents
                .into_iter()
                .filter(|row| row["closed"] != true)
                .collect();
            let reported: Vec<Value> = panes
                .iter()
                .filter(|row| row.get("agent").is_some())
                .cloned()
                .collect();
            ok(
                id,
                &json!({"type":"session_snapshot","snapshot":{"workspaces":state.get("workspaces").cloned().unwrap_or(json!([])),"tabs":state.get("tabs").cloned().unwrap_or(json!([])),"panes":panes,"agents":reported}}),
            )
        }
        "pane.get" => {
            let mut info = pane_info(state, &row);
            if let Some(pane) = state.get("get_pane_id") {
                info["pane"]["pane_id"] = pane.clone();
            }
            ok(id, &info)
        }
        "agent.prompt" => prompt_reply(state, id, &mode, index, row),
        "pane.send_keys" | "pane.send_text" | "pane.send_input" => ok(id, &json!({"type":"ok"})),
        "pane.scroll" => {
            let rows = rows(state);
            let max = rows.len().max(VIEWPORT_ROWS) - VIEWPORT_ROWS;
            let offset = params["offset_from_bottom"]
                .as_u64()
                .expect("scroll has an offset");
            state["offset"] = json!(offset.min(max as u64));
            ok(id, &pane_info(state, &row))
        }
        "pane.read" => {
            let screen_mode = state["screen_mode"].as_str().unwrap_or_default().to_owned();
            let mut changed = row.clone();
            match screen_mode.as_str() {
                "restart" => changed["agent"] = json!("other-cli"),
                "terminal-restart" => changed["terminal_id"] = json!("terminal-2"),
                _ => {}
            }
            update_row(state, index, changed);
            if screen_mode == "oversized" {
                return ok(
                    id,
                    &json!({"type":"pane_read","read":{"text":"x".repeat(256 * 1024 + 1)}}),
                );
            }
            let text = read_rows(state, &params);
            ok(id, &json!({"type":"pane_read","read":{"text":text}}))
        }
        _ => panic!("unexpected Herdr method: {request}"),
    }
}
