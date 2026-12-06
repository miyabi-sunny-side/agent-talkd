import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Agent } from "./api";
import DetailPane from "./DetailPane.svelte";

const agent: Agent = {
  pane_id: "w1:p1",
  terminal_id: "t1",
  name: "agent-talk",
  workspace: "home-server",
  workspace_id: "w1",
  tab_id: "w1:t1",
  cwd: "/work/agent-talkd",
  harness: "agy",
  status: "subagent_running",
  session_id: "s1",
  conversation: "native",
  subagents: [
    {
      conversation_id: "child-1",
      role: "UI Implementer",
      prompt: "Build cockpit UI",
      status: "running",
      latest_step: 4,
      latest_tool: "run_command: cargo test",
      elapsed_secs: 125,
    },
  ],
};

let fetcher: ReturnType<typeof vi.fn>;

beforeEach(() => {
  sessionStorage.clear();
  fetcher = vi.fn(async (path: string) => {
    if (path === "/api/messages")
      return Response.json({ status: "submitted", via: "prompt" });
    if (path === "/api/keys") return Response.json({ status: "submitted" });
    if (path.startsWith("/api/images"))
      return Response.json({
        path: "/home/u/.cache/agent-talk/images/image-abc.png",
      });
    return Response.json({
      pane_id: "w1:p1",
      session_id: "s1",
      messages: [
        {
          id: "1",
          role: "assistant",
          text: "実際の報告",
          tool_calls: [{ name: "edit_file", summary: "App.svelte" }],
        },
      ],
      truncated: false,
      older_cursor: null,
      next_cursor: "cursor-1",
      has_more: false,
    });
  });
  vi.stubGlobal("fetch", fetcher);
});

afterEach(() => vi.unstubAllGlobals());

it("renders subagent X-ray card, native conversation, and submits original text", async () => {
  render(DetailPane, { agent, available: true, connected: true });
  await screen.findByText("実際の報告");
  expect(screen.getByText(/UI Implementer/)).toBeTruthy();
  expect(screen.getByText("run_command: cargo test")).toBeTruthy();
  expect(screen.getByText("Step 4")).toBeTruthy();

  const box = screen.getByRole("textbox", { name: /指示本文/ });
  await fireEvent.input(box, { target: { value: " 原文\n追加指示 " } });
  await fireEvent.click(screen.getByRole("button", { name: "送信" }));
  await screen.findByText(/送信を受け付けました/);
  const call = fetcher.mock.calls.find((c) => c[0] === "/api/messages");
  expect(
    JSON.parse((call as unknown as [string, RequestInit])[1].body as string)
      .body,
  ).toBe(" 原文\n追加指示 ");
});

it("preserves failed drafts and blocks changed sessions", async () => {
  fetcher.mockImplementation(async (path: string) =>
    path === "/api/messages"
      ? Response.json(
          { error: { code: "blocked", message: "承認待ち" } },
          { status: 409 },
        )
      : Response.json({
          pane_id: "w1:p1",
          session_id: "s1",
          messages: [],
          truncated: false,
          older_cursor: null,
          next_cursor: "cursor-1",
          has_more: false,
        }),
  );
  const { rerender } = render(DetailPane, {
    agent,
    available: true,
    connected: true,
  });
  const box = screen.getByRole("textbox", {
    name: /指示本文/,
  }) as HTMLTextAreaElement;
  await fireEvent.input(box, { target: { value: "残す下書き" } });
  await fireEvent.click(screen.getByRole("button", { name: "送信" }));
  await screen.findByText(/下書きを保持/);
  expect(box.value).toBe("残す下書き");

  await rerender({
    agent: { ...agent, session_id: "s-new" },
    available: true,
    connected: true,
  });
  await screen.findByText(/別のセッション/);
  expect(
    (screen.getByRole("button", { name: "送信" }) as HTMLButtonElement)
      .disabled,
  ).toBe(true);
});

it("uploads images into draft without sending until 送信 is clicked", async () => {
  render(DetailPane, { agent, available: true, connected: true });
  const box = screen.getByRole("textbox", {
    name: /指示本文/,
  }) as HTMLTextAreaElement;
  await fireEvent.input(box, { target: { value: "調査お願いします" } });
  const input = document.querySelector<HTMLInputElement>("input[type=file]")!;
  const file = new File([new Uint8Array(8)], "shot.png", { type: "image/png" });
  await fireEvent.change(input, { target: { files: [file] } });
  await waitFor(() =>
    expect(box.value).toBe(
      "調査お願いします\n/home/u/.cache/agent-talk/images/image-abc.png\n",
    ),
  );
  expect(
    fetcher.mock.calls.filter((c) => c[0] === "/api/messages"),
  ).toHaveLength(0);
});

it("isolates pane.close inside the ⋮ overflow menu and shows only 2-choice banner when blocked", async () => {
  const onopencloseconfirm = vi.fn();
  render(DetailPane, {
    agent: { ...agent, status: "blocked", preview: "Allow push?" },
    available: true,
    connected: true,
    onopencloseconfirm,
  });

  // Blocked banner has OK (Enter) and 画面を開く, never NG/Esc.
  expect(screen.getByRole("button", { name: "OK (Enter)" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "画面を開く" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^NG$|^Esc$/i })).toBeNull();

  await fireEvent.click(screen.getByRole("button", { name: "OK (Enter)" }));
  await waitFor(() =>
    expect(fetcher.mock.calls.some((c) => c[0] === "/api/keys")).toBe(true),
  );

  // Close pane is hidden inside the ⋮ menu.
  expect(
    screen.queryByRole("button", { name: "この pane を閉じる" }),
  ).toBeNull();
  await fireEvent.click(screen.getByRole("button", { name: "pane メニュー" }));
  await fireEvent.click(
    screen.getByRole("button", { name: "この pane を閉じる" }),
  );
  expect(onopencloseconfirm).toHaveBeenCalledTimes(1);
});

it("follows harness promotion from empty to agy on the same terminal without locking", async () => {
  fetcher.mockImplementation(async (path: string) => {
    if (path === "/api/messages")
      return Response.json({ status: "submitted", via: "prompt" });
    if (path.startsWith("/api/terminal")) {
      const params = new URL(path, "http://localhost").searchParams;
      return Response.json({
        pane_id: params.get("pane") ?? "w1:p1",
        terminal_id: params.get("terminal") ?? "t1",
        session_id: params.get("session") ?? "s-shell",
        start: 0,
        rows: ["booting..."],
        live: 0,
        captured_at: Date.now(),
      });
    }
    return Response.json({ status: "submitted" });
  });

  const shellAgent: Agent = {
    ...agent,
    harness: "",
    status: "unknown",
    session_id: "s-shell",
    conversation: "terminal",
    subagents: [],
  };
  const { rerender } = render(DetailPane, {
    agent: shellAgent,
    available: true,
    connected: true,
  });

  const box = screen.getByRole("textbox", {
    name: /指示本文/,
  }) as HTMLTextAreaElement;
  await fireEvent.input(box, { target: { value: "起動直後の指示" } });

  await rerender({
    agent: {
      ...shellAgent,
      harness: "agy",
      status: "idle",
      session_id: "s-agy",
      name: "agy-1",
    },
    available: true,
    connected: true,
  });

  expect(screen.queryByText(/別のセッション/)).toBeNull();
  expect(box.value).toBe("起動直後の指示");
  const sendBtn = screen.getByRole("button", {
    name: "送信",
  }) as HTMLButtonElement;
  expect(sendBtn.disabled).toBe(false);

  await fireEvent.click(sendBtn);
  await screen.findByText(/送信を受け付けました/);
  const msgCall = fetcher.mock.calls.find((c) => c[0] === "/api/messages");
  expect(
    JSON.parse((msgCall as unknown as [string, RequestInit])[1].body as string),
  ).toEqual({
    pane_id: "w1:p1",
    session_id: "s-agy",
    body: "起動直後の指示",
  });
});

it("follows conversation promotion from terminal to native and fetches structured history", async () => {
  fetcher.mockImplementation(async (path: string) => {
    if (path.startsWith("/api/terminal")) {
      return Response.json({
        pane_id: "w1:p1",
        terminal_id: "t1",
        session_id: "s1",
        start: 0,
        rows: ["initial terminal output"],
        live: 0,
        captured_at: Date.now(),
      });
    }
    if (path.startsWith("/api/conversation")) {
      return Response.json({
        pane_id: "w1:p1",
        session_id: "s1",
        messages: [
          { id: "m1", role: "user", text: "こんにちは" },
          { id: "m2", role: "assistant", text: "構造化会話へ昇格しました" },
        ],
        truncated: false,
        older_cursor: null,
        next_cursor: "c2",
        has_more: false,
      });
    }
    return Response.json({ status: "submitted" });
  });

  const terminalAgent: Agent = {
    ...agent,
    conversation: "terminal",
    subagents: [],
  };
  const { rerender } = render(DetailPane, {
    agent: terminalAgent,
    available: true,
    connected: true,
  });
  await screen.findByText("initial terminal output");

  await rerender({
    agent: { ...terminalAgent, conversation: "native" },
    available: true,
    connected: true,
  });
  await screen.findByText("構造化会話へ昇格しました");
});

it("offers one-click resync to a genuinely changed session without leaking the old draft", async () => {
  fetcher.mockImplementation(async (path: string) => {
    if (path === "/api/messages")
      return Response.json({ status: "submitted", via: "prompt" });
    if (path.startsWith("/api/conversation")) {
      const params = new URL(path, "http://localhost").searchParams;
      return Response.json({
        pane_id: "w1:p1",
        session_id: params.get("session") ?? "s1",
        messages: [],
        truncated: false,
        older_cursor: null,
        next_cursor: "c1",
        has_more: false,
      });
    }
    return Response.json({ status: "submitted" });
  });

  const { rerender } = render(DetailPane, {
    agent,
    available: true,
    connected: true,
  });
  const box = screen.getByRole("textbox", {
    name: /指示本文/,
  }) as HTMLTextAreaElement;
  await fireEvent.input(box, { target: { value: "旧セッションの下書き" } });

  await rerender({
    agent: { ...agent, terminal_id: "t-new", session_id: "s-new" },
    available: true,
    connected: true,
  });
  await screen.findByText(/別のセッション/);
  expect(
    (screen.getByRole("button", { name: "送信" }) as HTMLButtonElement)
      .disabled,
  ).toBe(true);

  await fireEvent.click(
    screen.getByRole("button", { name: "新しいセッションへ切替" }),
  );
  await waitFor(() => expect(screen.queryByText(/別のセッション/)).toBeNull());
  expect(box.value).toBe("");
  expect(
    sessionStorage.getItem(
      `agent-talkd:draft:${JSON.stringify(["w1:p1", "s1"])}`,
    ),
  ).toBe("旧セッションの下書き");

  await fireEvent.input(box, { target: { value: "新しい宛先への指示" } });
  await fireEvent.click(screen.getByRole("button", { name: "送信" }));
  await screen.findByText(/送信を受け付けました/);
  const msgCall = fetcher.mock.calls.find((c) => c[0] === "/api/messages");
  expect(
    JSON.parse((msgCall as unknown as [string, RequestInit])[1].body as string),
  ).toEqual({
    pane_id: "w1:p1",
    session_id: "s-new",
    body: "新しい宛先への指示",
  });
});
