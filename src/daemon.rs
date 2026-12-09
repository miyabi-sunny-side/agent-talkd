//! Stateless HTTP console. Herdr owns destinations; each CLI owns its transcript.
use std::{
    collections::BTreeMap,
    convert::Infallible,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
    time::Duration,
};

use anyhow::{Context, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body, Frame, Incoming, SizeHint},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    net::TcpListener,
    sync::{Mutex, broadcast::error::RecvError, mpsc},
};

use crate::{
    config::Config,
    events::{self, EventHub},
    herdr::{Format, Herdr, Placement, Rename, Rows},
    history, images, projects,
    store::{BindingInput, PresetInput, SnippetInput, Store, StoreError},
    tasks::TaskServerClient,
    terminal_ws::{self, ControlRegistry},
};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));
}

const MAX_BODY: usize = 64 * 1024;
const SSE_CHANNEL_CAPACITY: usize = 64;
const SSE_KEEPALIVE: Duration = Duration::from_secs(15);

struct SseStream {
    rx: mpsc::Receiver<Bytes>,
}

impl Body for SseStream {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.rx
            .poll_recv(cx)
            .map(|chunk| chunk.map(|bytes| Ok(Frame::data(bytes))))
    }
}

enum HttpBody {
    Full(Full<Bytes>),
    Stream(SseStream),
}

impl Body for HttpBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match self.get_mut() {
            Self::Full(full) => Pin::new(full).poll_frame(cx),
            Self::Stream(stream) => Pin::new(stream).poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Self::Full(full) => full.is_end_stream(),
            Self::Stream(_) => false,
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Full(full) => full.size_hint(),
            Self::Stream(_) => SizeHint::default(),
        }
    }
}

type HttpResponse = Response<HttpBody>;

struct Console {
    herdr: Arc<Herdr>,
    store: Arc<Store>,
    tasks: Arc<TaskServerClient>,
    events: EventHub,
    controls: Arc<ControlRegistry>,
    home: PathBuf,
    projects_dir: PathBuf,
    images: PathBuf,
    // Prevent two browser submissions from interleaving in a terminal input field.
    input: Mutex<()>,
}

pub async fn run(config: Config) -> Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(config.log_level)
        .with_writer(std::io::stderr)
        .try_init()
        .ok();
    let listener = TcpListener::bind(config.http_addr)
        .await
        .context("cannot bind HTTP listener")?;
    let store = Arc::new(Store::open(config.data_dir, &config.home)?);
    let tasks = Arc::new(TaskServerClient::new(config.task_server_url));
    let herdr = Arc::new(Herdr::new(config.herdr_socket));
    let events = EventHub::start(
        Arc::clone(&herdr),
        config.home.clone(),
        Arc::clone(&store),
        Arc::clone(&tasks),
    );
    let console = Arc::new(Console {
        herdr,
        store,
        tasks,
        events,
        controls: Arc::new(ControlRegistry::new()),
        images: images::directory(&config.home),
        projects_dir: config.projects_dir,
        home: config.home,
        input: Mutex::new(()),
    });
    let directory = console.images.clone();
    tokio::spawn(async move {
        loop {
            let directory = directory.clone();
            match tokio::task::spawn_blocking(move || {
                images::sweep(&directory, std::time::SystemTime::now())
            })
            .await
            {
                Ok(Ok(0)) => {}
                Ok(Ok(removed)) => tracing::info!(removed, "expired images removed"),
                Ok(Err(error)) => tracing::warn!(%error, "cannot remove expired images"),
                Err(error) => tracing::warn!(%error, "image cleanup stopped"),
            }
            tokio::time::sleep(Duration::from_mins(10)).await;
        }
    });
    tracing::info!(address = %listener.local_addr()?, "remote console listening");
    loop {
        tokio::select! {
            connection = listener.accept() => {
                let (stream, _) = connection?;
                let console = console.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |request| {
                        let console = console.clone();
                        async move { Ok::<_, Infallible>(handle(console, request).await) }
                    });
                    if let Err(error) = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades()
                        .await
                    {
                        tracing::debug!(%error, "HTTP connection closed");
                    }
                });
            }
            result = tokio::signal::ctrl_c() => { result?; return Ok(()); }
        }
    }
}

async fn handle(console: Arc<Console>, request: Request<Incoming>) -> HttpResponse {
    let path = request.uri().path();
    match (request.method(), path) {
        (&Method::GET, "/api/hello") => json_response(
            StatusCode::OK,
            &json!({"name":"agent-talk","version":env!("CARGO_PKG_VERSION")}),
        ),
        (&Method::GET, "/api/agents") => {
            match events::fetch_enriched_overview(
                &console.herdr,
                &console.home,
                &console.store,
                &console.tasks,
                true,
            )
            .await
            {
                Ok(overview) => json_response(StatusCode::OK, &overview),
                Err(error) => adapter_error(&error),
            }
        }
        (&Method::GET, "/api/events") => sse_events(&console).await,
        (&Method::GET, path) if path.starts_with("/api/agents/") => {
            agent_subroute(&console, request).await
        }
        (&Method::GET, "/api/snippets") => json_response(
            StatusCode::OK,
            &json!({"snippets": console.store.list_snippets()}),
        ),
        (&Method::POST, "/api/snippets") => snippets_create(&console, request).await,
        (&Method::PUT, "/api/snippets") => snippets_update(&console, None, request).await,
        (&Method::PUT, path) if path.starts_with("/api/snippets/") => {
            let raw_id = path["/api/snippets/".len()..].to_owned();
            snippets_update(&console, Some(&raw_id), request).await
        }
        (&Method::DELETE, "/api/snippets") => snippets_delete(&console, None, request).await,
        (&Method::DELETE, path) if path.starts_with("/api/snippets/") => {
            let raw_id = path["/api/snippets/".len()..].to_owned();
            snippets_delete(&console, Some(&raw_id), request).await
        }
        (&Method::GET, "/api/presets") => json_response(
            StatusCode::OK,
            &json!({"presets": console.store.list_presets()}),
        ),
        (&Method::POST, "/api/presets") => presets_create(&console, request).await,
        (&Method::PUT, "/api/presets") => presets_update(&console, None, request).await,
        (&Method::PUT, path) if path.starts_with("/api/presets/") => {
            let raw_id = path["/api/presets/".len()..].to_owned();
            presets_update(&console, Some(&raw_id), request).await
        }
        (&Method::DELETE, "/api/presets") => presets_delete(&console, None, request).await,
        (&Method::DELETE, path) if path.starts_with("/api/presets/") => {
            let raw_id = path["/api/presets/".len()..].to_owned();
            presets_delete(&console, Some(&raw_id), request).await
        }
        (&Method::GET, "/api/bindings") => json_response(
            StatusCode::OK,
            &json!({"bindings": console.store.list_bindings()}),
        ),
        (&Method::PUT, "/api/bindings") => bindings_put(&console, None, request).await,
        (&Method::PUT, path) if path.starts_with("/api/bindings/") => {
            let raw_target = path["/api/bindings/".len()..].to_owned();
            bindings_put(&console, Some(&raw_target), request).await
        }
        (&Method::DELETE, "/api/bindings") => bindings_delete(&console, None, request).await,
        (&Method::DELETE, path) if path.starts_with("/api/bindings/") => {
            let raw_target = path["/api/bindings/".len()..].to_owned();
            bindings_delete(&console, Some(&raw_target), request).await
        }
        (&Method::GET, "/api/tasks/summary") => {
            tasks_summary(&console, request.uri().query()).await
        }
        (&Method::GET, "/api/projects") => list_projects(&console).await,
        (&Method::GET, "/api/kinds") => match console.herdr.kinds().await {
            Ok(kinds) => json_response(StatusCode::OK, &json!({"kinds":kinds})),
            Err(error) => adapter_error(&error),
        },
        (&Method::POST, "/api/panes") => start(&console, request).await,
        (&Method::POST, "/api/panes/close") => close(&console, request).await,
        (&Method::POST, "/api/workspaces/close") => close_workspace(&console, request).await,
        (&Method::POST, "/api/rename") => rename(&console, request).await,
        (&Method::GET, "/api/screen") => screen(&console, request.uri().query()).await,
        (&Method::GET, "/api/terminal") => terminal(&console, request.uri().query()).await,
        (&Method::GET, "/api/conversation") => conversation(&console, request.uri().query()).await,
        (&Method::POST, "/api/messages") => submit(&console, request).await,
        (&Method::POST, "/api/keys") => keys(&console, request).await,
        (&Method::POST, "/api/input") => input(&console, request).await,
        (&Method::POST, "/api/images") => upload(&console, request).await,
        (_, path) if path.starts_with("/api/") || path == "/api" => {
            error_response(StatusCode::NOT_FOUND, "not_found", "この API はありません")
        }
        (&Method::GET, path) => static_response(path),
        _ => error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "この操作は利用できません",
        ),
    }
}

async fn screen(console: &Console, query: Option<&str>) -> HttpResponse {
    let Ok(query) = parse_query(query.unwrap_or_default()) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "宛先と端末を指定してください",
        );
    };
    let (Some(pane), Some(terminal)) = (query.get("pane"), query.get("terminal")) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "宛先と端末を指定してください",
        );
    };
    if query
        .keys()
        .any(|key| !matches!(key.as_str(), "pane" | "terminal" | "session" | "format"))
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "画面取得の指定を確認してください",
        );
    }
    let format = match query.get("format").map(String::as_str) {
        None | Some("text") => Format::Text,
        Some("ansi") => Format::Ansi,
        Some(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "画面取得の指定を確認してください",
            );
        }
    };
    match console
        .herdr
        .screen(
            pane,
            terminal,
            query.get("session").map(String::as_str),
            format,
        )
        .await
    {
        Ok(screen) => json_response(StatusCode::OK, &screen),
        Err(error) => adapter_error(&error),
    }
}

async fn terminal(console: &Console, query: Option<&str>) -> HttpResponse {
    let invalid = || {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "宛先・端末・セッションを指定してください",
        )
    };
    let Ok(query) = parse_query(query.unwrap_or_default()) else {
        return invalid();
    };
    let (Some(pane), Some(terminal), Some(session)) = (
        query.get("pane"),
        query.get("terminal"),
        query.get("session"),
    ) else {
        return invalid();
    };
    let row = |key: &str| query.get(key).map(|value| value.parse::<u64>());
    let rows = match (row("from"), row("to")) {
        (None, None) => Rows::Latest,
        (Some(Ok(from)), None) => Rows::From(from),
        (None, Some(Ok(to))) => Rows::Before(to),
        _ => return invalid(),
    };
    if ["before", "after", "format"]
        .iter()
        .any(|key| query.contains_key(*key))
    {
        return invalid();
    }
    match console.herdr.terminal(pane, terminal, session, rows).await {
        Ok(rows) => json_response(StatusCode::OK, &rows),
        Err(error) => adapter_error(&error),
    }
}

async fn conversation(console: &Console, query: Option<&str>) -> HttpResponse {
    let Ok(query) = parse_query(query.unwrap_or_default()) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "宛先とセッションを指定してください",
        );
    };
    if ["terminal", "from", "to", "format"]
        .iter()
        .any(|key| query.contains_key(*key))
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "履歴取得の指定を確認してください",
        );
    }
    let agent = match verified_agent(console, &query).await {
        Ok(agent) => agent,
        Err(response) => return response,
    };
    let pagination = if let Some(cursor) = query.get("before") {
        history::Page::Before(cursor.clone())
    } else if let Some(cursor) = query.get("after") {
        history::Page::After(cursor.clone())
    } else {
        history::Page::Latest
    };
    let home = console.home.clone();
    match tokio::task::spawn_blocking(move || history::read_page(&agent, &home, &pagination)).await
    {
        Ok(Ok(conversation)) => json_response(StatusCode::OK, &conversation),
        Ok(Err(error)) => adapter_error(&error),
        Err(_) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "history_unavailable",
            "会話履歴を読み出せませんでした",
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    pane_id: String,
    session_id: String,
    body: String,
}

fn validate_message(message: &Message) -> bool {
    valid_target(&message.pane_id, &message.session_id)
        && crate::herdr::validate_message(&message.body).is_ok()
}

fn same_origin(headers: &hyper::HeaderMap) -> bool {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|value| value == "cross-site")
    {
        return false;
    }
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let Ok(uri) = origin.parse::<hyper::Uri>() else {
        return false;
    };
    matches!(uri.scheme_str(), Some("http" | "https"))
        && uri.authority().is_some_and(|authority| {
            headers
                .get(header::HOST)
                .and_then(|host| host.to_str().ok())
                == Some(authority.as_str())
        })
}

/// Read a same-origin JSON body for a write to the terminal.
async fn json_body<T: serde::de::DeserializeOwned>(
    request: Request<Incoming>,
) -> Result<T, HttpResponse> {
    if !same_origin(request.headers()) {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "同じサイトから送信してください",
        ));
    }
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_none_or(|value| {
            !value
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
    {
        return Err(error_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "invalid_content_type",
            "JSON で送信してください",
        ));
    }
    let collected = tokio::time::timeout(
        Duration::from_secs(10),
        Limited::new(request.into_body(), MAX_BODY).collect(),
    )
    .await;
    let Ok(Ok(collected)) = collected else {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "本文が大きすぎるか、受信が完了しませんでした",
        ));
    };
    serde_json::from_slice::<T>(&collected.to_bytes()).map_err(|_| {
        error_response(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "宛先・セッション・本文を確認してください",
        )
    })
}

fn valid_target(pane: &str, session: &str) -> bool {
    !pane.is_empty() && pane.len() <= 256 && !session.is_empty() && session.len() <= 4096
}

async fn submit(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let message = match json_body::<Message>(request).await {
        Ok(message) => message,
        Err(response) => return response,
    };
    if !validate_message(&message) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "空の本文、32 KiB を超える本文、制御文字は送れません",
        );
    }
    let _guard = console.input.lock().await;
    match console
        .herdr
        .send(&message.pane_id, &message.session_id, &message.body)
        .await
    {
        Ok(via) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &json!({"status":"submitted","via":via}))
        }
        Err(error) => adapter_error(&error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyPress {
    pane_id: String,
    session_id: String,
    keys: Vec<String>,
}

async fn keys(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let keys = match json_body::<KeyPress>(request).await {
        Ok(keys) => keys,
        Err(response) => return response,
    };
    if !valid_target(&keys.pane_id, &keys.session_id)
        || crate::herdr::validate_keys(&keys.keys).is_err()
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "キーの名前を確認してください",
        );
    }
    let _guard = console.input.lock().await;
    match console
        .herdr
        .keys(&keys.pane_id, &keys.session_id, &keys.keys)
        .await
    {
        Ok(()) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &json!({"status":"submitted"}))
        }
        Err(error) => adapter_error(&error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    placement: Placement,
    #[serde(default)]
    preset_id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    name: Option<String>,
}

async fn start(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let start = match json_body::<Start>(request).await {
        Ok(start) => start,
        Err(response) => return response,
    };
    let preset = if let Some(preset_id) = start
        .preset_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        let Some(found) = console.store.get_preset(preset_id) else {
            return error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                "指定された起動プリセットが見つかりません",
            );
        };
        Some(found)
    } else {
        None
    };
    let Some(kind) = start
        .kind
        .filter(|value| !value.trim().is_empty())
        .or_else(|| preset.as_ref().map(|item| item.kind.clone()))
    else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "CLI 種別または起動プリセットを指定してください",
        );
    };
    let Some(cwd) = start
        .cwd
        .filter(|value| !value.trim().is_empty())
        .or_else(|| preset.as_ref().and_then(|item| item.cwd.clone()))
    else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "作業ディレクトリを指定してください",
        );
    };
    let args = start
        .args
        .or_else(|| preset.as_ref().map(|item| item.args.clone()))
        .unwrap_or_default();
    let _guard = console.input.lock().await;
    match console
        .herdr
        .start(
            &start.placement,
            &cwd,
            &kind,
            &args,
            start.name.as_deref().filter(|name| !name.trim().is_empty()),
        )
        .await
    {
        Ok(started) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &started)
        }
        Err(error) => adapter_error(&error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    pane_id: String,
    session_id: String,
}

async fn close(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let target = match json_body::<Target>(request).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    if !valid_target(&target.pane_id, &target.session_id) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "宛先を確認してください",
        );
    }
    let _guard = console.input.lock().await;
    match console
        .herdr
        .close(&target.pane_id, &target.session_id)
        .await
    {
        Ok(()) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &json!({"status":"closed"}))
        }
        Err(error) => adapter_error(&error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceClose {
    workspace_id: String,
    terminals: Vec<String>,
}

async fn close_workspace(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let target = match json_body::<WorkspaceClose>(request).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let _guard = console.input.lock().await;
    match console
        .herdr
        .close_workspace(&target.workspace_id, &target.terminals)
        .await
    {
        Ok(()) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &json!({"status":"closed"}))
        }
        Err(error) => adapter_error(&error),
    }
}

async fn rename(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let rename = match json_body::<Rename>(request).await {
        Ok(rename) => rename,
        Err(response) => return response,
    };
    let _guard = console.input.lock().await;
    match console.herdr.rename(&rename).await {
        Ok(()) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &json!({"status":"renamed"}))
        }
        Err(error) => adapter_error(&error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    pane_id: String,
    session_id: String,
    text: String,
    enter: bool,
}

async fn input(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let input = match json_body::<Input>(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    if !valid_target(&input.pane_id, &input.session_id)
        || crate::herdr::validate_message(&input.text).is_err()
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_body",
            "空の文字、32 KiB を超える文字、制御文字は送れません",
        );
    }
    let _guard = console.input.lock().await;
    match console
        .herdr
        .input(&input.pane_id, &input.session_id, &input.text, input.enter)
        .await
    {
        Ok(()) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &json!({"status":"submitted"}))
        }
        Err(error) => adapter_error(&error),
    }
}

/// The live agent for `pane`, only while it still runs the requested CLI `session`.
async fn verified_agent(
    console: &Console,
    query: &BTreeMap<String, String>,
) -> Result<crate::herdr::Agent, HttpResponse> {
    let (Some(pane), Some(session)) = (query.get("pane"), query.get("session")) else {
        return Err(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "宛先とセッションを指定してください",
        ));
    };
    let agent = console
        .herdr
        .get(pane)
        .await
        .map_err(|error| adapter_error(&error))?;
    if agent.session_id != *session {
        return Err(error_response(
            StatusCode::CONFLICT,
            "session_changed",
            "対象のセッションが変わりました。一覧から確認し直してください",
        ));
    }
    Ok(agent)
}

async fn upload(console: &Console, request: Request<Incoming>) -> HttpResponse {
    if !same_origin(request.headers()) {
        return error_response(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "同じサイトから送信してください",
        );
    }
    let unsupported = || {
        error_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_image",
            "PNG・JPEG・WebP の画像を選んでください。HEIC などは JPEG で保存し直すと送れます",
        )
    };
    // A non-safelisted type also makes cross-site browsers preflight the request.
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(images::declared_type)
        .is_none()
    {
        return unsupported();
    }
    let query = match parse_query(request.uri().query().unwrap_or_default()) {
        Ok(query) if query.keys().all(|key| key == "pane" || key == "session") => query,
        _ => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "宛先とセッションを指定してください",
            );
        }
    };
    if let Err(response) = verified_agent(console, &query).await {
        return response;
    }
    let too_large = || {
        error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "image_too_large",
            "画像は 20 MiB までです。縮小してから選び直してください",
        )
    };
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<usize>().ok());
    if declared.is_some_and(|length| length > images::MAX_BYTES) {
        return too_large();
    }
    // ponytail: one upload is buffered in memory (<= 20 MiB); stream to disk if many run at once.
    let collected = tokio::time::timeout(
        Duration::from_mins(2),
        Limited::new(request.into_body(), images::MAX_BYTES).collect(),
    )
    .await;
    let bytes = match collected {
        Ok(Ok(collected)) => collected.to_bytes(),
        Ok(Err(error)) if error.is::<http_body_util::LengthLimitError>() => return too_large(),
        _ => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "画像の受信が完了しませんでした。もう一度お試しください",
            );
        }
    };
    let Some(extension) = images::kind(&bytes) else {
        return unsupported();
    };
    let directory = console.images.clone();
    match tokio::task::spawn_blocking(move || images::save(&directory, &bytes, extension)).await {
        Ok(Ok(path)) if path.to_str().is_some() => {
            json_response(StatusCode::OK, &json!({"path": path}))
        }
        result => {
            if let Ok(Err(error)) = result {
                tracing::warn!(%error, "cannot store image");
            }
            error_response(
                StatusCode::INSUFFICIENT_STORAGE,
                "image_not_saved",
                "画像を保存できませんでした",
            )
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteId {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteTarget {
    target: String,
}

fn store_error(error: &StoreError) -> HttpResponse {
    match error {
        StoreError::Invalid(msg) => error_response(StatusCode::BAD_REQUEST, "invalid_body", msg),
        StoreError::NotFound(msg) => error_response(StatusCode::NOT_FOUND, "not_found", msg),
        StoreError::Conflict(msg) => error_response(StatusCode::CONFLICT, "conflict", msg),
        StoreError::Io(msg) => {
            tracing::warn!(%msg, "persistent store I/O error");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage_unavailable",
                "設定データを保存できませんでした",
            )
        }
    }
}

fn decode_path_segment(raw: &str) -> Result<String, (StatusCode, &'static str, &'static str)> {
    if raw.is_empty() || raw.contains('/') {
        return Err((StatusCode::NOT_FOUND, "not_found", "この API はありません"));
    }
    let decoded = decode(raw).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "識別子を確認してください",
        )
    })?;
    if decoded.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "識別子を確認してください",
        ));
    }
    Ok(decoded)
}

fn parse_simple_query(query: &str, allowed: &[&str]) -> Result<BTreeMap<String, String>> {
    anyhow::ensure!(query.len() <= 16 * 1024, "query too long");
    let mut fields = BTreeMap::new();
    for field in query.split('&').filter(|field| !field.is_empty()) {
        let (key, value) = field.split_once('=').context("query field has no value")?;
        let key = decode(key)?;
        anyhow::ensure!(allowed.contains(&key.as_str()), "unknown query field");
        let value = decode(value)?;
        anyhow::ensure!(
            !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control),
            "invalid query value"
        );
        anyhow::ensure!(fields.insert(key, value).is_none(), "duplicate query field");
    }
    Ok(fields)
}

async fn snippets_create(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let input = match json_body::<SnippetInput>(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    match console.store.create_snippet(input) {
        Ok(snippet) => json_response(StatusCode::CREATED, &json!({"snippet": snippet})),
        Err(error) => store_error(&error),
    }
}

async fn snippets_update(
    console: &Console,
    raw_id: Option<&str>,
    request: Request<Incoming>,
) -> HttpResponse {
    let path_id = match raw_id {
        Some(raw) => match decode_path_segment(raw) {
            Ok(id) => Some(id),
            Err((status, code, msg)) => return error_response(status, code, msg),
        },
        None => None,
    };
    let input = match json_body::<SnippetInput>(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let id = match (path_id, input.id.as_deref().map(str::trim)) {
        (Some(path_id), Some(body_id)) if !body_id.is_empty() && body_id != path_id => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "URL と本文の ID が一致しません",
            );
        }
        (Some(path_id), _) => path_id,
        (None, Some(body_id)) if !body_id.is_empty() => body_id.to_owned(),
        (None, _) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "更新するスニペットの ID を指定してください",
            );
        }
    };
    match console.store.update_snippet(&id, input) {
        Ok(snippet) => json_response(StatusCode::OK, &json!({"snippet": snippet})),
        Err(error) => store_error(&error),
    }
}

async fn snippets_delete(
    console: &Console,
    raw_id: Option<&str>,
    request: Request<Incoming>,
) -> HttpResponse {
    if !same_origin(request.headers()) {
        return error_response(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "同じサイトから送信してください",
        );
    }
    let id = if let Some(raw) = raw_id {
        match decode_path_segment(raw) {
            Ok(id) => id,
            Err((status, code, msg)) => return error_response(status, code, msg),
        }
    } else if let Some(query) = request.uri().query().filter(|q| !q.is_empty()) {
        match parse_simple_query(query, &["id"])
            .ok()
            .and_then(|mut q| q.remove("id"))
        {
            Some(id) => id,
            None => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_query",
                    "削除するスニペットの ID を指定してください",
                );
            }
        }
    } else {
        match json_body::<DeleteId>(request).await {
            Ok(body) => body.id,
            Err(response) => return response,
        }
    };
    match console.store.delete_snippet(&id) {
        Ok(()) => json_response(StatusCode::OK, &json!({"status": "deleted", "id": id})),
        Err(error) => store_error(&error),
    }
}

async fn presets_create(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let input = match json_body::<PresetInput>(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    match console.store.create_preset(input) {
        Ok(preset) => json_response(StatusCode::CREATED, &json!({"preset": preset})),
        Err(error) => store_error(&error),
    }
}

async fn presets_update(
    console: &Console,
    raw_id: Option<&str>,
    request: Request<Incoming>,
) -> HttpResponse {
    let path_id = match raw_id {
        Some(raw) => match decode_path_segment(raw) {
            Ok(id) => Some(id),
            Err((status, code, msg)) => return error_response(status, code, msg),
        },
        None => None,
    };
    let input = match json_body::<PresetInput>(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let id = match (path_id, input.id.as_deref().map(str::trim)) {
        (Some(path_id), Some(body_id)) if !body_id.is_empty() && body_id != path_id => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "URL と本文の ID が一致しません",
            );
        }
        (Some(path_id), _) => path_id,
        (None, Some(body_id)) if !body_id.is_empty() => body_id.to_owned(),
        (None, _) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "更新するプリセットの ID を指定してください",
            );
        }
    };
    match console.store.update_preset(&id, input) {
        Ok(preset) => json_response(StatusCode::OK, &json!({"preset": preset})),
        Err(error) => store_error(&error),
    }
}

async fn presets_delete(
    console: &Console,
    raw_id: Option<&str>,
    request: Request<Incoming>,
) -> HttpResponse {
    if !same_origin(request.headers()) {
        return error_response(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "同じサイトから送信してください",
        );
    }
    let id = if let Some(raw) = raw_id {
        match decode_path_segment(raw) {
            Ok(id) => id,
            Err((status, code, msg)) => return error_response(status, code, msg),
        }
    } else if let Some(query) = request.uri().query().filter(|q| !q.is_empty()) {
        match parse_simple_query(query, &["id"])
            .ok()
            .and_then(|mut q| q.remove("id"))
        {
            Some(id) => id,
            None => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_query",
                    "削除するプリセットの ID を指定してください",
                );
            }
        }
    } else {
        match json_body::<DeleteId>(request).await {
            Ok(body) => body.id,
            Err(response) => return response,
        }
    };
    match console.store.delete_preset(&id) {
        Ok(()) => json_response(StatusCode::OK, &json!({"status": "deleted", "id": id})),
        Err(error) => store_error(&error),
    }
}

async fn bindings_put(
    console: &Console,
    raw_target: Option<&str>,
    request: Request<Incoming>,
) -> HttpResponse {
    let path_target = match raw_target {
        Some(raw) => match decode_path_segment(raw) {
            Ok(target) => Some(target),
            Err((status, code, msg)) => return error_response(status, code, msg),
        },
        None => None,
    };
    let input = match json_body::<BindingInput>(request).await {
        Ok(input) => input,
        Err(response) => return response,
    };
    let target = match (path_target, input.target.as_deref().map(str::trim)) {
        (Some(path_target), Some(body_target))
            if !body_target.is_empty() && body_target != path_target =>
        {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "URL と本文の対象が一致しません",
            );
        }
        (Some(path_target), _) => path_target,
        (None, Some(body_target)) if !body_target.is_empty() => body_target.to_owned(),
        (None, _) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "対象の pane ID または名前を指定してください",
            );
        }
    };
    match console.store.put_binding(&target, input.project, input.tag) {
        Ok(binding) => {
            console.events.notify_changed();
            json_response(StatusCode::OK, &json!({"binding": binding}))
        }
        Err(error) => store_error(&error),
    }
}

async fn bindings_delete(
    console: &Console,
    raw_target: Option<&str>,
    request: Request<Incoming>,
) -> HttpResponse {
    if !same_origin(request.headers()) {
        return error_response(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "同じサイトから送信してください",
        );
    }
    let target = if let Some(raw) = raw_target {
        match decode_path_segment(raw) {
            Ok(target) => target,
            Err((status, code, msg)) => return error_response(status, code, msg),
        }
    } else if let Some(query) = request.uri().query().filter(|q| !q.is_empty()) {
        match parse_simple_query(query, &["target"])
            .ok()
            .and_then(|mut q| q.remove("target"))
        {
            Some(target) => target,
            None => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_query",
                    "削除する対象を指定してください",
                );
            }
        }
    } else {
        match json_body::<DeleteTarget>(request).await {
            Ok(body) => body.target,
            Err(response) => return response,
        }
    };
    match console.store.delete_binding(&target) {
        Ok(()) => {
            console.events.notify_changed();
            json_response(
                StatusCode::OK,
                &json!({"status": "deleted", "target": target}),
            )
        }
        Err(error) => store_error(&error),
    }
}

async fn tasks_summary(console: &Console, query: Option<&str>) -> HttpResponse {
    let Ok(query) =
        parse_simple_query(query.unwrap_or_default(), &["project", "tag", "ready_only"])
    else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "タスク取得の指定を確認してください",
        );
    };
    let ready_only = match query.get("ready_only").map(String::as_str) {
        None | Some("false" | "0") => false,
        Some("true" | "1") => true,
        Some(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "ready_only は true または false を指定してください",
            );
        }
    };
    let summary = console
        .tasks
        .summary(
            query.get("project").map(String::as_str),
            query.get("tag").map(String::as_str),
            ready_only,
        )
        .await;
    json_response(StatusCode::OK, &summary)
}

async fn list_projects(console: &Console) -> HttpResponse {
    let projects_dir = console.projects_dir.clone();
    let local_handle =
        tokio::task::spawn_blocking(move || projects::scan_local_repos(&projects_dir));
    let (herdr_overview, task_snapshot) =
        tokio::join!(console.herdr.list(), console.tasks.snapshot_cached());
    let local_repos = match local_handle.await {
        Ok(repos) => repos,
        Err(error) => {
            tracing::warn!(%error, "local project scan task failed");
            Vec::new()
        }
    };
    let agents = match herdr_overview {
        Ok(overview) => overview.agents,
        Err(error) => {
            tracing::debug!(%error, "herdr unavailable during /api/projects; falling back");
            Vec::new()
        }
    };
    let presets = console.store.list_presets();
    let bindings = console.store.list_bindings();
    let candidates = projects::collect_candidates(
        &console.home,
        &console.projects_dir,
        &local_repos,
        &agents,
        &presets,
        &bindings,
        task_snapshot.as_ref(),
    );
    json_response(StatusCode::OK, &json!({"projects": candidates}))
}

fn adapter_error(error: &anyhow::Error) -> HttpResponse {
    let detail = error.to_string();
    let (code, message) = error
        .downcast_ref::<crate::herdr::RemoteError>()
        .map_or(("unavailable", detail.as_str()), |error| {
            (error.code, error.message.as_str())
        });
    let status = match code {
        "cursor_changed"
        | "session_changed"
        | "blocked"
        | "agent_not_ready"
        | "unknown"
        | "unregistered"
        | "unsupported"
        | "terminal_conversation" => StatusCode::CONFLICT,
        "not_found" => StatusCode::NOT_FOUND,
        "invalid_cursor" | "invalid_input" => StatusCode::BAD_REQUEST,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    error_response(status, code, message.trim())
}

fn parse_query(query: &str) -> Result<BTreeMap<String, String>> {
    anyhow::ensure!(query.len() <= 16 * 1024, "query too long");
    let mut fields = BTreeMap::new();
    for field in query.split('&').filter(|field| !field.is_empty()) {
        let (key, value) = field.split_once('=').context("query field has no value")?;
        let key = decode(key)?;
        anyhow::ensure!(
            matches!(
                key.as_str(),
                "pane" | "terminal" | "session" | "before" | "after" | "from" | "to" | "format"
            ),
            "unknown query field"
        );
        anyhow::ensure!(
            fields.insert(key, decode(value)?).is_none(),
            "duplicate query field"
        );
    }
    anyhow::ensure!(
        [("before", "after"), ("from", "to")]
            .iter()
            .all(|(a, b)| !(fields.contains_key(*a) && fields.contains_key(*b))),
        "conflicting cursors"
    );
    for (key, value) in &fields {
        anyhow::ensure!(!value.is_empty(), "empty query field");
        match key.as_str() {
            "pane" | "terminal" => anyhow::ensure!(value.len() <= 256, "target too long"),
            "session" => anyhow::ensure!(value.len() <= 4096, "session too long"),
            "format" => anyhow::ensure!(value.len() <= 16, "format too long"),
            "from" | "to" => anyhow::ensure!(
                value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_digit()),
                "row must be a number"
            ),
            _ => history::validate_cursor(value)?,
        }
    }
    Ok(fields)
}

pub(crate) fn decode(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let pair = bytes
                    .get(index + 1..index + 3)
                    .context("incomplete escape")?;
                let hex = std::str::from_utf8(pair)?;
                decoded.push(u8::from_str_radix(hex, 16)?);
                index += 3;
            }
            byte => {
                decoded.push(if byte == b'+' { b' ' } else { byte });
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).context("query is not UTF-8")
}

fn json_response(status: StatusCode, value: &impl Serialize) -> HttpResponse {
    response(
        status,
        "application/json; charset=utf-8",
        Bytes::from(serde_json::to_vec(value).expect("API response serializes")),
    )
}

fn error_response(status: StatusCode, code: &str, message: &str) -> HttpResponse {
    json_response(status, &json!({"error":{"code":code,"message":message}}))
}

fn response(status: StatusCode, mime: &str, body: Bytes) -> HttpResponse {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "same-origin")
        .body(HttpBody::Full(Full::new(body)))
        .expect("static response headers are valid")
}

async fn agent_subroute(console: &Console, request: Request<Incoming>) -> HttpResponse {
    let rest = request.uri().path()["/api/agents/".len()..].to_owned();
    if let Some((raw_id, tail)) = rest.split_once('/') {
        if raw_id.is_empty() {
            return error_response(StatusCode::NOT_FOUND, "not_found", "この API はありません");
        }
        return match tail {
            "conversation" => agent_conversation(console, raw_id, request.uri().query()).await,
            "terminal/ws" => agent_terminal_ws(console, raw_id, request).await,
            _ => error_response(StatusCode::NOT_FOUND, "not_found", "この API はありません"),
        };
    }
    if rest.is_empty() {
        return error_response(StatusCode::NOT_FOUND, "not_found", "この API はありません");
    }
    agent_detail(console, &rest).await
}

async fn agent_terminal_ws(
    console: &Console,
    raw_id: &str,
    request: Request<Incoming>,
) -> HttpResponse {
    if !same_origin(request.headers()) {
        return error_response(
            StatusCode::FORBIDDEN,
            "cross_origin",
            "同じサイトから接続してください",
        );
    }
    let Ok(pane_id) = decode(raw_id) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "宛先を確認してください",
        );
    };
    if let Err(error) = crate::herdr::validate_pane(&pane_id) {
        return adapter_error(&error);
    }
    let Ok(query) = terminal_ws::parse_ws_query(request.uri().query().unwrap_or_default()) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "端末接続の指定を確認してください",
        );
    };
    let Ok(accept_key) = terminal_ws::validate_upgrade_headers(request.headers()) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_websocket_upgrade",
            "WebSocket 接続として要求してください",
        );
    };
    let overview = match console.herdr.list().await {
        Ok(overview) => overview,
        Err(error) => return adapter_error(&error),
    };
    let Some(agent) = overview
        .agents
        .into_iter()
        .find(|agent| agent.pane_id == pane_id)
    else {
        return error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "指定されたペインが見つかりません",
        );
    };
    if let Some(expected_session) = &query.session
        && agent.session_id != *expected_session
    {
        return error_response(
            StatusCode::CONFLICT,
            "session_changed",
            "対象のセッションが変わりました。一覧から確認し直してください",
        );
    }
    let herdr_socket = console.herdr.socket().to_path_buf();
    let controls = Arc::clone(&console.controls);
    tokio::spawn(async move {
        match hyper::upgrade::on(request).await {
            Ok(upgraded) => {
                terminal_ws::serve(upgraded, herdr_socket, pane_id, query, controls).await;
            }
            Err(error) => {
                tracing::debug!(%error, "WebSocket upgrade failed");
            }
        }
    });
    Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::UPGRADE, "websocket")
        .header(header::CONNECTION, "Upgrade")
        .header("sec-websocket-accept", accept_key)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "same-origin")
        .body(HttpBody::Full(Full::new(Bytes::new())))
        .expect("WebSocket upgrade response headers are valid")
}

async fn agent_detail(console: &Console, raw_id: &str) -> HttpResponse {
    let Ok(pane_id) = decode(raw_id) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "宛先を確認してください",
        );
    };
    if let Err(error) = crate::herdr::validate_pane(&pane_id) {
        return adapter_error(&error);
    }
    let overview = match events::fetch_enriched_overview(
        &console.herdr,
        &console.home,
        &console.store,
        &console.tasks,
        true,
    )
    .await
    {
        Ok(overview) => overview,
        Err(error) => return adapter_error(&error),
    };
    match overview
        .agents
        .into_iter()
        .find(|agent| agent.pane_id == pane_id)
    {
        Some(agent) => json_response(StatusCode::OK, &agent),
        None => error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "指定されたペインが見つかりません",
        ),
    }
}

async fn agent_conversation(console: &Console, raw_id: &str, query: Option<&str>) -> HttpResponse {
    let Ok(pane_id) = decode(raw_id) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "宛先を確認してください",
        );
    };
    if let Err(error) = crate::herdr::validate_pane(&pane_id) {
        return adapter_error(&error);
    }
    let Ok(query) = parse_query(query.unwrap_or_default()) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "履歴取得の指定を確認してください",
        );
    };
    if ["pane", "terminal", "from", "to", "format"]
        .iter()
        .any(|key| query.contains_key(*key))
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "履歴取得の指定を確認してください",
        );
    }
    let overview = match console.herdr.list().await {
        Ok(overview) => overview,
        Err(error) => return adapter_error(&error),
    };
    let Some(agent) = overview
        .agents
        .into_iter()
        .find(|agent| agent.pane_id == pane_id)
    else {
        return error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            "指定されたペインが見つかりません",
        );
    };
    if let Some(expected_session) = query.get("session")
        && agent.session_id != *expected_session
    {
        return error_response(
            StatusCode::CONFLICT,
            "session_changed",
            "対象のセッションが変わりました。一覧から確認し直してください",
        );
    }
    let pagination = if let Some(cursor) = query.get("before") {
        history::Page::Before(cursor.clone())
    } else if let Some(cursor) = query.get("after") {
        history::Page::After(cursor.clone())
    } else {
        history::Page::Latest
    };
    let home = console.home.clone();
    match tokio::task::spawn_blocking(move || history::read_page(&agent, &home, &pagination)).await
    {
        Ok(Ok(conversation)) => json_response(StatusCode::OK, &conversation),
        Ok(Err(error)) => adapter_error(&error),
        Err(_) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "history_unavailable",
            "会話履歴を読み出せませんでした",
        ),
    }
}

async fn sse_events(console: &Console) -> HttpResponse {
    let (initial, mut rx) = match console.events.subscribe_snapshot().await {
        Ok(pair) => pair,
        Err(error) => return adapter_error(&error),
    };
    let (tx, stream_rx) = mpsc::channel(SSE_CHANNEL_CAPACITY);
    let herdr = Arc::clone(&console.herdr);
    let home = console.home.clone();
    let store = Arc::clone(&console.store);
    let tasks = Arc::clone(&console.tasks);
    tokio::spawn(async move {
        if tx
            .send(events::snapshot_event(&initial).format_sse())
            .await
            .is_err()
        {
            return;
        }
        let mut keepalive = tokio::time::interval(SSE_KEEPALIVE);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume the immediate first tick so keepalive waits a full interval.
        keepalive.tick().await;
        loop {
            tokio::select! {
                received = rx.recv() => {
                    match received {
                        Ok(frame) => {
                            if tx.send(frame).await.is_err() {
                                break;
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            if let Ok(overview) = events::fetch_enriched_overview(
                                &herdr,
                                &home,
                                &store,
                                &tasks,
                                false,
                            )
                            .await
                                && tx.send(events::snapshot_event(&overview).format_sse()).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
                _ = keepalive.tick() => {
                    if tx.send(Bytes::from_static(b": keepalive\n\n")).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-accel-buffering", "no")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "same-origin")
        .body(HttpBody::Stream(SseStream { rx: stream_rx }))
        .expect("SSE response headers are valid")
}

fn static_response(path: &str) -> HttpResponse {
    let asset = embedded::ASSETS
        .iter()
        .find(|(route, _)| *route == path)
        .or_else(|| {
            embedded::ASSETS
                .iter()
                .find(|(route, _)| *route == "/index.html")
        });
    let Some((route, bytes)) = asset else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "static_assets_unavailable",
            "ブラウザ画面を含むビルドが必要です",
        );
    };
    let mime = match route.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    };
    response(StatusCode::OK, mime, Bytes::from_static(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn logging_probe() {
        if std::env::var_os("AGENT_TALK_TEST_LOGGING").is_none() {
            return;
        }
        // A held port makes run return after its real logging initialization.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut config = Config::discover().unwrap();
        config.http_addr = listener.local_addr().unwrap();
        assert!(run(config).await.is_err());
        tracing::error!("logging-probe-error");
        tracing::warn!("logging-probe-warn");
        tracing::info!("logging-probe-info");
        tracing::debug!("logging-probe-debug");
        tracing::trace!("logging-probe-trace");
    }

    #[test]
    fn log_level_controls_server_output_and_ignores_legacy_variables() {
        let cases = [
            (Some("off"), 0),
            (Some("error"), 1),
            (Some("warn"), 2),
            (Some("info"), 3),
            (Some("debug"), 4),
            (Some("trace"), 5),
            (None, 3),
            (Some(""), 3),
            (Some("invalid"), 3),
            (Some("DEBUG"), 3),
            (Some("Info"), 3),
            (Some(" debug"), 3),
            (Some("debug "), 3),
            (Some("trace\n"), 3),
            (Some("agent_talk=trace"), 3),
            (Some("warn,agent_talk=trace"), 3),
        ];
        let home = tempfile::tempdir().unwrap();
        for (level, count) in cases {
            for (legacy, rust_log) in [
                (None, None),
                (Some("off"), None),
                (Some("trace"), None),
                (None, Some("off")),
                (None, Some("trace")),
                (Some("off"), Some("trace")),
                (Some("trace"), Some("off")),
            ] {
                let mut command = std::process::Command::new(std::env::current_exe().unwrap());
                command
                    .args(["--exact", "daemon::tests::logging_probe", "--nocapture"])
                    .env("AGENT_TALK_TEST_LOGGING", "1")
                    .env("HOME", home.path())
                    .env_remove("PORT");
                for (name, value) in [
                    ("LOG_LEVEL", level),
                    ("AGENT_TALK_LOG_LEVEL", legacy),
                    ("RUST_LOG", rust_log),
                ] {
                    if let Some(value) = value {
                        command.env(name, value);
                    } else {
                        command.env_remove(name);
                    }
                }
                let output = command.output().unwrap();
                let stderr = String::from_utf8(output.stderr).unwrap();
                assert!(output.status.success(), "{stderr}");
                for (index, severity) in ["error", "warn", "info", "debug", "trace"]
                    .into_iter()
                    .enumerate()
                {
                    assert_eq!(
                        stderr.contains(&format!("logging-probe-{severity}")),
                        index < count,
                        "LOG_LEVEL={level:?}, legacy={legacy:?}, RUST_LOG={rust_log:?}, severity={severity}: {stderr}"
                    );
                }
            }
        }
    }

    #[test]
    fn query_preserves_opaque_identity_and_rejects_ambiguity() {
        let query = parse_query("pane=w1%3Ap2&session=a%2Fb%25%CE%B1").unwrap();
        assert_eq!(query["pane"], "w1:p2");
        assert_eq!(query["session"], "a/b%α");
        for invalid in [
            "pane=%",
            "pane=%ff",
            "pane=a&pane=b",
            "path=/tmp/file",
            "pane=",
            "session=",
            "before=",
            "after=garbage",
            "before=x&after=y",
            "after=x&after=y",
        ] {
            assert!(parse_query(invalid).is_err());
        }
    }

    #[test]
    fn message_validation_preserves_text_but_rejects_terminal_controls() {
        let mut message = Message {
            pane_id: "w1:p2".into(),
            session_id: "session".into(),
            body: "  原文\n続き\t保持  ".into(),
        };
        assert!(validate_message(&message));
        for body in ["", " \n", "text\u{1b}[A", "text\rnext", "\0"] {
            message.body = body.into();
            assert!(!validate_message(&message));
        }
        message.body = "a".repeat(32 * 1024 + 1);
        assert!(!validate_message(&message));
    }

    #[test]
    fn writes_reject_cross_site_and_allow_the_proxy_public_host() {
        let mut headers = hyper::HeaderMap::new();
        headers.insert(header::HOST, "example.ts.net:8443".parse().unwrap());
        headers.insert(
            header::ORIGIN,
            "https://example.ts.net:8443".parse().unwrap(),
        );
        assert!(same_origin(&headers));
        headers.insert(header::ORIGIN, "https://unrelated.example".parse().unwrap());
        assert!(!same_origin(&headers));
        headers.remove(header::ORIGIN);
        headers.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(!same_origin(&headers));
    }
}
