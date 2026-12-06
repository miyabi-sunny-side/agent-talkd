import { describe, expect, it } from "vitest";
import type { Agent, Heading } from "./api";
import {
  adjacentPane,
  extractVariables,
  filterAgents,
  formatElapsed,
  groupByWorkspace,
  interpolateSnippet,
  panePreviewLine,
  runningSubagentCount,
  sortAgentsByPriority,
  statusCounts,
  statusPriority,
} from "./cockpit";

function makeAgent(overrides: Partial<Agent> = {}): Agent {
  return {
    pane_id: "w1:p1",
    terminal_id: "t1",
    name: "agent",
    workspace: "work",
    workspace_id: "w1",
    tab_id: "w1:t1",
    cwd: "/home/miyabi/projects/agent-talkd",
    harness: "agy",
    status: "idle",
    session_id: "s1",
    conversation: "native",
    ...overrides,
  };
}

describe("cockpit priority sorting & filtering", () => {
  it("ranks statuses strictly blocked > subagent_running > working > done > idle > unknown", () => {
    const order = [
      "blocked",
      "subagent_running",
      "working",
      "done",
      "idle",
      "unknown",
    ];
    for (let i = 0; i < order.length - 1; i++) {
      expect(statusPriority(order[i]!)).toBeLessThan(
        statusPriority(order[i + 1]!),
      );
    }
    const shuffled = [
      makeAgent({ pane_id: "p-idle", name: "idle", status: "idle" }),
      makeAgent({ pane_id: "p-done", name: "done", status: "done" }),
      makeAgent({ pane_id: "p-work", name: "work", status: "working" }),
      makeAgent({
        pane_id: "p-sub",
        name: "sub",
        status: "subagent_running",
      }),
      makeAgent({ pane_id: "p-blk", name: "blk", status: "blocked" }),
      makeAgent({ pane_id: "p-unk", name: "shell", status: "unknown" }),
    ];
    expect(sortAgentsByPriority(shuffled).map((a) => a.pane_id)).toEqual([
      "p-blk",
      "p-sub",
      "p-work",
      "p-done",
      "p-idle",
      "p-unk",
    ]);
  });

  it("computes counts and filters by status category", () => {
    const list = [
      makeAgent({ pane_id: "1", status: "blocked" }),
      makeAgent({ pane_id: "2", status: "subagent_running" }),
      makeAgent({ pane_id: "3", status: "working" }),
      makeAgent({ pane_id: "4", status: "done" }),
      makeAgent({ pane_id: "5", status: "idle" }),
      makeAgent({ pane_id: "6", status: "unknown", harness: "" }),
    ];
    expect(statusCounts(list)).toEqual({
      all: 6,
      attention: 2,
      blocked: 1,
      done: 1,
      running: 2,
      subagent_running: 1,
      working: 1,
      idle: 2,
    });
    expect(filterAgents(list, "all")).toHaveLength(6);
    expect(filterAgents(list, "attention").map((a) => a.pane_id)).toEqual([
      "1",
      "4",
    ]);
    expect(filterAgents(list, "blocked").map((a) => a.pane_id)).toEqual(["1"]);
    expect(filterAgents(list, "running").map((a) => a.pane_id)).toEqual([
      "2",
      "3",
    ]);
    expect(filterAgents(list, "idle").map((a) => a.pane_id)).toEqual([
      "5",
      "6",
    ]);
  });

  it("groups by workspace ordered by highest-priority pane in each workspace", () => {
    const workspaces: Heading[] = [
      { id: "w1", workspace_id: "w1", label: "alpha" },
      { id: "w2", workspace_id: "w2", label: "beta" },
    ];
    const agents = [
      makeAgent({ pane_id: "w1:p1", workspace_id: "w1", status: "idle" }),
      makeAgent({
        pane_id: "w2:p1",
        workspace_id: "w2",
        workspace: "beta",
        status: "done",
      }),
      makeAgent({
        pane_id: "w2:p2",
        workspace_id: "w2",
        workspace: "beta",
        status: "blocked",
      }),
    ];
    const grouped = groupByWorkspace(agents, workspaces);
    expect(grouped.map((g) => g.heading.id)).toEqual(["w2", "w1"]);
    expect(grouped[0]!.members.map((a) => a.pane_id)).toEqual([
      "w2:p2",
      "w2:p1",
    ]);
  });
});

describe("subagents, preview, snippets, and navigation", () => {
  it("counts running subagents and formats elapsed time", () => {
    const agent = makeAgent({
      status: "subagent_running",
      subagents: [
        {
          conversation_id: "c1",
          role: "UI Implementer",
          prompt: "build UI",
          status: "running",
          latest_tool: "run_command: cargo test",
          elapsed_secs: 200,
        },
        {
          conversation_id: "c2",
          role: "Researcher",
          prompt: "read",
          status: "done",
          elapsed_secs: 65,
        },
        {
          conversation_id: "c3",
          role: "Verifier",
          prompt: "check",
          status: "running",
          elapsed_secs: 45,
        },
      ],
    });
    expect(runningSubagentCount(agent)).toBe(2);
    expect(formatElapsed(45)).toBe("45s");
    expect(formatElapsed(200)).toBe("3m20s");
    expect(formatElapsed(3665)).toBe("1h01m");
    expect(formatElapsed(null)).toBe("");
    expect(panePreviewLine(agent)).toContain("UI Implementer");
    expect(panePreviewLine(agent)).toContain("cargo test");
  });

  it("extracts and interpolates snippet variables cleanly", () => {
    const body = "{{repo}} の {{branch}} で {{task}} ({{repo}})";
    expect(extractVariables(body)).toEqual(["repo", "branch", "task"]);
    expect(
      interpolateSnippet(body, { repo: "agent-talkd", branch: "main" }),
    ).toBe("agent-talkd の main で {{task}} (agent-talkd)");
  });

  it("navigates adjacent panes without wrapping out of bounds", () => {
    const list = [
      makeAgent({ pane_id: "p1" }),
      makeAgent({ pane_id: "p2" }),
      makeAgent({ pane_id: "p3" }),
    ];
    expect(adjacentPane(list, "p1", 1)?.pane_id).toBe("p2");
    expect(adjacentPane(list, "p1", -1)).toBeNull();
    expect(adjacentPane(list, "p3", 1)).toBeNull();
    expect(adjacentPane(list, "p3", -1)?.pane_id).toBe("p2");
    expect(adjacentPane(list, null, 1)?.pane_id).toBe("p1");
  });
});
