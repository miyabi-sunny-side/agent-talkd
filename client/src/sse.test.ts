import { describe, expect, it } from "vitest";
import type { Overview } from "./api";
import { applySseMessage } from "./sse";

const baseOverview: Overview = {
  agents: [
    {
      pane_id: "w1:p1",
      terminal_id: "t1",
      name: "agent-talk",
      workspace: "home-server",
      workspace_id: "w1",
      tab_id: "w1:t1",
      cwd: "/work",
      harness: "agy",
      status: "idle",
      herdr_status: "idle",
      session_id: "s1",
      conversation: "native",
      subagents: [],
      preview: null,
      tasks: null,
    },
  ],
  workspaces: [{ id: "w1", workspace_id: "w1", label: "home-server" }],
  tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
};

describe("SSE state reducer", () => {
  it("replaces overview on snapshot and agents_changed", () => {
    const next = applySseMessage(baseOverview, "agents_changed", {
      agents: [
        ...baseOverview.agents,
        {
          ...baseOverview.agents[0]!,
          pane_id: "w1:p2",
          terminal_id: "t2",
          name: "moca",
          status: "blocked",
        },
      ],
      workspaces: baseOverview.workspaces,
      tabs: baseOverview.tabs,
    });
    expect(next.agents).toHaveLength(2);
    expect(next.agents[1]!.name).toBe("moca");
  });

  it("patches subagents, status, and preview on subagent_updated", () => {
    const next = applySseMessage(baseOverview, "subagent_updated", {
      pane_id: "w1:p1",
      session_id: "s1",
      status: "subagent_running",
      herdr_status: "done",
      preview: "cargo test 実行中",
      subagents: [
        {
          conversation_id: "c1",
          role: "Task Implementer",
          prompt: "work",
          status: "running",
          latest_step: 4,
          latest_tool: "run_command: cargo test",
        },
      ],
    });
    expect(next.agents[0]!.status).toBe("subagent_running");
    expect(next.agents[0]!.subagents).toHaveLength(1);
    expect(next.agents[0]!.preview).toBe("cargo test 実行中");
  });

  it("updates agent on agent_status and agent_updated", () => {
    const blocked = applySseMessage(baseOverview, "agent_status", {
      pane_id: "w1:p1",
      status: "blocked",
      herdr_status: "blocked",
      preview: "Allow bash?",
      agent: {
        ...baseOverview.agents[0]!,
        status: "blocked",
        herdr_status: "blocked",
        preview: "Allow bash?",
      },
    });
    expect(blocked.agents[0]!.status).toBe("blocked");
    expect(blocked.agents[0]!.preview).toBe("Allow bash?");
  });

  it("tracks working -> done -> idle transitions and ignores malformed subagent_updated lists", () => {
    const working = applySseMessage(baseOverview, "agent_status", {
      pane_id: "w1:p1",
      status: "working",
      herdr_status: "idle",
      preview: "cargo test 実行中",
    });
    expect(working.agents[0]!.status).toBe("working");
    expect(working.agents[0]!.herdr_status).toBe("idle");

    const ignoredMalformed = applySseMessage(working, "subagent_updated", {
      pane_id: "w1:p1",
      status: "working",
      subagents: [{ bad: true }],
    });
    expect(ignoredMalformed.agents[0]!.subagents).toEqual([]);

    const reconnected = applySseMessage(working, "snapshot", {
      agents: [
        {
          ...baseOverview.agents[0]!,
          status: "done",
          herdr_status: "done",
          preview: "完了しました",
        },
      ],
      workspaces: baseOverview.workspaces,
      tabs: baseOverview.tabs,
    });
    expect(reconnected.agents[0]!.status).toBe("done");
    expect(reconnected.agents[0]!.preview).toBe("完了しました");
  });
});
