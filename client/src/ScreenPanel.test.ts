import { render, screen, fireEvent, waitFor } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import ScreenPanel from "./ScreenPanel.svelte";
afterEach(() => vi.unstubAllGlobals());
const props = {
  pane: "w1:p3",
  terminal: "terminal-3",
  session: "original",
  active: true,
  available: true,
  connected: true,
  changed: false,
};
function response(text = "one  two\n  indented") {
  return Response.json({
    pane_id: props.pane,
    terminal_id: props.terminal,
    session_id: props.session,
    text,
    captured_at: 1788700000000,
    format: "ansi",
  });
}
it("fetches only when visible and preserves stale text with an explicit state", async () => {
  const fetcher = vi.fn().mockImplementation(async () => response());
  vi.stubGlobal("fetch", fetcher);
  const view = render(ScreenPanel, { ...props, active: false });
  expect(fetcher).not.toHaveBeenCalled();
  await view.rerender(props);
  const terminal = await screen.findByTestId("terminal-text");
  expect(terminal.textContent).toBe("one  two\n  indented");
  await view.rerender({ ...props, connected: false });
  await screen.findByText(/接続が切れています.*以前の表示/);
  expect(terminal.textContent).toBe("one  two\n  indented");
  await view.rerender({ ...props, available: false });
  await screen.findByText(/対象は退出しました.*以前の表示/);
  await view.rerender({ ...props, changed: true });
  await screen.findByText(/別のセッション.*以前の表示/);
});
it("ignores a delayed response after hiding and refreshes when reopened", async () => {
  let resolve!: (value: Response) => void;
  const fetcher = vi
    .fn()
    .mockImplementationOnce(
      () =>
        new Promise<Response>((r) => {
          resolve = r;
        }),
    )
    .mockImplementation(async () => response("new display"));
  vi.stubGlobal("fetch", fetcher);
  const view = render(ScreenPanel, props);
  await waitFor(() => expect(fetcher).toHaveBeenCalledTimes(1));
  await view.rerender({ ...props, active: false });
  resolve(response("old display"));
  await new Promise((r) => setTimeout(r, 0));
  expect(screen.queryByText("old display")).toBeNull();
  await view.rerender(props);
  await screen.findByText("new display");
  fetcher.mockRejectedValue(new Error("offline"));
  await fireEvent.click(screen.getByRole("button", { name: "画面を更新" }));
  await screen.findByText(/画面を取得できません.*以前の表示/);
  expect(screen.getByText("new display")).toBeTruthy();
});

it("reads an unregistered or unsupported terminal without a native session", async () => {
  const fetcher = vi.fn(async (_path: string) =>
    Response.json({
      pane_id: props.pane,
      terminal_id: props.terminal,
      session_id: null,
      text: "waiting for setup",
      format: "ansi",
      captured_at: 1788700000000,
    }),
  );
  vi.stubGlobal("fetch", fetcher);
  render(ScreenPanel, { ...props, session: null });
  await screen.findByText("waiting for setup");
  const query = new URL(
    fetcher.mock.calls[0]![0] as unknown as string,
    "http://localhost",
  ).searchParams;
  expect(query.get("terminal")).toBe(props.terminal);
  expect(query.has("session")).toBe(false);
});

it("shows the selected choice in colour and answers it with keys and text", async () => {
  const fetcher = vi.fn(async (path: string, init?: RequestInit) =>
    path.startsWith("/api/screen")
      ? response(
          "Trust this folder?\r\n\x1b[38;5;12m> Yes\x1b[0m\r\n  \x1b[38;5;8mNo\x1b[0m",
        )
      : Response.json({ status: "submitted", body: init?.body }),
  );
  vi.stubGlobal("fetch", fetcher);
  render(ScreenPanel, props);
  const selected = await screen.findByText("> Yes");
  expect(selected.style.color).toBe("rgb(92, 143, 255)");
  expect(screen.getByTestId("terminal-text").textContent).toBe(
    "Trust this folder?\n> Yes\n  No",
  );
  const reads = () =>
    fetcher.mock.calls.filter((c) => String(c[0]).startsWith("/api/screen"))
      .length;
  const before = reads();
  await fireEvent.click(screen.getByRole("button", { name: "下" }));
  await screen.findByText("下 を送りました。");
  await fireEvent.input(
    screen.getByRole("textbox", { name: /端末へ打つ文字/ }),
    { target: { value: "y" } },
  );
  await fireEvent.click(screen.getByRole("button", { name: "打って Enter" }));
  await screen.findByText("文字と Enter を送りました。");
  await fireEvent.input(
    screen.getByRole("textbox", { name: /端末へ打つ文字/ }),
    { target: { value: "ctrl+x f1" } },
  );
  await fireEvent.click(screen.getByRole("button", { name: "キーとして押す" }));
  await screen.findByText("ctrl+x f1 を送りました。");
  const writes = fetcher.mock.calls
    .filter((c) => !String(c[0]).startsWith("/api/screen"))
    .map((c) => [c[0], JSON.parse(String(c[1]!.body))]);
  expect(writes).toEqual([
    ["/api/keys", { pane_id: "w1:p3", session_id: "original", keys: ["down"] }],
    [
      "/api/input",
      { pane_id: "w1:p3", session_id: "original", text: "y", enter: true },
    ],
    [
      "/api/keys",
      { pane_id: "w1:p3", session_id: "original", keys: ["ctrl+x", "f1"] },
    ],
  ]);
  expect(reads()).toBeGreaterThanOrEqual(before + 3);
});
