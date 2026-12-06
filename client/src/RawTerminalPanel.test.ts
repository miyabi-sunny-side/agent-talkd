import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import RawTerminalPanel from "./RawTerminalPanel.svelte";

function toB64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin);
}

class FakeWebSocket {
  static OPEN = 1;
  static CLOSED = 3;
  static instances: FakeWebSocket[] = [];
  readyState = FakeWebSocket.OPEN;
  sent: string[] = [];
  private listeners = new Map<string, ((ev: unknown) => void)[]>();

  constructor(public url: string) {
    FakeWebSocket.instances.push(this);
    queueMicrotask(() => this.emit("open", {}));
  }

  addEventListener(type: string, fn: (ev: unknown) => void) {
    const list = this.listeners.get(type) ?? [];
    list.push(fn);
    this.listeners.set(type, list);
  }

  send(data: string) {
    this.sent.push(data);
  }

  close() {
    this.readyState = FakeWebSocket.CLOSED;
  }

  emit(type: string, ev: unknown) {
    for (const fn of this.listeners.get(type) ?? []) fn(ev);
  }
}

beforeEach(() => {
  FakeWebSocket.instances = [];
  vi.stubGlobal("WebSocket", FakeWebSocket);
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ status: "submitted" })),
  );
});

afterEach(() => vi.unstubAllGlobals());

it("starts in observe mode, renders ANSI frames, and toggles observe <-> control in one slot", async () => {
  render(RawTerminalPanel, {
    pane: "w1:p1",
    terminal: "t1",
    session: "s1",
    active: true,
    available: true,
    connected: true,
    changed: false,
  });

  await waitFor(() => expect(FakeWebSocket.instances).toHaveLength(1));
  const ws = FakeWebSocket.instances[0]!;
  expect(ws.url).toContain("/api/agents/w1%3Ap1/terminal/ws");

  ws.emit("message", {
    data: JSON.stringify({
      type: "terminal.mode",
      pane_id: "w1:p1",
      mode: "observe",
      cols: 60,
      rows: 10,
    }),
  });
  ws.emit("message", {
    data: JSON.stringify({
      type: "terminal.frame",
      seq: 1,
      full: true,
      width: 60,
      height: 10,
      bytes: toB64("\x1b[1;1H\x1b[32mHello Terminal\x1b[0m"),
    }),
  });

  await screen.findByText("Hello Terminal");
  const toggleBtn = screen.getByRole("button", { name: "control 取得" });
  await fireEvent.click(toggleBtn);
  expect(JSON.parse(ws.sent[0]!)).toMatchObject({
    type: "terminal.mode",
    mode: "control",
  });

  ws.emit("message", {
    data: JSON.stringify({
      type: "terminal.mode",
      pane_id: "w1:p1",
      mode: "control",
      cols: 60,
      rows: 10,
    }),
  });

  await screen.findByRole("button", { name: "control 解除" });

  // Extra Keys send terminal.input in control mode.
  await fireEvent.click(screen.getByRole("button", { name: "Enter" }));
  expect(JSON.parse(ws.sent[1]!)).toEqual({
    type: "terminal.input",
    text: "\r",
  });
});

it("shows observe-mode input guidance when typing in observe mode, while leaving Tab quiet", async () => {
  render(RawTerminalPanel, {
    pane: "w1:p1",
    terminal: "t1",
    session: "s1",
    active: true,
    available: true,
    connected: true,
    changed: false,
  });

  await waitFor(() => expect(FakeWebSocket.instances).toHaveLength(1));
  const ws = FakeWebSocket.instances[0]!;
  ws.emit("message", {
    data: JSON.stringify({
      type: "terminal.mode",
      pane_id: "w1:p1",
      mode: "observe",
      cols: 80,
      rows: 24,
    }),
  });

  const terminal = screen.getByTestId("raw-terminal-screen");
  await fireEvent.keyDown(terminal, { key: "Tab" });
  expect(screen.queryByText(/observe モード（閲覧専用）です/)).toBeNull();

  await fireEvent.keyDown(terminal, { key: "a" });
  await screen.findByText(
    "observe モード（閲覧専用）です。入力するには『control 取得』を押すか、下の入力欄を使ってください",
  );
  expect(ws.sent).toHaveLength(0);
});
