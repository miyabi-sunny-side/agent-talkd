<script lang="ts">
  import { untrack } from "svelte";
  import type { Segment } from "./ansi";
  import { parseAnsi } from "./ansi";
  import { errorReason, fetchScreen, sendKeys, typeText } from "./api";
  import Icon from "./Icon.svelte";
  import {
    EXTRA_KEYS,
    buildTerminalWsUrl,
    keyEventToTerminalText,
    type ExtraKeyDef,
  } from "./terminalWs";
  import { VtScreen } from "./vt";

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
    terminal: string;
    session: string | null;
    active: boolean;
    available: boolean;
    connected: boolean;
    changed: boolean;
  } = $props();

  let mode = $state<"observe" | "control">("observe");
  let wsState = $state<"connecting" | "open" | "closed" | "fallback">(
    "connecting",
  );
  let notice = $state("");
  let noticeKind = $state<"info" | "error">("info");
  let lines = $state<Segment[][]>([]);
  let dims = $state<{ cols: number; rows: number }>({ cols: 80, rows: 24 });
  let switching = $state(false);
  let sendingKey = $state(false);
  let quickText = $state("");
  let terminalEl = $state<HTMLElement | undefined>();

  let socket: WebSocket | null = null;
  let screen = new VtScreen(80, 24);
  let generation = 0;

  const canConnect = $derived(
    active && available && connected && !changed && !!pane,
  );
  const canSend = $derived(available && connected && !changed && !!session);

  function segStyle(segment: Segment): string {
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

  function estimateDimensions(): { cols: number; rows: number } {
    if (!terminalEl) return dims;
    const rect = terminalEl.getBoundingClientRect();
    if (rect.width < 100 || rect.height < 100) return dims;
    const cols = Math.max(
      40,
      Math.min(240, Math.floor((rect.width - 20) / 7.4)),
    );
    const rows = Math.max(
      12,
      Math.min(80, Math.floor((rect.height - 16) / 17.5)),
    );
    return { cols, rows };
  }

  function sendWs(payload: object): boolean {
    if (!socket || socket.readyState !== WebSocket.OPEN) return false;
    socket.send(JSON.stringify(payload));
    return true;
  }

  async function loadSnapshotFallback() {
    if (!terminal) return;
    try {
      const cap = await fetchScreen(pane, terminal, session);
      lines = parseAnsi(cap.text);
      wsState = "fallback";
    } catch (error) {
      noticeKind = "error";
      notice = `画面を取得できません: ${errorReason(error)}`;
    }
  }

  function connect() {
    closeSocket();
    if (!canConnect) return;
    const id = ++generation;
    wsState = "connecting";
    mode = "observe";
    switching = false;
    notice = "";
    noticeKind = "info";
    const size = estimateDimensions();
    dims = size;
    screen = new VtScreen(size.cols, size.rows);

    if (typeof WebSocket === "undefined") {
      void loadSnapshotFallback();
      return;
    }

    const url = buildTerminalWsUrl(
      window.location,
      pane,
      session,
      size.cols,
      size.rows,
    );
    const ws = new WebSocket(url);
    socket = ws;

    ws.addEventListener("open", () => {
      if (id !== generation) return;
      wsState = "open";
    });

    ws.addEventListener("message", (event) => {
      if (id !== generation || typeof event.data !== "string") return;
      let msg: Record<string, unknown>;
      try {
        msg = JSON.parse(event.data) as Record<string, unknown>;
      } catch {
        return;
      }
      const type = msg.type;
      if (type === "terminal.frame") {
        screen.applyFrame({
          full: Boolean(msg.full),
          width: typeof msg.width === "number" ? msg.width : undefined,
          height: typeof msg.height === "number" ? msg.height : undefined,
          bytes: typeof msg.bytes === "string" ? msg.bytes : undefined,
        });
        dims = { cols: screen.width, rows: screen.height };
        lines = screen.toLines();
      } else if (type === "terminal.mode") {
        const nextMode = msg.mode === "control" ? "control" : "observe";
        mode = nextMode;
        switching = false;
        if (typeof msg.cols === "number" && typeof msg.rows === "number") {
          dims = { cols: msg.cols, rows: msg.rows };
        }
        const code = typeof msg.code === "string" ? msg.code : "";
        const reason = typeof msg.reason === "string" ? msg.reason : "";
        if (code === "control_conflict") {
          noticeKind = "error";
          notice =
            reason ||
            "他のクライアントが control を保持しています。observe で閲覧中です。";
        } else if (code === "control_lost") {
          noticeKind = "error";
          notice = `control が解除されました（${reason || "接続断"}）。observe へ復帰しました。`;
        } else if (code === "control_failed") {
          noticeKind = "error";
          notice = `control へ切り替えできません: ${reason}`;
        } else {
          noticeKind = "info";
          notice =
            nextMode === "control"
              ? "control 中: キーボード入力が端末へ直接届きます。"
              : "";
        }
      } else if (type === "terminal.error") {
        switching = false;
        noticeKind = "error";
        notice =
          typeof msg.message === "string"
            ? msg.message
            : "端末ストリームエラー";
      } else if (type === "terminal.closed") {
        switching = false;
        mode = "observe";
        wsState = "closed";
        noticeKind = "error";
        notice =
          typeof msg.reason === "string"
            ? `端末ストリーム終了: ${msg.reason}`
            : "端末ストリームが終了しました。";
      }
    });

    ws.addEventListener("error", () => {
      if (id !== generation) return;
      noticeKind = "error";
      notice = "WebSocket 接続に失敗しました。スナップショットへ切り替えます。";
      void loadSnapshotFallback();
    });

    ws.addEventListener("close", () => {
      if (id !== generation) return;
      switching = false;
      mode = "observe";
      if (wsState !== "fallback") {
        wsState = "closed";
      }
    });
  }

  function closeSocket() {
    generation++;
    if (socket) {
      try {
        if (mode === "control" && socket.readyState === WebSocket.OPEN) {
          socket.send(JSON.stringify({ type: "terminal.release" }));
        }
        socket.close();
      } catch {
        /* ignore close race */
      }
      socket = null;
    }
    mode = "observe";
    switching = false;
  }

  function toggleMode() {
    if (switching || wsState !== "open") return;
    switching = true;
    const next = mode === "control" ? "observe" : "control";
    const size = estimateDimensions();
    sendWs({
      type: "terminal.mode",
      mode: next,
      cols: size.cols,
      rows: size.rows,
    });
    if (next === "control") terminalEl?.focus();
  }

  function onTerminalKeydown(event: KeyboardEvent) {
    if (mode !== "control") {
      if (
        event.key === "Tab" ||
        event.key === "Escape" ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        !keyEventToTerminalText(event)
      ) {
        return;
      }
      if (wsState === "open") {
        noticeKind = "info";
        notice =
          "observe モード（閲覧専用）です。入力するには『control 取得』を押すか、下の入力欄を使ってください";
      }
      return;
    }
    if (wsState !== "open") return;
    const text = keyEventToTerminalText(event);
    if (!text) return;
    event.preventDefault();
    event.stopPropagation();
    sendWs({ type: "terminal.input", text });
  }

  function onTerminalWheel(event: WheelEvent) {
    if (mode !== "control" || wsState !== "open") return;
    event.preventDefault();
    sendWs({
      type: "terminal.scroll",
      direction: event.deltaY < 0 ? "up" : "down",
      lines: 3,
    });
  }

  async function pressExtraKey(key: ExtraKeyDef) {
    if (!canSend || sendingKey) return;
    if (mode === "control" && wsState === "open") {
      sendWs({ type: "terminal.input", text: key.controlText });
      return;
    }
    sendingKey = true;
    try {
      await sendKeys(pane, session!, [key.herdrKey]);
      noticeKind = "info";
      notice = `${key.label} を送信しました。`;
      if (wsState === "fallback") await loadSnapshotFallback();
    } catch (error) {
      noticeKind = "error";
      notice = `${key.label} の送信に失敗: ${errorReason(error)}`;
    } finally {
      sendingKey = false;
    }
  }

  async function sendQuickText(enter: boolean) {
    const value = quickText;
    if (!value || !canSend || sendingKey) return;
    if (mode === "control" && wsState === "open") {
      sendWs({
        type: "terminal.input",
        text: enter ? `${value}\r` : value,
      });
      quickText = "";
      return;
    }
    sendingKey = true;
    try {
      await typeText(pane, session!, value, enter);
      quickText = "";
      if (wsState === "fallback") await loadSnapshotFallback();
    } catch (error) {
      noticeKind = "error";
      notice = `入力に失敗: ${errorReason(error)}`;
    } finally {
      sendingKey = false;
    }
  }

  $effect(() => {
    void session;
    if (canConnect) {
      untrack(() => connect());
    } else {
      untrack(() => closeSocket());
    }
    return () => closeSocket();
  });
</script>

<section
  class="raw-terminal-panel"
  hidden={!active}
  aria-label="生端末ストリーム"
>
  <div class="term-toolbar">
    <div class="term-state">
      <span
        class="status-dot"
        class:done={wsState === "open" && mode === "observe"}
        class:work={wsState === "open" && mode === "control"}
        class:danger={wsState === "closed"}
      ></span>
      <span class="mono term-mode-label">
        {#if wsState === "connecting"}
          接続中…
        {:else if wsState === "fallback"}
          静止画面 ({dims.cols}×{dims.rows})
        {:else if wsState === "closed"}
          切断
        {:else if mode === "control"}
          control ({dims.cols}×{dims.rows})
        {:else}
          observe ({dims.cols}×{dims.rows})
        {/if}
      </span>
    </div>

    <div class="term-actions">
      {#if wsState === "open"}
        <button
          type="button"
          class="btn sm"
          class:btn-warning={mode === "control"}
          disabled={switching}
          aria-pressed={mode === "control"}
          onclick={toggleMode}
        >
          <Icon name={mode === "control" ? "unlock" : "lock"} />
          {switching
            ? "切替中…"
            : mode === "control"
              ? "control 解除"
              : "control 取得"}
        </button>
      {:else}
        <button type="button" class="btn sm" onclick={connect}>再接続</button>
      {/if}
    </div>
  </div>

  {#if notice}
    <output
      class="term-notice"
      class:error={noticeKind === "error"}
      aria-live="polite"
    >
      {notice}
    </output>
  {/if}

  <div
    class="raw-terminal-screen"
    class:controlling={mode === "control"}
    role="textbox"
    aria-multiline="true"
    aria-readonly={mode !== "control"}
    tabindex="0"
    aria-label={mode === "control"
      ? "生端末（control 中・直接入力可能）"
      : "生端末（observe 閲覧中）"}
    data-testid="raw-terminal-screen"
    bind:this={terminalEl}
    onkeydown={onTerminalKeydown}
    onwheel={onTerminalWheel}
  >
    {#if lines.length > 0}{#each lines as line, index}{#if index > 0}{"\n"}{/if}{#each line as segment}{#if segStyle(segment)}<span
              style={segStyle(segment)}>{segment.text}</span
            >{:else}{segment.text}{/if}{/each}{/each}{:else}端末の初期フレームを待っています…{/if}
  </div>

  <div class="extra-keys-bar" role="group" aria-label="端末キー操作">
    <div class="extra-keys-row">
      {#each EXTRA_KEYS as key (key.herdrKey)}
        <button
          type="button"
          class="extra-key"
          class:danger={key.danger}
          aria-label={key.ariaLabel}
          disabled={!canSend || sendingKey}
          onclick={() => pressExtraKey(key)}
        >
          {key.label}
        </button>
      {/each}
    </div>
    <form
      class="extra-text-form"
      onsubmit={(e) => {
        e.preventDefault();
        void sendQuickText(true);
      }}
    >
      <input
        type="text"
        class="extra-text-input"
        aria-label="端末へ直接入力"
        placeholder="文字を直接入力して Enter…"
        bind:value={quickText}
        disabled={!canSend || sendingKey}
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
      />
      <button
        type="submit"
        class="btn sm"
        disabled={!canSend || sendingKey || !quickText}
      >
        送信
      </button>
    </form>
  </div>
</section>

<style>
  .raw-terminal-panel {
    display: flex;
    flex: 1;
    min-height: 0;
    flex-direction: column;
    background: var(--terminal-bg);
  }
  .raw-terminal-panel[hidden] {
    display: none;
  }
  .term-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: 6px var(--sp-3);
    border-bottom: 1px solid var(--border-subtle);
    background: var(--surface-subtle);
    flex-shrink: 0;
  }
  .term-state {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .term-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .term-notice {
    padding: 6px var(--sp-3);
    font-size: var(--fs-body-sm);
    color: var(--on-surface);
    background: var(--surface);
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }
  .term-notice.error {
    color: var(--danger);
    background: var(--danger-subtle);
  }
  .raw-terminal-screen {
    flex: 1;
    min-height: 0;
    margin: 0;
    padding: 10px var(--sp-3);
    overflow: auto;
    background: var(--terminal-bg);
    color: var(--terminal-fg);
    font-family: var(--mono);
    font-size: var(--fs-caption);
    line-height: 1.45;
    white-space: pre;
    tab-size: 8;
  }
  .raw-terminal-screen.controlling {
    box-shadow: inset 0 0 0 2px var(--warning);
  }
  .extra-keys-bar {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: var(--sp-2) 10px;
    border-top: 1px solid var(--border-subtle);
    background: var(--surface-subtle);
    flex-shrink: 0;
  }
  .extra-keys-row {
    display: flex;
    gap: 6px;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .extra-keys-row::-webkit-scrollbar {
    display: none;
  }
  .extra-key {
    min-width: 44px;
    min-height: 36px;
    padding: 0 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background-color: var(--surface-raised);
    color: var(--on-surface);
    font-family: var(--mono);
    font-size: var(--fs-caption);
    font-weight: 500;
    white-space: nowrap;
    cursor: pointer;
    flex-shrink: 0;
  }
  .extra-key:hover:not(:disabled) {
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .extra-key:active:not(:disabled) {
    background-image: linear-gradient(var(--active), var(--active));
  }
  .extra-key.danger {
    color: var(--danger);
    border-color: var(--danger);
    background-color: var(--danger-subtle);
  }
  .extra-key.danger:hover:not(:disabled) {
    background-color: var(--danger);
    background-image: none;
    color: var(--on-danger);
  }
  .extra-key:disabled {
    opacity: 0.5;
    border-style: dashed;
    cursor: not-allowed;
  }
  .extra-text-form {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .extra-text-input {
    flex: 1;
    min-width: 0;
    height: 36px;
    padding: 0 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    color: var(--on-surface);
    font-family: var(--mono);
    font-size: var(--fs-body-sm);
  }
  .extra-text-input:focus {
    outline: none;
    border-color: var(--primary);
    box-shadow: 0 0 0 1px var(--primary);
  }
  @media (max-width: 600px) {
    .raw-terminal-screen {
      font-size: 11px;
    }
  }
</style>
