import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import App from "./App.svelte";

const agentA = {
  pane_id: "w1:p1",
  name: "agent-talk",
  workspace: "home-server",
  workspace_id: "w1",
  tab_id: "w1:t1",
  cwd: "/work/agent-talkd",
  harness: "agy",
  status: "subagent_running",
  session_id: "s1",
  terminal_id: "t1",
  conversation: "native",
  subagents: [
    {
      conversation_id: "sub-1",
      role: "UI Implementer",
      prompt: "build UI",
      status: "running",
      latest_step: 2,
      latest_tool: "cargo test",
    },
  ],
};

const agentB = {
  pane_id: "w1:p2",
  name: "moca",
  workspace: "home-server",
  workspace_id: "w1",
  tab_id: "w1:t1",
  cwd: "/work/moca",
  harness: "codex",
  status: "blocked",
  session_id: "s2",
  terminal_id: "t2",
  conversation: "native",
  preview: "Allow git push?",
};

function stubMedia(desktop: boolean) {
  vi.stubGlobal(
    "matchMedia",
    vi.fn((query: string) => ({
      matches: desktop && query.includes("960"),
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  );
}

beforeEach(() => {
  window.history.replaceState(null, "", "/");
  stubMedia(true);
  vi.stubGlobal("EventSource", undefined);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) => {
      if (path === "/api/agents") {
        return Response.json({
          agents: [agentA, agentB],
          workspaces: [{ id: "w1", workspace_id: "w1", label: "home-server" }],
          tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
        });
      }
      if (path === "/api/snippets") {
        return Response.json({
          snippets: [
            {
              id: "snip-1",
              title: "差分レビュー",
              body: "今の差分をレビューしてください。",
              category: "レビュー",
              order: 10,
              variables: [],
            },
          ],
        });
      }
      if (path === "/api/presets") {
        return Response.json({
          presets: [
            {
              id: "agy",
              name: "Antigravity CLI (agy)",
              kind: "agy",
              args: [],
              cwd: "/work",
              order: 10,
            },
          ],
        });
      }
      if (path.startsWith("/api/tasks/summary")) {
        return Response.json({
          configured: false,
          available: false,
          counts: { ideas: 0, draft: 0, ready: 0, wip: 0, blocked: 0, done: 0 },
          projects: [],
          tags: [],
          tasks: [],
        });
      }
      if (path === "/api/kinds") {
        return Response.json({ kinds: ["agy", "codex", "claude"] });
      }
      if (path === "/api/projects") {
        return Response.json({
          projects: [
            {
              name: "agent-talkd",
              project: "sunny-side/agent-talkd",
              cwd: "/work/agent-talkd",
              sources: ["local", "pane"],
              active_panes: 1,
              ready_tasks: 1,
            },
            {
              name: "moca",
              project: "sunny-side/moca",
              cwd: "/work/moca",
              sources: ["local", "pane"],
              active_panes: 1,
              ready_tasks: 0,
            },
          ],
        });
      }
      if (path.startsWith("/api/conversation")) {
        const params = new URL(path, "http://localhost").searchParams;
        return Response.json({
          pane_id: params.get("pane") ?? "w1:p2",
          session_id: params.get("session") ?? "s2",
          messages: [],
          truncated: false,
          older_cursor: null,
          next_cursor: "c1",
          has_more: false,
        });
      }
      return Response.json({ status: "submitted" });
    }),
  );
});

afterEach(() => vi.unstubAllGlobals());

it("renders PC 2-pane cockpit, supports j/k navigation, and requires confirmation to close a pane", async () => {
  const writes: [string, unknown][] = [];
  const baseFetch = globalThis.fetch;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "POST") {
        writes.push([path, JSON.parse(String(init.body))]);
        if (path === "/api/panes/close")
          return Response.json({ status: "closed" });
      }
      return baseFetch(path, init);
    }),
  );

  render(App);
  // Highest-priority pane (blocked moca) is selected first in desktop 2-pane mode.
  await screen.findByRole("heading", { name: "moca" });

  // Press j to move to next pane (agent-talk).
  await fireEvent.keyDown(window, { key: "j" });
  await screen.findByRole("heading", { name: "agent-talk" });
  expect(window.location.search).toBe("?pane=w1%3Ap1");

  // Open ⋮ menu -> この pane を閉じる -> confirmation dialog -> confirm.
  await fireEvent.click(screen.getByRole("button", { name: "pane メニュー" }));
  await fireEvent.click(
    screen.getByRole("button", { name: "この pane を閉じる" }),
  );
  await screen.findByText(/本当に閉じますか/);
  expect(writes).toHaveLength(0);
  await fireEvent.click(
    screen.getByRole("button", { name: "この pane を閉じる" }),
  );
  await waitFor(() =>
    expect(writes[0]).toEqual([
      "/api/panes/close",
      { pane_id: "w1:p1", session_id: "s1" },
    ]),
  );
  await waitFor(() =>
    expect(
      screen.queryByRole("dialog", { name: "pane を閉じる確認" }),
    ).toBeNull(),
  );
});

it("keeps a missing deep-link and explains its absence on mobile", async () => {
  stubMedia(false);
  window.history.replaceState(null, "", "/agent?pane=missing");
  render(App);
  await screen.findByText(/この agent は見つかりません/);
  expect(window.location.search).toBe("?pane=missing");
});

it("waits until a newly launched agent leaves unknown status before opening it", async () => {
  let overviewCalls = 0;
  const baseFetch = globalThis.fetch;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string, init?: RequestInit) => {
      if (path === "/api/panes" && init?.method === "POST") {
        return Response.json({ pane_id: "w1:p9", started: true });
      }
      if (path === "/api/agents") {
        overviewCalls++;
        const agentsList =
          overviewCalls === 1
            ? [agentA, agentB]
            : overviewCalls === 2
              ? [
                  agentA,
                  agentB,
                  {
                    ...agentA,
                    pane_id: "w1:p9",
                    terminal_id: "t9",
                    name: "agy-9",
                    harness: "agy",
                    status: "unknown",
                    session_id: "s9",
                    conversation: "terminal",
                    subagents: [],
                  },
                ]
              : [
                  agentA,
                  agentB,
                  {
                    ...agentA,
                    pane_id: "w1:p9",
                    terminal_id: "t9",
                    name: "agy-9",
                    harness: "agy",
                    status: "idle",
                    session_id: "s9",
                    conversation: "terminal",
                    subagents: [],
                  },
                ];
        return Response.json({
          agents: agentsList,
          workspaces: [{ id: "w1", workspace_id: "w1", label: "home-server" }],
          tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
        });
      }
      if (path.startsWith("/api/terminal")) {
        return Response.json({
          pane_id: "w1:p9",
          terminal_id: "t9",
          session_id: "s9",
          start: 0,
          rows: ["ready"],
          live: 0,
          captured_at: Date.now(),
        });
      }
      return baseFetch(path, init);
    }),
  );

  render(App);
  await screen.findByRole("heading", { name: "moca" });

  await fireEvent.click(screen.getByRole("button", { name: /起動/ }));
  const launchForm = await screen.findByRole("dialog", {
    name: "新しい agent を起動",
  });
  const submitBtn = Array.from(launchForm.querySelectorAll("button")).find(
    (btn) => btn.type === "submit",
  )!;
  await fireEvent.click(submitBtn);

  await screen.findByRole("heading", { name: "agy-9" });
  expect(overviewCalls).toBeGreaterThanOrEqual(3);
  expect(window.location.search).toBe("?pane=w1%3Ap9");
});

it("keeps SSE working status consistent across list, detail, and filter counts without stale fetch overwrite", async () => {
  type Listener = (event: MessageEvent) => void;
  const listeners: Record<string, Listener[]> = {};
  class FakeEventSource {
    addEventListener(type: string, cb: Listener) {
      (listeners[type] ??= []).push(cb);
    }
    close() {}
  }
  vi.stubGlobal("EventSource", FakeEventSource);

  let resolveInitialFetch!: (res: Response) => void;
  const baseFetch = globalThis.fetch;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string, init?: RequestInit) => {
      if (path === "/api/agents") {
        return await new Promise<Response>((resolve) => {
          resolveInitialFetch = resolve;
        });
      }
      return baseFetch(path, init);
    }),
  );

  render(App);
  const emit = (type: string, payload: unknown) => {
    for (const cb of listeners[type] ?? []) {
      cb({ data: JSON.stringify(payload) } as MessageEvent);
    }
  };

  // SSE delivers newer working status while initial /api/agents fetch (with stale idle) is still in flight.
  emit("snapshot", {
    agents: [
      {
        ...agentA,
        pane_id: "w1:p1",
        name: "moca",
        status: "working",
        herdr_status: "idle",
        subagents: [],
      },
    ],
    workspaces: [{ id: "w1", workspace_id: "w1", label: "home-server" }],
    tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
  });

  await screen.findByRole("heading", { name: "moca" });
  // Now resolve the stale /api/agents response with idle; it must NOT overwrite SSE working.
  resolveInitialFetch(
    Response.json({
      agents: [
        {
          ...agentA,
          pane_id: "w1:p1",
          name: "moca",
          status: "idle",
          herdr_status: "idle",
          subagents: [],
        },
      ],
      workspaces: [{ id: "w1", workspace_id: "w1", label: "home-server" }],
      tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
    }),
  );

  await waitFor(() => {
    expect(screen.getAllByText("実行中").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByRole("button", { name: /稼働\s*1/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /待機\s*0/ })).toBeTruthy();
  });

  // Transition to done via SSE agent_status and verify list, detail, and counts follow.
  emit("agent_status", {
    pane_id: "w1:p1",
    status: "done",
    herdr_status: "done",
    agent: {
      ...agentA,
      pane_id: "w1:p1",
      name: "moca",
      status: "done",
      herdr_status: "done",
      subagents: [],
    },
  });

  await waitFor(() => {
    expect(screen.getByRole("button", { name: /出番\s*1/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: /稼働\s*0/ })).toBeTruthy();
  });
});

it("defaults to existing workspace tab from both PC n-key and mobile list launch entries", async () => {
  const pc = render(App);
  await screen.findByRole("heading", { name: "moca" });

  await fireEvent.keyDown(window, { key: "n" });
  await screen.findByRole("dialog", { name: "新しい agent を起動" });
  expect((screen.getByLabelText("置き場所") as HTMLSelectElement).value).toBe(
    "tab:w1",
  );
  pc.unmount();

  stubMedia(false);
  window.history.replaceState(null, "", "/");
  render(App);
  await screen.findByText("moca");

  await fireEvent.click(screen.getByRole("button", { name: /起動/ }));
  await screen.findByRole("dialog", { name: "新しい agent を起動" });
  expect((screen.getByLabelText("置き場所") as HTMLSelectElement).value).toBe(
    "tab:w1",
  );
});

it("keeps PC topbar free of duplicate status pills and limits Primary buttons to at most one", async () => {
  const { container } = render(App);
  await screen.findByRole("heading", { name: "moca" });

  // No duplicate status summary group in PC header.
  expect(screen.queryByRole("group", { name: "状態サマリー" })).toBeNull();

  // Only the composer 送信 button should have the primary class on PC.
  const primaries = container.querySelectorAll(".btn.primary");
  expect(primaries).toHaveLength(1);
  expect(primaries[0]?.textContent?.trim()).toBe("送信");
});
