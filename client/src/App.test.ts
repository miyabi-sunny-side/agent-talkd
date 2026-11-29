import { render, screen, fireEvent, waitFor } from "@testing-library/svelte";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import App from "./App.svelte";
const agent = {
  pane_id: "w:p",
  name: "codex",
  workspace: "work",
  workspace_id: "w1",
  tab_id: "w1:t1",
  cwd: "/work",
  harness: "codex",
  status: "idle",
  session_id: "s",
  terminal_id: "t",
  conversation: "native",
};
beforeEach(() => {
  window.history.replaceState(null, "", "/");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) =>
      path === "/api/agents"
        ? Response.json({ agents: [agent], workspaces: [], tabs: [] })
        : Response.json({
            pane_id: "w:p",
            session_id: "s",
            messages: [],
            truncated: false,
            older_cursor: null,
            next_cursor: "cursor-1",
            has_more: false,
          }),
    ),
  );
});
afterEach(() => vi.unstubAllGlobals());
it("opens a target and renders its native conversation", async () => {
  render(App);
  await fireEvent.click(
    await screen.findByRole("button", { name: /codex.*idle/ }),
  );
  await screen.findByRole("region", { name: "会話・報告" });
  expect(window.location.search).toBe("?pane=w%3Ap");
  expect(screen.queryByText("Letters")).toBeNull();
});
it("keeps a missing deep-link and explains its absence", async () => {
  window.history.replaceState(null, "", "/agent?pane=missing");
  render(App);
  await screen.findByText(/この agent は見つかりません/);
  expect(window.location.search).toBe("?pane=missing");
});
it("starts an agent in a new pane, renames it, and closes panes and workspaces", async () => {
  const shell = {
    ...agent,
    pane_id: "w1:p2",
    terminal_id: "t2",
    name: "build",
    harness: "",
    status: "unknown",
    conversation: "terminal",
  };
  const started = {
    ...agent,
    pane_id: "w1:p3",
    terminal_id: "t3",
    name: "agy-3",
    harness: "agy",
    status: "blocked",
    conversation: "terminal",
  };
  let panes = [agent, shell];
  const writes: [string, unknown][] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string, init?: RequestInit) => {
      if (init?.method === "POST") {
        writes.push([path, JSON.parse(String(init.body))]);
        if (path === "/api/panes") {
          panes = [...panes, started];
          return Response.json({ pane_id: "w1:p3", started: true });
        }
        if (path === "/api/panes/close") {
          panes = panes.filter((p) => p.pane_id !== "w1:p3");
          return Response.json({ status: "closed" });
        }
        if (path === "/api/workspaces/close")
          return Response.json({ status: "closed" });
        return Response.json({ status: "renamed" });
      }
      if (path === "/api/agents")
        return Response.json({
          agents: panes,
          workspaces: [{ id: "w1", workspace_id: "w1", label: "work" }],
          tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
        });
      if (path === "/api/kinds")
        return Response.json({ kinds: ["claude", "agy"] });
      if (path.startsWith("/api/terminal"))
        return Response.json({
          pane_id: "w1:p3",
          terminal_id: "t3",
          session_id: "s",
          start: 0,
          rows: ["Trust this folder?"],
          live: 0,
          captured_at: 1,
        });
      return Response.json({
        pane_id: "w:p",
        session_id: "s",
        messages: [],
        truncated: false,
        older_cursor: null,
        next_cursor: "c",
        has_more: false,
      });
    }),
  );
  render(App);
  const shellButton = await screen.findByRole("button", { name: /build/ });
  expect(shellButton.textContent).toContain("端末");
  await fireEvent.click(
    screen.getByRole("button", { name: "新しい agent を起こす" }),
  );
  await fireEvent.change(await screen.findByLabelText("CLI の種類"), {
    target: { value: "agy" },
  });
  await screen.findByRole("option", { name: "agy" });
  await fireEvent.change(screen.getByLabelText("CLI の種類"), {
    target: { value: "agy" },
  });
  await fireEvent.change(screen.getByLabelText("置き場所"), {
    target: { value: "tab:w1" },
  });
  await fireEvent.click(screen.getByRole("button", { name: "起こす" }));
  await screen.findByText("Trust this folder?");
  expect(window.location.search).toBe("?pane=w1%3Ap3");
  expect(writes[0]).toEqual([
    "/api/panes",
    {
      placement: { kind: "tab", workspace_id: "w1" },
      cwd: "/work",
      kind: "agy",
      name: null,
    },
  ]);
  await fireEvent.click(screen.getByRole("button", { name: "メニュー" }));
  await fireEvent.click(
    screen.getByRole("button", { name: "この pane の名前・閉じる" }),
  );
  await fireEvent.input(screen.getByLabelText("名前"), {
    target: { value: "reviewer" },
  });
  await fireEvent.click(screen.getByRole("button", { name: "名前を保存" }));
  await waitFor(() =>
    expect(writes[1]).toEqual([
      "/api/rename",
      { kind: "agent", pane_id: "w1:p3", session_id: "s", name: "reviewer" },
    ]),
  );
  await fireEvent.click(screen.getByRole("button", { name: "メニュー" }));
  await fireEvent.click(
    screen.getByRole("button", { name: "この pane の名前・閉じる" }),
  );
  await fireEvent.click(
    screen.getByRole("button", { name: "この pane を閉じる" }),
  );
  await screen.findByRole("heading", { name: "Herdr の pane" });
  expect(writes[2]).toEqual([
    "/api/panes/close",
    { pane_id: "w1:p3", session_id: "s" },
  ]);
  await fireEvent.click(screen.getByRole("button", { name: "work を管理" }));
  await fireEvent.click(
    screen.getByRole("button", { name: "workspace を閉じる" }),
  );
  await waitFor(() =>
    expect(writes[3]).toEqual([
      "/api/workspaces/close",
      { workspace_id: "w1", terminals: ["t", "t2"] },
    ]),
  );
});
