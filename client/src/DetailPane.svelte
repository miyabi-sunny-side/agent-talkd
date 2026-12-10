<script lang="ts" module>
  // Active draft inserters per (pane_id, session_id) so late image uploads reach the right draft.
  const inserters = new Map<string, (path: string) => void>();
</script>

<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import {
    ApiError,
    errorReason,
    fetchConversation,
    sendKeys,
    sendMessage,
    statusLabel,
    uploadImage,
    type Agent,
    type Message,
    type Snippet,
  } from "./api";
  import { runningSubagentCount, shortPath, statusTone } from "./cockpit";
  import { appendMessages, formatTimestamp } from "./conversation";
  import Icon from "./Icon.svelte";
  import { IMAGE_TYPES, appendPath, imageProblem } from "./image";
  import Markdown from "./Markdown.svelte";
  import RawTerminalPanel from "./RawTerminalPanel.svelte";
  import SubagentXray from "./SubagentXray.svelte";
  import TerminalLog from "./TerminalLog.svelte";

  let {
    agent,
    available,
    connected,
    isDesktop = true,
    snippets = [],
    prevAgentName = null,
    nextAgentName = null,
    view = $bindable<"conversation" | "terminal">("conversation"),
    onback,
    onopenswitcher,
    onswipe,
    onopensnippets,
    onopenbinding,
    onopenrename,
    onopencloseconfirm,
    onopenstart,
    onopentheme,
  }: {
    agent: Agent;
    available: boolean;
    connected: boolean;
    isDesktop?: boolean;
    snippets?: Snippet[];
    prevAgentName?: string | null;
    nextAgentName?: string | null;
    view?: "conversation" | "terminal";
    onback?: () => void;
    onopenswitcher?: () => void;
    onswipe?: (delta: -1 | 1) => void;
    onopensnippets?: (mode: "pick" | "manage") => void;
    onopenbinding?: () => void;
    onopenrename?: () => void;
    onopencloseconfirm?: () => void;
    onopenstart?: () => void;
    onopentheme?: () => void;
  } = $props();

  let target = $state(
    untrack(() => ({
      pane: agent.pane_id,
      terminal: agent.terminal_id,
      session: agent.session_id,
      name: agent.name,
      harness: agent.harness,
      conversation: agent.conversation,
    })),
  );

  function makeDraftKey(pane: string, session: string): string {
    return `agent-talkd:draft:${JSON.stringify([pane, session])}`;
  }

  const draftKey = $derived(makeDraftKey(target.pane, target.session));

  function loadDraft(key: string): string {
    try {
      return sessionStorage.getItem(key) ?? "";
    } catch {
      return "";
    }
  }

  let draft = $state(loadDraft(untrack(() => draftKey)));
  let sending = $state(false);
  let approving = $state(false);
  let result = $state("");
  let failed = $state(false);
  let messages = $state<Message[]>([]);
  let loaded = $state(false);
  let historyError = $state("");
  let truncated = $state(false);
  let olderCursor = $state<string | null>(null);
  let nextCursor = $state("");
  let pollCursor = "";
  let detached = $state(false);
  let limited = $state(false);
  let retryMode: "poll" | "latest" | "older" | "newer" = "poll";
  let unread = $state(false);
  let atBottom = $state(true);
  let paging = $state(false);
  let cursorChanged = $state(false);
  let uploading = $state(false);
  let imageStatus = $state("");
  let imageFailed = $state(false);
  let retryFile = $state<File | null>(null);
  let menuOpen = $state(false);
  let terminalLog = $state<ReturnType<typeof TerminalLog>>();
  let logStatus = $state("");
  let logBehind = $state(false);

  let fileInput = $state<HTMLInputElement | undefined>();
  let detailEl = $state<HTMLElement | undefined>();
  let textarea = $state<HTMLTextAreaElement | undefined>();
  let menuButton = $state<HTMLButtonElement | undefined>();
  let viewport = $state<HTMLElement | undefined>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;
  let fetching = false;
  let queued: "latest" | "older" | "newer" | undefined;

  // Touch swipe tracking for mobile pane switching.
  let touchStartX = 0;
  let touchStartY = 0;
  let touchEligible = false;

  const isHarnessPromotion = $derived(
    agent.pane_id === target.pane &&
      agent.terminal_id === target.terminal &&
      target.harness === "" &&
      agent.harness !== "",
  );
  const changed = $derived(
    agent.session_id !== target.session && !isHarnessPromotion,
  );
  const screenChanged = $derived(
    agent.terminal_id !== target.terminal || changed,
  );
  const tone = $derived(statusTone(agent.status));
  const subCount = $derived(runningSubagentCount(agent));
  const quickSnippets = $derived(
    snippets.filter((s) => s.variables.length === 0).slice(0, 3),
  );
  const blockedReason = $derived(
    changed
      ? "別のセッションに変わりました。下書きは以前の宛先に保管しています。"
      : !available
        ? "対象は退出しました。報告と下書きは保持しています。"
        : !connected
          ? "接続が切れています。再接続後に送信できます。"
          : "",
  );

  function resetConversationState() {
    messages = [];
    loaded = false;
    historyError = "";
    truncated = false;
    olderCursor = null;
    nextCursor = "";
    pollCursor = "";
    detached = false;
    limited = false;
    retryMode = "poll";
    unread = false;
    atBottom = true;
    paging = false;
    cursorChanged = false;
    queued = undefined;
  }

  function resyncTarget() {
    const nextKey = makeDraftKey(agent.pane_id, agent.session_id);
    target = {
      pane: agent.pane_id,
      terminal: agent.terminal_id,
      session: agent.session_id,
      name: agent.name,
      harness: agent.harness,
      conversation: agent.conversation,
    };
    draft = loadDraft(nextKey);
    resetConversationState();
    result = "";
    failed = false;
    imageStatus = "";
    imageFailed = false;
    retryFile = null;
  }

  $effect(() => {
    if (
      agent.pane_id === target.pane &&
      agent.terminal_id === target.terminal &&
      target.harness === "" &&
      agent.harness !== ""
    ) {
      const oldKey = makeDraftKey(target.pane, target.session);
      const promotedToNative =
        target.conversation === "terminal" && agent.conversation === "native";
      try {
        sessionStorage.removeItem(oldKey);
      } catch {
        /* storage unavailable */
      }
      target = {
        pane: agent.pane_id,
        terminal: agent.terminal_id,
        session: agent.session_id,
        name: agent.name,
        harness: agent.harness,
        conversation: agent.conversation,
      };
      if (promotedToNative) resetConversationState();
      return;
    }
    if (
      agent.pane_id === target.pane &&
      agent.terminal_id === target.terminal &&
      agent.session_id === target.session &&
      target.conversation === "terminal" &&
      agent.conversation === "native"
    ) {
      target = {
        ...target,
        name: agent.name,
        conversation: "native",
      };
      resetConversationState();
      return;
    }
    if (
      agent.pane_id === target.pane &&
      agent.terminal_id === target.terminal &&
      agent.session_id === target.session &&
      agent.name !== target.name
    ) {
      target = {
        ...target,
        name: agent.name,
      };
    }
  });

  $effect(() => {
    const key = draftKey;
    try {
      if (draft) sessionStorage.setItem(key, draft);
      else sessionStorage.removeItem(key);
    } catch {
      /* storage unavailable */
    }
  });

  $effect(() => {
    const key = draftKey;
    inserters.set(key, insertPath);
    return () => {
      if (inserters.get(key) === insertPath) inserters.delete(key);
    };
  });

  $effect(() => {
    const isNative = target.conversation === "native";
    const session = target.session;
    const activeView = view;
    if (isNative && activeView === "conversation" && session) {
      untrack(() => {
        if (timer) clearTimeout(timer);
        void refresh().finally(schedule);
      });
    } else {
      untrack(() => {
        if (timer) clearTimeout(timer);
      });
    }
  });

  export function insertDraft(text: string) {
    draft = draft.trim() ? `${draft.replace(/\s+$/, "")}\n${text}` : text;
    view = "conversation";
    void tick().then(() => {
      textarea?.focus();
      if (textarea) {
        textarea.setSelectionRange(draft.length, draft.length);
      }
    });
  }

  export async function sendImmediate(text: string) {
    if (
      !text.trim() ||
      sending ||
      uploading ||
      blockedReason ||
      !target.session
    )
      return;
    draft = text;
    await deliverMessage(text);
  }

  function trackScroll() {
    if (!viewport) return;
    atBottom =
      viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 64;
  }

  async function refresh(mode: "poll" | "latest" | "older" | "newer" = "poll") {
    if (fetching) {
      if (mode !== "poll") queued = mode;
      return;
    }
    if (
      disposed ||
      view !== "conversation" ||
      target.conversation !== "native" ||
      changed ||
      !available ||
      (cursorChanged && mode !== "latest")
    )
      return;
    fetching = true;
    paging = mode !== "poll";
    const origin = document.activeElement;
    const cursor =
      mode === "older" && olderCursor
        ? { before: olderCursor }
        : mode === "newer"
          ? { after: nextCursor }
          : mode === "poll" && pollCursor
            ? { after: pollCursor }
            : {};
    const reqPane = target.pane;
    const reqSession = target.session;
    try {
      const response = await fetchConversation(reqPane, reqSession, cursor);
      if (
        disposed ||
        changed ||
        view !== "conversation" ||
        target.session !== reqSession ||
        target.conversation !== "native"
      )
        return;
      const follow =
        !loaded ||
        mode === "latest" ||
        (mode === "poll" && atBottom && !detached);
      const previousTop = viewport?.scrollTop ?? 0;
      const anchor = Array.from(
        viewport?.querySelectorAll<HTMLElement>("[data-message-id]") ?? [],
      ).find(
        (element) =>
          viewport &&
          element.getBoundingClientRect().bottom >=
            viewport.getBoundingClientRect().top,
      );
      const anchorY = anchor?.getBoundingClientRect().top;
      if (mode !== "poll" || !loaded) {
        limited = false;
        messages = response.messages;
        olderCursor = response.older_cursor;
        nextCursor = response.next_cursor;
        detached = mode === "older" || (mode === "newer" && response.has_more);
        if (!detached) pollCursor = response.next_cursor;
        unread = false;
        truncated = response.truncated;
      } else {
        pollCursor = response.next_cursor;
        if (response.messages.length) {
          unread = true;
          if (!detached) {
            const appended = appendMessages(messages, response.messages);
            if (appended) {
              messages = appended;
              nextCursor = response.next_cursor;
            } else {
              detached = true;
              limited = true;
            }
          }
        } else if (!detached) nextCursor = response.next_cursor;
        truncated ||= response.truncated;
      }
      loaded = true;
      if (mode !== "poll" || retryMode === "poll") historyError = "";
      cursorChanged = false;
      await tick();
      if (viewport) {
        if ((follow && !detached) || mode === "older")
          viewport.scrollTop = viewport.scrollHeight;
        else if (mode === "newer") viewport.scrollTop = 0;
        else if (anchor?.isConnected && anchorY !== undefined)
          viewport.scrollTop += anchor.getBoundingClientRect().top - anchorY;
        else viewport.scrollTop = previousTop;
        trackScroll();
      }
      if (atBottom && !detached) unread = false;
      await tick();
      if (
        mode !== "poll" &&
        origin instanceof HTMLButtonElement &&
        !origin.isConnected &&
        document.activeElement === document.body
      ) {
        viewport?.focus({ preventScroll: true });
      }
    } catch (error) {
      if (!disposed) {
        retryMode = mode;
        cursorChanged =
          error instanceof ApiError && error.code === "cursor_changed";
        historyError = cursorChanged
          ? "履歴ファイルが変わりました。最新へ戻って読み直してください。"
          : errorReason(error);
      }
    } finally {
      fetching = false;
      paging = false;
      if (queued) {
        const next = queued;
        queued = undefined;
        void refresh(next);
      }
    }
  }

  function schedule() {
    if (timer) clearTimeout(timer);
    if (
      !disposed &&
      view === "conversation" &&
      document.visibilityState === "visible"
    ) {
      timer = setTimeout(() => {
        void refresh().finally(schedule);
      }, 2500);
    }
  }

  function insertPath(path: string) {
    draft = appendPath(draft, path);
  }

  function deliverPath(path: string, key: string) {
    const live = inserters.get(key);
    if (live) return live(path);
    try {
      sessionStorage.setItem(
        key,
        appendPath(sessionStorage.getItem(key) ?? "", path),
      );
    } catch {
      /* storage unavailable */
    }
  }

  async function upload(file: File) {
    const problem = imageProblem(file);
    if (problem) {
      imageFailed = true;
      retryFile = null;
      imageStatus = problem;
      return;
    }
    if (uploading || !target.session) return;
    const uploadPane = target.pane;
    const uploadSession = target.session;
    const uploadDraftKey = draftKey;
    uploading = true;
    imageFailed = false;
    retryFile = null;
    imageStatus = "画像をアップロードしています…";
    try {
      deliverPath(
        await uploadImage(uploadPane, uploadSession, file),
        uploadDraftKey,
      );
      if (disposed) return;
      imageStatus = "画像を本文に追加しました（24時間後に自動削除）。";
      await tick();
      textarea?.focus();
    } catch (error) {
      if (disposed) return;
      imageFailed = true;
      const final =
        error instanceof ApiError &&
        ["unsupported_image", "image_too_large"].includes(error.code);
      retryFile = final ? null : file;
      imageStatus = `${errorReason(error)}。本文は変更していません。`;
    } finally {
      uploading = false;
    }
  }

  function picked(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (file) void upload(file);
  }

  async function deliverMessage(body: string) {
    if (
      sending ||
      uploading ||
      blockedReason ||
      !target.session ||
      !body.trim()
    )
      return;
    const sendPane = target.pane;
    const sendSession = target.session;
    const sendDraftKey = draftKey;
    sending = true;
    result = "送信中です…";
    failed = false;
    try {
      const via = await sendMessage(sendPane, sendSession, body);
      if (draft === body && draftKey === sendDraftKey) {
        draft = "";
        try {
          if (sessionStorage.getItem(sendDraftKey) === body)
            sessionStorage.removeItem(sendDraftKey);
        } catch {
          /* retain memory */
        }
      }
      if (!imageFailed) imageStatus = "";
      result =
        via === "input"
          ? "端末へ文字と Enter として入力しました。"
          : "送信を受け付けました。";
      if (target.conversation === "native") void refresh();
      else void terminalLog?.poll();
    } catch (error) {
      failed = true;
      const uncertain =
        !(error instanceof ApiError) ||
        ["network", "invalid_response", "http", "delivery_unknown"].includes(
          error.code,
        );
      result = `${errorReason(error)}。${uncertain ? "履歴を確認してから再送してください。" : "下書きを保持しています。"}`;
    } finally {
      sending = false;
    }
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    await deliverMessage(draft);
  }

  async function approveEnter() {
    if (approving || !target.session || blockedReason) return;
    approving = true;
    failed = false;
    try {
      await sendKeys(target.pane, target.session, ["enter"]);
      result = "OK (Enter) を送信しました。";
      if (target.conversation === "native") void refresh();
      else void terminalLog?.poll();
    } catch (error) {
      failed = true;
      result = `承認送信に失敗: ${errorReason(error)}`;
    } finally {
      approving = false;
    }
  }

  async function switchView(next: "conversation" | "terminal") {
    view = next;
    await tick();
  }

  function closeMenu() {
    menuOpen = false;
    menuButton?.focus();
  }

  function onTouchStart(event: TouchEvent) {
    if (isDesktop || !onswipe || event.touches.length !== 1) {
      touchEligible = false;
      return;
    }
    const el = event.target as HTMLElement | null;
    if (
      el?.closest(
        ".raw-terminal-screen, pre, table, input, textarea, button, .extra-keys-bar",
      )
    ) {
      touchEligible = false;
      return;
    }
    const t = event.touches[0]!;
    touchStartX = t.clientX;
    touchStartY = t.clientY;
    touchEligible = true;
  }

  function onTouchEnd(event: TouchEvent) {
    if (!touchEligible || !onswipe || event.changedTouches.length !== 1) return;
    touchEligible = false;
    const t = event.changedTouches[0]!;
    const dx = t.clientX - touchStartX;
    const dy = t.clientY - touchStartY;
    if (Math.abs(dx) >= 64 && Math.abs(dx) > Math.abs(dy) * 1.6) {
      onswipe(dx < 0 ? 1 : -1);
    }
  }

  $effect(() => {
    const el = detailEl;
    if (!el) return;
    el.addEventListener("touchstart", onTouchStart, { passive: true });
    el.addEventListener("touchend", onTouchEnd, { passive: true });
    return () => {
      el.removeEventListener("touchstart", onTouchStart);
      el.removeEventListener("touchend", onTouchEnd);
    };
  });

  onMount(() => {
    const visibility = () => {
      if (timer) clearTimeout(timer);
      if (
        document.visibilityState === "visible" &&
        target.conversation === "native" &&
        view === "conversation"
      )
        void refresh().finally(schedule);
    };
    document.addEventListener("visibilitychange", visibility);
    return () => {
      disposed = true;
      if (timer) clearTimeout(timer);
      document.removeEventListener("visibilitychange", visibility);
    };
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (menuOpen && e.key === "Escape") {
      e.preventDefault();
      e.stopImmediatePropagation();
      closeMenu();
    }
  }}
/>

<div class="detail-pane" bind:this={detailEl}>
  <header class="detail-head" class:mobile={!isDesktop}>
    <div class="detail-head-left">
      {#if !isDesktop && onback}
        <button
          type="button"
          class="icon-btn"
          aria-label="一覧へ戻る"
          onclick={onback}
        >
          <Icon name="back" />
        </button>
      {/if}

      {#if !isDesktop && onopenswitcher}
        <button
          type="button"
          class="mobile-switcher-btn"
          aria-label={`${agent.name} — pane を切り替え`}
          onclick={onopenswitcher}
        >
          {#if tone === "sub"}
            <span class="status-spinner" aria-hidden="true"></span>
          {:else}
            <span class={`status-dot ${tone}`} aria-hidden="true"></span>
          {/if}
          <strong class="detail-title">{agent.name}</strong>
          <Icon name="chevron-down" />
        </button>
      {:else}
        {#if tone === "sub"}
          <span class="status-spinner" aria-hidden="true"></span>
        {:else}
          <span class={`status-dot ${tone}`} aria-hidden="true"></span>
        {/if}
        <h1 class="detail-title" title={agent.cwd}>{agent.name}</h1>
        {#if agent.workspace}
          <span class="detail-ws">{agent.workspace}</span>
        {/if}
      {/if}

      {#if isDesktop || subCount === 0}
        <span class={`pill pill-${tone} header-status-pill`}>
          {agent.harness ? statusLabel(agent.status) : "端末"}
        </span>
      {/if}
      {#if subCount > 0}
        <span class="pill pill-sub mono">Sub×{subCount}</span>
      {/if}
      {#if isDesktop && agent.tasks?.linked && agent.tasks.ready_count != null}
        <button
          type="button"
          class="pill pill-muted mono pill-btn"
          onclick={() => onopenbinding?.()}
        >
          ready {agent.tasks.ready_count}件
        </button>
      {/if}
    </div>

    <div class="detail-head-right">
      {#if isDesktop}
        <div class="tabs detail-tabs" role="tablist" aria-label="表示切替">
          <button
            type="button"
            class="tab"
            role="tab"
            aria-selected={view === "conversation"}
            onclick={() => switchView("conversation")}
          >
            会話
          </button>
          <button
            type="button"
            class="tab"
            role="tab"
            aria-selected={view === "terminal"}
            onclick={() => switchView("terminal")}
          >
            生端末
          </button>
        </div>
      {:else}
        <button
          type="button"
          class="btn sm"
          aria-pressed={view === "terminal"}
          onclick={() =>
            switchView(view === "conversation" ? "terminal" : "conversation")}
        >
          <Icon name={view === "conversation" ? "terminal" : "chat"} />
          {view === "conversation" ? "生端末" : "会話"}
        </button>
      {/if}

      <div class="menu-wrapper">
        <button
          bind:this={menuButton}
          type="button"
          class="icon-btn"
          aria-label="pane メニュー"
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          onclick={() => (menuOpen = !menuOpen)}
        >
          <Icon name="more" />
        </button>
        {#if menuOpen}
          <button
            type="button"
            class="menu-overlay"
            tabindex="-1"
            aria-label="メニューを閉じる"
            onclick={closeMenu}
          ></button>
          <nav class="menu-dropdown" aria-label="pane 操作メニュー">
            {#if onopenrename}
              <button
                type="button"
                class="menu-item"
                onclick={() => {
                  menuOpen = false;
                  onopenrename();
                }}
              >
                名前を変更
              </button>
            {/if}
            {#if onopenbinding}
              <button
                type="button"
                class="menu-item"
                onclick={() => {
                  menuOpen = false;
                  onopenbinding();
                }}
              >
                task-server 紐付け
              </button>
            {/if}
            {#if onopensnippets}
              <button
                type="button"
                class="menu-item"
                onclick={() => {
                  menuOpen = false;
                  onopensnippets("manage");
                }}
              >
                スニペット管理
              </button>
            {/if}
            {#if onopenstart}
              <button
                type="button"
                class="menu-item"
                onclick={() => {
                  menuOpen = false;
                  onopenstart();
                }}
              >
                新しい agent を起動
              </button>
            {/if}
            {#if onopentheme}
              <button
                type="button"
                class="menu-item"
                onclick={() => {
                  menuOpen = false;
                  onopentheme();
                }}
              >
                テーマ設定
              </button>
            {/if}
            {#if onopencloseconfirm && available}
              <hr class="menu-divider" />
              <button
                type="button"
                class="menu-item danger"
                onclick={() => {
                  menuOpen = false;
                  onopencloseconfirm();
                }}
              >
                この pane を閉じる
              </button>
            {/if}
          </nav>
        {/if}
      </div>
    </div>
  </header>

  {#if !isDesktop && (prevAgentName || nextAgentName)}
    <div class="swipe-hint" aria-hidden="true">
      <span class="swipe-side">
        {#if prevAgentName}
          <Icon name="back" />
          <span class="swipe-name">{prevAgentName}</span>
        {/if}
      </span>
      <span class="swipe-center">スワイプ切替</span>
      <span class="swipe-side swipe-side-right">
        {#if nextAgentName}
          <span class="swipe-name">{nextAgentName}</span>
          <Icon name="chevron-right" />
        {/if}
      </span>
    </div>
  {/if}

  {#if agent.status === "blocked" && available && !changed}
    <div class="blocked-banner" role="region" aria-label="承認待ちの操作">
      <div class="blocked-banner-text">
        <strong>承認待ち</strong>
        {#if agent.preview}
          <span class="mono">{agent.preview}</span>
        {/if}
      </div>
      <div class="blocked-banner-actions">
        <button
          type="button"
          class="btn sm danger"
          disabled={approving}
          onclick={approveEnter}
        >
          {approving ? "送信中…" : "OK (Enter)"}
        </button>
        {#if view !== "terminal"}
          <button
            type="button"
            class="btn sm"
            onclick={() => switchView("terminal")}
          >
            画面を開く
          </button>
        {/if}
      </div>
    </div>
  {/if}

  {#if view === "conversation"}
    {#if target.conversation === "terminal"}
      {#if logStatus || logBehind}
        <div class="stream-status-strip">
          <output aria-live="polite">{logStatus}</output>
          {#if logBehind}
            <button
              type="button"
              class="btn sm"
              onclick={() => terminalLog?.latest()}
            >
              最新へ戻る
            </button>
          {/if}
        </div>
      {/if}
      {#key target.session}
        <TerminalLog
          bind:this={terminalLog}
          bind:status={logStatus}
          bind:behind={logBehind}
          pane={target.pane}
          terminal={target.terminal}
          session={target.session}
          active={view === "conversation"}
          {available}
          {connected}
          changed={screenChanged}
        >
          <div class="stream-meta-line">
            <span class="mono"
              >{target.harness || "端末"} · {shortPath(agent.cwd)}</span
            >
          </div>
          {#if blockedReason}
            <div class="availability availability-row" role="status">
              <span>{blockedReason}</span>
              {#if changed && available}
                <button type="button" class="btn sm" onclick={resyncTarget}>
                  新しいセッションへ切替
                </button>
              {/if}
            </div>
          {/if}
          <SubagentXray subagents={agent.subagents ?? []} />
        </TerminalLog>
      {/key}
    {:else}
      {#if historyError || paging || limited || detached || unread || !atBottom}
        <div class="stream-status-strip">
          <output aria-live="polite">
            {historyError
              ? `会話を更新できません: ${historyError}`
              : paging
                ? "ページを読み込んでいます…"
                : limited
                  ? "表示上限に達しました。最新へ戻ると続きを読めます。"
                  : detached
                    ? unread
                      ? "新しい会話があります（過去を表示中）"
                      : "過去の会話を表示中"
                    : unread
                      ? "新しい会話があります"
                      : ""}
          </output>
          <div class="stream-status-btns">
            {#if historyError && !cursorChanged}
              <button
                type="button"
                class="btn sm"
                onclick={() => refresh(retryMode)}
              >
                再試行
              </button>
            {/if}
            {#if loaded && (!atBottom || detached || unread || cursorChanged)}
              <button
                type="button"
                class="btn sm"
                disabled={paging}
                onclick={() => refresh("latest")}
              >
                最新へ戻る
              </button>
            {/if}
          </div>
        </div>
      {/if}

      <!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable conversation supports keyboard scrolling.) -->
      <section
        class="conversation-panel"
        aria-label="会話・報告"
        bind:this={viewport}
        onscroll={trackScroll}
        tabindex="0"
      >
        <div class="stream-inner">
          <div class="stream-meta-line">
            <span class="mono">{target.harness || "端末"} · {agent.cwd}</span>
          </div>
          {#if blockedReason}
            <div class="availability availability-row" role="status">
              <span>{blockedReason}</span>
              {#if changed && available}
                <button type="button" class="btn sm" onclick={resyncTarget}>
                  新しいセッションへ切替
                </button>
              {/if}
            </div>
          {/if}

          <SubagentXray subagents={agent.subagents ?? []} />

          {#if !loaded && !historyError}
            <div class="panel-state" aria-busy="true">
              <span class="spinner" aria-hidden="true"></span>
              <p>直近の会話を読み込んでいます</p>
            </div>
          {:else if loaded && messages.length === 0}
            <p class="panel-note">
              表示できる会話・報告はまだありません。下の入力欄から指示を送れます。
            </p>
          {/if}

          {#if olderCursor}
            <button
              type="button"
              class="btn sm history-page"
              disabled={paging || cursorChanged}
              onclick={() => refresh("older")}
            >
              古い会話を読む
            </button>
          {/if}

          {#if truncated}
            <p class="panel-note">
              大きすぎる記録や読み取れない記録の一部を省いています。
            </p>
          {/if}

          <ol class="conversation-list">
            {#each messages as message (message.id)}
              {@const timestamp = formatTimestamp(message.timestamp)}
              <li
                data-message-id={message.id}
                class:user={message.role === "user"}
              >
                <div class="message-meta">
                  <strong>
                    {message.role === "user" ? "あなた" : "エージェント"}
                  </strong>
                  {#if timestamp}
                    <time
                      class="mono"
                      datetime={message.timestamp ?? undefined}
                    >
                      {timestamp}
                    </time>
                  {/if}
                </div>
                {#if message.role === "assistant"}
                  <Markdown text={message.text} />
                  {#if message.tool_calls && message.tool_calls.length > 0}
                    <details class="tool-calls-box">
                      <summary class="mono">
                        ツール実行 ({message.tool_calls.length})
                      </summary>
                      <ul class="tool-calls-list mono">
                        {#each message.tool_calls as call, idx (idx)}
                          <li>
                            <strong>{call.name}</strong>: {call.summary}
                          </li>
                        {/each}
                      </ul>
                    </details>
                  {/if}
                {:else}
                  <p class="user-text">{message.text}</p>
                {/if}
              </li>
            {/each}
          </ol>

          {#if detached}
            <button
              type="button"
              class="btn sm history-page"
              disabled={paging || cursorChanged}
              onclick={() => refresh("newer")}
            >
              新しい会話へ
            </button>
          {/if}
        </div>
      </section>
    {/if}

    <form class="cockpit-composer" onsubmit={submit} aria-label="指示を送信">
      {#if isDesktop}
        <div class="composer-snippet-bar">
          <span class="snippet-bar-label">スニペット</span>
          {#each quickSnippets as snip (snip.id)}
            <button
              type="button"
              class="snip-chip"
              onclick={() => insertDraft(snip.body)}
            >
              {snip.title}
            </button>
          {/each}
          {#if onopensnippets}
            <button
              type="button"
              class="snip-chip"
              onclick={() => onopensnippets("pick")}
            >
              <Icon name="snippet" /> 一覧・変数挿入
            </button>
          {/if}
          {#if onopenbinding}
            <button
              type="button"
              class="snip-chip"
              onclick={() => onopenbinding()}
            >
              <Icon name="task" />
              {agent.tasks?.linked
                ? `タスク (${agent.tasks.ready_count ?? 0})`
                : "タスク紐付け"}
            </button>
          {/if}
        </div>
      {/if}

      {#if imageStatus || result}
        <div class="composer-status-row">
          {#if imageStatus}
            <output
              class="status-msg"
              class:failed={imageFailed}
              aria-live="polite"
            >
              {imageStatus}
            </output>
            {#if retryFile && !uploading}
              <button
                type="button"
                class="btn sm"
                aria-label="画像を再試行"
                onclick={() => retryFile && upload(retryFile)}
              >
                再試行
              </button>
            {/if}
          {:else if result}
            <output class="status-msg" class:failed aria-live="polite">
              {result}
            </output>
          {/if}
        </div>
      {/if}

      <div class="composer-row">
        {#if !isDesktop && onopensnippets}
          <button
            type="button"
            class="btn sm snippet-mobile-btn"
            aria-label="スニペットを開く"
            onclick={() => onopensnippets("pick")}
          >
            <Icon name="snippet" /><span class="snippet-mobile-label">定型</span
            >
          </button>
        {/if}

        <button
          type="button"
          class="icon-btn-compose"
          aria-label={uploading ? "画像をアップロード中" : "画像を追加"}
          disabled={uploading || sending || !target.session || changed}
          onclick={() => fileInput?.click()}
        >
          <Icon name="image" />
        </button>
        <input
          type="file"
          accept={IMAGE_TYPES.join(",")}
          hidden
          bind:this={fileInput}
          onchange={picked}
        />

        <label class="sr-only" for="composer-body">
          {target.name} への指示本文
        </label>
        <textarea
          id="composer-body"
          class="composer-textarea"
          bind:this={textarea}
          bind:value={draft}
          rows={isDesktop ? 2 : 1}
          placeholder={`${target.name} へ指示を入力…`}
          onkeydown={(e) => {
            if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
              e.preventDefault();
              void deliverMessage(draft);
            }
          }}></textarea>

        <button
          type="submit"
          class="btn primary send-btn"
          disabled={sending || uploading || !!blockedReason || !draft.trim()}
        >
          {sending ? "送信中…" : "送信"}
        </button>
      </div>
    </form>
  {:else}
    {#if blockedReason}
      <div
        class="availability availability-row terminal-availability"
        role="status"
      >
        <span>{blockedReason}</span>
        {#if changed && available}
          <button type="button" class="btn sm" onclick={resyncTarget}>
            新しいセッションへ切替
          </button>
        {/if}
      </div>
    {/if}
    {#key target.session}
      <RawTerminalPanel
        pane={target.pane}
        terminal={target.terminal}
        session={target.session}
        active={view === "terminal"}
        {available}
        {connected}
        changed={screenChanged}
      />
    {/key}
  {/if}
</div>

<style>
  .detail-pane {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
    min-height: 0;
    background: var(--surface);
  }
  .detail-head {
    display: flex;
    height: var(--subheader-h);
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: 0 var(--sp-2) 0 var(--sp-4);
    border-bottom: 1px solid var(--border-subtle);
    background: var(--surface);
    flex-shrink: 0;
  }
  .detail-head.mobile {
    height: var(--header-h);
    padding: 0 var(--sp-2);
    background: var(--surface-subtle);
  }
  .detail-head-left {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    flex: 1;
    overflow: hidden;
  }
  .detail-head-right {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex-shrink: 0;
    height: 100%;
  }
  .detail-tabs {
    height: 100%;
    align-items: stretch;
  }
  .detail-tabs .tab {
    min-height: 0;
    height: 100%;
    padding: 0 var(--sp-3);
  }
  .detail-title {
    margin: 0;
    font-size: var(--fs-h2);
    font-weight: 600;
    line-height: 1.35;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .detail-ws {
    font-size: var(--fs-caption);
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .mobile-switcher-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 36px;
    padding: 0 6px;
    border: 0;
    border-radius: var(--radius-sm);
    color: var(--on-surface);
    background: transparent;
    cursor: pointer;
    min-width: 0;
  }
  .mobile-switcher-btn:hover {
    background: var(--hover);
  }
  .mobile-switcher-btn:active {
    background: var(--active);
  }
  .pill-btn {
    cursor: pointer;
  }
  .pill-btn:hover {
    background-image: linear-gradient(var(--hover), var(--hover));
    color: var(--on-surface);
  }
  .swipe-hint {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-1) var(--sp-3);
    border-bottom: 1px solid var(--border-subtle);
    background: var(--surface);
    font-size: var(--fs-caption);
    line-height: 1.3;
    color: var(--muted);
    flex-shrink: 0;
  }
  .swipe-side {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    min-width: 0;
    flex: 1;
  }
  .swipe-side-right {
    justify-content: flex-end;
  }
  .swipe-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .swipe-center {
    flex-shrink: 0;
  }
  .blocked-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-4);
    border-bottom: 1px solid var(--danger);
    background: var(--danger-subtle);
    flex-shrink: 0;
    flex-wrap: wrap;
  }
  .blocked-banner-text {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    flex: 1;
    font-size: var(--fs-body-sm);
  }
  .blocked-banner-text strong {
    color: var(--danger);
    font-weight: 600;
    flex-shrink: 0;
  }
  .blocked-banner-text span {
    font-size: var(--fs-caption);
    color: var(--on-surface);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .blocked-banner-actions {
    display: flex;
    gap: var(--sp-2);
    flex-shrink: 0;
  }
  .stream-status-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: 6px var(--sp-4);
    border-bottom: 1px solid var(--border-subtle);
    background: var(--surface-subtle);
    font-size: var(--fs-body-sm);
    color: var(--muted);
    flex-shrink: 0;
  }
  .stream-status-btns {
    display: flex;
    gap: var(--sp-2);
    flex-shrink: 0;
  }
  .stream-inner {
    width: min(880px, 100%);
    margin: 0 auto;
  }
  .stream-meta-line {
    margin-bottom: var(--sp-2);
    font-size: var(--fs-caption);
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .availability-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .terminal-availability {
    margin: var(--sp-2) var(--sp-3) 0;
    flex-shrink: 0;
  }
  .user-text {
    margin: var(--sp-2) 0 0;
    font-size: var(--fs-body);
    line-height: 1.6;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .tool-calls-box {
    margin-top: var(--sp-2);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    padding: 6px 10px;
    font-size: var(--fs-caption);
  }
  .tool-calls-box summary {
    cursor: pointer;
    color: var(--muted);
    font-weight: 500;
  }
  .tool-calls-list {
    margin: 6px 0 2px;
    padding-left: 16px;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    color: var(--on-surface);
  }
  .cockpit-composer {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3)
      calc(var(--sp-3) + env(safe-area-inset-bottom, 0px));
    border-top: 1px solid var(--border-subtle);
    background: var(--surface-subtle);
    flex-shrink: 0;
  }
  .composer-snippet-bar {
    display: flex;
    align-items: center;
    gap: 6px;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .composer-snippet-bar::-webkit-scrollbar {
    display: none;
  }
  .snippet-bar-label {
    font-size: var(--fs-caption);
    font-weight: 500;
    color: var(--muted);
    white-space: nowrap;
  }
  .snip-chip {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    min-height: 28px;
    padding: 0 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background-color: var(--surface-raised);
    color: var(--on-surface);
    font-size: var(--fs-caption);
    font-weight: 500;
    white-space: nowrap;
    cursor: pointer;
    flex-shrink: 0;
  }
  .snip-chip:hover {
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .snip-chip:active {
    background-image: linear-gradient(var(--active), var(--active));
  }
  .composer-status-row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-body-sm);
  }
  .status-msg {
    color: var(--muted);
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .status-msg.failed {
    color: var(--danger);
  }
  .composer-row {
    display: flex;
    align-items: flex-end;
    gap: var(--sp-2);
  }
  .snippet-mobile-btn {
    min-height: 36px;
  }
  .icon-btn-compose {
    display: inline-flex;
    width: 36px;
    height: 36px;
    align-items: center;
    justify-content: center;
    padding: 0;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background-color: var(--surface-raised);
    color: var(--on-surface);
    cursor: pointer;
    flex-shrink: 0;
  }
  .icon-btn-compose:hover:not(:disabled) {
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .icon-btn-compose:active:not(:disabled) {
    background-image: linear-gradient(var(--active), var(--active));
  }
  .icon-btn-compose:disabled {
    opacity: 0.5;
    border-style: dashed;
    cursor: not-allowed;
  }
  .composer-textarea {
    flex: 1;
    min-width: 0;
    min-height: 36px;
    max-height: 140px;
    padding: var(--sp-2) 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    color: var(--on-surface);
    font-size: var(--fs-body);
    line-height: 1.45;
    resize: vertical;
  }
  .composer-textarea:focus {
    outline: none;
    border-color: var(--primary);
    box-shadow: 0 0 0 1px var(--primary);
  }
  .send-btn {
    min-height: 36px;
    padding: var(--sp-2) var(--sp-4);
    flex-shrink: 0;
  }
  @media (max-width: 640px) {
    .cockpit-composer {
      padding: var(--sp-2) var(--sp-2)
        calc(var(--sp-2) + env(safe-area-inset-bottom, 0px));
    }
    .composer-row {
      gap: 6px;
    }
    .snippet-mobile-btn {
      padding: 0 var(--sp-2);
      min-height: 36px;
    }
    .icon-btn-compose {
      width: 36px;
      height: 36px;
    }
    .composer-textarea {
      min-height: 36px;
      height: 36px;
      padding: 8px 10px;
      font-size: var(--fs-body-sm);
      line-height: 1.35;
      overflow-y: hidden;
      resize: none;
    }
    .send-btn {
      min-height: 36px;
      padding: 0 var(--sp-3);
    }
  }
  @media (max-width: 360px) {
    .snippet-mobile-label,
    .header-status-pill {
      display: none;
    }
    .snippet-mobile-btn {
      width: 36px;
      padding: 0;
    }
  }
  .menu-divider {
    margin: var(--sp-1) 0;
    border: 0;
    border-top: 1px solid var(--border-subtle);
  }
  .menu-item.danger {
    color: var(--danger);
  }
  .menu-item.danger:hover {
    background: var(--danger-subtle);
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }
</style>
