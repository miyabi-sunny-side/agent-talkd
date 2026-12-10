import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, expect, it, vi } from "vitest";
import ThemeModal from "./ThemeModal.svelte";
import { applyTheme, loadTheme, saveTheme, THEME_STORAGE_KEY } from "./theme";

beforeEach(() => {
  window.localStorage.clear();
  delete document.documentElement.dataset.theme;
});

it("falls back to system for a missing or unknown stored value", () => {
  expect(loadTheme()).toBe("system");
  window.localStorage.setItem(THEME_STORAGE_KEY, "sepia");
  expect(loadTheme()).toBe("system");
});

it("stores every choice and drives data-theme", () => {
  saveTheme("light");
  expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");
  expect(document.documentElement.dataset.theme).toBe("light");
  expect(loadTheme()).toBe("light");

  saveTheme("dark");
  expect(document.documentElement.dataset.theme).toBe("dark");

  // system は属性を外して prefers-color-scheme に委ねる。key は消さず
  // "system" を明示保存する。
  saveTheme("system");
  expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("system");
  expect(document.documentElement.dataset.theme).toBeUndefined();
});

it("applies without saving when only the attribute should change", () => {
  applyTheme("light");
  expect(document.documentElement.dataset.theme).toBe("light");
  expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBeNull();
});

it("offers three Sumi/Yuki radio choices with roving tabindex, keyboard nav, and stays open", async () => {
  const onclose = vi.fn();
  render(ThemeModal, { onclose });

  const group = screen.getByRole("radiogroup", { name: "テーマ" });
  const options = Array.from(group.querySelectorAll("[role='radio']"));
  expect(options.map((option) => option.textContent?.trim())).toEqual([
    "自動（システム）",
    "ライト（Yuki）",
    "ダーク（Sumi）",
  ]);
  // 既定 (未保存) は system、選択中のみ tabindex="0"。
  const autoRadio = screen.getByRole("radio", { name: "自動（システム）" });
  const lightRadio = screen.getByRole("radio", { name: "ライト（Yuki）" });
  const darkRadio = screen.getByRole("radio", { name: "ダーク（Sumi）" });
  expect(autoRadio.getAttribute("aria-checked")).toBe("true");
  expect(autoRadio.getAttribute("tabindex")).toBe("0");
  expect(lightRadio.getAttribute("tabindex")).toBe("-1");

  await fireEvent.click(lightRadio);
  expect(document.documentElement.dataset.theme).toBe("light");
  expect(window.localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");
  // 変化を目視確認できるようモーダルは開いたまま。
  expect(onclose).not.toHaveBeenCalled();
  expect(lightRadio.getAttribute("aria-checked")).toBe("true");
  expect(lightRadio.getAttribute("tabindex")).toBe("0");
  expect(autoRadio.getAttribute("tabindex")).toBe("-1");

  // 矢印キー・Home/End で即時切替できる。
  await fireEvent.keyDown(lightRadio, { key: "ArrowDown" });
  expect(document.documentElement.dataset.theme).toBe("dark");
  expect(darkRadio.getAttribute("aria-checked")).toBe("true");

  await fireEvent.keyDown(darkRadio, { key: "Home" });
  expect(document.documentElement.dataset.theme).toBeUndefined();
  expect(autoRadio.getAttribute("aria-checked")).toBe("true");

  await fireEvent.keyDown(autoRadio, { key: "End" });
  expect(document.documentElement.dataset.theme).toBe("dark");
  expect(darkRadio.getAttribute("aria-checked")).toBe("true");
});

it("closes on Escape, the close button, and the scrim", async () => {
  const onclose = vi.fn();
  const { container } = render(ThemeModal, { onclose });

  await fireEvent.keyDown(window, { key: "Escape" });
  expect(onclose).toHaveBeenCalledTimes(1);

  onclose.mockClear();
  const closeButtons = screen.getAllByRole("button", { name: "閉じる" });
  // icon × (modal head) を押す。scrim も同名なので最後ではなく head 側。
  await fireEvent.click(closeButtons[closeButtons.length - 1]!);
  expect(onclose).toHaveBeenCalledTimes(1);

  onclose.mockClear();
  await fireEvent.click(container.querySelector(".scrim")!);
  expect(onclose).toHaveBeenCalledTimes(1);
});
