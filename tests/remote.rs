//! Exercise the shipped HTTP binary against isolated Herdr and transcript fixtures.
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::ffi::OsStringExt,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

mod support;

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(port: u16, method: &str, path: &str, body: Option<&Value>, extra: &str) -> (u16, Value) {
    let body = body.map_or_else(String::new, Value::to_string);
    raw(
        port,
        method,
        path,
        "application/json",
        body.as_bytes(),
        extra,
    )
}

fn raw(
    port: u16,
    method: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
    extra: &str,
) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    write!(stream,"{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",body.len()).expect("write request head");
    // The server may answer and close before an oversized body is fully sent.
    let _ = stream.write_all(body);
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("read UTF-8 response");
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .expect("response has a header terminator");
    let status = headers
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("status line has a numeric code: {headers}"));
    for expected in [
        "content-type: application/json; charset=utf-8",
        "cache-control: no-store",
        "x-content-type-options: nosniff",
        "referrer-policy: same-origin",
    ] {
        assert!(
            headers
                .lines()
                .any(|line| line.eq_ignore_ascii_case(expected)),
            "{method} {path} lacks `{expected}`: {headers}"
        );
    }
    (
        status,
        serde_json::from_str(body)
            .unwrap_or_else(|error| panic!("{method} {path} body is not JSON ({error}): {body}")),
    )
}

fn start(fixture: &support::HerdrFixture, home: &std::path::Path) -> (Process, u16) {
    start_with_env(fixture, home, &[])
}

fn start_with_env(
    fixture: &support::HerdrFixture,
    home: &std::path::Path,
    extra_env: &[(&str, &str)],
) -> (Process, u16) {
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("reserve a free local port")
        .port();
    let mut command = Command::new(env!("CARGO_BIN_EXE_agent-talk"));
    command
        .arg("daemon")
        .env("HOME", home)
        .env("HERDR_SOCKET_PATH", fixture.socket())
        .env("HERDR_SESSION", "ignored-when-a-socket-is-given")
        .env_remove("AGENT_TALK_HERDR_SOCKET")
        .env_remove("TASK_SERVER_URL")
        .env_remove("DATA_DIR")
        .env_remove("XDG_DATA_HOME")
        .env_remove("PROJECTS_DIR")
        .env("PORT", port.to_string())
        .env("AGENT_TALK_HTTP_ADDR", "invalid-legacy-address")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let process = Process(command.spawn().expect("spawn agent-talk daemon"));
    for attempt in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        assert!(attempt < 99, "daemon did not start");
        thread::sleep(Duration::from_millis(20));
    }
    (process, port)
}

#[test]
fn browser_api_routes_original_text_to_the_verified_session_and_reads_native_output() {
    for pane in ["w1:p2", "w2N:p3", "w2J:p9", "w2E:p6", "w10:p2N", "w2N:p3J"] {
        verified_session_lifecycle(pane);
    }
}

#[allow(clippy::too_many_lines)] // One end-to-end lifecycle, with shared isolated CLI state.
fn verified_session_lifecycle(pane: &str) {
    let workspace = pane.split_once(':').expect("pane ids are workspace:pane").0;
    let encoded_pane = pane.replace(':', "%3A");
    let directory = tempfile::tempdir().expect("create HOME directory");
    let row = json!({"pane_id":pane,"terminal_id":"terminal-1","workspace_id":workspace,"agent":"codex","agent_status":"working","agent_session":{"source":"herdr:codex","agent":"codex","kind":"id","value":"session-a"}});
    let fixture = support::HerdrFixture::new(&row);
    let mut numeric_row = row.clone();
    numeric_row["pane_id"] = json!("w10:p1");
    numeric_row["workspace_id"] = json!("w10");
    fixture.update(|state| state["extra_rows"] = json!([numeric_row]));
    let history_dir = directory.path().join(".codex/sessions");
    std::fs::create_dir_all(&history_dir).expect("create Codex history directory");
    std::fs::write(history_dir.join("rollout-session-a.jsonl"),concat!(
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"session-a\"}}\n",
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"確認\"}]}}\n",
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"実セッションの報告\"}]}}\n"
    )).expect("write Codex transcript");
    let (_process, port) = start(&fixture, directory.path());
    let (status, agents) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "{pane}: {agents}");
    assert_eq!(
        agents["agents"].as_array().map(Vec::len),
        Some(2),
        "{pane}: both panes are listed: {agents}"
    );
    assert_eq!(agents["agents"][0]["pane_id"], pane, "{pane}: first agent");
    assert_eq!(
        agents["agents"][1]["pane_id"], "w10:p1",
        "{pane}: numeric workspace is ordered after"
    );
    let token = agents["agents"][0]["session_id"]
        .as_str()
        .expect("listed agent has a session token");
    let body = json!({"pane_id":pane,"session_id":token,"body":"  原文\n$(literal) `本文`  "});
    assert_eq!(
        request(port, "POST", "/api/messages", Some(&body), "").1,
        json!({"status":"submitted","via":"prompt"}),
        "{pane}: message is submitted"
    );
    assert_eq!(
        fixture.prompts(),
        vec![json!({"target":pane,"text":body["body"]})],
        "{pane}: original text reaches the verified pane"
    );
    let path = format!("/api/conversation?pane={encoded_pane}&session={token}");
    let (status, conversation) = request(port, "GET", &path, None, "");
    assert_eq!(status, 200, "{pane}: {conversation}");
    assert_eq!(
        conversation["messages"][1]["text"], "実セッションの報告",
        "{pane}: conversation[\"messages\"][1][\"text\"]"
    );
    assert_eq!(
        conversation["pane_id"], pane,
        "{pane}: conversation[\"pane_id\"]"
    );
    assert_eq!(
        conversation["session_id"], token,
        "{pane}: conversation[\"session_id\"]"
    );
    assert_eq!(
        conversation["messages"][0]["role"], "user",
        "{pane}: conversation[\"messages\"][0][\"role\"]"
    );
    assert_eq!(
        conversation["messages"][1]["role"], "assistant",
        "{pane}: conversation[\"messages\"][1][\"role\"]"
    );
    assert!(
        conversation["messages"][0].get("timestamp").is_none(),
        "{pane}: transcript without timestamps omits them"
    );
    assert_eq!(
        conversation["truncated"], false,
        "{pane}: conversation[\"truncated\"]"
    );
    assert_eq!(
        conversation["pending_tail"], false,
        "{pane}: conversation[\"pending_tail\"]"
    );
    assert_eq!(
        conversation["older_cursor"],
        Value::Null,
        "{pane}: conversation[\"older_cursor\"]"
    );
    assert_eq!(
        conversation["has_more"], false,
        "{pane}: conversation[\"has_more\"]"
    );
    let cursor = conversation["next_cursor"]
        .as_str()
        .expect("conversation has a next cursor");
    let newer_path = format!("{path}&after={cursor}");
    assert!(
        request(port, "GET", &newer_path, None, "").1["messages"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "{pane}: no messages after the latest cursor"
    );
    let mut transcript = std::fs::OpenOptions::new()
        .append(true)
        .open(history_dir.join("rollout-session-a.jsonl"))
        .expect("open Codex transcript");
    for i in 0..503 {
        writeln!(transcript, "{}", json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":format!("追加{i}")}]}})).expect("append Codex transcript");
    }
    let (status, added) = request(port, "GET", &newer_path, None, "");
    assert_eq!(status, 200, "{pane}: {added}");
    assert_eq!(
        added["messages"].as_array().map(Vec::len),
        Some(500),
        "{pane}: newer page is capped"
    );
    assert_eq!(
        added["messages"][0]["text"], "追加0",
        "{pane}: newer page order"
    );
    assert_eq!(added["has_more"], true, "{pane}: capped page has more");
    let next = added["next_cursor"]
        .as_str()
        .expect("capped page has a next cursor");
    let tail = request(port, "GET", &format!("{path}&after={next}"), None, "").1;
    assert_eq!(
        tail["messages"].as_array().map(Vec::len),
        Some(3),
        "{pane}: tail page: {tail}"
    );
    assert_eq!(tail["has_more"], false, "{pane}: tail page is last");
    let before = request(port, "GET", &format!("{path}&before={cursor}"), None, "").1;
    assert_eq!(
        before["messages"].as_array().map(Vec::len),
        Some(2),
        "{pane}: older page: {before}"
    );
    for suffix in [
        "&before=x",
        "&after=",
        "&before=x&after=y",
        "&after=x&after=x",
        "&other=x",
        "&pane=another",
    ] {
        assert_eq!(
            request(port, "GET", &format!("{path}{suffix}"), None, "").0,
            400,
            "{pane}: conversation query {suffix} is rejected"
        );
    }
    std::fs::write(history_dir.join("rollout-session-a.jsonl"), "")
        .expect("truncate Codex transcript");
    assert_eq!(
        request(port, "GET", &newer_path, None, "").0,
        409,
        "{pane}: truncated transcript invalidates the cursor"
    );
    assert_eq!(
        request(
            port,
            "POST",
            "/api/messages",
            Some(&body),
            "Origin: https://unrelated.example\r\n"
        )
        .0,
        403,
        "{pane}: cross-origin POST is rejected"
    );
    fixture.update(|state| state["row"]["agent_status"] = json!("blocked"));
    assert_eq!(
        request(port, "POST", "/api/messages", Some(&body), "").1,
        json!({"status":"submitted","via":"input"}),
        "{pane}: a blocked agent receives the letter as terminal input"
    );
    let keys = json!({"pane_id":pane,"session_id":token,"keys":["down","enter"]});
    let typed = json!({"pane_id":pane,"session_id":token,"text":"y","enter":false});
    for (path, write) in [("/api/keys", &keys), ("/api/input", &typed)] {
        assert_eq!(
            request(port, "POST", path, Some(write), "").1,
            json!({"status":"submitted"}),
            "{pane}: {path} reaches a blocked agent"
        );
        assert_eq!(
            request(
                port,
                "POST",
                path,
                Some(write),
                "Origin: https://unrelated.example\r\n"
            )
            .0,
            403,
            "{pane}: cross-origin {path} is rejected"
        );
    }
    for (path, invalid) in [
        (
            "/api/keys",
            json!({"pane_id":pane,"session_id":token,"keys":[]}),
        ),
        (
            "/api/keys",
            json!({"pane_id":pane,"session_id":token,"keys":["two words"]}),
        ),
        (
            "/api/input",
            json!({"pane_id":pane,"session_id":token,"text":"","enter":true}),
        ),
        (
            "/api/input",
            json!({"pane_id":pane,"session_id":token,"text":"x"}),
        ),
    ] {
        assert_eq!(
            request(port, "POST", path, Some(&invalid), "").0,
            400,
            "{pane}: {path} rejects {invalid}"
        );
    }
    let writes: Vec<Value> = fixture
        .calls()
        .into_iter()
        .filter(|call| call[0].as_str().is_some_and(|m| m.starts_with("pane.send")))
        .collect();
    assert_eq!(
        writes,
        vec![
            json!(["pane.send_input", {"pane_id":pane,"text":body["body"],"keys":["enter"]}]),
            json!(["pane.send_keys", {"pane_id":pane,"keys":["down","enter"]}]),
            json!(["pane.send_text", {"pane_id":pane,"text":"y"}]),
        ],
        "{pane}: each write reaches the pane once"
    );
    let screen_path =
        format!("/api/screen?pane={encoded_pane}&terminal=terminal-1&session={token}");
    let (status, screen) = request(port, "GET", &screen_path, None, "");
    assert_eq!(status, 200, "blocked targets remain readable: {screen}");
    assert_eq!(screen["pane_id"], pane, "{pane}: screen[\"pane_id\"]");
    assert_eq!(
        screen["session_id"], token,
        "{pane}: screen[\"session_id\"]"
    );
    assert_eq!(
        screen["terminal_id"], "terminal-1",
        "{pane}: screen[\"terminal_id\"]"
    );
    assert_eq!(
        screen["text"], "確認してください\n[許可] [拒否]\n",
        "{pane}: screen[\"text\"]"
    );
    assert_eq!(screen["format"], "text", "{pane}: screen[\"format\"]");
    let (status, ansi) = request(port, "GET", &format!("{screen_path}&format=ansi"), None, "");
    assert_eq!(
        (status, &ansi["format"]),
        (200, &json!("ansi")),
        "{pane}: colour screen: {ansi}"
    );
    assert!(
        screen["captured_at"]
            .as_u64()
            .is_some_and(|at| at > 1_700_000_000_000),
        "{pane}: screen has a millisecond capture time: {screen}"
    );
    for suffix in [
        "&pane=w1:p3",
        "&other=x",
        "&before=x",
        "&from=1",
        "&format=html",
    ] {
        assert_eq!(
            request(port, "GET", &format!("{screen_path}{suffix}"), None, "").0,
            400,
            "{pane}: screen query {suffix} is rejected"
        );
    }
    assert_eq!(
        request(port, "GET", "/api/screen?pane=w1:p2", None, "").0,
        400,
        "screen requires a terminal id"
    );
    let terminal_path = &format!("/api/screen?pane={encoded_pane}&terminal=terminal-1");
    for (mode, expected) in [
        ("oversized", 503),
        ("restart", 409),
        ("terminal-restart", 409),
    ] {
        fixture.update(|state| {
            state["row"]["agent"] = json!("codex");
            state["row"]["terminal_id"] = json!("terminal-1");
            state["screen_mode"] = json!(mode);
        });
        let (status, failure) = request(port, "GET", terminal_path, None, "");
        assert_eq!(status, expected, "{mode}: {failure}");
        assert!(
            failure.get("text").is_none(),
            "{mode}: failed screen read returns no text"
        );
    }
    fixture.update(|state| {
        state["screen_mode"] = json!("");
        state["row"]["terminal_id"] = json!("terminal-1");
        state["row"]["agent"] = json!("codex");
        state["row"]["agent_status"] = json!("working");
        state["row"]["agent_session"]["value"] = json!("session-b");
    });
    assert_eq!(
        request(port, "POST", "/api/messages", Some(&body), "").1,
        json!({"status":"submitted","via":"prompt"}),
        "{pane}: a new native session of the same agent still receives letters"
    );
    fixture.update(|state| state["row"]["terminal_id"] = json!("terminal-2"));
    assert_eq!(
        request(port, "GET", terminal_path, None, "").0,
        409,
        "{pane}: terminal change is a conflict"
    );
    assert_eq!(
        request(port, "POST", "/api/messages", Some(&body), "").1["error"]["code"],
        "session_changed",
        "{pane}: a restarted terminal receives no input"
    );
    assert_eq!(
        request(port, "GET", &path, None, "").0,
        409,
        "{pane}: conversation of a changed session is a conflict"
    );
    assert_eq!(
        fixture.prompts().len(),
        3,
        "{pane}: the first letter, Herdr's refused attempt and the new-session letter"
    );
    for path in [
        "/api/letters",
        "/api/mailboxes",
        "/api/who",
        "/api/list-peers",
        "/api/agents/w1:p2/screen",
    ] {
        assert_eq!(
            request(port, "GET", path, None, "").0,
            404,
            "removed route {path} stays absent"
        );
    }
    assert_eq!(
        request(port, "GET", "/api/conversation?pane=%", None, "").0,
        400,
        "malformed percent-encoding is rejected"
    );
    assert_eq!(
        request(port, "GET", "/api/hello", None, "").0,
        200,
        "daemon survives malformed requests"
    );
}

#[test]
fn any_agent_kind_receives_letters_and_its_replies_are_read_from_the_terminal() {
    let directory = tempfile::tempdir().expect("create HOME directory");
    let row = json!({"pane_id":"w1:p3","terminal_id":"terminal-agy","workspace_id":"w1","agent":"agy","agent_status":"working"});
    let fixture = support::HerdrFixture::new(&row);
    let grok = json!({"pane_id":"w1:p4","terminal_id":"terminal-grok","workspace_id":"w1","agent":"grok","agent_status":"unknown","launch_pending":true});
    let claude = json!({"pane_id":"w1:p5","terminal_id":"terminal-claude","workspace_id":"w1","agent":"claude","agent_status":"idle","agent_session":null});
    let rows: Vec<String> = (1..=1010).map(|n| format!("出力 {n}")).collect();
    fixture.update(|state| {
        state["extra_rows"] = json!([grok, claude]);
        state["rows"] = json!(rows);
    });
    let (_process, port) = start(&fixture, directory.path());
    let (status, agents) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "{agents}");
    for (index, pane) in ["w1:p3", "w1:p4", "w1:p5"].into_iter().enumerate() {
        let agent = &agents["agents"][index];
        assert_eq!(agent["pane_id"], pane, "{agents}");
        assert_eq!(agent["conversation"], "terminal", "{pane}: {agent}");
        let token = agent["session_id"]
            .as_str()
            .expect("every agent has a token");
        let body =
            json!({"pane_id":pane,"session_id":token,"body":"一行目\n二行目 /tmp/image-a.png"});
        assert_eq!(
            request(port, "POST", "/api/messages", Some(&body), "").1,
            json!({"status":"submitted","via":"prompt"}),
            "{pane} accepts a letter whatever its kind, state or registration"
        );
        assert_eq!(
            fixture.prompts().last(),
            Some(&json!({"target":pane,"text":body["body"]})),
            "{pane}: the original text reaches the pane once"
        );
        let encoded = pane.replace(':', "%3A");
        let (status, conversation) = request(
            port,
            "GET",
            &format!("/api/conversation?pane={encoded}&session={token}"),
            None,
            "",
        );
        assert_eq!(
            (status, &conversation["error"]["code"]),
            (409, &json!("terminal_conversation")),
            "{pane}: {conversation}"
        );
    }
    let token = agents["agents"][0]["session_id"]
        .as_str()
        .expect("agy has a token");
    let base = format!("/api/terminal?pane=w1%3Ap3&terminal=terminal-agy&session={token}");
    let (status, latest) = request(port, "GET", &base, None, "");
    assert_eq!(status, 200, "{latest}");
    assert_eq!(
        latest["start"], 10,
        "the latest 1000 rows: {}",
        latest["start"]
    );
    assert_eq!(latest["rows"][0], "出力 11", "rows are terminal text");
    assert_eq!(latest["live"], 1006, "the 4-row viewport starts here");
    let (status, older) = request(port, "GET", &format!("{base}&to=10"), None, "");
    assert_eq!(status, 200, "{older}");
    assert_eq!(
        (&older["start"], &older["rows"][9]),
        (&json!(0), &json!("出力 10")),
        "older rows are read back"
    );
    let (status, tail) = request(port, "GET", &format!("{base}&from=1005"), None, "");
    assert_eq!(status, 200, "{tail}");
    assert_eq!(
        tail["rows"],
        json!([
            "出力 1006",
            "出力 1007",
            "出力 1008",
            "出力 1009",
            "出力 1010"
        ]),
        "polling reads only the changing tail"
    );
    for suffix in ["&from=1&to=2", "&from=x", "&before=x", "&other=1"] {
        assert_eq!(
            request(port, "GET", &format!("{base}{suffix}"), None, "").0,
            400,
            "terminal query {suffix} is rejected"
        );
    }
    assert_eq!(
        request(
            port,
            "GET",
            "/api/terminal?pane=w1%3Ap3&terminal=terminal-agy&session=other",
            None,
            ""
        )
        .0,
        409,
        "another occupant's token reads nothing"
    );
}

#[test]
fn panes_without_agents_are_listed_and_agents_are_started_renamed_and_closed() {
    let directory = tempfile::tempdir().expect("create HOME directory");
    let shell = json!({"pane_id":"w1:p2","terminal_id":"terminal-shell","workspace_id":"w1","tab_id":"w1:t1","cwd":"/work","agent_status":"unknown","label":"build"});
    let fixture = support::HerdrFixture::new(&shell);
    fixture.update(|state| {
        state["workspaces"] = json!([{"workspace_id":"w1","label":"home","number":1}]);
        state["tabs"] = json!([{"tab_id":"w1:t1","workspace_id":"w1","label":"1","number":1}]);
    });
    let (_process, port) = start(&fixture, directory.path());
    let (status, overview) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "{overview}");
    let pane = &overview["agents"][0];
    assert_eq!(
        (
            &pane["harness"],
            &pane["name"],
            &pane["workspace"],
            &pane["conversation"]
        ),
        (
            &json!(""),
            &json!("build"),
            &json!("home"),
            &json!("terminal")
        ),
        "a shell pane is listed by its label: {pane}"
    );
    assert_eq!(overview["workspaces"][0]["id"], "w1", "{overview}");
    assert_eq!(overview["tabs"][0]["id"], "w1:t1", "{overview}");
    let token = pane["session_id"].as_str().expect("a pane has a token");
    let letter = json!({"pane_id":"w1:p2","session_id":token,"body":"ls"});
    assert_eq!(
        request(port, "POST", "/api/messages", Some(&letter), "").1,
        json!({"status":"submitted","via":"input"}),
        "a pane without an agent receives typed input with Enter"
    );
    assert!(fixture.prompts().is_empty(), "no agent prompt for a shell");
    assert_eq!(
        request(port, "GET", "/api/kinds", None, "").1,
        json!({"kinds":["claude","agy","grok"]}),
        "agent kinds come from Herdr"
    );
    let made = start_in_each_placement(port, &fixture);
    let starts: Vec<Value> = fixture
        .calls()
        .into_iter()
        .filter(|call| call[0] == "agent.start")
        .map(|call| json!([call[1]["kind"], call[1]["pane_id"], call[1]["name"]]))
        .collect();
    assert_eq!(starts.len(), 3, "{starts:?}");
    assert_eq!(
        starts[0],
        json!(["agy", made[0], format!("agy-{}", &made[0][4..])])
    );
    let overview = request(port, "GET", "/api/agents", None, "").1;
    let started = overview["agents"]
        .as_array()
        .and_then(|agents| agents.iter().find(|a| a["pane_id"] == made[2].as_str()))
        .expect("the started agent is listed");
    assert_eq!(
        (&started["harness"], &started["status"]),
        (&json!("agy"), &json!("blocked")),
        "a start prompt shows as blocked: {started}"
    );
    rename_and_close(port, &fixture, &made, token, started);
}

/// Start an agy in a new workspace, a new tab and a split pane; return the new panes.
fn start_in_each_placement(port: u16, fixture: &support::HerdrFixture) -> Vec<String> {
    let mut made = Vec::new();
    for placement in [
        json!({"kind":"workspace"}),
        json!({"kind":"tab","workspace_id":"w1"}),
        json!({"kind":"split","pane_id":"w1:p2","direction":"right"}),
    ] {
        let body = json!({"placement":placement,"cwd":"/work/new","kind":"agy","name":null});
        let (status, started) = request(port, "POST", "/api/panes", Some(&body), "");
        assert_eq!(status, 200, "{placement}: {started}");
        assert_eq!(started["started"], true, "{placement}: {started}");
        made.push(started["pane_id"].as_str().expect("a new pane").to_owned());
    }
    let creates: Vec<Value> = fixture
        .calls()
        .into_iter()
        .filter(|call| {
            call[0]
                .as_str()
                .is_some_and(|m| matches!(m, "workspace.create" | "tab.create" | "pane.split"))
        })
        .collect();
    assert_eq!(
        creates,
        vec![
            json!(["workspace.create", {"cwd":"/work/new"}]),
            json!(["tab.create", {"workspace_id":"w1","cwd":"/work/new"}]),
            json!(["pane.split", {"target_pane_id":"w1:p2","direction":"right","cwd":"/work/new"}]),
        ],
        "each placement makes its pane with Herdr"
    );
    made
}

fn rename_and_close(
    port: u16,
    fixture: &support::HerdrFixture,
    made: &[String],
    token: &str,
    started: &Value,
) {
    let started_token = started["session_id"].as_str().expect("token").to_owned();
    for (rename, method) in [
        (
            json!({"kind":"agent","pane_id":made[2],"session_id":started_token,"name":"reviewer"}),
            "agent.rename",
        ),
        (
            json!({"kind":"pane","pane_id":"w1:p2","session_id":token,"label":""}),
            "pane.rename",
        ),
        (
            json!({"kind":"tab","tab_id":"w1:t1","label":"work"}),
            "tab.rename",
        ),
        (
            json!({"kind":"workspace","workspace_id":"w1","label":"home 2"}),
            "workspace.rename",
        ),
    ] {
        assert_eq!(
            request(port, "POST", "/api/rename", Some(&rename), "").1,
            json!({"status":"renamed"}),
            "{method}"
        );
        assert_eq!(
            fixture.calls().last().map(|call| call[0].clone()),
            Some(json!(method)),
            "{rename}"
        );
    }
    assert_eq!(
        fixture.calls().last().map(|call| call[1].clone()),
        Some(json!({"workspace_id":"w1","label":"home 2"})),
        "the workspace label is passed verbatim"
    );
    let stale = json!({"kind":"pane","pane_id":"w1:p2","session_id":"other","label":"x"});
    assert_eq!(
        request(port, "POST", "/api/rename", Some(&stale), "").1["error"]["code"],
        "session_changed",
        "a stale pane is not renamed"
    );
    close_panes(port, fixture, made, &started_token);
}

fn close_panes(port: u16, fixture: &support::HerdrFixture, made: &[String], started_token: &str) {
    let close = json!({"pane_id":made[2],"session_id":started_token});
    assert_eq!(
        request(
            port,
            "POST",
            "/api/panes/close",
            Some(&close),
            "Origin: https://unrelated.example\r\n"
        )
        .0,
        403,
        "cross-origin close is rejected"
    );
    assert_eq!(
        request(port, "POST", "/api/panes/close", Some(&close), "").1,
        json!({"status":"closed"}),
        "the started pane closes"
    );
    let workspace = |terminals: Value| json!({"workspace_id":"w9","terminals":terminals});
    assert_eq!(
        request(
            port,
            "POST",
            "/api/workspaces/close",
            Some(&workspace(json!(["terminal-other"]))),
            ""
        )
        .1["error"]["code"],
        "session_changed",
        "a workspace whose panes changed is not closed"
    );
    assert_eq!(
        request(
            port,
            "POST",
            "/api/workspaces/close",
            Some(&workspace(json!(["terminal-new-1"]))),
            ""
        )
        .1,
        json!({"status":"closed"}),
        "the new workspace closes with the panes the person saw"
    );
    let remaining: Vec<Value> = request(port, "GET", "/api/agents", None, "").1["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .map(|a| a["pane_id"].clone())
        .collect();
    assert_eq!(
        remaining,
        vec![json!("w1:p2"), json!(made[1])],
        "closed panes leave the list"
    );
    fixture.update(|state| state["mode"] = json!("start-error"));
    let body = json!({"placement":{"kind":"tab","workspace_id":"w1"},"cwd":"/work","kind":"agy","name":"x"});
    let (status, failed) = request(port, "POST", "/api/panes", Some(&body), "");
    assert_eq!(status, 200, "{failed}");
    assert_eq!(
        failed["started"], false,
        "Herdr's reason is reported with the pane: {failed}"
    );
    assert!(
        failed["message"].as_str().is_some_and(|m| !m.is_empty()),
        "{failed}"
    );
    for invalid in [
        json!({"placement":{"kind":"tab","workspace_id":"w1"},"cwd":"relative","kind":"agy","name":null}),
        json!({"placement":{"kind":"split","pane_id":"w1:p2","direction":"up"},"cwd":"/w","kind":"agy","name":null}),
        json!({"placement":{"kind":"tab","workspace_id":"w1"},"cwd":"/w","kind":"","name":null}),
    ] {
        assert_eq!(
            request(port, "POST", "/api/panes", Some(&invalid), "").0,
            400,
            "{invalid}"
        );
    }
}

#[test]
fn images_are_stored_briefly_for_the_verified_session_only() {
    let home = tempfile::tempdir().unwrap();
    let row = json!({"pane_id":"w1:p2","terminal_id":"terminal-1","workspace_id":"w1","agent":"codex","agent_status":"idle","agent_session":{"source":"herdr:codex","agent":"codex","kind":"id","value":"session-a"}});
    let fixture = support::HerdrFixture::new(&row);
    let (_process, port) = start(&fixture, home.path());
    let agents = request(port, "GET", "/api/agents", None, "").1;
    let token = agents["agents"][0]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/api/images?pane=w1%3Ap2&session={token}");
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR-image";

    let (status, stored) = raw(port, "POST", &path, "image/png", png, "");
    assert_eq!(status, 200, "{stored}");
    let file = std::path::PathBuf::from(stored["path"].as_str().unwrap());
    let directory = home
        .path()
        .join(".cache/agent-talk/images")
        .canonicalize()
        .unwrap();
    assert!(file.is_absolute());
    assert_eq!(file.parent().unwrap(), directory);
    assert_eq!(file.extension().unwrap(), "png");
    assert_eq!(std::fs::read(&file).unwrap(), png);
    assert!(fixture.prompts().is_empty(), "uploading never sends input");

    for (content_type, body, extra, status, code) in [
        (
            "image/heic",
            &b"\0\0\0\x18ftypheic"[..],
            "",
            415,
            "unsupported_image",
        ),
        ("image/png", b"not an image", "", 415, "unsupported_image"),
        ("image/jpeg", b"%PDF-1.7", "", 415, "unsupported_image"),
        ("text/plain", png, "", 415, "unsupported_image"),
        (
            "image/png",
            png,
            "Origin: https://unrelated.example\r\n",
            403,
            "cross_origin",
        ),
        (
            "image/png",
            png,
            "Sec-Fetch-Site: cross-site\r\n",
            403,
            "cross_origin",
        ),
    ] {
        let (actual, failure) = raw(port, "POST", &path, content_type, body, extra);
        assert_eq!(actual, status, "{content_type}: {failure}");
        assert_eq!(failure["error"]["code"], code);
    }
    let oversized = vec![0_u8; 20 * 1024 * 1024 + 1];
    let (status, failure) = raw(port, "POST", &path, "image/png", &oversized, "");
    assert_eq!(status, 413, "{failure}");
    for target in [
        "/api/images",
        "/api/images?pane=w1%3Ap2",
        "/api/images?pane=w1%3Ap2&session=other",
        "/api/images?pane=w1%3Ap2&session=x&path=/tmp/x",
    ] {
        let (status, failure) = raw(port, "POST", target, "image/png", png, "");
        assert!(
            matches!(status, 400 | 404 | 409),
            "{target}: {status} {failure}"
        );
    }
    fixture.update(|state| state["row"]["agent_status"] = json!("blocked"));
    assert_eq!(raw(port, "POST", &path, "image/png", png, "").0, 200);
    let files = std::fs::read_dir(&directory).unwrap().count();
    assert_eq!(files, 2, "rejected uploads leave no files");
    assert!(fixture.prompts().is_empty());
}

#[test]
fn removed_peer_and_lifecycle_commands_fail_explicitly() {
    for command in [
        "send",
        "reply",
        "list-peers",
        "read",
        "ack",
        "ensure-daemon",
        "run",
    ] {
        assert!(
            !Command::new(env!("CARGO_BIN_EXE_agent-talk"))
                .arg(command)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        );
    }
}

#[test]
fn invalid_port_fails_before_starting_the_daemon() {
    let home = tempfile::tempdir().unwrap();
    for port in ["", "0", "65536", "-1", "+5002", " 5002", "5002 ", "bad"]
        .into_iter()
        .map(OsString::from)
        .chain([OsString::from_vec(vec![0xff])])
    {
        let output = Command::new(env!("CARGO_BIN_EXE_agent-talk"))
            .arg("daemon")
            .env("HOME", home.path())
            .env("PORT", &port)
            .env("AGENT_TALK_HTTP_ADDR", "127.0.0.1:5002")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "PORT={port:?}");
        assert!(stderr.contains("PORT"), "{stderr}");
    }
}

fn write_agy_transcript(home: &std::path::Path, id: &str, lines: &[Value]) -> std::path::PathBuf {
    use std::fmt::Write as _;
    let path = home
        .join(".gemini/antigravity-cli/brain")
        .join(id)
        .join(".system_generated/logs/transcript.jsonl");
    std::fs::create_dir_all(path.parent().expect("transcript parent"))
        .expect("create transcript directory");
    let mut body = String::new();
    for line in lines {
        let _ = writeln!(body, "{line}");
    }
    std::fs::write(&path, body).expect("write transcript");
    path
}

fn seed_agy_fixture(home: &std::path::Path) -> std::path::PathBuf {
    write_agy_transcript(
        home,
        "agy-parent-1",
        &[
            json!({
                "step_index": 0,
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:00Z",
                "content": "<USER_REQUEST>\nビルドとテストを進めて\n</USER_REQUEST>"
            }),
            json!({
                "step_index": 1,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:05Z",
                "tool_calls": [
                    {"name": "invoke_subagent", "args": {
                        "Role": "\"Task Implementer\"",
                        "Prompt": "\"実装を完走してください\"",
                        "TypeName": "\"self\""
                    }}
                ]
            }),
            json!({
                "step_index": 2,
                "type": "GENERIC",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:06Z",
                "content": "Created the following subagent:\n{\n  \"conversationId\": \"agy-child-1\"\n}\n"
            }),
            json!({
                "step_index": 3,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:07Z",
                "content": "サブエージェントを起動しました。"
            }),
        ],
    );
    write_agy_transcript(
        home,
        "agy-child-1",
        &[
            json!({
                "step_index": 0,
                "type": "SYSTEM_MESSAGE",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:06Z",
                "content": "task prompt"
            }),
            json!({
                "step_index": 4,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-06T06:00:30Z",
                "tool_calls": [
                    {"name": "run_command", "args": {"toolSummary": "\"Cargo test\""}}
                ]
            }),
        ],
    )
}

#[test]
fn agy_transcript_subagents_status_and_conversation_endpoints() {
    let home = tempfile::tempdir().expect("create temp HOME");
    seed_agy_fixture(home.path());

    let agy_row = json!({
        "pane_id": "w1:p2",
        "terminal_id": "term-agy-1",
        "workspace_id": "w1",
        "agent": "agy",
        "agent_status": "done",
        "agent_session": {
            "source": "herdr:antigravity_cli",
            "agent": "agy",
            "kind": "id",
            "value": "agy-parent-1"
        }
    });
    let missing_row = json!({
        "pane_id": "w1:p3",
        "terminal_id": "term-agy-2",
        "workspace_id": "w1",
        "agent": "agy",
        "agent_status": "idle",
        "agent_session": {
            "source": "herdr:antigravity_cli",
            "agent": "agy",
            "kind": "id",
            "value": "does-not-exist"
        }
    });
    let fixture = support::HerdrFixture::new(&agy_row);
    fixture.update(|state| state["extra_rows"] = json!([missing_row]));
    let (_process, port) = start(&fixture, home.path());

    let (status, overview) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "GET /api/agents succeeds: {overview}");
    let first = &overview["agents"][0];
    assert_eq!(
        first["status"], "subagent_running",
        "synthesized true status"
    );
    assert_eq!(first["herdr_status"], "done", "raw Herdr status preserved");
    assert_eq!(
        first["preview"], "サブエージェントを起動しました。",
        "latest 1-line summary preview"
    );
    assert_eq!(
        first["subagents"].as_array().map(Vec::len),
        Some(1),
        "1 subagent"
    );
    assert_eq!(
        first["subagents"][0]["conversation_id"], "agy-child-1",
        "child id"
    );
    assert_eq!(
        first["subagents"][0]["role"], "Task Implementer",
        "child role"
    );
    assert_eq!(first["subagents"][0]["status"], "running", "child running");
    assert_eq!(
        first["subagents"][0]["latest_tool"], "run_command: Cargo test",
        "child latest tool"
    );

    let second = &overview["agents"][1];
    assert_eq!(
        second["status"], "idle",
        "missing transcript keeps raw status"
    );
    assert_eq!(
        second["subagents"],
        json!([]),
        "missing transcript has empty subagents"
    );
    assert_eq!(
        second["conversation"], "terminal",
        "missing transcript falls back to terminal"
    );

    let detail = assert_agy_detail_and_blocked(port, &fixture);
    assert_agy_conversation_and_fallback(
        port,
        detail["session_id"].as_str().expect("session token"),
        second["session_id"]
            .as_str()
            .expect("missing agent session"),
    );
}

fn assert_agy_detail_and_blocked(port: u16, fixture: &support::HerdrFixture) -> Value {
    // GET /api/agents/{id} works with both raw and percent-encoded pane IDs.
    for path in ["/api/agents/w1:p2", "/api/agents/w1%3Ap2"] {
        let (status, detail) = request(port, "GET", path, None, "");
        assert_eq!(status, 200, "{path}: {detail}");
        assert_eq!(
            detail["status"], "subagent_running",
            "{path}: synthesized status"
        );
        assert_eq!(detail["herdr_status"], "done", "{path}: raw status");
        assert_eq!(
            detail["subagents"][0]["status"], "running",
            "{path}: child status"
        );
    }
    assert_eq!(
        request(port, "GET", "/api/agents/w9:p9", None, "").0,
        404,
        "absent pane returns 404"
    );
    assert_eq!(
        request(port, "GET", "/api/agents/not-a-pane", None, "").0,
        400,
        "invalid pane returns 400"
    );

    // Blocked always takes priority over subagent_running.
    fixture.update(|state| state["row"]["agent_status"] = json!("blocked"));
    let (status, detail) = request(port, "GET", "/api/agents/w1:p2", None, "");
    assert_eq!(status, 200, "blocked detail succeeds: {detail}");
    assert_eq!(
        detail["status"], "blocked",
        "blocked beats subagent_running"
    );
    assert_eq!(detail["herdr_status"], "blocked", "raw status blocked");
    detail
}

fn assert_agy_conversation_and_fallback(port: u16, agy_token: &str, missing_token: &str) {
    // GET /api/agents/{id}/conversation returns structured agy conversation.
    let (status, conv) = request(port, "GET", "/api/agents/w1:p2/conversation", None, "");
    assert_eq!(status, 200, "conversation succeeds: {conv}");
    assert_eq!(
        conv["messages"].as_array().map(Vec::len),
        Some(3),
        "user + tool + reply"
    );
    assert_eq!(conv["messages"][0]["role"], "user", "first message is user");
    assert_eq!(
        conv["messages"][0]["text"], "ビルドとテストを進めて",
        "stripped user text"
    );
    assert_eq!(
        conv["messages"][1]["tool_calls"][0]["name"], "invoke_subagent",
        "tool call summary present"
    );
    assert_eq!(
        conv["messages"][2]["text"], "サブエージェントを起動しました。",
        "assistant reply text"
    );

    // Existing /api/conversation?pane=...&session=... also reads agy structured conversation.
    let (status, legacy_conv) = request(
        port,
        "GET",
        &format!("/api/conversation?pane=w1%3Ap2&session={agy_token}"),
        None,
        "",
    );
    assert_eq!(
        status, 200,
        "legacy /api/conversation supports agy: {legacy_conv}"
    );
    assert_eq!(
        legacy_conv["messages"].as_array().map(Vec::len),
        Some(3),
        "same 3 messages"
    );

    // Existing screen and keys endpoints continue working even when transcript is absent.
    let (status, screen) = request(
        port,
        "GET",
        &format!("/api/screen?pane=w1%3Ap3&terminal=term-agy-2&session={missing_token}"),
        None,
        "",
    );
    assert_eq!(
        status, 200,
        "screen stays readable when transcript is missing: {screen}"
    );
    let keys = json!({"pane_id":"w1:p3","session_id":missing_token,"keys":["enter"]});
    assert_eq!(
        request(port, "POST", "/api/keys", Some(&keys), "").0,
        200,
        "keys stay writable when transcript is missing"
    );
}

struct SseReader {
    reader: std::io::BufReader<TcpStream>,
    chunked: bool,
    buffer: String,
}

impl SseReader {
    fn connect(port: u16) -> Self {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect SSE");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set SSE timeout");
        write!(
            stream,
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
        )
        .expect("write SSE request");
        let mut reader = std::io::BufReader::new(stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            let read = std::io::BufRead::read_line(&mut reader, &mut line).expect("read header");
            assert!(read > 0, "SSE response ended before headers");
            headers.push_str(&line);
            if headers.ends_with("\r\n\r\n") {
                break;
            }
        }
        assert!(
            headers.starts_with("HTTP/1.1 200"),
            "SSE status 200: {headers}"
        );
        let lower = headers.to_ascii_lowercase();
        assert!(
            lower.contains("content-type: text/event-stream"),
            "SSE content-type: {headers}"
        );
        let chunked = lower.contains("transfer-encoding: chunked");
        Self {
            reader,
            chunked,
            buffer: String::new(),
        }
    }

    fn read_more(&mut self) {
        if self.chunked {
            let mut size_line = String::new();
            std::io::BufRead::read_line(&mut self.reader, &mut size_line).expect("read chunk size");
            let size = usize::from_str_radix(size_line.trim(), 16).expect("parse hex chunk size");
            assert!(size > 0, "unexpected EOF chunk on SSE stream");
            let mut chunk = vec![0_u8; size];
            self.reader.read_exact(&mut chunk).expect("read chunk body");
            let mut crlf = [0_u8; 2];
            self.reader.read_exact(&mut crlf).expect("read chunk crlf");
            self.buffer
                .push_str(&String::from_utf8(chunk).expect("UTF-8 SSE chunk"));
        } else {
            let mut line = String::new();
            let read = std::io::BufRead::read_line(&mut self.reader, &mut line).expect("read SSE");
            assert!(read > 0, "unexpected EOF on SSE stream");
            self.buffer.push_str(&line);
        }
    }

    fn next_event(&mut self) -> (String, Value) {
        loop {
            while let Some(pos) = self.buffer.find("\n\n") {
                let frame = self.buffer[..pos].to_owned();
                self.buffer.drain(..pos + 2);
                let mut name = None;
                let mut data = None;
                for line in frame.lines() {
                    if let Some(rest) = line.strip_prefix("event: ") {
                        name = Some(rest.to_owned());
                    } else if let Some(rest) = line.strip_prefix("data: ") {
                        data = Some(rest.to_owned());
                    }
                }
                if let (Some(name), Some(data)) = (name, data) {
                    let parsed: Value =
                        serde_json::from_str(&data).expect("SSE data is valid JSON");
                    return (name, parsed);
                }
            }
            self.read_more();
        }
    }
}

#[test]
fn sse_events_streams_snapshot_subagent_completion_and_blocked_transitions() {
    let home = tempfile::tempdir().expect("create temp HOME");
    let child_path = seed_agy_fixture(home.path());
    let row = json!({
        "pane_id": "w1:p2",
        "terminal_id": "term-agy-1",
        "workspace_id": "w1",
        "agent": "agy",
        "agent_status": "done",
        "agent_session": {
            "source": "herdr:antigravity_cli",
            "agent": "agy",
            "kind": "id",
            "value": "agy-parent-1"
        }
    });
    let fixture = support::HerdrFixture::new(&row);
    let (_process, port) = start(&fixture, home.path());

    let mut sse = SseReader::connect(port);
    let (event, snapshot) = sse.next_event();
    assert_eq!(event, "snapshot", "initial event is snapshot");
    assert_eq!(
        snapshot["agents"][0]["status"], "subagent_running",
        "snapshot reflects running subagent"
    );

    // Complete the child subagent by appending its send_message + final response.
    let mut child_file = std::fs::OpenOptions::new()
        .append(true)
        .open(&child_path)
        .expect("open child transcript");
    writeln!(
        child_file,
        "{}",
        json!({
            "step_index": 5,
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-12-06T06:00:50Z",
            "tool_calls": [
                {"name": "send_message", "args": {"Recipient": "\"agy-parent-1\"", "Message": "\"実装完了\""}}
            ]
        })
    )
    .expect("append send_message");
    writeln!(
        child_file,
        "{}",
        json!({
            "step_index": 6,
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-12-06T06:00:51Z",
            "content": "Done."
        })
    )
    .expect("append final response");
    drop(child_file);

    let mut saw_subagent_done = false;
    let mut saw_true_done = false;
    for _ in 0..4 {
        let (name, data) = sse.next_event();
        if name == "subagent_updated" && data["subagents"][0]["status"] == "done" {
            saw_subagent_done = true;
            assert_eq!(data["subagents"][0]["summary"], "実装完了", "child summary");
        }
        if name == "agent_status"
            && data["previous_status"] == "subagent_running"
            && data["status"] == "done"
        {
            saw_true_done = true;
        }
        if saw_subagent_done && saw_true_done {
            break;
        }
    }
    assert!(
        saw_subagent_done,
        "received subagent_updated with done child"
    );
    assert!(
        saw_true_done,
        "received agent_status subagent_running -> done"
    );

    // Transition Herdr status to blocked and expect immediate agent_status event.
    fixture.update(|state| state["row"]["agent_status"] = json!("blocked"));
    let (name, data) = sse.next_event();
    assert_eq!(name, "agent_status", "blocked triggers agent_status");
    assert_eq!(data["status"], "blocked", "status transitioned to blocked");

    // Add a second pane and expect agents_changed.
    fixture.update(|state| {
        state["extra_rows"] = json!([{
            "pane_id": "w1:p9",
            "terminal_id": "term-new",
            "workspace_id": "w1",
            "agent": "codex",
            "agent_status": "working"
        }]);
    });
    let (name, data) = sse.next_event();
    assert_eq!(name, "agents_changed", "new pane triggers agents_changed");
    assert_eq!(data["added"], json!(["w1:p9"]), "added pane reported");
}

fn append_agy_lines(path: &std::path::Path, lines: &[Value]) {
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open transcript for append");
    for line in lines {
        writeln!(file, "{line}").expect("append transcript line");
    }
}

fn seed_moca_background_parent(home: &std::path::Path, parent_id: &str) -> std::path::PathBuf {
    write_agy_transcript(
        home,
        parent_id,
        &[
            json!({
                "step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-09T05:00:00Z",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"cargo test\""}}]
            }),
            json!({
                "step_index": 1, "type": "GENERIC", "status": "RUNNING",
                "created_at": "2026-12-09T05:00:05Z",
                "content": format!("Created At: 2026-12-09T14:00:05+09:00\nTool is running as a background task with task id: {parent_id}/task-1\nTask Description: cargo test")
            }),
            json!({
                "step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-09T05:00:06Z",
                "content": "テスト実行中です。"
            }),
        ],
    )
}

fn handoff_to_running_child(
    home: &std::path::Path,
    parent_path: &std::path::Path,
    parent_id: &str,
    child_id: &str,
) -> std::path::PathBuf {
    let child_path = write_agy_transcript(
        home,
        child_id,
        &[
            json!({
                "step_index": 0, "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-12-09T05:00:10Z",
                "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-09T05:00:10Z sender={parent_id} priority=MESSAGE_PRIORITY_HIGH content=verify\n</SYSTEM_MESSAGE>")
            }),
            json!({
                "step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-09T05:00:12Z",
                "tool_calls": [{"name": "run_command", "args": {"toolSummary": "\"Verify\""}}]
            }),
        ],
    );
    append_agy_lines(
        parent_path,
        &[
            json!({
                "step_index": 3, "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-12-09T05:00:09Z",
                "content": format!("<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-09T05:00:09Z sender={parent_id}/task-1 priority=MESSAGE_PRIORITY_HIGH content=Task id \"{parent_id}/task-1\" finished with result:\nCommand exited with code 0.\n</SYSTEM_MESSAGE>")
            }),
            json!({
                "step_index": 4, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-09T05:00:10Z",
                "tool_calls": [{"name": "invoke_subagent", "args": {"Role": "\"Verifier\"", "Prompt": "\"verify\""}}]
            }),
            json!({
                "step_index": 5, "type": "GENERIC", "status": "DONE",
                "created_at": "2026-12-09T05:00:10Z",
                "content": format!("Created the following subagent:\n{{\"conversationId\": \"{child_id}\"}}")
            }),
            json!({
                "step_index": 6, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-09T05:00:11Z",
                "content": "検証をサブエージェントへ委譲しました。"
            }),
        ],
    );
    child_path
}

#[test]
fn agy_parent_background_work_and_child_session_handoff_stay_consistent_over_http_and_sse() {
    let home = tempfile::tempdir().expect("create temp HOME");
    let parent_id = "agy-moca-parent";
    let child_id = "agy-moca-child";
    let parent_path = seed_moca_background_parent(home.path(), parent_id);

    let row = json!({
        "pane_id": "w1:p2",
        "terminal_id": "term-agy-moca",
        "workspace_id": "w1",
        "agent": "agy",
        "agent_status": "idle",
        "agent_session": {
            "source": "herdr:antigravity_cli",
            "agent": "agy",
            "kind": "id",
            "value": parent_id
        }
    });
    let fixture = support::HerdrFixture::new(&row);
    let (_process, port) = start(&fixture, home.path());

    let (status, overview) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "{overview}");
    assert_eq!(overview["agents"][0]["status"], "working");

    let mut sse = SseReader::connect(port);
    let (event, snapshot) = sse.next_event();
    assert_eq!(event, "snapshot");
    assert_eq!(snapshot["agents"][0]["status"], "working");

    let child_path = handoff_to_running_child(home.path(), &parent_path, parent_id, child_id);
    fixture.update(|state| {
        state["row"]["agent_session"]["value"] = json!(child_id);
        state["row"]["agent_status"] = json!("idle");
    });

    let mut saw_subagent_running = false;
    for _ in 0..5 {
        let (name, data) = sse.next_event();
        if name == "agent_status" && data["status"] == "subagent_running" {
            saw_subagent_running = true;
            assert_eq!(data["agent"]["subagents"][0]["conversation_id"], child_id);
            assert_eq!(data["agent"]["subagents"][0]["status"], "running");
            break;
        }
    }
    assert!(saw_subagent_running);

    append_agy_lines(
        &child_path,
        &[json!({
            "step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-12-09T05:00:20Z",
            "content": "All checks passed."
        })],
    );
    let mut saw_settled = false;
    for _ in 0..5 {
        let (name, data) = sse.next_event();
        if name == "agent_status" && data["status"] == "idle" {
            saw_settled = true;
            break;
        }
    }
    assert!(saw_settled);
}

fn start_with_bin_dir(
    fixture: &support::HerdrFixture,
    home: &std::path::Path,
    bin_dir: &std::path::Path,
) -> (Process, u16) {
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("reserve a free local port")
        .port();
    let base_path = std::env::var_os("PATH").unwrap_or_default();
    let mut path_entries = vec![bin_dir.to_path_buf()];
    path_entries.extend(std::env::split_paths(&base_path));
    let joined_path = std::env::join_paths(path_entries).expect("join PATH");
    let process = Process(
        Command::new(env!("CARGO_BIN_EXE_agent-talk"))
            .arg("daemon")
            .env("HOME", home)
            .env("PATH", joined_path)
            .env("HERDR_SOCKET_PATH", fixture.socket())
            .env("HERDR_SESSION", "ignored-when-a-socket-is-given")
            .env_remove("AGENT_TALK_HERDR_SOCKET")
            .env("PORT", port.to_string())
            .env("AGENT_TALK_HTTP_ADDR", "invalid-legacy-address")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn agent-talk daemon"),
    );
    for attempt in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        assert!(attempt < 99, "daemon did not start");
        thread::sleep(Duration::from_millis(20));
    }
    (process, port)
}

fn install_fake_herdr(dir: &std::path::Path, state_dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        r#"#!/usr/bin/env python3
import base64, json, os, signal, sys, time

state_dir = {state_dir:?}
args = sys.argv[1:]
if len(args) < 4 or args[0:2] != ["terminal", "session"]:
    sys.stderr.write(f"unexpected args: {{args}}\n")
    sys.exit(2)

mode = args[2]
pane = args[3]
cols, rows = 80, 24
i = 4
while i < len(args):
    if args[i] == "--cols" and i + 1 < len(args):
        cols = int(args[i + 1])
        i += 2
    elif args[i] == "--rows" and i + 1 < len(args):
        rows = int(args[i + 1])
        i += 2
    else:
        i += 1

pid = os.getpid()
with open(os.path.join(state_dir, "pids.log"), "a", encoding="utf-8") as f:
    f.write(f"{{pid}} {{mode}} {{pane}} {{cols}} {{rows}} {{os.environ.get('HERDR_SOCKET_PATH', '')}}\n")

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def frame(seq, text, width=None, height=None, full=False):
    emit({{
        "type": "terminal.frame",
        "seq": seq,
        "full": full,
        "width": width or cols,
        "height": height or rows,
        "encoding": "ansi",
        "bytes": base64.b64encode(text.encode("utf-8")).decode("ascii"),
    }})

if mode == "control":
    if os.path.exists(os.path.join(state_dir, "external_lock")):
        emit({{
            "type": "terminal.closed",
            "reason": "terminal attach failed: terminal term-1 already has an attached client; retry with --takeover",
        }})
        sys.exit(0)
    frame(1, f"\x1b[32mCTRL:{{pane}}\x1b[0m", full=True)
    seq = 2
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        cmd = json.loads(raw)
        with open(os.path.join(state_dir, "commands.log"), "a", encoding="utf-8") as f:
            f.write(json.dumps(cmd) + "\n")
        kind = cmd.get("type")
        if kind == "terminal.release":
            emit({{"type": "terminal.closed", "reason": "detached"}})
            sys.exit(0)
        elif kind == "terminal.input":
            if cmd.get("text") == "__TAKEOVER__":
                emit({{"type": "terminal.closed", "reason": "control taken over by another client"}})
                sys.exit(0)
            frame(seq, f"INPUT:{{cmd.get('text') or cmd.get('bytes')}}")
            seq += 1
        elif kind == "terminal.resize":
            cols = int(cmd["cols"])
            rows = int(cmd["rows"])
            frame(seq, f"RESIZE:{{cols}}x{{rows}}", width=cols, height=rows, full=True)
            seq += 1
        elif kind == "terminal.scroll":
            frame(seq, f"SCROLL:{{cmd['direction']}}:{{cmd['lines']}}")
            seq += 1
        elif kind == "terminal.mouse":
            frame(seq, f"MOUSE:{{cmd['action']}}:{{cmd.get('button', '')}}:{{cmd['column']}},{{cmd['row']}}")
            seq += 1
    sys.exit(0)
elif mode == "observe":
    frame(1, f"\x1b[36mOBS:{{pane}}\x1b[0m", full=True)
    seq = 2
    while True:
        time.sleep(0.05)
        if os.path.exists(os.path.join(state_dir, "close_observe")):
            emit({{"type": "terminal.closed", "reason": "pane closed"}})
            sys.exit(0)
        if os.path.exists(os.path.join(state_dir, "emit_observe_update")) and seq == 2:
            frame(seq, "LIVE_BROADCAST_FRAME")
            seq += 1
"#,
        state_dir = state_dir.to_string_lossy()
    );
    let path = dir.join("herdr");
    std::fs::write(&path, script).expect("write fake herdr");
    let mut perms = std::fs::metadata(&path)
        .expect("fake herdr metadata")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).expect("chmod fake herdr");
}

fn pid_is_gone_and_not_zombie(pid: u32) -> bool {
    let stat_path = format!("/proc/{pid}/stat");
    match std::fs::read_to_string(stat_path) {
        Err(_) => true,
        Ok(content) => content
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.chars().next())
            .is_some_and(|state| state == 'X'),
    }
}

async fn next_ws_json(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for WebSocket message")
            .expect("WebSocket stream stayed open")
            .expect("WebSocket frame decoded cleanly");
        match frame {
            Message::Text(text) => {
                return serde_json::from_str(&text)
                    .unwrap_or_else(|err| panic!("invalid JSON from WebSocket ({err}): {text}"));
            }
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected WebSocket frame: {other:?}"),
        }
    }
}

async fn next_ws_of_type(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    expected_type: &str,
) -> Value {
    for _ in 0..16 {
        let message = next_ws_json(ws).await;
        if message["type"] == expected_type {
            return message;
        }
    }
    panic!("did not receive WebSocket message of type `{expected_type}`");
}

async fn send_ws_json(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    value: &Value,
) {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    ws.send(Message::Text(value.to_string().into()))
        .await
        .expect("send WebSocket JSON command");
}

async fn connect_terminal_ws(
    port: u16,
    path: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let url = format!("ws://127.0.0.1:{port}{path}");
    let mut req = url.into_client_request().expect("build ws request");
    req.headers_mut().insert(
        "Origin",
        format!("http://127.0.0.1:{port}")
            .parse()
            .expect("same-origin header"),
    );
    let (ws, response) = tokio_tungstenite::connect_async(req)
        .await
        .expect("connect to terminal WebSocket");
    assert_eq!(
        response.status().as_u16(),
        101,
        "WebSocket upgrade returns 101 Switching Protocols"
    );
    ws
}

#[test]
fn terminal_ws_validates_upgrade_origin_and_session() {
    let home = tempfile::tempdir().expect("create temp HOME");
    let row = json!({"pane_id":"w1:p2","terminal_id":"term-1","workspace_id":"w1","agent":"agy","agent_status":"idle"});
    let fixture = support::HerdrFixture::new(&row);
    let (_process, port) = start(&fixture, home.path());
    let agents = request(port, "GET", "/api/agents", None, "").1;
    let token = agents["agents"][0]["session_id"]
        .as_str()
        .expect("agent has session token");

    assert_eq!(
        request(port, "GET", "/api/agents/w1:p2/terminal/ws", None, "").0,
        400,
        "plain HTTP GET without WebSocket upgrade headers returns 400"
    );
    let ws_headers = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    assert_eq!(
        request(
            port,
            "GET",
            "/api/agents/w1:p2/terminal/ws",
            None,
            &format!("{ws_headers}Origin: https://unrelated.example\r\n")
        )
        .0,
        403,
        "cross-origin WebSocket upgrade is rejected"
    );
    assert_eq!(
        request(
            port,
            "GET",
            "/api/agents/w9:p9/terminal/ws",
            None,
            ws_headers
        )
        .0,
        404,
        "unknown pane returns 404 before upgrade"
    );
    assert_eq!(
        request(
            port,
            "GET",
            "/api/agents/not-a-pane/terminal/ws",
            None,
            ws_headers
        )
        .0,
        400,
        "invalid pane id returns 400 before upgrade"
    );
    assert_eq!(
        request(
            port,
            "GET",
            "/api/agents/w1:p2/terminal/ws?cols=0",
            None,
            ws_headers
        )
        .0,
        400,
        "out-of-range cols returns 400"
    );
    assert_eq!(
        request(
            port,
            "GET",
            "/api/agents/w1:p2/terminal/ws?session=wrong",
            None,
            ws_headers
        )
        .0,
        409,
        "mismatched session returns 409"
    );
    // Existing screen and keys APIs remain intact alongside terminal/ws.
    assert_eq!(
        request(
            port,
            "GET",
            &format!("/api/screen?pane=w1%3Ap2&terminal=term-1&session={token}"),
            None,
            ""
        )
        .0,
        200,
        "existing /api/screen stays backward compatible"
    );
    assert_eq!(
        request(
            port,
            "POST",
            "/api/keys",
            Some(&json!({"pane_id":"w1:p2","session_id":token,"keys":["enter"]})),
            ""
        )
        .0,
        200,
        "existing /api/keys stays backward compatible"
    );
}

type TestWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[tokio::test]
async fn terminal_ws_streams_observe_switches_control_handles_conflicts_and_reaps_children() {
    let home = tempfile::tempdir().expect("create temp HOME");
    let bin_dir = tempfile::tempdir().expect("create fake bin dir");
    let state_dir = tempfile::tempdir().expect("create fake herdr state dir");
    install_fake_herdr(bin_dir.path(), state_dir.path());

    let row = json!({"pane_id":"w1:p2","terminal_id":"term-1","workspace_id":"w1","agent":"agy","agent_status":"idle"});
    let fixture = support::HerdrFixture::new(&row);
    let (_process, port) = start_with_bin_dir(&fixture, home.path(), bin_dir.path());

    let mut ws_a = connect_terminal_ws(port, "/api/agents/w1:p2/terminal/ws?cols=80&rows=24").await;
    let mut ws_b = connect_terminal_ws(port, "/api/agents/w1%3Ap2/terminal/ws").await;

    assert_concurrent_observe_and_external_conflict(&mut ws_a, &mut ws_b, state_dir.path()).await;
    assert_control_commands_and_release(&mut ws_a, &mut ws_b).await;
    assert_takeover_fallback(&mut ws_b).await;

    // Client A acquires control again, then abruptly disconnects -> child is reaped & slot freed.
    send_ws_json(&mut ws_a, &json!({"type":"terminal.mode","mode":"control"})).await;
    assert_eq!(
        next_ws_of_type(&mut ws_a, "terminal.mode").await["mode"],
        "control",
        "client A re-acquires control"
    );
    let _ = next_ws_of_type(&mut ws_a, "terminal.frame").await;
    drop(ws_a);
    drop(ws_b);

    assert_children_reaped_and_commands_recorded(state_dir.path(), port).await;
}

async fn assert_concurrent_observe_and_external_conflict(
    ws_a: &mut TestWs,
    ws_b: &mut TestWs,
    state_dir: &std::path::Path,
) {
    let mode_a = next_ws_json(ws_a).await;
    assert_eq!(mode_a["type"], "terminal.mode", "initial mode for client A");
    assert_eq!(mode_a["mode"], "observe", "client A starts in observe");
    let frame_a = next_ws_json(ws_a).await;
    assert_eq!(
        frame_a["type"], "terminal.frame",
        "client A gets ANSI frame"
    );
    assert_eq!(frame_a["encoding"], "ansi", "frame encoding is ansi");

    let mode_b = next_ws_json(ws_b).await;
    assert_eq!(mode_b["mode"], "observe", "client B starts in observe");
    assert_eq!(
        next_ws_json(ws_b).await["type"],
        "terminal.frame",
        "client B concurrently receives observe frame"
    );

    std::fs::write(state_dir.join("emit_observe_update"), "1").expect("trigger observe update");
    assert_eq!(
        next_ws_json(ws_a).await["seq"],
        2,
        "observer A receives live stream frame"
    );
    assert_eq!(
        next_ws_json(ws_b).await["seq"],
        2,
        "observer B receives live stream frame"
    );

    // Sending input in observe mode is rejected without switching modes.
    send_ws_json(ws_a, &json!({"type":"terminal.input","text":"ls\r"})).await;
    let err_a = next_ws_json(ws_a).await;
    assert_eq!(err_a["type"], "terminal.error", "observe rejects input");
    assert_eq!(
        err_a["code"], "control_required",
        "error code is control_required"
    );

    // External controller conflict (e.g. PC TUI holding control) notifies and stays in observe.
    std::fs::write(state_dir.join("external_lock"), "1").expect("set external lock");
    send_ws_json(ws_a, &json!({"type":"terminal.mode","mode":"control"})).await;
    let conflict = next_ws_json(ws_a).await;
    assert_eq!(conflict["type"], "terminal.mode", "conflict reports mode");
    assert_eq!(
        conflict["mode"], "observe",
        "conflict safely stays in observe"
    );
    assert_eq!(
        conflict["code"], "control_conflict",
        "external lock reports control_conflict"
    );
    std::fs::remove_file(state_dir.join("external_lock")).expect("clear external lock");
}

async fn assert_control_commands_and_release(ws_a: &mut TestWs, ws_b: &mut TestWs) {
    // Client A acquires control; client B gets in-process control_conflict.
    send_ws_json(
        ws_a,
        &json!({"type":"terminal.mode","mode":"control","cols":100,"rows":30}),
    )
    .await;
    let ctrl_mode = next_ws_json(ws_a).await;
    assert_eq!(ctrl_mode["mode"], "control", "client A switched to control");
    assert_eq!(ctrl_mode["cols"], 100, "control cols reflected");
    assert_eq!(ctrl_mode["rows"], 30, "control rows reflected");
    assert_eq!(
        next_ws_json(ws_a).await["type"],
        "terminal.frame",
        "control delivers initial frame"
    );

    send_ws_json(ws_b, &json!({"type":"terminal.mode","mode":"control"})).await;
    let busy_b = next_ws_json(ws_b).await;
    assert_eq!(
        busy_b["mode"], "observe",
        "client B stays in observe on conflict"
    );
    assert_eq!(
        busy_b["code"], "control_conflict",
        "in-process contention reports control_conflict"
    );

    // Client A sends input, resize, scroll, and mouse commands through control.
    send_ws_json(ws_a, &json!({"type":"terminal.input","text":"pwd\r"})).await;
    assert_eq!(
        next_ws_json(ws_a).await["type"],
        "terminal.frame",
        "input triggers frame"
    );
    send_ws_json(
        ws_a,
        &json!({"type":"terminal.resize","cols":110,"rows":35}),
    )
    .await;
    let resized = next_ws_json(ws_a).await;
    assert_eq!(resized["width"], 110, "resize width forwarded");
    assert_eq!(resized["height"], 35, "resize height forwarded");
    send_ws_json(
        ws_a,
        &json!({"type":"terminal.scroll","direction":"up","lines":5}),
    )
    .await;
    assert_eq!(
        next_ws_json(ws_a).await["type"],
        "terminal.frame",
        "scroll forwarded"
    );
    send_ws_json(
        ws_a,
        &json!({"type":"terminal.mouse","action":"down","button":"left","column":4,"row":2}),
    )
    .await;
    assert_eq!(
        next_ws_json(ws_a).await["type"],
        "terminal.frame",
        "mouse forwarded"
    );

    // Client A switches back to observe, releasing control cleanly so client B can acquire it.
    send_ws_json(ws_a, &json!({"type":"terminal.mode","mode":"observe"})).await;
    let back_obs = next_ws_json(ws_a).await;
    assert_eq!(back_obs["mode"], "observe", "client A returned to observe");
    assert_eq!(back_obs["reason"], "released", "release reason reported");
    assert_eq!(
        next_ws_json(ws_a).await["type"],
        "terminal.frame",
        "observe resumes frames after release"
    );
}

async fn assert_takeover_fallback(ws_b: &mut TestWs) {
    // Client B acquires control, then experiences unexpected takeover -> safe fallback to observe.
    send_ws_json(ws_b, &json!({"type":"terminal.mode","mode":"control"})).await;
    assert_eq!(
        next_ws_json(ws_b).await["mode"],
        "control",
        "client B acquires control after client A released"
    );
    assert_eq!(
        next_ws_json(ws_b).await["type"],
        "terminal.frame",
        "client B receives control frame"
    );
    send_ws_json(
        ws_b,
        &json!({"type":"terminal.input","text":"__TAKEOVER__"}),
    )
    .await;
    let fallback = next_ws_json(ws_b).await;
    assert_eq!(
        fallback["type"], "terminal.mode",
        "takeover emits mode fallback"
    );
    assert_eq!(
        fallback["mode"], "observe",
        "takeover falls back to observe"
    );
    assert_eq!(
        fallback["code"], "control_lost",
        "takeover reports control_lost"
    );
    assert_eq!(
        next_ws_json(ws_b).await["type"],
        "terminal.frame",
        "observe resumes after takeover"
    );
}

async fn assert_children_reaped_and_commands_recorded(state_dir: &std::path::Path, port: u16) {
    let pids_raw = std::fs::read_to_string(state_dir.join("pids.log")).expect("read pids log");
    let pids: Vec<u32> = pids_raw
        .lines()
        .filter_map(|line| line.split_whitespace().next()?.parse().ok())
        .collect();
    assert!(!pids.is_empty(), "spawned herdr child processes recorded");
    for attempt in 0..40 {
        if pids.iter().all(|&pid| pid_is_gone_and_not_zombie(pid)) {
            break;
        }
        assert!(
            attempt < 39,
            "leftover or zombie herdr child processes remain: {pids:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let commands_raw =
        std::fs::read_to_string(state_dir.join("commands.log")).expect("read commands log");
    let commands: Vec<Value> = commands_raw
        .lines()
        .map(|line| serde_json::from_str(line).expect("command JSON"))
        .collect();
    assert!(
        commands
            .iter()
            .any(|c| c == &json!({"type":"terminal.input","text":"pwd\r"})),
        "input command recorded: {commands:?}"
    );
    assert!(
        commands
            .iter()
            .any(|c| c == &json!({"type":"terminal.resize","cols":110,"rows":35})),
        "resize command recorded: {commands:?}"
    );
    assert!(
        commands
            .iter()
            .any(|c| c == &json!({"type":"terminal.scroll","direction":"up","lines":5})),
        "scroll command recorded: {commands:?}"
    );
    assert!(
        commands.iter().any(|c| c
            == &json!({"type":"terminal.mouse","action":"down","button":"left","column":4,"row":2})),
        "mouse command recorded: {commands:?}"
    );
    assert!(
        commands
            .iter()
            .filter(|c| c["type"] == "terminal.release")
            .count()
            >= 2,
        "terminal.release sent on mode switch and disconnect: {commands:?}"
    );

    // Confirm a fresh client can still acquire control after the previous abrupt disconnect.
    let mut ws_c = connect_terminal_ws(port, "/api/agents/w1:p2/terminal/ws").await;
    assert_eq!(
        next_ws_json(&mut ws_c).await["mode"],
        "observe",
        "fresh client starts in observe"
    );
    let _ = next_ws_json(&mut ws_c).await;
    send_ws_json(&mut ws_c, &json!({"type":"terminal.mode","mode":"control"})).await;
    assert_eq!(
        next_ws_json(&mut ws_c).await["mode"],
        "control",
        "control slot was freed on disconnect"
    );
    drop(ws_c);
}

fn assert_seeded_defaults(port: u16) {
    let (status, snippets) = request(port, "GET", "/api/snippets", None, "");
    assert_eq!(status, 200, "GET /api/snippets succeeds: {snippets}");
    let seeded_snippets = snippets["snippets"].as_array().expect("snippets array");
    assert!(
        seeded_snippets.len() >= 4,
        "seeded practical snippets: {snippets}"
    );
    assert!(
        seeded_snippets.iter().any(|s| s["title"]
            .as_str()
            .unwrap_or_default()
            .contains("タスクを全部片付けて")),
        "includes default task-work snippet"
    );

    let (status, presets) = request(port, "GET", "/api/presets", None, "");
    assert_eq!(status, 200, "GET /api/presets succeeds: {presets}");
    let seeded_presets = presets["presets"].as_array().expect("presets array");
    assert!(
        seeded_presets.len() >= 3,
        "seeded practical presets: {presets}"
    );
    for preset in seeded_presets {
        for arg in preset["args"].as_array().expect("args array") {
            let text = arg.as_str().unwrap_or_default();
            assert!(
                !text.contains("effort:medium") && !text.contains("--effort"),
                "no preset hardcodes effort:medium: {preset}"
            );
        }
    }
}

fn exercise_snippet_crud(port: u16) {
    let (status, _) = request(
        port,
        "POST",
        "/api/snippets",
        Some(&json!({"title":"Evil","body":"nope"})),
        "Origin: https://evil.example\r\n",
    );
    assert_eq!(status, 403, "cross-origin snippet write rejected");

    let (status, created) = request(
        port,
        "POST",
        "/api/snippets",
        Some(&json!({
            "id": "deploy-check",
            "title": "デプロイ確認",
            "body": "{{repo}} の {{branch}} を確認して",
            "category": "運用",
            "order": 1
        })),
        "",
    );
    assert_eq!(status, 201, "POST /api/snippets creates: {created}");
    assert_eq!(
        created["snippet"]["variables"],
        json!(["repo", "branch"]),
        "extracts placeholder slots"
    );

    let (status, updated) = request(
        port,
        "PUT",
        "/api/snippets/deploy-check",
        Some(&json!({
            "title": "リリース確認",
            "body": "{{task}} を実行して",
            "category": "運用",
            "order": 2
        })),
        "",
    );
    assert_eq!(status, 200, "PUT /api/snippets/:id updates: {updated}");
    assert_eq!(
        updated["snippet"]["variables"],
        json!(["task"]),
        "recomputes placeholder slots on update"
    );

    let (status, created_tmp) = request(
        port,
        "POST",
        "/api/snippets",
        Some(&json!({"id":"temp-snip","title":"一時","body":"消す"})),
        "",
    );
    assert_eq!(status, 201, "create temp snippet: {created_tmp}");
    let (status, deleted) = request(port, "DELETE", "/api/snippets/temp-snip", None, "");
    assert_eq!(status, 200, "DELETE /api/snippets/:id deletes: {deleted}");
    assert_eq!(deleted["status"], "deleted", "delete receipt");
}

fn exercise_preset_crud_and_launch(port: u16, fixture: &support::HerdrFixture) {
    let (status, created_preset) = request(
        port,
        "POST",
        "/api/presets",
        Some(&json!({
            "id": "claude-auto",
            "name": "Claude 自動",
            "kind": "claude",
            "args": ["--dangerously-skip-permissions"],
            "cwd": "/tmp",
            "label": "auto",
            "order": 1
        })),
        "",
    );
    assert_eq!(status, 201, "POST /api/presets creates: {created_preset}");

    let (status, launch) = request(
        port,
        "POST",
        "/api/panes",
        Some(&json!({
            "placement": {"kind": "workspace"},
            "preset_id": "claude-auto"
        })),
        "",
    );
    assert_eq!(
        status, 200,
        "POST /api/panes with preset_id succeeds: {launch}"
    );
    assert_eq!(launch["started"], true, "agent started from preset");
    let start_call = fixture
        .calls()
        .into_iter()
        .find(|call| call[0] == "agent.start")
        .expect("Herdr received agent.start");
    assert_eq!(start_call[1]["kind"], "claude", "preset kind forwarded");
    assert_eq!(
        start_call[1]["args"],
        json!(["--dangerously-skip-permissions"]),
        "preset args forwarded to Herdr agent.start"
    );

    let (status, _) = request(
        port,
        "POST",
        "/api/panes",
        Some(&json!({"placement": {"kind": "workspace"}, "preset_id": "missing"})),
        "",
    );
    assert_eq!(status, 404, "unknown preset_id returns 404");
}

#[test]
fn snippets_presets_and_bindings_crud_persist_across_restart_and_launch_from_preset() {
    let home = tempfile::tempdir().expect("create isolated HOME");
    let row = json!({
        "pane_id": "w1:p2",
        "terminal_id": "terminal-1",
        "workspace_id": "w1",
        "tab_id": "w1:t1",
        "name": "agent-talkd",
        "agent": "agy",
        "agent_status": "idle"
    });
    let fixture = support::HerdrFixture::new(&row);
    let (process, port) = start(&fixture, home.path());

    assert_seeded_defaults(port);
    exercise_snippet_crud(port);
    exercise_preset_crud_and_launch(port, &fixture);

    // Binding CRUD + unlinked task-server behavior (never 500).
    let (status, bound) = request(
        port,
        "PUT",
        "/api/bindings/w1%3Ap2",
        Some(&json!({"project": "sunny-side/agent-talkd", "tag": "agent-talk"})),
        "",
    );
    assert_eq!(status, 200, "PUT /api/bindings/:target succeeds: {bound}");
    assert_eq!(bound["binding"]["target"], "w1:p2", "decoded target saved");

    let (status, summary) = request(port, "GET", "/api/tasks/summary", None, "");
    assert_eq!(
        status, 200,
        "GET /api/tasks/summary succeeds when unset: {summary}"
    );
    assert_eq!(summary["configured"], false, "unconfigured when env unset");
    assert_eq!(summary["available"], false, "unavailable when env unset");

    let (status, agents) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "GET /api/agents succeeds: {agents}");
    let bound_agent = agents["agents"]
        .as_array()
        .expect("agents array")
        .iter()
        .find(|agent| agent["pane_id"] == "w1:p2")
        .expect("w1:p2 present");
    assert_eq!(bound_agent["tasks"]["linked"], false, "binding unlinked");
    assert!(
        bound_agent["tasks"].get("ready_count").is_none(),
        "ready_count omitted when unlinked"
    );

    // Restart daemon with same HOME and confirm persistence across restarts.
    drop(process);
    let (_restarted, port2) = start(&fixture, home.path());
    let (_, persisted_snippets) = request(port2, "GET", "/api/snippets", None, "");
    assert!(
        persisted_snippets["snippets"]
            .as_array()
            .expect("snippets array")
            .iter()
            .any(|s| s["id"] == "deploy-check" && s["title"] == "リリース確認"),
        "updated snippet persisted across restart: {persisted_snippets}"
    );
    let (_, persisted_presets) = request(port2, "GET", "/api/presets", None, "");
    assert!(
        persisted_presets["presets"]
            .as_array()
            .expect("presets array")
            .iter()
            .any(|p| p["id"] == "claude-auto"),
        "created preset persisted across restart: {persisted_presets}"
    );
    let (_, persisted_bindings) = request(port2, "GET", "/api/bindings", None, "");
    assert_eq!(
        persisted_bindings["bindings"].as_array().map(Vec::len),
        Some(1),
        "binding persisted across restart: {persisted_bindings}"
    );

    let (status, _) = request(port2, "DELETE", "/api/bindings/w1%3Ap2", None, "");
    assert_eq!(status, 200, "DELETE /api/bindings/:target succeeds");
    let (_, agents_after) = request(port2, "GET", "/api/agents", None, "");
    let unbound_agent = agents_after["agents"]
        .as_array()
        .expect("agents array")
        .iter()
        .find(|agent| agent["pane_id"] == "w1:p2")
        .expect("w1:p2 present");
    assert!(
        unbound_agent.get("tasks").is_none(),
        "tasks omitted once binding is deleted"
    );
}

fn mock_task_list_page() -> Value {
    json!({
        "tasks": [
            {
                "id": "t-ready-1",
                "status": "ready",
                "title": "Build snippets API",
                "project": "sunny-side/agent-talkd",
                "priority": 20,
                "tags": ["agent-talk", "backend"],
                "updated_at": "2026-12-06T06:00:00Z"
            },
            {
                "id": "t-blocked-dep",
                "status": "ready",
                "title": "Build cockpit UI",
                "project": "sunny-side/agent-talkd",
                "priority": 15,
                "depends_on": ["t-ready-1"],
                "unresolved_depends_on": ["t-ready-1"],
                "tags": ["agent-talk", "ui"],
                "updated_at": "2026-12-06T06:01:00Z"
            },
            {
                "id": "t-wip-1",
                "status": "wip",
                "title": "In flight work",
                "project": "sunny-side/agent-talkd",
                "priority": 10,
                "tags": ["agent-talk"],
                "updated_at": "2026-12-06T06:02:00Z"
            },
            {
                "id": "t-infra-1",
                "status": "ready",
                "title": "Update nginx",
                "project": "sunny-side/home-server",
                "priority": 5,
                "tags": ["infra"],
                "updated_at": "2026-12-06T06:03:00Z"
            }
        ],
        "counts": {
            "ideas": 1,
            "draft": 0,
            "ready": 3,
            "wip": 1,
            "blocked": 0,
            "done": 12
        },
        "total": 4,
        "next_offset": null
    })
}

fn handle_mock_mcp_connection(mut stream: TcpStream) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut header_end = None;
    let mut content_length = 0usize;
    while let Ok(read) = stream.read(&mut chunk) {
        if read == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..read]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&buf[..pos]);
            for line in head.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_length
        {
            break;
        }
    }
    let Some(end) = header_end else {
        return;
    };
    let body: Value = serde_json::from_slice(&buf[end..end + content_length]).unwrap_or_default();
    let (status_line, extra_headers, resp_body) = match body["method"].as_str().unwrap_or_default()
    {
        "initialize" => (
            "HTTP/1.1 200 OK",
            "Content-Type: text/event-stream\r\nMcp-Session-Id: mock-sess-1\r\n",
            format!(
                "data: {}\n\n",
                json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "task-server", "version": "0.1.0"}
                    }
                })
            ),
        ),
        "notifications/initialized" => (
            "HTTP/1.1 202 Accepted",
            "Content-Type: application/json\r\n",
            String::new(),
        ),
        "tools/call" => (
            "HTTP/1.1 200 OK",
            "Content-Type: text/event-stream\r\n",
            format!(
                "id: 0\ndata: {}\n\n",
                json!({
                    "jsonrpc": "2.0",
                    "id": body["id"],
                    "result": {
                        "isError": false,
                        "structuredContent": mock_task_list_page()
                    }
                })
            ),
        ),
        _ => (
            "HTTP/1.1 400 Bad Request",
            "Content-Type: application/json\r\n",
            "{}".into(),
        ),
    };
    let _ = write!(
        stream,
        "{status_line}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
        resp_body.len()
    );
}

fn spawn_mock_task_server() -> (
    u16,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread::JoinHandle<()>,
) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let running = Arc::new(AtomicBool::new(true));
    let running_server = Arc::clone(&running);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock task-server");
    let mock_port = listener.local_addr().expect("mock task-server addr").port();
    listener
        .set_nonblocking(true)
        .expect("set mock task-server nonblocking");
    let handle = thread::spawn(move || {
        while running_server.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => handle_mock_mcp_connection(stream),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (mock_port, running, handle)
}

#[test]
fn task_server_mcp_integration_enriches_summary_and_agents_and_handles_outage() {
    use std::sync::atomic::Ordering;

    let (mock_port, running, server_thread) = spawn_mock_task_server();
    let home = tempfile::tempdir().expect("create isolated HOME");
    let row = json!({
        "pane_id": "w1:p2",
        "terminal_id": "terminal-1",
        "workspace_id": "w1",
        "tab_id": "w1:t1",
        "name": "agent-talkd",
        "agent": "agy",
        "agent_status": "idle"
    });
    let fixture = support::HerdrFixture::new(&row);
    fixture.update(|state| {
        state["extra_rows"] = json!([{
            "pane_id": "w1:p3",
            "terminal_id": "terminal-2",
            "workspace_id": "w1",
            "tab_id": "w1:t1",
            "name": "infra-ops",
            "agent": "codex",
            "agent_status": "idle"
        }]);
    });

    let task_url = format!("http://127.0.0.1:{mock_port}/mcp");
    let (_process, port) = start_with_env(&fixture, home.path(), &[("TASK_SERVER_URL", &task_url)]);

    let (status, summary) = request(port, "GET", "/api/tasks/summary", None, "");
    assert_eq!(status, 200, "GET /api/tasks/summary succeeds: {summary}");
    assert_eq!(summary["configured"], true, "configured=true");
    assert_eq!(summary["available"], true, "available=true");
    assert_eq!(summary["counts"]["ready"], 3, "overall ready count");
    assert_eq!(
        summary["projects"][0]["name"], "sunny-side/agent-talkd",
        "top project sorted first"
    );
    assert_eq!(
        summary["projects"][0]["ready"], 1,
        "only runnable ready counted in ready"
    );

    let (status, filtered) = request(
        port,
        "GET",
        "/api/tasks/summary?project=sunny-side%2Fagent-talkd&ready_only=true",
        None,
        "",
    );
    assert_eq!(status, 200, "filtered summary succeeds: {filtered}");
    assert_eq!(
        filtered["tasks"].as_array().map(Vec::len),
        Some(1),
        "only runnable task matches"
    );
    assert_eq!(filtered["tasks"][0]["id"], "t-ready-1", "expected task id");

    assert_eq!(
        request(
            port,
            "PUT",
            "/api/bindings",
            Some(&json!({"target": "w1:p2", "project": "sunny-side/agent-talkd"})),
            "",
        )
        .0,
        200,
        "bind w1:p2 by pane_id"
    );
    assert_eq!(
        request(
            port,
            "PUT",
            "/api/bindings",
            Some(&json!({"target": "infra-ops", "tag": "infra"})),
            "",
        )
        .0,
        200,
        "bind infra-ops by pane name"
    );

    let (status, agents) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "GET /api/agents succeeds: {agents}");
    let list = agents["agents"].as_array().expect("agents array");
    let p2 = list
        .iter()
        .find(|a| a["pane_id"] == "w1:p2")
        .expect("w1:p2");
    assert_eq!(p2["tasks"]["linked"], true, "p2 linked");
    assert_eq!(p2["tasks"]["ready_count"], 1, "p2 runnable ready count");
    assert_eq!(p2["tasks"]["active_count"], 3, "p2 active count");
    let p3 = list
        .iter()
        .find(|a| a["pane_id"] == "w1:p3")
        .expect("w1:p3");
    assert_eq!(p3["tasks"]["linked"], true, "p3 linked by pane name");
    assert_eq!(p3["tasks"]["ready_count"], 1, "p3 runnable ready count");

    // Simulate task-server outage: daemon stays 200 OK with available=false / linked=false.
    running.store(false, Ordering::SeqCst);
    server_thread.join().expect("mock task-server stopped");
    assert_task_server_outage_fallback(port);
}

fn assert_task_server_outage_fallback(port: u16) {
    let (status, down_summary) = request(port, "GET", "/api/tasks/summary", None, "");
    assert_eq!(status, 200, "summary stays 200 on outage: {down_summary}");
    assert_eq!(down_summary["configured"], true, "still configured");
    assert_eq!(down_summary["available"], false, "unavailable on outage");
    assert_eq!(down_summary["tasks"], json!([]), "empty tasks on outage");

    let (status, down_agents) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "agents stays 200 on outage: {down_agents}");
    let p2_down = down_agents["agents"]
        .as_array()
        .expect("agents array")
        .iter()
        .find(|a| a["pane_id"] == "w1:p2")
        .expect("w1:p2");
    assert_eq!(p2_down["tasks"]["linked"], false, "linked=false on outage");
    assert!(
        p2_down["tasks"].get("ready_count").is_none(),
        "ready_count omitted on outage"
    );
}

#[test]
fn messages_endpoint_retries_agent_not_ready_and_falls_back_on_blocked() {
    let directory = tempfile::tempdir().expect("create HOME directory");
    let row = json!({
        "pane_id": "w1:p2",
        "terminal_id": "terminal-new-agy",
        "workspace_id": "w1",
        "agent": "agy",
        "agent_status": "unknown",
    });
    let fixture = support::HerdrFixture::new(&row);
    let (_process, port) = start(&fixture, directory.path());
    let (status, agents) = request(port, "GET", "/api/agents", None, "");
    assert_eq!(status, 200, "{agents}");
    let token = agents["agents"][0]["session_id"]
        .as_str()
        .expect("listed agent has a session token");

    fixture.update(|state| {
        state["not_ready_remaining"] = json!(2);
        state["status_after_ready"] = json!("idle");
    });
    let body = json!({"pane_id": "w1:p2", "session_id": token, "body": "起動直後の指示"});
    let (status, reply) = request(port, "POST", "/api/messages", Some(&body), "");
    assert_eq!(
        status, 200,
        "prompt succeeds after agent_not_ready: {reply}"
    );
    assert_eq!(reply, json!({"status": "submitted", "via": "prompt"}));

    fixture.update(|state| {
        state["row"]["agent_status"] = json!("unknown");
        state["not_ready_remaining"] = json!(2);
        state["status_after_ready"] = json!("blocked");
    });
    let (status, reply) = request(port, "POST", "/api/messages", Some(&body), "");
    assert_eq!(
        status, 200,
        "falls back to input when blocked after agent_not_ready: {reply}"
    );
    assert_eq!(reply, json!({"status": "submitted", "via": "input"}));
}

#[test]
fn projects_endpoint_aggregates_local_repos_panes_presets_and_task_server() {
    use std::sync::atomic::Ordering;

    let (mock_port, running, server_thread) = spawn_mock_task_server();
    let home = tempfile::tempdir().expect("create isolated HOME");
    let projects_root = home.path().join("projects");
    let talkd_main = projects_root.join("sunny-side/agent-talkd/main");
    let home_server = projects_root.join("sunny-side/home-server");
    std::fs::create_dir_all(projects_root.join("sunny-side/agent-talkd/.bare"))
        .expect("create .bare dir");
    std::fs::create_dir_all(&talkd_main).expect("create bare worktree main");
    std::fs::write(talkd_main.join(".git"), "gitdir: ../.bare/worktrees/main\n")
        .expect("write worktree .git");
    std::fs::create_dir_all(home_server.join(".git")).expect("create standard repo .git");

    let row = json!({
        "pane_id": "w1:p2",
        "terminal_id": "terminal-1",
        "workspace_id": "w1",
        "tab_id": "w1:t1",
        "name": "agent-talkd",
        "cwd": talkd_main.to_str().expect("UTF-8 path"),
        "agent": "agy",
        "agent_status": "idle"
    });
    let fixture = support::HerdrFixture::new(&row);
    let task_url = format!("http://127.0.0.1:{mock_port}/mcp");
    let (_process, port) = start_with_env(&fixture, home.path(), &[("TASK_SERVER_URL", &task_url)]);

    // Add a custom preset pointing at a non-repo directory.
    let (status, _) = request(
        port,
        "POST",
        "/api/presets",
        Some(&json!({
            "name": "Ops",
            "kind": "codex",
            "cwd": "/srv/ops"
        })),
        "",
    );
    assert_eq!(status, 201, "preset created");

    let (status, body) = request(port, "GET", "/api/projects", None, "");
    assert_eq!(status, 200, "GET /api/projects succeeds: {body}");
    let projects = body["projects"].as_array().expect("projects array");

    let talkd = projects
        .iter()
        .find(|item| item["project"] == "sunny-side/agent-talkd")
        .expect("agent-talkd candidate");
    assert_eq!(talkd["name"], "agent-talkd", "short name");
    assert_eq!(
        talkd["cwd"],
        talkd_main.to_str().expect("UTF-8 path"),
        "resolved bare main worktree cwd"
    );
    assert_eq!(talkd["active_panes"], 1, "active pane count");
    assert_eq!(talkd["ready_tasks"], 1, "runnable ready task count");
    assert_eq!(
        talkd["sources"],
        json!(["local", "task_server", "pane"]),
        "deduplicated sources"
    );

    let srv = projects
        .iter()
        .find(|item| item["cwd"] == "/srv/ops")
        .expect("preset candidate");
    assert_eq!(srv["name"], "ops", "preset short name");
    assert_eq!(srv["sources"], json!(["preset"]), "preset source");

    let hs = projects
        .iter()
        .find(|item| item["project"] == "sunny-side/home-server")
        .expect("home-server candidate");
    assert_eq!(
        hs["cwd"],
        home_server.to_str().expect("UTF-8 path"),
        "standard repo cwd"
    );

    running.store(false, Ordering::SeqCst);
    server_thread.join().expect("mock task-server stopped");
}
