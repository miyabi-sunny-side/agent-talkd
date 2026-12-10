import { fireEvent, render, screen, within } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import type { Overview } from "./api";
import PaneList from "./PaneList.svelte";

const overview: Overview = {
  workspaces: [{ id: "w1", workspace_id: "w1", label: "home-server" }],
  tabs: [{ id: "w1:t1", workspace_id: "w1", label: "1" }],
  agents: [
    {
      pane_id: "w1:p-idle",
      terminal_id: "t1",
      name: "video-desk",
      workspace: "home-server",
      workspace_id: "w1",
      tab_id: "w1:t1",
      cwd: "/projects/video-desk",
      harness: "agy",
      status: "idle",
      session_id: "s1",
      conversation: "native",
    },
    {
      pane_id: "w1:p-blk",
      terminal_id: "t2",
      name: "moca",
      workspace: "home-server",
      workspace_id: "w1",
      tab_id: "w1:t1",
      cwd: "/projects/moca",
      harness: "agy",
      status: "blocked",
      session_id: "s2",
      conversation: "native",
      preview: "Allow bash: git push origin main?",
    },
    {
      pane_id: "w1:p-sub",
      terminal_id: "t3",
      name: "agent-talk",
      workspace: "home-server",
      workspace_id: "w1",
      tab_id: "w1:t1",
      cwd: "/projects/agent-talkd",
      harness: "agy",
      status: "subagent_running",
      session_id: "s3",
      conversation: "native",
      subagents: [
        {
          conversation_id: "sub-1",
          role: "UI Implementer",
          prompt: "build UI",
          status: "running",
          latest_tool: "run_command: cargo test",
        },
        {
          conversation_id: "sub-2",
          role: "Verifier",
          prompt: "verify",
          status: "running",
        },
      ],
      tasks: {
        target: "agent-talk",
        project: "sunny-side/agent-talkd",
        linked: true,
        ready_count: 3,
        active_count: 4,
      },
    },
  ],
};

describe("PaneList safety and prioritization", () => {
  it("never renders destructive close buttons on list rows and offers only 2 choices for blocked panes", async () => {
    const onselect = vi.fn();
    const onapprove = vi.fn();
    render(PaneList, {
      overview,
      groupMode: "priority",
      onselect,
      onapprove,
    });

    // No close / NG / Esc buttons anywhere in list rows.
    expect(screen.queryByRole("button", { name: /閉じる|×|削除/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /^NG$|^Esc$/i })).toBeNull();

    // Blocked pane exposes exactly two immediate actions: OK (Enter) and 画面を開く.
    const actionGroup = screen.getByRole("group", {
      name: "moca の承認操作",
    });
    const buttons = within(actionGroup).getAllByRole("button");
    expect(buttons.map((b) => b.textContent?.trim())).toEqual([
      "OK (Enter)",
      "画面を開く",
    ]);

    await fireEvent.click(buttons[0]!);
    expect(onapprove).toHaveBeenCalledWith(
      expect.objectContaining({ pane_id: "w1:p-blk" }),
    );
    await fireEvent.click(buttons[1]!);
    expect(onselect).toHaveBeenCalledWith(
      expect.objectContaining({ pane_id: "w1:p-blk" }),
    );
  });

  it("shows Sub×N, ready N件, and 1-line preview in priority order", () => {
    render(PaneList, {
      overview,
      groupMode: "priority",
      onselect: vi.fn(),
      onapprove: vi.fn(),
    });

    expect(screen.getByText("Sub×2")).toBeTruthy();
    expect(screen.getByText("ready 3件")).toBeTruthy();
    expect(
      screen.getByText(/UI Implementer: run_command: cargo test/),
    ).toBeTruthy();

    const items = screen.getAllByRole("listitem");
    expect(items[0]!.textContent).toContain("moca");
    expect(items[1]!.textContent).toContain("agent-talk");
    expect(items[2]!.textContent).toContain("video-desk");
  });

  it("uses danger style for blocked OK (Enter) on desktop and primary only on first blocked card on mobile", () => {
    const desktop = render(PaneList, {
      overview,
      compact: false,
      onselect: vi.fn(),
      onapprove: vi.fn(),
    });
    const desktopOk = desktop.getByRole("button", { name: "OK (Enter)" });
    expect(desktopOk.classList.contains("danger")).toBe(true);
    expect(desktopOk.classList.contains("primary")).toBe(false);
    desktop.unmount();

    const mobile = render(PaneList, {
      overview,
      groupMode: "priority",
      compact: true,
      onselect: vi.fn(),
      onapprove: vi.fn(),
    });
    const mobileOk = mobile.getByRole("button", { name: "OK (Enter)" });
    expect(mobileOk.classList.contains("primary")).toBe(true);
  });
});
