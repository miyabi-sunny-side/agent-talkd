import { expect, it } from "vitest";
import type { Agent, LaunchPreset, Overview, ProjectCandidate } from "./api";
import {
  defaultPlacementWhere,
  deriveBaseNameFromCwd,
  fallbackProjectsFromOverview,
  filterProjects,
  findMatchingProjectByCwd,
  mergeWithFallbackProjects,
  suggestPaneName,
} from "./launch";

function sampleAgent(overrides: Partial<Agent> = {}): Agent {
  return {
    pane_id: "w1:p1",
    terminal_id: "t1",
    name: "agent-talkd",
    workspace: "projects",
    workspace_id: "w1",
    tab_id: "w1:t1",
    cwd: "/home/u/projects/sunny-side/agent-talkd/main",
    harness: "agy",
    status: "idle",
    session_id: "s1",
    conversation: "terminal",
    ...overrides,
  };
}

function sampleOverview(overrides: Partial<Overview> = {}): Overview {
  return {
    agents: [sampleAgent()],
    workspaces: [
      { id: "w1", workspace_id: "w1", label: "work" },
      { id: "w2", workspace_id: "w2", label: "projects" },
    ],
    tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
    ...overrides,
  };
}

it("defaults placement to existing workspace tab rather than new workspace or split", () => {
  const overview = sampleOverview();
  const beside = sampleAgent({ workspace_id: "w1" });

  // Selected pane's workspace wins even when beside is provided (split is opt-in).
  expect(defaultPlacementWhere(overview, beside, "w2")).toBe("tab:w1");

  // Without beside, prefers last used workspace if still present.
  expect(defaultPlacementWhere(overview, null, "w1")).toBe("tab:w1");

  // Without valid last workspace, prefers workspace labeled "projects".
  expect(defaultPlacementWhere(overview, null, "missing")).toBe("tab:w2");

  // Without "projects" workspace, falls back to the first existing workspace.
  const noProjectsLabel = sampleOverview({
    workspaces: [
      { id: "w9", workspace_id: "w9", label: "alpha" },
      { id: "w10", workspace_id: "w10", label: "beta" },
    ],
  });
  expect(defaultPlacementWhere(noProjectsLabel, null, null)).toBe("tab:w9");

  // Only when there are 0 workspaces does it default to a new workspace.
  const empty = sampleOverview({ agents: [], workspaces: [], tabs: [] });
  expect(defaultPlacementWhere(empty, null, "w1")).toBe("workspace");
});

it("derives base pane name from cwd and handles main/master worktrees", () => {
  expect(
    deriveBaseNameFromCwd("/home/u/projects/sunny-side/agent-talkd/main/"),
  ).toBe("agent-talkd");
  expect(deriveBaseNameFromCwd("/work/legacy/master")).toBe("legacy");
  expect(deriveBaseNameFromCwd("/work/moca")).toBe("moca");
  expect(deriveBaseNameFromCwd("/")).toBe("");
  expect(deriveBaseNameFromCwd("")).toBe("");
});

it("suggests collision-free pane names with numeric suffixes", () => {
  expect(suggestPaneName("agent-talkd", [])).toBe("agent-talkd");
  expect(suggestPaneName("agent-talkd", ["home-server"])).toBe("agent-talkd");
  expect(suggestPaneName("agent-talkd", ["agent-talkd"])).toBe("agent-talkd-2");
  expect(suggestPaneName("agent-talkd", ["Agent-Talkd", "agent-talkd-2"])).toBe(
    "agent-talkd-3",
  );
  expect(suggestPaneName("  ", ["a"])).toBe("");
});

it("synthesizes deduplicated fallback candidates from active panes and presets", () => {
  const overview = sampleOverview({
    agents: [
      sampleAgent({
        pane_id: "w1:p1",
        cwd: "/work/agent-talkd/main/",
        tasks: {
          target: "w1:p1",
          project: "sunny-side/agent-talkd",
          linked: true,
          ready_count: 2,
        },
      }),
      sampleAgent({
        pane_id: "w1:p2",
        cwd: "/work/agent-talkd/main",
      }),
    ],
  });
  const presets: LaunchPreset[] = [
    {
      id: "p1",
      name: "agy",
      kind: "agy",
      args: [],
      cwd: "/work/agent-talkd/main",
      order: 10,
    },
    {
      id: "p2",
      name: "ops",
      kind: "codex",
      args: [],
      cwd: "/srv/ops",
      order: 20,
    },
  ];
  const fallback = fallbackProjectsFromOverview(overview, presets);
  expect(fallback).toEqual([
    {
      name: "agent-talkd",
      project: "sunny-side/agent-talkd",
      cwd: "/work/agent-talkd/main",
      sources: ["pane", "preset"],
      active_panes: 2,
      ready_tasks: 2,
    },
    {
      name: "ops",
      project: null,
      cwd: "/srv/ops",
      sources: ["preset"],
      active_panes: 0,
      ready_tasks: 0,
    },
  ]);

  const serverList: ProjectCandidate[] = [
    {
      name: "home-server",
      project: "sunny-side/home-server",
      cwd: "/home/u/projects/sunny-side/home-server",
      sources: ["local"],
      active_panes: 0,
      ready_tasks: 0,
    },
  ];
  expect(mergeWithFallbackProjects(serverList, overview, presets)).toEqual(
    serverList,
  );
  expect(mergeWithFallbackProjects([], overview, presets)).toEqual(fallback);
});

it("filters and ranks projects across name, owner/repo, and cwd", () => {
  const candidates: ProjectCandidate[] = [
    {
      name: "docs",
      project: "org/docs",
      cwd: "/home/u/projects/org/agent-talk-docs",
      sources: ["local"],
      active_panes: 0,
      ready_tasks: 0,
    },
    {
      name: "agent-talkd",
      project: "sunny-side/agent-talkd",
      cwd: "/home/u/projects/sunny-side/agent-talkd/main",
      sources: ["local"],
      active_panes: 1,
      ready_tasks: 2,
    },
    {
      name: "home-server",
      project: "sunny-side/home-server",
      cwd: "/home/u/projects/sunny-side/home-server",
      sources: ["local"],
      active_panes: 0,
      ready_tasks: 0,
    },
  ];

  // Prefix on name ranks ahead of cwd substring match.
  expect(filterProjects(candidates, "agent-talk").map((c) => c.name)).toEqual([
    "agent-talkd",
    "docs",
  ]);
  // Multi-token filter matches owner + repo and ranks name/project matches ahead of `/home/` cwd hits.
  expect(filterProjects(candidates, "sunny server").map((c) => c.name)).toEqual(
    ["home-server"],
  );
  expect(filterProjects(candidates, "sunny home").map((c) => c.name)).toEqual([
    "home-server",
    "agent-talkd",
  ]);
  // Empty query preserves server order.
  expect(filterProjects(candidates, "   ").map((c) => c.name)).toEqual([
    "docs",
    "agent-talkd",
    "home-server",
  ]);
  // Matching by normalized cwd.
  expect(
    findMatchingProjectByCwd(
      candidates,
      "/home/u/projects/sunny-side/agent-talkd/main/",
    )?.name,
  ).toBe("agent-talkd");
});
