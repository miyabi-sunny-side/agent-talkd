import { describe, expect, it } from "vitest";
import { VtScreen, decodeBase64Utf8 } from "./vt";

function toB64(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = "";
  for (const byte of bytes) bin += String.fromCharCode(byte);
  return btoa(bin);
}

describe("VtScreen ANSI terminal frame renderer", () => {
  it("decodes UTF-8 Japanese base64 payloads", () => {
    expect(decodeBase64Utf8(toB64("こんにちは\n世界"))).toBe(
      "こんにちは\n世界",
    );
  });

  it("positions rows accurately with CSI CUP and SGR colors from Herdr frames", () => {
    const vt = new VtScreen(40, 4);
    vt.applyFrame({
      full: true,
      width: 40,
      height: 4,
      bytes: toB64(
        "\x1b[?2026h\x1b[?25l\x1b]8;;\x1b\\\x1b[2J\x1b[1;1H\x1b[32magent-hub\x1b[0m /tmp $\x1b[2;1HLine two\x1b[4;1HBottom",
      ),
    });
    const lines = vt.toLines();
    expect(lines).toHaveLength(4);
    expect(
      lines[0]!
        .map((s) => s.text)
        .join("")
        .trimEnd(),
    ).toBe("agent-hub /tmp $");
    expect(lines[0]![0]!.fg).toBe("#98c379");
    expect(
      lines[1]!
        .map((s) => s.text)
        .join("")
        .trimEnd(),
    ).toBe("Line two");
    expect(
      lines[2]!
        .map((s) => s.text)
        .join("")
        .trimEnd(),
    ).toBe("");
    expect(
      lines[3]!
        .map((s) => s.text)
        .join("")
        .trimEnd(),
    ).toBe("Bottom");
  });

  it("applies incremental differential updates without wiping untouched rows", () => {
    const vt = new VtScreen(30, 3);
    vt.applyFrame({
      full: true,
      width: 30,
      height: 3,
      bytes: toB64("\x1b[1;1HRow 1\x1b[2;1HRow 2\x1b[3;1HRow 3"),
    });
    vt.applyFrame({
      full: false,
      bytes: toB64("\x1b[2;1H\x1b[2KUpdated 2"),
    });
    const text = vt.toLines().map((line) =>
      line
        .map((s) => s.text)
        .join("")
        .trimEnd(),
    );
    expect(text).toEqual(["Row 1", "Updated 2", "Row 3"]);
  });

  it("handles plain newline-delimited frames without CUP sequences", () => {
    const vt = new VtScreen(40, 4);
    vt.applyFrame({
      full: true,
      width: 40,
      height: 4,
      bytes: toB64("\x1b[36mOBS:w1:p1\x1b[0m\nSecond line"),
    });
    const lines = vt.toLines();
    expect(
      lines[0]!
        .map((s) => s.text)
        .join("")
        .trimEnd(),
    ).toBe("OBS:w1:p1");
    expect(lines[0]![0]!.fg).toBe("#56b6c2");
    expect(
      lines[1]!
        .map((s) => s.text)
        .join("")
        .trimEnd(),
    ).toBe("Second line");
  });
});
