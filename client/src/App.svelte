<script lang="ts">
  import { onMount, tick } from "svelte";
  import {
    errorReason,
    fetchOverview,
    fetchPresets,
    fetchSnippets,
    fetchTasksSummary,
    sendKeys,
    type Agent,
    type Heading,
    type LaunchPreset,
    type Overview,
    type Snippet,
    type TaskSummaryResponse,
  } from "./api";
  import BindingModal from "./BindingModal.svelte";
  import {
    adjacentPane,
    filterAgents,
    sortAgentsByPriority,
    statusCounts,
    type StatusFilter,
  } from "./cockpit";
  import DetailPane from "./DetailPane.svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";
  import PaneList from "./PaneList.svelte";
  import PaneModal from "./PaneModal.svelte";
  import { currentRoute, navigate, onPopstate, type Route } from "./router";
  import SnippetDrawer from "./SnippetDrawer.svelte";
  import { applySseMessage, connectEvents } from "./sse";
  import StartModal from "./StartModal.svelte";
  import ThemeModal from "./ThemeModal.svelte";
  import WorkspaceModal from "./WorkspaceModal.svelte";

  let overview = $state<Overview>({ agents: [], workspaces: [], tabs: [] });
  let snippets = $state<Snippet[]>([]);
  let presets = $state<LaunchPreset[]>([]);
  let tasksSummary = $state<TaskSummaryResponse | null>(null);
  let phase = $state<"loading" | "ready" | "error">("loading");
  let reason = $state("");
  let sseLive = $state(false);
  let route = $state<Route>(currentRoute());
  let lastSeen = $state<Agent | null>(null);
  let filter = $state<StatusFilter>("all");
  let groupMode = $state<"workspace" | "priority">("workspace");
  let detailView = $state<"conversation" | "terminal">("conversation");
  let isDesktop = $state(
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(min-width: 960px)").matches
      : true,
  );

  // Modals & sheets.
  let mobileMenuOpen = $state(false);
  let switcherOpen = $state(false);
  let themeOpen = $state(false);
  let starting = $state<Agent | null | undefined>(undefined);
  let paneModal = $state<{ agent: Agent; confirmClose: boolean } | null>(null);
  let bindingAgent = $state<Agent | null>(null);
  let snippetModal = $state<{ mode: "pick" | "manage" } | null>(null);
  let managingWorkspace = $state<Heading | null>(null);
  let approvingPane = $state<string | null>(null);
  let actionToast = $state("");

  let detailRef = $state<ReturnType<typeof DetailPane>>();
  let fromRegistry = false;
  let generation = 0;
  let pollTimer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false;

  const agents = $derived(overview.agents);
  const counts = $derived(statusCounts(agents));
  const orderedAgents = $derived(sortAgentsByPriority(agents));
  const visibleOrdered = $derived(filterAgents(agents, filter));

  // On desktop `/`, automatically display the highest-priority pane in the right cockpit pane.
  const activePaneId = $derived(
    route.view === "agent"
      ? route.pane
      : isDesktop
        ? (orderedAgents[0]?.pane_id ?? null)
        : null,
  );

  const liveSelected = $derived(
    activePaneId
      ? (agents.find((a) => a.pane_id === activePaneId) ?? null)
      : null,
  );

  $effect(() => {
    if (liveSelected) lastSeen = liveSelected;
    else if (route.view !== "agent") lastSeen = null;
  });

  const selected = $derived(
    liveSelected ??
      (route.view === "agent" && lastSeen?.pane_id === route.pane
        ? lastSeen
        : null),
  );

  const prevAgent = $derived(
    selected ? adjacentPane(orderedAgents, selected.pane_id, -1) : null,
  );
  const nextAgent = $derived(
    selected ? adjacentPane(orderedAgents, selected.pane_id, 1) : null,
  );

  $effect(() => {
    document.title =
      route.view === "agent"
        ? `agent talk · ${selected?.name ?? "agent"}`
        : "agent talk · cockpit";
  });

  async function refreshOverview() {
    const id = ++generation;
    try {
      const found = await fetchOverview();
      if (disposed || id !== generation) return;
      overview = found;
      phase = "ready";
      reason = "";
    } catch (error) {
      if (disposed || id !== generation) return;
      if (phase !== "ready") phase = "error";
      reason = errorReason(error);
    }
  }

  async function refreshAux() {
    const [s, p, t] = await Promise.allSettled([
      fetchSnippets(),
      fetchPresets(),
      fetchTasksSummary(),
    ]);
    if (disposed) return;
    if (s.status === "fulfilled") snippets = s.value;
    if (p.status === "fulfilled") presets = p.value;
    if (t.status === "fulfilled") tasksSummary = t.value;
  }

  function scheduleFallbackPoll() {
    if (pollTimer) clearTimeout(pollTimer);
    if (!disposed && document.visibilityState === "visible") {
      // Slower safety poll when SSE is active, faster fallback if SSE disconnects.
      const interval = sseLive ? 15000 : 4000;
      pollTimer = setTimeout(() => {
        void refreshOverview().finally(scheduleFallbackPoll);
      }, interval);
    }
  }

  function selectAgent(agent: Agent, replace = false) {
    switcherOpen = false;
    mobileMenuOpen = false;
    const mode = replace || isDesktop ? "replace" : "push";
    navigate({ view: "agent", pane: agent.pane_id }, mode);
    route = { view: "agent", pane: agent.pane_id };
    if (mode === "push") fromRegistry = true;
  }

  function goHome() {
    mobileMenuOpen = false;
    switcherOpen = false;
    if (route.view === "registry") return;
    if (fromRegistry && !isDesktop) {
      window.history.back();
      return;
    }
    navigate({ view: "registry" }, "replace");
    route = { view: "registry" };
    fromRegistry = false;
  }

  async function approveBlocked(agent: Agent) {
    if (approvingPane) return;
    approvingPane = agent.pane_id;
    actionToast = "";
    try {
      await sendKeys(agent.pane_id, agent.session_id, ["enter"]);
      actionToast = `${agent.name} へ OK (Enter) を送信しました。`;
      await refreshOverview();
    } catch (error) {
      actionToast = `${agent.name} の承認に失敗: ${errorReason(error)}`;
    } finally {
      approvingPane = null;
    }
  }

  async function openedNewPane(pane: string, waitForAgent: boolean) {
    starting = undefined;
    for (let attempt = 0; attempt < 20; attempt++) {
      await refreshOverview();
      if (disposed) return;
      const listed = agents.find((agent) => agent.pane_id === pane);
      if (
        listed &&
        (!waitForAgent || (listed.harness && listed.status !== "unknown"))
      )
        break;
      await new Promise((resolve) => setTimeout(resolve, 400));
    }
    if (disposed) return;
    navigate({ view: "agent", pane }, isDesktop ? "replace" : "push");
    route = { view: "agent", pane };
    fromRegistry = !isDesktop;
  }

  async function closedPane() {
    paneModal = null;
    if (disposed) return;
    await refreshOverview();
    if (disposed) return;
    navigate({ view: "registry" }, "replace");
    route = { view: "registry" };
    fromRegistry = false;
  }

  function stepPane(delta: -1 | 1) {
    const list = visibleOrdered.length > 0 ? visibleOrdered : orderedAgents;
    const next = adjacentPane(list, selected?.pane_id ?? null, delta);
    if (next) selectAgent(next, true);
  }

  function onGlobalKeydown(event: KeyboardEvent) {
    if (mobileMenuOpen && event.key === "Escape") {
      event.preventDefault();
      mobileMenuOpen = false;
      return;
    }
    if (
      themeOpen ||
      starting !== undefined ||
      paneModal ||
      bindingAgent ||
      snippetModal ||
      managingWorkspace ||
      switcherOpen
    ) {
      return;
    }
    const target = event.target;
    if (
      target instanceof HTMLElement &&
      (target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT" ||
        target.isContentEditable ||
        target.classList.contains("raw-terminal-screen"))
    ) {
      return;
    }
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "j") {
      event.preventDefault();
      stepPane(1);
    } else if (event.key === "k") {
      event.preventDefault();
      stepPane(-1);
    } else if (event.key === "t" && selected) {
      event.preventDefault();
      detailView = detailView === "conversation" ? "terminal" : "conversation";
    } else if (event.key === "n") {
      event.preventDefault();
      starting = selected;
    }
  }

  onMount(() => {
    const media =
      typeof window.matchMedia === "function"
        ? window.matchMedia("(min-width: 960px)")
        : null;
    const onMedia = (e: MediaQueryListEvent) => {
      isDesktop = e.matches;
    };
    if (media) {
      isDesktop = media.matches;
      media.addEventListener("change", onMedia);
    }

    void refreshOverview();
    void refreshAux();
    scheduleFallbackPoll();

    const sse = connectEvents({
      onOpen: () => {
        if (!sseLive) {
          sseLive = true;
          scheduleFallbackPoll();
        }
      },
      onError: () => {
        if (sseLive) {
          sseLive = false;
          scheduleFallbackPoll();
        }
      },
      onEvent: (type, payload) => {
        if (disposed) return;
        const wasLive = sseLive;
        sseLive = true;
        // Invalidate any older in-flight /api/agents fetch so it cannot clobber newer SSE state.
        generation++;
        overview = applySseMessage(overview, type, payload);
        phase = "ready";
        reason = "";
        if (!wasLive) scheduleFallbackPoll();
      },
    });

    const unsubPop = onPopstate((next) => {
      route = next;
      if (next.view === "registry") fromRegistry = false;
    });

    const onVisibility = () => {
      if (pollTimer) clearTimeout(pollTimer);
      if (document.visibilityState === "visible") {
        void refreshOverview().finally(scheduleFallbackPoll);
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      disposed = true;
      generation++;
      if (pollTimer) clearTimeout(pollTimer);
      sse?.close();
      unsubPop();
      media?.removeEventListener("change", onMedia);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  });
</script>

<svelte:window onkeydown={onGlobalKeydown} />

{#if isDesktop}
  <!-- PC 2-pane cockpit -->
  <div class="pc-shell">
    <header class="pc-topbar">
      <div class="topbar-left">
        <button
          type="button"
          class="brand-link"
          onclick={goHome}
          aria-label="agent talk — ホーム"
        >
          agent <i>talk</i>
        </button>

        <div class="topbar-pills" role="group" aria-label="状態サマリー">
          {#if counts.blocked > 0}
            <button
              type="button"
              class="pill pill-danger mono pill-btn"
              onclick={() =>
                (filter = filter === "blocked" ? "all" : "blocked")}
            >
              承認待ち {counts.blocked}
            </button>
          {/if}
          {#if counts.done > 0}
            <button
              type="button"
              class="pill pill-done mono pill-btn"
              onclick={() => (filter = filter === "done" ? "all" : "done")}
            >
              完了 {counts.done}
            </button>
          {/if}
          {#if counts.subagent_running > 0}
            <button
              type="button"
              class="pill pill-sub mono pill-btn"
              onclick={() =>
                (filter = filter === "running" ? "all" : "running")}
            >
              子稼働 {counts.subagent_running}
            </button>
          {/if}
          <span
            class="pill pill-muted mono"
            title={sseLive ? "SSE リアルタイム接続中" : "ポーリング待機"}
          >
            <span class="status-dot" class:done={sseLive} class:idle={!sseLive}
            ></span>
            {agents.length} pane
          </span>
        </div>
      </div>

      <div class="topbar-right">
        <button
          type="button"
          class="btn sm primary"
          onclick={() => (starting = selected)}
        >
          <Icon name="plus" /> 起動
        </button>
        <button
          type="button"
          class="btn sm quiet"
          aria-label="スニペット管理"
          onclick={() => (snippetModal = { mode: "manage" })}
        >
          <Icon name="snippet" /> スニペット
        </button>
        <button
          type="button"
          class="icon-btn-top"
          aria-label="テーマ設定"
          onclick={() => (themeOpen = true)}
        >
          <Icon name="settings" />
        </button>
      </div>
    </header>

    {#if reason || actionToast}
      <div
        class="global-banner"
        class:error={!!reason}
        role={reason ? "alert" : "status"}
      >
        <span>{reason ? `一覧を更新できません: ${reason}` : actionToast}</span>
        {#if reason}
          <button type="button" class="btn sm" onclick={refreshOverview}>
            再試行
          </button>
        {:else}
          <button
            type="button"
            class="icon-btn-sm"
            aria-label="通知を閉じる"
            onclick={() => (actionToast = "")}
          >
            <Icon name="x" />
          </button>
        {/if}
      </div>
    {/if}

    <div class="pc-body">
      <aside class="pc-sidebar" aria-label="pane サイドバー">
        {#if phase === "loading"}
          <div class="state-card" aria-busy="true">
            <span class="brush-loader"></span>
            <p>接続を確かめています</p>
          </div>
        {:else if phase === "error" && agents.length === 0}
          <div class="state-card error" role="alert">
            <p>一覧を読み込めません。{reason}</p>
            <button type="button" class="btn sm" onclick={refreshOverview}>
              再試行
            </button>
          </div>
        {:else}
          <PaneList
            {overview}
            selectedPaneId={selected?.pane_id ?? null}
            bind:filter
            bind:groupMode
            {approvingPane}
            onselect={(agent) => selectAgent(agent, true)}
            onapprove={approveBlocked}
            onmanageworkspace={(heading) => (managingWorkspace = heading)}
          />
        {/if}
      </aside>

      <main class="pc-main">
        {#if selected}
          {#key selected.pane_id}
            <DetailPane
              bind:this={detailRef}
              agent={selected}
              available={!!liveSelected}
              connected={!reason}
              isDesktop={true}
              {snippets}
              bind:view={detailView}
              onopensnippets={(mode) => (snippetModal = { mode })}
              onopenbinding={() => (bindingAgent = selected)}
              onopenrename={() =>
                (paneModal = { agent: selected, confirmClose: false })}
              onopencloseconfirm={() =>
                (paneModal = { agent: selected, confirmClose: true })}
              onopenstart={() => (starting = selected)}
              onopentheme={() => (themeOpen = true)}
            />
          {/key}
        {:else if route.view === "agent" && phase === "ready"}
          <div class="state-card">
            <p>この agent は見つかりません。退出したか、対象が変わりました。</p>
            <button type="button" class="btn" onclick={goHome}>一覧へ</button>
          </div>
        {:else if phase === "loading"}
          <div class="state-card" aria-busy="true">
            <span class="brush-loader"></span>
            <p>pane を読み込んでいます</p>
          </div>
        {:else}
          <div class="state-card">
            <p>
              Herdr に pane はありません。「＋ 起動」から agent を起こせます。
            </p>
            <button
              type="button"
              class="btn primary"
              onclick={() => (starting = null)}
            >
              <Icon name="plus" /> 新しい agent を起動
            </button>
          </div>
        {/if}
      </main>
    </div>
  </div>
{:else}
  <!-- Mobile single-pane layout with compressed 1-row header & bottom sheets -->
  <div class="mobile-shell">
    {#if route.view === "agent"}
      <main class="mobile-detail-main">
        {#if selected}
          {#key selected.pane_id}
            <DetailPane
              bind:this={detailRef}
              agent={selected}
              available={!!liveSelected}
              connected={!reason}
              isDesktop={false}
              {snippets}
              prevAgentName={prevAgent?.name ?? null}
              nextAgentName={nextAgent?.name ?? null}
              bind:view={detailView}
              onback={goHome}
              onopenswitcher={() => (switcherOpen = true)}
              onswipe={stepPane}
              onopensnippets={(mode) => (snippetModal = { mode })}
              onopenbinding={() => (bindingAgent = selected)}
              onopenrename={() =>
                (paneModal = { agent: selected, confirmClose: false })}
              onopencloseconfirm={() =>
                (paneModal = { agent: selected, confirmClose: true })}
              onopenstart={() => (starting = selected)}
              onopentheme={() => (themeOpen = true)}
            />
          {/key}
        {:else if phase === "loading"}
          <header class="mobile-topbar">
            <button
              type="button"
              class="icon-btn-top"
              aria-label="一覧へ戻る"
              onclick={goHome}
            >
              <Icon name="back" />
            </button>
            <span class="brand-link">agent <i>talk</i></span>
            <span></span>
          </header>
          <div class="state-card" aria-busy="true">
            <span class="brush-loader"></span>
            <p>接続を確かめています</p>
          </div>
        {:else if phase === "error"}
          <header class="mobile-topbar">
            <button
              type="button"
              class="icon-btn-top"
              aria-label="一覧へ戻る"
              onclick={goHome}
            >
              <Icon name="back" />
            </button>
            <span class="brand-link">agent <i>talk</i></span>
            <span></span>
          </header>
          <div class="state-card error" role="alert">
            <p>一覧を読み込めません。{reason}</p>
            <button type="button" class="btn" onclick={refreshOverview}>
              再試行
            </button>
          </div>
        {:else}
          <header class="mobile-topbar">
            <button
              type="button"
              class="icon-btn-top"
              aria-label="一覧へ戻る"
              onclick={goHome}
            >
              <Icon name="back" />
            </button>
            <span class="brand-link">agent <i>talk</i></span>
            <span></span>
          </header>
          <div class="state-card">
            <p>この agent は見つかりません。退出したか、対象が変わりました。</p>
            <button type="button" class="btn" onclick={goHome}>一覧へ</button>
          </div>
        {/if}
      </main>
    {:else}
      <header class="mobile-topbar">
        <button
          type="button"
          class="brand-link"
          onclick={goHome}
          aria-label="agent talk"
        >
          agent <i>talk</i>
        </button>
        <div class="topbar-right">
          <button
            type="button"
            class="btn sm primary"
            onclick={() => (starting = null)}
          >
            <Icon name="plus" /> 起動
          </button>
          <div class="menu-wrapper">
            <button
              type="button"
              class="icon-btn-top"
              aria-label="メニュー"
              aria-haspopup="menu"
              aria-expanded={mobileMenuOpen}
              onclick={() => (mobileMenuOpen = !mobileMenuOpen)}
            >
              <Icon name="menu" />
            </button>
            {#if mobileMenuOpen}
              <button
                type="button"
                class="menu-overlay"
                tabindex="-1"
                aria-label="メニューを閉じる"
                onclick={() => (mobileMenuOpen = false)}
              ></button>
              <nav class="menu-dropdown" aria-label="メニュー">
                <button
                  type="button"
                  class="menu-item"
                  onclick={() => {
                    mobileMenuOpen = false;
                    snippetModal = { mode: "manage" };
                  }}
                >
                  スニペット管理
                </button>
                <button
                  type="button"
                  class="menu-item"
                  onclick={() => {
                    mobileMenuOpen = false;
                    themeOpen = true;
                  }}
                >
                  テーマ設定
                </button>
              </nav>
            {/if}
          </div>
        </div>
      </header>

      {#if reason || actionToast}
        <div
          class="global-banner"
          class:error={!!reason}
          role={reason ? "alert" : "status"}
        >
          <span>{reason ? `更新できません: ${reason}` : actionToast}</span>
          {#if reason}
            <button type="button" class="btn sm" onclick={refreshOverview}>
              再試行
            </button>
          {/if}
        </div>
      {/if}

      <main class="mobile-list-main">
        {#if phase === "loading"}
          <div class="state-card" aria-busy="true">
            <span class="brush-loader"></span>
            <p>接続を確かめています</p>
          </div>
        {:else if phase === "ready" && agents.length === 0}
          <div class="state-card">
            <p>Herdr に pane はありません。「＋ 起動」から起こせます。</p>
            <button
              type="button"
              class="btn primary"
              onclick={() => (starting = null)}
            >
              <Icon name="plus" /> 新しい agent を起動
            </button>
          </div>
        {:else}
          <PaneList
            {overview}
            selectedPaneId={null}
            bind:filter
            groupMode="priority"
            compact={true}
            {approvingPane}
            onselect={(agent) => selectAgent(agent, false)}
            onapprove={approveBlocked}
            onmanageworkspace={(heading) => (managingWorkspace = heading)}
          />
        {/if}
      </main>
    {/if}
  </div>
{/if}

{#if switcherOpen}
  <Modal title="pane を切り替え" sheet onclose={() => (switcherOpen = false)}>
    <div class="switcher-body">
      <PaneList
        {overview}
        selectedPaneId={selected?.pane_id ?? null}
        bind:filter
        groupMode="priority"
        compact={true}
        {approvingPane}
        onselect={(agent) => selectAgent(agent, true)}
        onapprove={approveBlocked}
      />
    </div>
  </Modal>
{/if}

{#if themeOpen}
  <ThemeModal onclose={() => (themeOpen = false)} />
{/if}

{#if starting !== undefined}
  <StartModal
    {overview}
    {presets}
    beside={starting}
    onclose={() => (starting = undefined)}
    onopen={openedNewPane}
    onpresetschanged={refreshAux}
  />
{/if}

{#if paneModal}
  <PaneModal
    agent={paneModal.agent}
    initialConfirmClose={paneModal.confirmClose}
    onclose={() => (paneModal = null)}
    onrenamed={() => {
      paneModal = null;
      void refreshOverview();
    }}
    onclosed={closedPane}
  />
{/if}

{#if bindingAgent}
  <BindingModal
    agent={bindingAgent}
    onclose={() => (bindingAgent = null)}
    onchanged={async () => {
      await refreshOverview();
      await refreshAux();
    }}
    oninsert={(text) => {
      void tick().then(() => detailRef?.insertDraft(text));
    }}
  />
{/if}

{#if snippetModal}
  <SnippetDrawer
    {snippets}
    selectedAgent={selected}
    {overview}
    {tasksSummary}
    initialMode={snippetModal.mode}
    sheet={!isDesktop}
    onclose={() => (snippetModal = null)}
    oninsert={selected ? (text) => detailRef?.insertDraft(text) : undefined}
    onsend={selected
      ? (text) => void detailRef?.sendImmediate(text)
      : undefined}
    onchanged={refreshAux}
  />
{/if}

{#if managingWorkspace}
  <WorkspaceModal
    workspace={managingWorkspace}
    tabs={overview.tabs.filter(
      (tab) => tab.workspace_id === managingWorkspace?.id,
    )}
    panes={agents.filter((a) => a.workspace_id === managingWorkspace?.id)}
    onclose={() => (managingWorkspace = null)}
    onchanged={() => void refreshOverview()}
    onclosed={() => {
      managingWorkspace = null;
      void refreshOverview();
    }}
  />
{/if}

<style>
  .pc-shell,
  .mobile-shell {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100dvh;
    overflow: hidden;
    background: var(--surface);
  }
  .pc-topbar,
  .mobile-topbar {
    display: flex;
    height: 46px;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding-inline: var(--chrome-inline-start) var(--chrome-inline-end);
    border-bottom: 1px solid var(--border);
    background: var(--surface-raised);
    flex-shrink: 0;
  }
  .topbar-left {
    display: flex;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }
  .topbar-pills {
    display: flex;
    align-items: center;
    gap: 6px;
    overflow-x: auto;
  }
  .topbar-right {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
  .icon-btn-top {
    display: grid;
    width: 36px;
    height: 36px;
    place-items: center;
    padding: 0;
    border: 0;
    border-radius: 8px;
    color: var(--on-surface);
    background: transparent;
    cursor: pointer;
  }
  .icon-btn-top:hover {
    color: var(--accent);
    background: var(--surface-hover);
  }
  .global-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 14px;
    border-bottom: 1px solid var(--border);
    background: var(--surface-subtle);
    font-size: 12px;
    color: var(--on-surface-sub);
    flex-shrink: 0;
  }
  .global-banner.error {
    color: var(--danger);
    background: var(--danger-subtle);
    border-bottom-color: var(--danger-border);
  }
  .pc-body {
    display: grid;
    grid-template-columns: 340px minmax(0, 1fr);
    flex: 1;
    min-height: 0;
  }
  .pc-sidebar {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--border);
    background: var(--surface-sidebar);
  }
  .pc-main,
  .mobile-detail-main,
  .mobile-list-main {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
    min-height: 0;
    width: 100%;
    max-width: none;
    margin: 0;
    padding: 0;
  }
  .switcher-body {
    display: flex;
    flex-direction: column;
    max-height: 64dvh;
    margin: 0 -10px;
  }
  .pill-btn {
    cursor: pointer;
  }
</style>
