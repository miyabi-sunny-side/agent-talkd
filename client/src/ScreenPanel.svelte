<script lang="ts">
  import { untrack } from "svelte";
  import {
    fetchScreen,
    errorReason,
    sendKeys,
    typeText,
    type ScreenCapture,
  } from "./api";
  import { parseAnsi, type Segment } from "./ansi";
  let {
    pane,
    terminal,
    session,
    active,
    available,
    connected,
    changed,
  }: {
    pane: string;
    terminal: string | undefined;
    session: string | null;
    active: boolean;
    available: boolean;
    connected: boolean;
    changed: boolean;
  } = $props();
  // Keys an approval prompt or a TUI asks for, without modifier keys on a phone.
  const KEYS: { key: string; label: string; name?: string }[] = [
    { key: "enter", label: "Enter" },
    { key: "esc", label: "Esc" },
    { key: "up", label: "↑", name: "上" },
    { key: "down", label: "↓", name: "下" },
    { key: "left", label: "←", name: "左" },
    { key: "right", label: "→", name: "右" },
    { key: "tab", label: "Tab" },
    { key: "shift+tab", label: "⇧Tab", name: "Shift+Tab" },
    { key: "backspace", label: "⌫", name: "Backspace" },
    { key: "y", label: "y" },
    { key: "n", label: "n" },
    ..."1234567890".split("").map((key) => ({ key, label: key })),
  ];
  let capture = $state<ScreenCapture | null>(null);
  let reason = $state("");
  let pending = $state(false);
  let fresh = $state(false);
  let visible = $state(document.visibilityState === "visible");
  let typed = $state("");
  let sending = $state(false);
  let sent = $state("");
  let sendFailed = $state(false);
  let generation = 0;
  let controller: AbortController | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const canRead = $derived(
    active && visible && available && connected && !changed && !!terminal,
  );
  const canWrite = $derived(
    available && connected && !changed && !!session && !sending,
  );
  const lines = $derived<Segment[][]>(capture ? parseAnsi(capture.text) : []);
  const screenState = $derived(
    changed
      ? "別のセッションに変わりました。一覧から対象を開き直してください。"
      : !available
        ? "対象は退出しました。"
        : !connected
          ? "接続が切れています。"
          : !terminal
            ? "対象の端末を特定できません。"
            : reason
              ? `画面を取得できません: ${reason}。`
              : !fresh
                ? "現在の画面を確認しています…"
                : "接続中",
  );
  function style(segment: Segment): string {
    const fg = segment.inverse
      ? (segment.bg ?? "var(--terminal-bg)")
      : segment.fg;
    const bg = segment.inverse
      ? (segment.fg ?? "var(--terminal-fg)")
      : segment.bg;
    return [
      fg && `color:${fg}`,
      bg && `background:${bg}`,
      segment.bold && "font-weight:700",
      segment.dim && "opacity:0.7",
      segment.italic && "font-style:italic",
      segment.underline && "text-decoration:underline",
    ]
      .filter(Boolean)
      .join(";");
  }
  async function refresh() {
    if (!canRead || pending || !terminal) return;
    const id = generation;
    pending = true;
    controller = new AbortController();
    if (timer) clearTimeout(timer);
    try {
      const next = await fetchScreen(
        pane,
        terminal,
        session,
        controller.signal,
      );
      if (id !== generation || !canRead) return;
      capture = next;
      reason = "";
      fresh = true;
    } catch (error) {
      if (id !== generation || !canRead) return;
      reason = errorReason(error);
      fresh = false;
    } finally {
      if (id === generation) {
        pending = false;
        if (canRead) timer = setTimeout(() => void refresh(), 2000);
      }
    }
  }
  /** Write to the terminal, then show its new state at once. */
  async function write(label: string, action: () => Promise<void>) {
    if (!canWrite) return;
    sending = true;
    sendFailed = false;
    sent = "";
    try {
      await action();
      sent = `${label} を送りました。`;
    } catch (error) {
      sendFailed = true;
      sent = `${label} を送れません: ${errorReason(error)}。自動では再送しません。`;
    } finally {
      sending = false;
    }
    if (pending) {
      generation++;
      controller?.abort();
      pending = false;
    }
    await refresh();
  }
  function press(keys: string[], label: string) {
    void write(label, () => sendKeys(pane, session!, keys));
  }
  function type(enter: boolean) {
    const text = typed;
    if (!text.trim()) return;
    void write(enter ? "文字と Enter" : "文字", async () => {
      await typeText(pane, session!, text, enter);
      if (typed === text) typed = "";
    });
  }
  function pressNamed() {
    const keys = typed.trim().split(/\s+/).filter(Boolean);
    if (!keys.length) return;
    void write(keys.join(" "), async () => {
      await sendKeys(pane, session!, keys);
      typed = "";
    });
  }
  $effect(() => {
    if (canRead) untrack(() => void refresh());
    return () => {
      generation++;
      controller?.abort();
      if (timer) clearTimeout(timer);
      pending = false;
      fresh = false;
    };
  });
</script>

<svelte:document
  onvisibilitychange={() => {
    visible = document.visibilityState === "visible";
  }}
/>
<section class="screen-panel" hidden={!active} aria-label="現在の端末画面">
  <div class="screen-status">
    <output aria-live="polite"
      >{screenState}{capture && (!fresh || !canRead)
        ? " 以前の表示です。現在の画面ではありません。"
        : ""}</output
    >
    <button
      class="quiet-button"
      disabled={!canRead || pending}
      onclick={refresh}>画面を更新</button
    >
    {#if capture}<time datetime={new Date(capture.captured_at).toISOString()}
        >取得 {new Date(capture.captured_at).toLocaleTimeString("ja-JP")}</time
      >{/if}
  </div>
  {#if capture}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable terminal text supports keyboard reading.) -->
    <pre
      class:stale={!fresh || !canRead}
      tabindex="0"
      aria-label="端末の表示テキスト"
      data-testid="terminal-text">{#each lines as line, index}{#if index > 0}{"\n"}{/if}{#each line as segment}{#if style(segment)}<span
              style={style(segment)}>{segment.text}</span
            >{:else}{segment.text}{/if}{/each}{/each}</pre>
  {:else}<p class="panel-note">
      {pending ? "画面を取得しています…" : "取得済みの画面はありません。"}
    </p>{/if}
  <div class="screen-keys" role="group" aria-label="端末へ送るキー">
    {#each KEYS as { key, label, name } (key)}<button
        type="button"
        class="key-button"
        aria-label={name}
        disabled={!canWrite}
        onclick={() => press([key], name ?? label)}>{label}</button
      >{/each}<button
      type="button"
      class="key-button interrupt"
      aria-label="Ctrl+C（中断）"
      disabled={!canWrite}
      onclick={() => press(["ctrl+c"], "Ctrl+C")}>Ctrl-C</button
    >
  </div>
  <div class="screen-input">
    <input
      aria-label="端末へ打つ文字、またはキーの名前"
      placeholder="文字、またはキーの名前（ctrl+x など）"
      bind:value={typed}
      autocomplete="off"
      autocapitalize="off"
      spellcheck="false"
    />
    <button
      type="button"
      class="quiet-button"
      disabled={!canWrite || !typed.trim()}
      onclick={() => type(false)}>打つ</button
    ><button
      type="button"
      class="quiet-button"
      disabled={!canWrite || !typed.trim()}
      onclick={() => type(true)}>打って Enter</button
    ><button
      type="button"
      class="quiet-button"
      disabled={!canWrite || !typed.trim()}
      onclick={pressNamed}>キーとして押す</button
    >
    <output class="screen-sent" class:failed={sendFailed} aria-live="polite"
      >{sent}</output
    >
  </div>
</section>
