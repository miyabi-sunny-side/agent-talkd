import { describe, expect, it } from "vitest";
import {
  EXTRA_KEYS,
  buildTerminalWsUrl,
  keyEventToTerminalText,
} from "./terminalWs";

describe("terminalWs helpers", () => {
  it("builds ws/wss URLs with encoded pane_id, session, and dimensions", () => {
    expect(
      buildTerminalWsUrl(
        { protocol: "http:", host: "127.0.0.1:5002" },
        "w1:p2",
        "sess-1",
        100,
        32,
      ),
    ).toBe(
      "ws://127.0.0.1:5002/api/agents/w1%3Ap2/terminal/ws?session=sess-1&cols=100&rows=32",
    );
    expect(
      buildTerminalWsUrl(
        { protocol: "https:", host: "talk.example.ts.net" },
        "w1/p3",
        null,
      ),
    ).toBe("wss://talk.example.ts.net/api/agents/w1%2Fp3/terminal/ws");
  });

  it("maps keyboard events to raw terminal escape sequences", () => {
    expect(keyEventToTerminalText({ key: "Enter" })).toBe("\r");
    expect(keyEventToTerminalText({ key: "Escape" })).toBe("\x1b");
    expect(keyEventToTerminalText({ key: "Tab" })).toBe("\t");
    expect(keyEventToTerminalText({ key: "Tab", shiftKey: true })).toBe(
      "\x1b[Z",
    );
    expect(keyEventToTerminalText({ key: "ArrowUp" })).toBe("\x1b[A");
    expect(keyEventToTerminalText({ key: "ArrowDown" })).toBe("\x1b[B");
    expect(keyEventToTerminalText({ key: "Backspace" })).toBe("\x7f");
    expect(keyEventToTerminalText({ key: "c", ctrlKey: true })).toBe("\x03");
    expect(keyEventToTerminalText({ key: "a" })).toBe("a");
    expect(keyEventToTerminalText({ key: "Shift" })).toBeNull();
  });

  it("provides minimal mobile Extra Keys set", () => {
    expect(EXTRA_KEYS.map((k) => k.herdrKey)).toEqual([
      "enter",
      "esc",
      "ctrl+c",
      "up",
      "down",
      "tab",
    ]);
  });
});
