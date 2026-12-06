import { fireEvent, render, screen } from "@testing-library/svelte";
import { describe, expect, it, vi } from "vitest";
import type { Overview, Snippet } from "./api";
import SnippetDrawer from "./SnippetDrawer.svelte";

const snippets: Snippet[] = [
  {
    id: "task-work-target",
    title: "指定リポジトリのタスクを全部片付けて",
    body: "{{repo}} のタスクを全て片付けてください。",
    category: "タスク",
    order: 10,
    variables: ["repo"],
  },
];

const overview: Overview = {
  agents: [],
  workspaces: [],
  tabs: [],
};

describe("SnippetDrawer variable interpolation", () => {
  it("interpolates tapped variable chips and inserts or sends expanded text", async () => {
    const oninsert = vi.fn();
    const onsend = vi.fn();
    const onclose = vi.fn();
    render(SnippetDrawer, {
      snippets,
      overview,
      tasksSummary: {
        configured: true,
        available: true,
        counts: { ideas: 0, draft: 0, ready: 2, wip: 0, blocked: 0, done: 0 },
        projects: [
          {
            name: "agent-talkd",
            ready: 2,
            ready_total: 2,
            wip: 0,
            blocked: 0,
            draft: 0,
            active: 2,
          },
          {
            name: "video-desk",
            ready: 1,
            ready_total: 1,
            wip: 0,
            blocked: 0,
            draft: 0,
            active: 1,
          },
        ],
        tags: [],
        tasks: [],
      },
      onclose,
      oninsert,
      onsend,
      onchanged: vi.fn(),
    });

    await fireEvent.click(screen.getByRole("button", { name: "video-desk" }));
    expect(
      screen.getByText("video-desk のタスクを全て片付けてください。"),
    ).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "このまま送信" }));
    expect(onsend).toHaveBeenCalledWith(
      "video-desk のタスクを全て片付けてください。",
    );
    expect(onclose).toHaveBeenCalledTimes(1);
  });
});
