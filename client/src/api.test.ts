import { afterEach, expect, it, vi } from "vitest";
import {
  fetchConversation,
  fetchOverview,
  fetchProjects,
  sendMessage,
} from "./api";
afterEach(() => vi.unstubAllGlobals());
it("loads registered remote targets", async () => {
  const agent = {
    pane_id: "w:p",
    name: "codex",
    workspace: "work",
    workspace_id: "w1",
    tab_id: "w1:t1",
    cwd: "/work",
    harness: "codex",
    status: "busy",
    session_id: "s",
    terminal_id: "t",
    conversation: "native",
  };
  const overview = { agents: [agent], workspaces: [], tabs: [] };
  const fetcher = vi.fn().mockResolvedValue(Response.json(overview));
  vi.stubGlobal("fetch", fetcher);
  expect(await fetchOverview()).toEqual(overview);
  expect(fetcher.mock.calls[0][0]).toBe("/api/agents");
});
it("rejects a conversation from a replaced session", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn().mockResolvedValue(
      Response.json({
        pane_id: "w:p",
        session_id: "other",
        messages: [],
        truncated: false,
        older_cursor: null,
        next_cursor: "cursor-1",
        has_more: false,
      }),
    ),
  );
  await expect(fetchConversation("w:p", "original")).rejects.toThrow(
    "応答形式",
  );
});
it("submits original text with the exact target session", async () => {
  const fetcher = vi
    .fn()
    .mockResolvedValue(Response.json({ status: "submitted", via: "prompt" }));
  vi.stubGlobal("fetch", fetcher);
  await sendMessage("pane/α", "s", "  原文\n次の行  ");
  expect(JSON.parse(fetcher.mock.calls[0][1].body)).toEqual({
    pane_id: "pane/α",
    session_id: "s",
    body: "  原文\n次の行  ",
  });
});
it("surfaces structured errors without retrying a submission", async () => {
  const fetcher = vi
    .fn()
    .mockResolvedValue(
      Response.json(
        { error: { code: "blocked", message: "承認待ちです" } },
        { status: 409 },
      ),
    );
  vi.stubGlobal("fetch", fetcher);
  await expect(sendMessage("p", "s", "本文")).rejects.toThrow("承認待ちです");
  expect(fetcher).toHaveBeenCalledTimes(1);
});
it("encodes opaque paging cursors with the selected session", async () => {
  const fetcher = vi.fn().mockResolvedValue(
    Response.json({
      pane_id: "p",
      session_id: "s",
      messages: [],
      truncated: false,
      older_cursor: null,
      next_cursor: "end",
      has_more: false,
    }),
  );
  vi.stubGlobal("fetch", fetcher);
  await fetchConversation("p", "s", { before: "opaque:/+?" });
  expect(
    new URL(fetcher.mock.calls[0][0], "http://localhost").searchParams.get(
      "before",
    ),
  ).toBe("opaque:/+?");
});

it("loads project candidates from /api/projects", async () => {
  const projects = [
    {
      name: "agent-talkd",
      project: "sunny-side/agent-talkd",
      cwd: "/home/u/projects/sunny-side/agent-talkd/main",
      sources: ["local", "task_server"],
      active_panes: 1,
      ready_tasks: 2,
    },
  ];
  const fetcher = vi.fn().mockResolvedValue(Response.json({ projects }));
  vi.stubGlobal("fetch", fetcher);
  expect(await fetchProjects()).toEqual(projects);
  expect(fetcher.mock.calls[0][0]).toBe("/api/projects");
});
