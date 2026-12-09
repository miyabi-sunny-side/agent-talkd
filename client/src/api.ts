/** Summary of a child subagent aggregated from a parent `agy` transcript. */
export interface SubagentSummary {
  conversation_id: string;
  role: string;
  prompt: string;
  /** `"running"`, `"done"`, or `"error"`. */
  status: string;
  started_at?: string | null;
  updated_at?: string | null;
  elapsed_secs?: number | null;
  latest_step?: number | null;
  latest_tool?: string | null;
  summary?: string | null;
}

export interface TaskBrief {
  id: string;
  title: string;
  priority: number;
  project?: string | null;
  tags?: string[];
}

export interface AgentTaskInfo {
  target: string;
  project?: string | null;
  tag?: string | null;
  linked: boolean;
  ready_count?: number | null;
  active_count?: number | null;
  ready_tasks?: TaskBrief[];
}

export interface AgentSession {
  source: string;
  agent: string;
  kind: string;
  value: string;
}

/** A Herdr pane; `harness` is empty when no agent runs in it. */
export interface Agent {
  pane_id: string;
  terminal_id: string;
  name: string;
  /** Workspace label; `workspace_id` addresses it. */
  workspace: string;
  workspace_id: string;
  tab_id: string;
  cwd: string;
  harness: string;
  /** Synthesized status: blocked | subagent_running | working | done | idle | unknown */
  status: string;
  /** Raw status reported by Herdr before subagent synthesis. */
  herdr_status?: string;
  /** Opaque identity of the agent occupying the terminal. */
  session_id: string;
  /** Where replies are read: the CLI's native transcript or Herdr's terminal output. */
  conversation: "native" | "terminal";
  agent_session?: AgentSession | null;
  subagents?: SubagentSummary[];
  preview?: string | null;
  tasks?: AgentTaskInfo | null;
}

export interface ToolCallSummary {
  name: string;
  summary: string;
}

export interface Message {
  id: string;
  role: "user" | "assistant";
  text: string;
  timestamp?: string | null;
  tool_calls?: ToolCallSummary[];
}

export interface Conversation {
  pane_id: string;
  session_id: string;
  messages: Message[];
  truncated: boolean;
  pending_tail?: boolean;
  older_cursor: string | null;
  next_cursor: string;
  has_more: boolean;
}

export interface Snippet {
  id: string;
  title: string;
  body: string;
  category: string;
  order: number;
  variables: string[];
}

export interface SnippetInput {
  id?: string;
  title: string;
  body: string;
  category?: string;
  order?: number;
}

export interface LaunchPreset {
  id: string;
  name: string;
  kind: string;
  args: string[];
  cwd?: string | null;
  label?: string | null;
  order: number;
}

export type ProjectSource = "local" | "task_server" | "pane" | "preset";

export interface ProjectCandidate {
  name: string;
  project?: string | null;
  cwd?: string | null;
  sources: ProjectSource[];
  active_panes: number;
  ready_tasks: number;
}

export interface PresetInput {
  id?: string;
  name: string;
  kind: string;
  args?: string[];
  cwd?: string | null;
  label?: string | null;
  order?: number;
}

export interface Binding {
  target: string;
  project?: string | null;
  tag?: string | null;
}

export interface StatusCounts {
  ideas: number;
  draft: number;
  ready: number;
  wip: number;
  blocked: number;
  done: number;
}

export interface LabelCount {
  name: string;
  ready: number;
  ready_total: number;
  wip: number;
  blocked: number;
  draft: number;
  active: number;
}

export interface TaskSummaryItem {
  id: string;
  status: string;
  title: string;
  project?: string | null;
  priority: number;
  tags: string[];
  runnable: boolean;
  unresolved_depends_on: string[];
  updated_at: string;
}

export interface TaskSummaryResponse {
  configured: boolean;
  available: boolean;
  counts: StatusCounts;
  projects: LabelCount[];
  tags: LabelCount[];
  tasks: TaskSummaryItem[];
}

export class ApiError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function nullable(value: unknown): boolean {
  return value === null || typeof value === "string";
}

function invalid(): never {
  throw new ApiError("invalid_response", "応答形式が不正です");
}

async function request(path: string, init: RequestInit = {}): Promise<unknown> {
  let response: Response;
  try {
    response = await fetch(path, {
      cache: "no-store",
      ...init,
      headers: { Accept: "application/json", ...init.headers },
    });
  } catch {
    throw new ApiError("network", "接続できません");
  }
  const body: unknown = await response.json().catch(() => null);
  if (!response.ok) {
    if (
      record(body) &&
      record(body.error) &&
      typeof body.error.message === "string" &&
      typeof body.error.code === "string"
    )
      throw new ApiError(body.error.code, body.error.message);
    throw new ApiError(
      "http",
      `接続先がエラーを返しました (HTTP ${response.status})`,
    );
  }
  return body;
}

export interface Heading {
  id: string;
  workspace_id: string;
  label: string;
}

export interface Overview {
  agents: Agent[];
  workspaces: Heading[];
  tabs: Heading[];
}

function headings(value: unknown): value is Heading[] {
  return (
    Array.isArray(value) &&
    value.every(
      (h) =>
        record(h) &&
        ["id", "workspace_id", "label"].every((k) => typeof h[k] === "string"),
    )
  );
}

export function isValidAgent(a: unknown): a is Agent {
  return (
    record(a) &&
    [
      "pane_id",
      "terminal_id",
      "name",
      "workspace",
      "workspace_id",
      "tab_id",
      "cwd",
      "harness",
      "status",
      "session_id",
    ].every((k) => typeof a[k] === "string") &&
    (a.conversation === "native" || a.conversation === "terminal")
  );
}

/** Every Herdr pane, with the workspaces and tabs that head them. */
export async function fetchOverview(): Promise<Overview> {
  const body = await request("/api/agents");
  if (
    !record(body) ||
    !Array.isArray(body.agents) ||
    !headings(body.workspaces) ||
    !headings(body.tabs) ||
    !body.agents.every(isValidAgent)
  )
    invalid();
  return body as unknown as Overview;
}

export async function fetchKinds(): Promise<string[]> {
  const body = await request("/api/kinds");
  if (
    !record(body) ||
    !Array.isArray(body.kinds) ||
    !body.kinds.every((k) => typeof k === "string")
  )
    invalid();
  return body.kinds as string[];
}

function isValidProjectCandidate(value: unknown): value is ProjectCandidate {
  return (
    record(value) &&
    typeof value.name === "string" &&
    (value.project === undefined || nullable(value.project)) &&
    (value.cwd === undefined || nullable(value.cwd)) &&
    Array.isArray(value.sources) &&
    value.sources.every((s) => typeof s === "string") &&
    typeof value.active_panes === "number" &&
    typeof value.ready_tasks === "number"
  );
}

export async function fetchProjects(): Promise<ProjectCandidate[]> {
  const body = await request("/api/projects");
  if (
    !record(body) ||
    !Array.isArray(body.projects) ||
    !body.projects.every(isValidProjectCandidate)
  )
    invalid();
  return body.projects as unknown as ProjectCandidate[];
}

export async function fetchConversation(
  pane: string,
  session: string,
  cursor: { before?: string; after?: string } = {},
): Promise<Conversation> {
  const body = await request(
    `/api/conversation?${new URLSearchParams({ pane, session, ...cursor })}`,
  );
  if (
    !record(body) ||
    body.pane_id !== pane ||
    body.session_id !== session ||
    typeof body.truncated !== "boolean" ||
    !nullable(body.older_cursor) ||
    typeof body.next_cursor !== "string" ||
    typeof body.has_more !== "boolean" ||
    !Array.isArray(body.messages) ||
    !body.messages.every(
      (m) =>
        record(m) &&
        typeof m.id === "string" &&
        (m.role === "user" || m.role === "assistant") &&
        typeof m.text === "string" &&
        (m.timestamp === undefined || nullable(m.timestamp)),
    )
  )
    invalid();
  return body as unknown as Conversation;
}

async function write(
  path: string,
  body: object,
  status = "submitted",
): Promise<unknown> {
  const result = await request(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!record(result) || result.status !== status) invalid();
  return result;
}

export type Placement =
  | { kind: "workspace" }
  | { kind: "tab"; workspace_id: string }
  | { kind: "split"; pane_id: string; direction: "right" | "down" };

export interface Launch {
  pane_id: string;
  started: boolean;
  message?: string;
}

export interface StartAgentOptions {
  placement: Placement;
  cwd?: string | null;
  kind?: string | null;
  preset_id?: string | null;
  args?: string[];
  name?: string | null;
}

/** Make a pane with Herdr and start an agent (directly or from a preset). */
export async function startAgent(
  placementOrOptions: Placement | StartAgentOptions,
  cwd?: string,
  kind?: string,
  name?: string | null,
): Promise<Launch> {
  let payload: Record<string, unknown>;
  if ("placement" in placementOrOptions) {
    payload = { placement: placementOrOptions.placement };
    if (placementOrOptions.preset_id)
      payload.preset_id = placementOrOptions.preset_id;
    if (placementOrOptions.cwd) payload.cwd = placementOrOptions.cwd;
    if (placementOrOptions.kind) payload.kind = placementOrOptions.kind;
    if (placementOrOptions.args !== undefined)
      payload.args = placementOrOptions.args;
    if (placementOrOptions.name !== undefined)
      payload.name = placementOrOptions.name;
  } else {
    payload = {
      placement: placementOrOptions,
      cwd,
      kind,
      name: name ?? null,
    };
  }
  const body = await request("/api/panes", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  if (
    !record(body) ||
    typeof body.pane_id !== "string" ||
    typeof body.started !== "boolean" ||
    !(body.message === undefined || typeof body.message === "string")
  )
    invalid();
  return body as unknown as Launch;
}

export async function closePane(
  pane_id: string,
  session_id: string,
): Promise<void> {
  await write("/api/panes/close", { pane_id, session_id }, "closed");
}

/** Close a workspace that still holds exactly these terminals. */
export async function closeWorkspace(
  workspace_id: string,
  terminals: string[],
): Promise<void> {
  await write("/api/workspaces/close", { workspace_id, terminals }, "closed");
}

export type Rename =
  | { kind: "agent"; pane_id: string; session_id: string; name: string }
  | { kind: "pane"; pane_id: string; session_id: string; label: string }
  | { kind: "tab"; tab_id: string; label: string }
  | { kind: "workspace"; workspace_id: string; label: string };

export async function rename(target: Rename): Promise<void> {
  await write("/api/rename", target, "renamed");
}

/** Send a letter. Herdr prompts the agent, or it is typed with Enter when the agent is blocked. */
export async function sendMessage(
  pane_id: string,
  session_id: string,
  body: string,
): Promise<"prompt" | "input"> {
  const result = (await write("/api/messages", {
    pane_id,
    session_id,
    body,
  })) as Record<string, unknown>;
  if (result.via !== "prompt" && result.via !== "input") invalid();
  return result.via;
}

/** Press named keys (`enter`, `down`, `ctrl+c` …) in the terminal. */
export async function sendKeys(
  pane_id: string,
  session_id: string,
  keys: string[],
): Promise<void> {
  await write("/api/keys", { pane_id, session_id, keys });
}

/** Type text into the terminal, optionally followed by Enter. */
export async function typeText(
  pane_id: string,
  session_id: string,
  text: string,
  enter: boolean,
): Promise<void> {
  await write("/api/input", { pane_id, session_id, text, enter });
}

/** Store an image briefly on the server; returns the absolute path agents can read. */
export async function uploadImage(
  pane: string,
  session: string,
  file: File,
): Promise<string> {
  const result = await request(
    `/api/images?${new URLSearchParams({ pane, session })}`,
    {
      method: "POST",
      headers: { "Content-Type": file.type },
      body: file,
    },
  );
  if (
    !record(result) ||
    typeof result.path !== "string" ||
    !result.path.startsWith("/")
  )
    invalid();
  return result.path as string;
}

export async function fetchSnippets(): Promise<Snippet[]> {
  const body = await request("/api/snippets");
  if (!record(body) || !Array.isArray(body.snippets)) invalid();
  return body.snippets as Snippet[];
}

export async function createSnippet(input: SnippetInput): Promise<Snippet> {
  const body = await request("/api/snippets", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(input),
  });
  if (!record(body) || !record(body.snippet)) invalid();
  return body.snippet as unknown as Snippet;
}

export async function updateSnippet(
  id: string,
  input: SnippetInput,
): Promise<Snippet> {
  const body = await request(`/api/snippets/${encodeURIComponent(id)}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(input),
  });
  if (!record(body) || !record(body.snippet)) invalid();
  return body.snippet as unknown as Snippet;
}

export async function deleteSnippet(id: string): Promise<void> {
  await request(`/api/snippets/${encodeURIComponent(id)}`, {
    method: "DELETE",
  });
}

export async function fetchPresets(): Promise<LaunchPreset[]> {
  const body = await request("/api/presets");
  if (!record(body) || !Array.isArray(body.presets)) invalid();
  return body.presets as LaunchPreset[];
}

export async function createPreset(input: PresetInput): Promise<LaunchPreset> {
  const body = await request("/api/presets", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(input),
  });
  if (!record(body) || !record(body.preset)) invalid();
  return body.preset as unknown as LaunchPreset;
}

export async function updatePreset(
  id: string,
  input: PresetInput,
): Promise<LaunchPreset> {
  const body = await request(`/api/presets/${encodeURIComponent(id)}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(input),
  });
  if (!record(body) || !record(body.preset)) invalid();
  return body.preset as unknown as LaunchPreset;
}

export async function deletePreset(id: string): Promise<void> {
  await request(`/api/presets/${encodeURIComponent(id)}`, {
    method: "DELETE",
  });
}

export async function fetchBindings(): Promise<Binding[]> {
  const body = await request("/api/bindings");
  if (!record(body) || !Array.isArray(body.bindings)) invalid();
  return body.bindings as Binding[];
}

export async function putBinding(
  target: string,
  project?: string | null,
  tag?: string | null,
): Promise<Binding> {
  const body = await request(`/api/bindings/${encodeURIComponent(target)}`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      project: project?.trim() || null,
      tag: tag?.trim() || null,
    }),
  });
  if (!record(body) || !record(body.binding)) invalid();
  return body.binding as unknown as Binding;
}

export async function deleteBinding(target: string): Promise<void> {
  await request(`/api/bindings/${encodeURIComponent(target)}`, {
    method: "DELETE",
  });
}

export async function fetchTasksSummary(
  params: { project?: string; tag?: string; ready_only?: boolean } = {},
): Promise<TaskSummaryResponse> {
  const query = new URLSearchParams();
  if (params.project) query.set("project", params.project);
  if (params.tag) query.set("tag", params.tag);
  if (params.ready_only) query.set("ready_only", "true");
  const suffix = query.toString() ? `?${query}` : "";
  const body = await request(`/api/tasks/summary${suffix}`);
  if (
    !record(body) ||
    typeof body.configured !== "boolean" ||
    typeof body.available !== "boolean" ||
    !Array.isArray(body.projects) ||
    !Array.isArray(body.tags) ||
    !Array.isArray(body.tasks)
  )
    invalid();
  return body as unknown as TaskSummaryResponse;
}

export function errorReason(error: unknown): string {
  return error instanceof Error ? error.message : "接続できません";
}

export function statusLabel(status: string): string {
  return (
    (
      {
        blocked: "承認待ち",
        subagent_running: "子稼働中",
        working: "実行中",
        done: "完了",
        idle: "待機",
        unknown: "端末",
      } as Record<string, string>
    )[status] ?? status
  );
}

export interface ScreenCapture {
  pane_id: string;
  terminal_id: string;
  session_id: string | null;
  text: string;
  captured_at: number;
  format: "text" | "ansi";
}

export async function fetchScreen(
  pane: string,
  terminal: string,
  session: string | null,
  signal?: AbortSignal,
): Promise<ScreenCapture> {
  const query = new URLSearchParams({ pane, terminal, format: "ansi" });
  if (session) query.set("session", session);
  const body = await request(`/api/screen?${query}`, { signal });
  if (
    !record(body) ||
    body.pane_id !== pane ||
    body.terminal_id !== terminal ||
    !nullable(body.session_id) ||
    (session !== null && body.session_id !== session) ||
    typeof body.text !== "string" ||
    body.format !== "ansi" ||
    typeof body.captured_at !== "number" ||
    !Number.isFinite(body.captured_at) ||
    body.captured_at <= 0 ||
    body.captured_at > 8640000000000000
  )
    invalid();
  return body as unknown as ScreenCapture;
}

export interface TerminalRows {
  pane_id: string;
  terminal_id: string;
  session_id: string;
  start: number;
  rows: string[];
  live: number;
  captured_at: number;
}

function row(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/** Rendered terminal rows: the latest, from a row to the bottom, or the page before a row. */
export async function fetchTerminal(
  pane: string,
  terminal: string,
  session: string,
  cursor: { from?: number; to?: number } = {},
): Promise<TerminalRows> {
  const query = new URLSearchParams({ pane, terminal, session });
  if (cursor.from !== undefined) query.set("from", String(cursor.from));
  if (cursor.to !== undefined) query.set("to", String(cursor.to));
  const body = await request(`/api/terminal?${query}`);
  if (
    !record(body) ||
    body.pane_id !== pane ||
    body.terminal_id !== terminal ||
    body.session_id !== session ||
    !row(body.start) ||
    !row(body.live) ||
    !Array.isArray(body.rows) ||
    !body.rows.every((line) => typeof line === "string") ||
    typeof body.captured_at !== "number"
  )
    invalid();
  return body as unknown as TerminalRows;
}
