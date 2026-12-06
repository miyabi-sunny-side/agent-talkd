import type { Agent, Heading, Overview } from "./api";

export type StatusFilter =
  "all" | "attention" | "blocked" | "running" | "done" | "idle";

export interface StatusSummaryCounts {
  all: number;
  attention: number;
  blocked: number;
  done: number;
  running: number;
  subagent_running: number;
  working: number;
  idle: number;
}

export interface WorkspaceGroup {
  heading: Heading;
  members: Agent[];
}

const PRIORITY: Record<string, number> = {
  blocked: 0,
  subagent_running: 1,
  working: 2,
  done: 3,
  idle: 4,
};

/** Priority rank: blocked > subagent_running > working > done > idle > other. */
export function statusPriority(status: string): number {
  return PRIORITY[status] ?? 5;
}

/** Semantic status tone key used for styling dots, borders, and badges. */
export function statusTone(
  status: string,
): "danger" | "sub" | "work" | "done" | "idle" {
  switch (status) {
    case "blocked":
      return "danger";
    case "subagent_running":
      return "sub";
    case "working":
      return "work";
    case "done":
      return "done";
    default:
      return "idle";
  }
}

export function sortAgentsByPriority(agents: readonly Agent[]): Agent[] {
  return [...agents].sort((a, b) => {
    const diff = statusPriority(a.status) - statusPriority(b.status);
    if (diff !== 0) return diff;
    const subDiff = runningSubagentCount(b) - runningSubagentCount(a);
    if (subDiff !== 0) return subDiff;
    const nameDiff = a.name.localeCompare(b.name, "ja");
    if (nameDiff !== 0) return nameDiff;
    return a.pane_id.localeCompare(b.pane_id);
  });
}

export function statusCounts(agents: readonly Agent[]): StatusSummaryCounts {
  const counts: StatusSummaryCounts = {
    all: agents.length,
    attention: 0,
    blocked: 0,
    done: 0,
    running: 0,
    subagent_running: 0,
    working: 0,
    idle: 0,
  };
  for (const agent of agents) {
    switch (agent.status) {
      case "blocked":
        counts.blocked++;
        counts.attention++;
        break;
      case "done":
        counts.done++;
        counts.attention++;
        break;
      case "subagent_running":
        counts.subagent_running++;
        counts.running++;
        break;
      case "working":
        counts.working++;
        counts.running++;
        break;
      default:
        counts.idle++;
        break;
    }
  }
  return counts;
}

export function matchesStatusFilter(
  agent: Agent,
  filter: StatusFilter,
): boolean {
  switch (filter) {
    case "all":
      return true;
    case "attention":
      return agent.status === "blocked" || agent.status === "done";
    case "blocked":
      return agent.status === "blocked";
    case "running":
      return agent.status === "subagent_running" || agent.status === "working";
    case "done":
      return agent.status === "done";
    case "idle":
      return (
        agent.status !== "blocked" &&
        agent.status !== "subagent_running" &&
        agent.status !== "working" &&
        agent.status !== "done"
      );
  }
}

export function filterAgents(
  agents: readonly Agent[],
  filter: StatusFilter,
): Agent[] {
  return sortAgentsByPriority(
    agents.filter((agent) => matchesStatusFilter(agent, filter)),
  );
}

/** Group agents by workspace, sorting workspaces and members by highest urgency. */
export function groupByWorkspace(
  agents: readonly Agent[],
  workspaces: readonly Heading[],
): WorkspaceGroup[] {
  const map = new Map<string, Agent[]>();
  for (const agent of agents) {
    const bucket = map.get(agent.workspace_id);
    if (bucket) bucket.push(agent);
    else map.set(agent.workspace_id, [agent]);
  }
  const groups: WorkspaceGroup[] = [...map].map(([id, members]) => {
    const sortedMembers = sortAgentsByPriority(members);
    const heading = workspaces.find((w) => w.id === id) ?? {
      id,
      workspace_id: id,
      label: sortedMembers[0]?.workspace || id,
    };
    return { heading, members: sortedMembers };
  });
  groups.sort((a, b) => {
    const aBest = a.members[0] ? statusPriority(a.members[0].status) : 99;
    const bBest = b.members[0] ? statusPriority(b.members[0].status) : 99;
    if (aBest !== bBest) return aBest - bBest;
    return (a.heading.label || a.heading.id).localeCompare(
      b.heading.label || b.heading.id,
      "ja",
    );
  });
  return groups;
}

export function runningSubagentCount(agent: Agent): number {
  return (agent.subagents ?? []).filter((s) => s.status === "running").length;
}

export function formatElapsed(seconds?: number | null): string {
  if (seconds === undefined || seconds === null || !Number.isFinite(seconds))
    return "";
  const total = Math.max(0, Math.floor(seconds));
  if (total < 60) return `${total}s`;
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  if (mins < 60) return `${mins}m${String(secs).padStart(2, "0")}s`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  return `${hours}h${String(remMins).padStart(2, "0")}m`;
}

/** One-line preview shown in pane rows without opening the pane. */
export function panePreviewLine(agent: Agent): string {
  const runningChild = (agent.subagents ?? []).find(
    (s) => s.status === "running",
  );
  if (runningChild) {
    const detail =
      runningChild.latest_tool ||
      runningChild.summary ||
      runningChild.prompt ||
      "実行中";
    return `↳ ${runningChild.role}: ${detail}`;
  }
  if (agent.preview?.trim()) return agent.preview.trim();
  if (!agent.harness)
    return agent.cwd ? `端末 · ${shortPath(agent.cwd)}` : "端末";
  return shortPath(agent.cwd) || agent.harness;
}

export function shortPath(fullPath: string): string {
  const trimmed = fullPath.replace(/\/+$/, "");
  if (!trimmed) return "";
  const parts = trimmed.split("/").filter(Boolean);
  if (parts.length <= 2) return trimmed;
  return `…/${parts.slice(-2).join("/")}`;
}

/** Extract unique `{{var}}` placeholder names in order of appearance. */
export function extractVariables(body: string): string[] {
  const vars: string[] = [];
  const seen = new Set<string>();
  const pattern = /\{\{([A-Za-z0-9_.-]{1,64})\}\}/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(body)) !== null) {
    const name = match[1]!;
    if (!seen.has(name)) {
      seen.add(name);
      vars.push(name);
    }
  }
  return vars;
}

/** Replace `{{var}}` slots with provided non-empty values. */
export function interpolateSnippet(
  body: string,
  values: Record<string, string>,
): string {
  return body.replace(/\{\{([A-Za-z0-9_.-]{1,64})\}\}/g, (raw, name) => {
    const replacement = values[name]?.trim();
    return replacement ? replacement : raw;
  });
}

/** Collect practical variable candidate values from live overview and task-server summary. */
export function variableSuggestions(
  varName: string,
  selected: Agent | null,
  overview: Overview,
  projects: readonly string[],
  tags: readonly string[],
): string[] {
  const candidates = new Set<string>();
  const lower = varName.toLowerCase();
  if (lower === "task" || lower === "project" || lower === "repo") {
    if (selected?.tasks?.project) candidates.add(selected.tasks.project);
    if (selected?.tasks?.tag) candidates.add(selected.tasks.tag);
    if (selected?.name) candidates.add(selected.name);
    for (const project of projects) candidates.add(project);
    if (lower === "task") {
      for (const tag of tags) candidates.add(tag);
    }
    for (const agent of overview.agents) {
      const leaf = agent.cwd.split("/").filter(Boolean).pop();
      if (leaf && leaf !== "main") candidates.add(leaf);
    }
  } else if (lower === "branch") {
    candidates.add("main");
    candidates.add("master");
  } else if (lower === "tag") {
    if (selected?.tasks?.tag) candidates.add(selected.tasks.tag);
    for (const tag of tags) candidates.add(tag);
  }
  return [...candidates].slice(0, 12);
}

/** Return the next or previous pane in an ordered list without wrapping. */
export function adjacentPane(
  ordered: readonly Agent[],
  currentPaneId: string | null,
  delta: -1 | 1,
): Agent | null {
  if (ordered.length === 0) return null;
  if (!currentPaneId) return ordered[0] ?? null;
  const index = ordered.findIndex((a) => a.pane_id === currentPaneId);
  if (index < 0) return ordered[0] ?? null;
  const next = index + delta;
  if (next < 0 || next >= ordered.length) return null;
  return ordered[next] ?? null;
}
