import { expect, it } from "vitest";
import { parseAnsi } from "./ansi";

it("keeps text and lines while colouring SGR runs", () => {
  const lines = parseAnsi(
    "\x1b[0m\x1b[38;5;12m> Yes\x1b[0m\r\n  \x1b[38;5;8mNo\x1b[0m\r\nplain",
  );
  expect(lines.map((line) => line.map((s) => s.text).join(""))).toEqual([
    "> Yes",
    "  No",
    "plain",
  ]);
  expect(lines[0]![0]).toMatchObject({ text: "> Yes", fg: "#5c8fff" });
  expect(lines[1]![1]).toMatchObject({ text: "No", fg: "#808080" });
  expect(lines[2]![0]).toEqual({ text: "plain" });
});

it("supports bold, inverse, 16, 256 and true colours and resets", () => {
  const [line] = parseAnsi(
    "\x1b[1;31mA\x1b[22;7;48;2;1;2;3mB\x1b[27;39;49mC\x1b[38;5;196mD\x1b[38;5;244mE\x1b[0mF",
  );
  expect(line).toEqual([
    { text: "A", fg: "#e06c75", bold: true },
    { text: "B", fg: "#e06c75", bg: "rgb(1,2,3)", inverse: true },
    { text: "C" },
    { text: "D", fg: "rgb(255,0,0)" },
    { text: "E", fg: "rgb(128,128,128)" },
    { text: "F" },
  ]);
});

it("drops cursor, title and other control sequences without inventing text", () => {
  expect(
    parseAnsi("a\x1b[2K\x1b[?25lb\x1b]0;title\x07c\x1b]8;;http://x\x1b\\d\re"),
  ).toEqual([[{ text: "abcde" }]]);
});
