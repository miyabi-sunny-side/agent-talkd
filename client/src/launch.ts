import type {
  Agent,
  LaunchPreset,
  Overview,
  ProjectCandidate,
  ProjectSource,
} from "./api";

export const LAST_WORKSPACE_STORAGE_KEY = "agent-talkd:last-launch-workspace";

export function readLastLaunchWorkspace(): string | null {
  try {
    const value = localStorage.getItem(LAST_WORKSPACE_STORAGE_KEY)?.trim();
    return value ? value : null;
  } catch {
    return null;
  }
}

export function saveLastLaunchWorkspace(workspaceId: string): void {
  try {
    const trimmed = workspaceId.trim();
    if (trimmed) localStorage.setItem(LAST_WORKSPACE_STORAGE_KEY, trimmed);
  } catch {
    // Ignore storage failures in private browsing or restricted environments.
  }
}

/**
 * Determine the default placement option value for the launch modal:
 * 1. Selected pane's workspace (new tab) when present in `overview.workspaces`
 * 2. Last used workspace (new tab) when still present
 * 3. Workspace named `projects` (case-insensitive) when present
 * 4. First existing workspace (new tab)
 * 5. `"workspace"` (new workspace) only when no workspaces exist
 */
export function defaultPlacementWhere(
  overview: Overview,
  beside: Agent | null,
  lastWorkspaceId: string | null = null,
): string {
  const workspaces = overview.workspaces;
  if (workspaces.length === 0) return "workspace";

  if (beside && workspaces.some((w) => w.id === beside.workspace_id)) {
    return `tab:${beside.workspace_id}`;
  }
  if (lastWorkspaceId && workspaces.some((w) => w.id === lastWorkspaceId)) {
    return `tab:${lastWorkspaceId}`;
  }
  const projectsWorkspace = workspaces.find(
    (w) =>
      w.label.trim().toLowerCase() === "projects" ||
      w.id.toLowerCase() === "projects",
  );
  if (projectsWorkspace) {
    return `tab:${projectsWorkspace.id}`;
  }
  return `tab:${workspaces[0]!.id}`;
}

export function normalizeCwd(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  const stripped = trimmed.replace(/\/+$/, "");
  return stripped || "/";
}

/**
 * Extract a meaningful base name from a working directory path.
 * When the leaf segment is `main` or `master`, prefer its parent segment.
 */
export function deriveBaseNameFromCwd(rawCwd: string): string {
  const normalized = normalizeCwd(rawCwd);
  if (!normalized || normalized === "/") return "";
  const parts = normalized.split("/").filter(Boolean);
  if (parts.length === 0) return "";
  const leaf = parts[parts.length - 1]!;
  if (
    parts.length >= 2 &&
    (leaf.toLowerCase() === "main" || leaf.toLowerCase() === "master")
  ) {
    return parts[parts.length - 2]!;
  }
  return leaf;
}

/**
 * Suggest a pane name from a base name, avoiding case-insensitive collisions
 * against existing pane names by appending `-2`, `-3`, etc.
 */
export function suggestPaneName(
  baseName: string,
  existingNames: readonly string[],
): string {
  const trimmed = baseName.trim();
  if (!trimmed) return "";
  const taken = new Set(
    existingNames.map((n) => n.trim().toLowerCase()).filter(Boolean),
  );
  if (!taken.has(trimmed.toLowerCase())) return trimmed;
  let suffix = 2;
  while (taken.has(`${trimmed}-${suffix}`.toLowerCase())) {
    suffix++;
  }
  return `${trimmed}-${suffix}`;
}

/**
 * Synthesize deduplicated fallback candidates from active panes and launch presets
 * when `/api/projects` is unavailable or returns empty.
 */
export function fallbackProjectsFromOverview(
  overview: Overview,
  presets: readonly LaunchPreset[],
): ProjectCandidate[] {
  const byCwd = new Map<string, ProjectCandidate>();

  const addSource = (sources: ProjectSource[], source: ProjectSource) => {
    if (!sources.includes(source)) sources.push(source);
  };

  for (const agent of overview.agents) {
    const cwd = normalizeCwd(agent.cwd);
    if (!cwd) continue;
    const existing = byCwd.get(cwd);
    if (existing) {
      addSource(existing.sources, "pane");
      existing.active_panes += 1;
      if (!existing.project && agent.tasks?.project) {
        existing.project = agent.tasks.project;
      }
    } else {
      const project = agent.tasks?.project ?? null;
      const name =
        (project ? project.split("/").filter(Boolean).pop() : null) ??
        deriveBaseNameFromCwd(cwd) ??
        cwd;
      byCwd.set(cwd, {
        name: name || cwd,
        project,
        cwd,
        sources: ["pane"],
        active_panes: 1,
        ready_tasks: agent.tasks?.ready_count ?? 0,
      });
    }
  }

  for (const preset of presets) {
    const cwd = preset.cwd ? normalizeCwd(preset.cwd) : "";
    if (!cwd) continue;
    const existing = byCwd.get(cwd);
    if (existing) {
      addSource(existing.sources, "preset");
    } else {
      byCwd.set(cwd, {
        name: deriveBaseNameFromCwd(cwd) || preset.name,
        project: null,
        cwd,
        sources: ["preset"],
        active_panes: 0,
        ready_tasks: 0,
      });
    }
  }

  return [...byCwd.values()];
}

export function mergeWithFallbackProjects(
  serverProjects: readonly ProjectCandidate[],
  overview: Overview,
  presets: readonly LaunchPreset[],
): ProjectCandidate[] {
  if (serverProjects.length > 0) return [...serverProjects];
  return fallbackProjectsFromOverview(overview, presets);
}

/**
 * Filter and rank project candidates by multi-token case-insensitive query
 * matching `name`, `project` (`owner/repo`), and `cwd`.
 */
export function filterProjects(
  projects: readonly ProjectCandidate[],
  query: string,
): ProjectCandidate[] {
  const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return [...projects];

  const scored: { item: ProjectCandidate; score: number; index: number }[] = [];
  for (let index = 0; index < projects.length; index++) {
    const item = projects[index]!;
    const nameLower = item.name.toLowerCase();
    const projectLower = (item.project ?? "").toLowerCase();
    const cwdLower = (item.cwd ?? "").toLowerCase();
    const matched = tokens.every(
      (token) =>
        nameLower.includes(token) ||
        projectLower.includes(token) ||
        cwdLower.includes(token),
    );
    if (!matched) continue;

    let score = 0;
    for (const token of tokens) {
      if (nameLower === token || projectLower === token) score += 0;
      else if (nameLower.startsWith(token)) score += 1;
      else if (
        projectLower.startsWith(token) ||
        projectLower.split("/").some((seg) => seg.startsWith(token))
      )
        score += 2;
      else if (nameLower.includes(token) || projectLower.includes(token))
        score += 3;
      else score += 6;
    }

    scored.push({ item, score, index });
  }

  scored.sort((a, b) => a.score - b.score || a.index - b.index);
  return scored.map((entry) => entry.item);
}

export function findMatchingProjectByCwd(
  projects: readonly ProjectCandidate[],
  rawCwd: string,
): ProjectCandidate | null {
  const normalized = normalizeCwd(rawCwd);
  if (!normalized) return null;
  return (
    projects.find(
      (item) => item.cwd && normalizeCwd(item.cwd) === normalized,
    ) ?? null
  );
}
