import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Agent, LaunchPreset, Overview, ProjectCandidate } from "./api";
import { LAST_WORKSPACE_STORAGE_KEY } from "./launch";
import StartModal from "./StartModal.svelte";

const agentA: Agent = {
  pane_id: "w1:p1",
  terminal_id: "t1",
  name: "agent-talkd",
  workspace: "work",
  workspace_id: "w1",
  tab_id: "w1:t1",
  cwd: "/home/u/projects/sunny-side/agent-talkd/main",
  harness: "agy",
  status: "idle",
  session_id: "s1",
  conversation: "terminal",
};

const overviewWithWorkspaces: Overview = {
  agents: [agentA],
  workspaces: [
    { id: "w1", workspace_id: "w1", label: "work" },
    { id: "w2", workspace_id: "w2", label: "projects" },
  ],
  tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
};

const defaultPresets: LaunchPreset[] = [
  {
    id: "agy",
    name: "Antigravity CLI (agy)",
    kind: "agy",
    args: [],
    cwd: "/home/u",
    order: 10,
  },
  {
    id: "codex",
    name: "Codex",
    kind: "codex",
    args: [],
    cwd: "/home/u",
    order: 20,
  },
];

const sampleProjects: ProjectCandidate[] = [
  {
    name: "agent-talkd",
    project: "sunny-side/agent-talkd",
    cwd: "/home/u/projects/sunny-side/agent-talkd/main",
    sources: ["local", "task_server", "pane"],
    active_panes: 1,
    ready_tasks: 2,
  },
  {
    name: "home-server",
    project: "sunny-side/home-server",
    cwd: "/home/u/projects/sunny-side/home-server",
    sources: ["local"],
    active_panes: 0,
    ready_tasks: 1,
  },
  {
    name: "orca-server",
    project: "sunny-side/orca-server",
    cwd: "/home/u/projects/sunny-side/orca-server/main",
    sources: ["local"],
    active_panes: 0,
    ready_tasks: 0,
  },
];

beforeEach(() => {
  localStorage.clear();
});

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

function stubFetch(
  options: {
    projects?: ProjectCandidate[] | Error;
    kinds?: string[];
    onPostPane?: (body: unknown) => void;
    onPresetWrite?: (method: string, path: string, body?: unknown) => void;
  } = {},
) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string, init?: RequestInit) => {
      if (path === "/api/kinds") {
        return Response.json({
          kinds: options.kinds ?? ["agy", "codex", "claude"],
        });
      }
      if (path === "/api/projects") {
        if (options.projects instanceof Error) {
          throw options.projects;
        }
        return Response.json({ projects: options.projects ?? sampleProjects });
      }
      if (path === "/api/panes" && init?.method === "POST") {
        const body = JSON.parse(String(init.body));
        options.onPostPane?.(body);
        return Response.json({ pane_id: "w1:p9", started: true });
      }
      if (path.startsWith("/api/presets")) {
        const method = init?.method ?? "GET";
        const body = init?.body ? JSON.parse(String(init.body)) : undefined;
        options.onPresetWrite?.(method, path, body);
        if (method === "POST") {
          return Response.json(
            {
              preset: {
                id: "custom-1",
                ...body,
              },
            },
            { status: 201 },
          );
        }
        if (method === "PUT") {
          return Response.json({ preset: { id: "agy", ...body } });
        }
        if (method === "DELETE") {
          return Response.json({ status: "deleted", id: "codex" });
        }
      }
      return Response.json({ status: "ok" });
    }),
  );
}

it("defaults placement to selected workspace tab, filters and picks project via keyboard, and launches with auto-filled cwd and pane name", async () => {
  let sentBody: unknown = null;
  stubFetch({ onPostPane: (body) => (sentBody = body) });

  const onopen = vi.fn();
  const onclose = vi.fn();

  render(StartModal, {
    props: {
      overview: overviewWithWorkspaces,
      presets: defaultPresets,
      beside: agentA,
      onopen,
      onclose,
    },
  });

  // Initial placement is a new tab in beside's workspace (w1), NOT split or new workspace.
  const whereSelect = screen.getByLabelText("置き場所") as HTMLSelectElement;
  expect(whereSelect.value).toBe("tab:w1");

  // Initial pane name avoids collision with existing "agent-talkd".
  const nameInput = screen.getByLabelText("pane 名") as HTMLInputElement;
  expect(nameInput.value).toBe("agent-talkd-2");

  // Wait for /api/projects to populate options.
  await screen.findByText("home-server");

  // Filter via combobox and select via keyboard ArrowDown + Enter.
  const combo = screen.getByRole("combobox", { name: "プロジェクト" });
  await fireEvent.input(combo, { target: { value: "sunny-side" } });
  await fireEvent.keyDown(combo, { key: "ArrowDown" });
  await fireEvent.keyDown(combo, { key: "Enter" });

  const cwdInput = screen.getByLabelText(
    "作業ディレクトリ",
  ) as HTMLInputElement;
  expect(cwdInput.value).toBe("/home/u/projects/sunny-side/home-server");
  expect(nameInput.value).toBe("home-server");

  // Switching CLI preset must preserve the chosen project's cwd and pane name.
  await fireEvent.click(screen.getByRole("button", { name: /Codex/ }));
  expect(cwdInput.value).toBe("/home/u/projects/sunny-side/home-server");
  expect(nameInput.value).toBe("home-server");

  await fireEvent.click(screen.getByRole("button", { name: "起動する" }));

  await waitFor(() => {
    expect(sentBody).toEqual({
      placement: { kind: "tab", workspace_id: "w1" },
      preset_id: "codex",
      cwd: "/home/u/projects/sunny-side/home-server",
      kind: "codex",
      args: [],
      name: "home-server",
    });
    expect(onopen).toHaveBeenCalledWith("w1:p9", true);
  });
  expect(localStorage.getItem(LAST_WORKSPACE_STORAGE_KEY)).toBe("w1");
});

it("defaults to projects workspace when beside is null, and new workspace only when 0 workspaces exist", () => {
  stubFetch();

  const first = render(StartModal, {
    props: {
      overview: overviewWithWorkspaces,
      presets: defaultPresets,
      beside: null,
      onopen: vi.fn(),
      onclose: vi.fn(),
    },
  });
  expect((screen.getByLabelText("置き場所") as HTMLSelectElement).value).toBe(
    "tab:w2",
  );
  first.unmount();

  render(StartModal, {
    props: {
      overview: { agents: [], workspaces: [], tabs: [] },
      presets: defaultPresets,
      beside: null,
      onopen: vi.fn(),
      onclose: vi.fn(),
    },
  });
  expect((screen.getByLabelText("置き場所") as HTMLSelectElement).value).toBe(
    "workspace",
  );
});

it("closes candidate listbox first on Escape before closing the modal on second Escape", async () => {
  stubFetch();
  const onclose = vi.fn();
  render(StartModal, {
    props: {
      overview: overviewWithWorkspaces,
      presets: defaultPresets,
      beside: agentA,
      onopen: vi.fn(),
      onclose,
    },
  });

  await screen.findByRole("listbox", { name: "プロジェクト候補" });
  const combo = screen.getByRole("combobox", { name: "プロジェクト" });

  // First Escape closes only the listbox, keeping the modal open.
  await fireEvent.keyDown(combo, { key: "Escape" });
  expect(
    screen.queryByRole("listbox", { name: "プロジェクト候補" }),
  ).toBeNull();
  expect(onclose).not.toHaveBeenCalled();

  // Second Escape bubbles up to Modal and closes it.
  await fireEvent.keyDown(combo, { key: "Escape" });
  expect(onclose).toHaveBeenCalledTimes(1);
});

it("falls back gracefully when /api/projects fails and supports free-text cwd, custom pane name, and custom CLI", async () => {
  let sentBody: unknown = null;
  stubFetch({
    projects: new Error("network down"),
    onPostPane: (body) => (sentBody = body),
  });

  render(StartModal, {
    props: {
      overview: overviewWithWorkspaces,
      presets: defaultPresets,
      beside: agentA,
      onopen: vi.fn(),
      onclose: vi.fn(),
    },
  });

  await screen.findByText(/プロジェクト一覧を取得できませんでした/);

  // Fallback still lists the live pane's cwd as an option.
  const listbox = screen.getByRole("listbox", { name: "プロジェクト候補" });
  expect(
    within(listbox).getByRole("option", { name: /agent-talkd/ }),
  ).toBeTruthy();

  // Switch to custom CLI with args.
  await fireEvent.click(screen.getByRole("button", { name: /カスタム起動/ }));
  const kindSelect = screen.getByLabelText("CLI の種類") as HTMLSelectElement;
  await fireEvent.change(kindSelect, { target: { value: "claude" } });
  const argsInput = screen.getByLabelText(
    "追加引数（任意・スペース区切り）",
  ) as HTMLInputElement;
  await fireEvent.input(argsInput, {
    target: { value: "--dangerously-skip-permissions" },
  });

  // Free-text cwd auto-updates pane name; then manual pane name edit is preserved.
  const cwdInput = screen.getByLabelText(
    "作業ディレクトリ",
  ) as HTMLInputElement;
  const nameInput = screen.getByLabelText("pane 名") as HTMLInputElement;
  await fireEvent.input(cwdInput, { target: { value: "/srv/sandbox/main" } });
  expect(nameInput.value).toBe("sandbox");

  await fireEvent.input(nameInput, { target: { value: "my-custom-pane" } });
  await fireEvent.input(cwdInput, { target: { value: "/srv/other-dir" } });
  expect(nameInput.value).toBe("my-custom-pane");

  await fireEvent.click(screen.getByRole("button", { name: "起動する" }));
  await waitFor(() => {
    expect(sentBody).toEqual({
      placement: { kind: "tab", workspace_id: "w1" },
      cwd: "/srv/other-dir",
      kind: "claude",
      args: ["--dangerously-skip-permissions"],
      name: "my-custom-pane",
    });
  });
});

it("preserves preset CRUD management in the presets tab", async () => {
  const calls: { method: string; path: string; body?: unknown }[] = [];
  stubFetch({
    onPresetWrite: (method, path, body) => calls.push({ method, path, body }),
  });
  const onpresetschanged = vi.fn();

  render(StartModal, {
    props: {
      overview: overviewWithWorkspaces,
      presets: defaultPresets,
      beside: agentA,
      onopen: vi.fn(),
      onclose: vi.fn(),
      onpresetschanged,
    },
  });

  await fireEvent.click(screen.getByRole("tab", { name: /プリセット管理/ }));
  await fireEvent.click(screen.getByRole("button", { name: /プリセット追加/ }));

  await fireEvent.input(screen.getByLabelText("プリセット名"), {
    target: { value: "Fast Claude" },
  });
  await fireEvent.input(screen.getByLabelText("CLI 種別"), {
    target: { value: "claude" },
  });
  await fireEvent.click(screen.getByRole("button", { name: "保存" }));

  await waitFor(() => {
    expect(calls[0]).toMatchObject({
      method: "POST",
      path: "/api/presets",
      body: expect.objectContaining({ name: "Fast Claude", kind: "claude" }),
    });
  });

  // Delete an existing preset after the form closes and returns to list view.
  const deleteBtn = await screen.findByRole("button", {
    name: "Codex を削除",
  });
  await fireEvent.click(deleteBtn);
  await waitFor(() => {
    expect(
      calls.some(
        (c) => c.method === "DELETE" && c.path === "/api/presets/codex",
      ),
    ).toBe(true);
  });
  expect(onpresetschanged).toHaveBeenCalled();
});
