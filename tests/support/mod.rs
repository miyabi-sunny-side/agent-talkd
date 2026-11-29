//! In-process Herdr socket API modelling only the methods agent-talk calls.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const VIEWPORT_ROWS: usize = 4;

pub struct HerdrFixture {
    pub directory: tempfile::TempDir,
    state: Arc<Mutex<Value>>,
}
impl HerdrFixture {
    pub fn new(row: &Value) -> Self {
        let directory = tempfile::tempdir().expect("create fixture directory");
        let listener =
            UnixListener::bind(directory.path().join("herdr.sock")).expect("bind fixture socket");
        let state = Arc::new(Mutex::new(json!({"row":row,"calls":[],"offset":0})));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = Arc::clone(&shared);
                thread::spawn(move || serve(stream, &state));
            }
        });
        Self { directory, state }
    }
    pub fn socket(&self) -> PathBuf {
        self.directory.path().join("herdr.sock")
    }
    pub fn update(&self, update: impl FnOnce(&mut Value)) {
        update(&mut self.state.lock().expect("fixture state lock"));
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

fn serve(stream: UnixStream, state: &Mutex<Value>) {
    let mut line = String::new();
    let mut reader = BufReader::new(stream.try_clone().expect("clone fixture stream"));
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let request: Value =
        serde_json::from_str(&line).expect("agent-talk sends one JSON request per line");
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
    json!({"type":"pane_info","pane":{"pane_id":row["pane_id"],"terminal_id":row["terminal_id"],"scroll":{"offset_from_bottom":state["offset"],"max_offset_from_bottom":total - VIEWPORT_ROWS,"viewport_rows":VIEWPORT_ROWS}}})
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
    let index = target.and_then(|target| agents.iter().position(|row| row["pane_id"] == target));
    if target.is_some() && index.is_none() {
        return fail(id, "agent_not_found");
    }
    let index = index.unwrap_or(0);
    let row = agents[index].clone();
    let mode = state["mode"].as_str().unwrap_or_default().to_owned();
    match method.as_str() {
        "session.snapshot" => ok(
            id,
            &json!({"type":"session_snapshot","snapshot":{"workspaces":state.get("workspaces").cloned().unwrap_or(json!([])),"tabs":state.get("tabs").cloned().unwrap_or(json!([])),"panes":[],"agents":agents}}),
        ),
        "agent.get" => {
            let mut row = row;
            if let Some(pane) = state.get("get_pane_id") {
                row["pane_id"] = pane.clone();
            }
            ok(id, &json!({"type":"agent_info","agent":row}))
        }
        "agent.prompt" => match mode.as_str() {
            "timeout" => Reply::Hang,
            "oversized" => Reply::Raw(vec![b'x'; 4 * 1024 * 1024 + 1]),
            "invalid-json" => Reply::Raw(b"not json\n".to_vec()),
            "closed" => Reply::Close,
            _ if row["agent_status"] == "blocked" || mode == "blocked" => fail(id, "agent_blocked"),
            "wrong-terminal" => {
                let mut row = row;
                row["terminal_id"] = json!("other-terminal");
                ok(id, &json!({"type":"agent_prompted","agent":row}))
            }
            _ => ok(id, &json!({"type":"agent_prompted","agent":row})),
        },
        "pane.get" => ok(id, &pane_info(state, &row)),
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
            if index == 0 {
                state["row"] = changed;
            } else {
                state["extra_rows"][index - 1] = changed;
            }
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
