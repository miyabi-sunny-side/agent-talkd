import { render, screen, fireEvent, waitFor } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import TerminalLog from "./TerminalLog.svelte";
import ConversationPanel from "./ConversationPanel.svelte";
import type { Agent } from "./api";
afterEach(() => vi.unstubAllGlobals());
const props = {
  pane: "w1:p3",
  terminal: "terminal-3",
  session: "agy-token",
  active: true,
  available: true,
  connected: true,
  changed: false,
};
function rows(start: number, lines: string[], live: number) {
  return Response.json({
    pane_id: props.pane,
    terminal_id: props.terminal,
    session_id: props.session,
    start,
    rows: lines,
    live,
    captured_at: 1788700000000,
  });
}
function cursor(call: unknown[]) {
  const query = new URL(call[0] as string, "http://localhost").searchParams;
  return { from: query.get("from"), to: query.get("to") };
}
const log = () => screen.getByTestId("terminal-log").textContent;

it("reads back older output and splices only the changing tail", async () => {
  const replies = [
    rows(2, ["c", "d", "e", ""], 4),
    rows(0, ["a", "b"], 4),
    rows(3, ["d", "E", "f"], 5),
    rows(4, ["rewritten"], 5),
    rows(1, ["new start"], 1),
  ];
  const fetcher = vi.fn(async () => replies.shift()!);
  vi.stubGlobal("fetch", fetcher);
  const view = render(TerminalLog, props);
  await waitFor(() => expect(log()).toBe("c\nd\ne"));
  await fireEvent.click(screen.getByRole("button", { name: "前の出力" }));
  await waitFor(() => expect(log()).toBe("a\nb\nc\nd\ne"));
  expect(screen.getByText("端末の出力の先頭です。")).toBeTruthy();
  await view.component.poll();
  expect(log()).toBe("a\nb\nc\nd\nE\nf");
  await view.component.poll();
  await waitFor(() => expect(log()).toBe("new start"));
  expect(fetcher.mock.calls.map(cursor)).toEqual([
    { from: null, to: null },
    { from: null, to: "2" },
    { from: "3", to: null },
    { from: "4", to: null },
    { from: null, to: null },
  ]);
});

it("shows a terminal agent's replies in 会話 and points the sender there", async () => {
  const agent: Agent = {
    pane_id: props.pane,
    terminal_id: props.terminal,
    name: "agy",
    workspace: "work",
    workspace_id: "w1",
    tab_id: "w1:t1",
    cwd: "/work",
    harness: "agy",
    status: "working",
    session_id: props.session,
    conversation: "terminal",
  };
  const fetcher = vi.fn(async (path: string) =>
    path === "/api/messages"
      ? Response.json({ status: "submitted", via: "prompt" })
      : rows(0, ["> 依頼", "返答の本文"], 1),
  );
  vi.stubGlobal("fetch", fetcher);
  render(ConversationPanel, { agent, available: true, connected: true });
  await waitFor(() => expect(log()).toBe("> 依頼\n返答の本文"));
  await fireEvent.click(screen.getByRole("button", { name: /手紙/ }));
  await fireEvent.input(screen.getByRole("textbox", { name: "本文" }), {
    target: { value: "作業中でも追加の依頼" },
  });
  await fireEvent.click(screen.getByRole("button", { name: "送信" }));
  await screen.findByText(/会話の端末出力で確認できます/);
  expect(
    fetcher.mock.calls.some((call) =>
      String(call[0]).startsWith("/api/conversation"),
    ),
  ).toBe(false);
});

it("keeps a ruled line on one line and the text around it as rows", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () =>
      rows(0, ["前の文", "─".repeat(119), "> 依頼", "返答の本文", ""], 3),
    ),
  );
  render(TerminalLog, props);
  await waitFor(() =>
    expect(log()).toBe(`前の文${"─".repeat(119)}> 依頼\n返答の本文`),
  );
  const rules = screen.getByTestId("terminal-log").querySelectorAll(".rule");
  expect(rules).toHaveLength(1);
  expect(rules[0]!.textContent).toBe("─".repeat(119));
});
