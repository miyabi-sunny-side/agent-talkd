import { expect, it } from "vitest";
import {
  displayRows,
  isRule,
  mergeTail,
  pollFrom,
  prependOlder,
} from "./terminal";

const log = { start: 10, rows: ["a", "b", "c", "d"], live: 12 };

it("polls from the last settled row so a rewritten history is noticed", () => {
  expect(pollFrom(log)).toBe(11);
  expect(pollFrom({ ...log, live: 10 })).toBe(10);
});

it("replaces only the changing tail and keeps settled rows", () => {
  expect(
    mergeTail(log, { start: 11, rows: ["b", "C", "D", "e"], live: 13 }),
  ).toEqual({ start: 10, rows: ["a", "b", "C", "D", "e"], live: 13 });
});

it("asks for a reload when the settled row or the start no longer match", () => {
  expect(mergeTail(log, { start: 11, rows: ["x", "c"], live: 12 })).toBeNull();
  expect(mergeTail(log, { start: 3, rows: ["b"], live: 4 })).toBeNull();
});

it("keeps the newest rows within the display limit", () => {
  const merged = mergeTail(
    { start: 0, rows: ["a", "b"], live: 1 },
    { start: 0, rows: ["a", "b", "c", "d"], live: 3 },
    3,
  );
  expect(merged).toEqual({ start: 1, rows: ["b", "c", "d"], live: 3 });
});

it("prepends only the page that ends where the log begins", () => {
  expect(prependOlder(log, { start: 8, rows: ["y", "z"] })).toEqual({
    start: 8,
    rows: ["y", "z", "a", "b", "c", "d"],
    live: 12,
  });
  expect(prependOlder(log, { start: 7, rows: ["y", "z"] })).toBeNull();
});

it("shows rows without the blank rows below the last output", () => {
  expect(displayRows(["one", "", "two", "", ""])).toEqual(["one", "", "two"]);
});

it("recognises rows that only draw a line", () => {
  for (const row of ["─".repeat(119), "  ━━━━━━  ", "═══ ═══", "└──────┘"])
    expect(isRule(row), row).toBe(true);
  for (const row of [
    "",
    "──",
    "> Auto mode ──────",
    "──── 2 ────",
    "? for shortcuts",
    "-----",
  ])
    expect(isRule(row), row).toBe(false);
});
