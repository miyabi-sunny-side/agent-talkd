<script lang="ts">
  import { statusLabel, type Agent, type Heading, type Overview } from "./api";
  import {
    filterAgents,
    groupByWorkspace,
    panePreviewLine,
    runningSubagentCount,
    statusCounts,
    statusTone,
    type StatusFilter,
  } from "./cockpit";
  import Icon from "./Icon.svelte";

  let {
    overview,
    selectedPaneId = null,
    filter = $bindable<StatusFilter>("all"),
    groupMode = $bindable<"workspace" | "priority">("workspace"),
    compact = false,
    sseLive = false,
    approvingPane = null,
    onselect,
    onapprove,
    onmanageworkspace,
  }: {
    overview: Overview;
    selectedPaneId?: string | null;
    filter?: StatusFilter;
    groupMode?: "workspace" | "priority";
    compact?: boolean;
    sseLive?: boolean;
    approvingPane?: string | null;
    onselect: (agent: Agent) => void;
    onapprove: (agent: Agent) => void;
    onmanageworkspace?: (heading: Heading) => void;
  } = $props();

  let idleExpanded = $state(false);

  const counts = $derived(statusCounts(overview.agents));
  const filtered = $derived(filterAgents(overview.agents, filter));
  const workspaceGroups = $derived(
    groupByWorkspace(filtered, overview.workspaces),
  );

  // Split priority buckets for clean visual scanning in priority mode.
  const blockedList = $derived(filtered.filter((a) => a.status === "blocked"));
  const firstBlockedId = $derived(blockedList[0]?.pane_id ?? null);
  const activeList = $derived(
    filtered.filter(
      (a) => a.status === "subagent_running" || a.status === "working",
    ),
  );
  const doneList = $derived(filtered.filter((a) => a.status === "done"));
  const idleList = $derived(
    filtered.filter(
      (a) =>
        a.status !== "blocked" &&
        a.status !== "subagent_running" &&
        a.status !== "working" &&
        a.status !== "done",
    ),
  );
  const hasNonIdle = $derived(
    blockedList.length + activeList.length + doneList.length > 0,
  );
  const showIdleItems = $derived(
    filter === "idle" || !hasNonIdle || idleExpanded || !compact,
  );
</script>

{#snippet paneRow(agent: Agent, showWorkspace: boolean)}
  {@const tone = statusTone(agent.status)}
  {@const subCount = runningSubagentCount(agent)}
  {@const isSelected = selectedPaneId === agent.pane_id}
  {@const isBlocked = agent.status === "blocked"}
  {@const preview = panePreviewLine(agent)}
  <div class="pane-item" class:selected={isSelected} class:blocked={isBlocked}>
    <button
      type="button"
      class="pane-row-btn"
      data-pane={agent.pane_id}
      aria-current={isSelected ? "true" : undefined}
      aria-label={`${agent.name} (${statusLabel(agent.status)})${subCount > 0 ? ` サブエージェント${subCount}件稼働` : ""}`}
      onclick={() => onselect(agent)}
    >
      <div class="pane-row-top">
        <span class="pane-name-wrap">
          {#if tone === "sub"}
            <span class="status-spinner" aria-hidden="true"></span>
          {:else}
            <span class={`status-dot ${tone}`} aria-hidden="true"></span>
          {/if}
          <span class="pane-name">{agent.name}</span>
          {#if showWorkspace && agent.workspace}
            <span class="pane-ws">{agent.workspace}</span>
          {/if}
        </span>
        <span class={`status-tag ${tone}`}>
          {agent.harness ? statusLabel(agent.status) : "端末"}
        </span>
      </div>
      {#if subCount > 0 || (agent.tasks?.linked && agent.tasks.ready_count != null)}
        <div class="pane-meta-row">
          {#if subCount > 0}
            <span class="pill pill-sub mono">Sub×{subCount}</span>
          {/if}
          {#if agent.tasks?.linked && agent.tasks.ready_count != null}
            <span class="pill pill-muted mono">
              ready {agent.tasks.ready_count}件
            </span>
          {/if}
        </div>
      {/if}
      {#if preview}
        <div class="pane-preview" class:danger={isBlocked}>
          {preview}
        </div>
      {/if}
    </button>

    {#if isBlocked}
      <div
        class="blocked-actions"
        role="group"
        aria-label={`${agent.name} の承認操作`}
      >
        <button
          type="button"
          class={compact && firstBlockedId === agent.pane_id
            ? "btn sm primary"
            : "btn sm danger"}
          disabled={approvingPane === agent.pane_id}
          onclick={() => onapprove(agent)}
        >
          {approvingPane === agent.pane_id ? "送信中…" : "OK (Enter)"}
        </button>
        <button type="button" class="btn sm" onclick={() => onselect(agent)}>
          画面を開く
        </button>
      </div>
    {/if}
  </div>
{/snippet}

<div class="pane-list-shell" class:compact>
  <div class="filter-bar">
    <div class="filter-chips" role="group" aria-label="状態フィルタ">
      <button
        type="button"
        class="chip"
        class:active={filter === "all"}
        onclick={() => (filter = "all")}
      >
        すべて <span class="mono">{counts.all}</span>
      </button>
      <button
        type="button"
        class="chip"
        class:active={filter === "attention"}
        class:chip-danger={counts.blocked > 0 && filter !== "attention"}
        onclick={() => (filter = "attention")}
      >
        出番 <span class="mono">{counts.attention}</span>
      </button>
      <button
        type="button"
        class="chip"
        class:active={filter === "running"}
        onclick={() => (filter = "running")}
      >
        稼働 <span class="mono">{counts.running}</span>
      </button>
      <button
        type="button"
        class="chip"
        class:active={filter === "idle"}
        onclick={() => (filter = "idle")}
      >
        待機 <span class="mono">{counts.idle}</span>
      </button>
    </div>

    {#if !compact}
      <div class="sidebar-meta-row">
        <span
          class="sse-indicator mono"
          title={sseLive ? "SSE リアルタイム接続中" : "ポーリング待機"}
        >
          <span
            class="status-dot"
            class:done={sseLive}
            class:idle={!sseLive}
            aria-hidden="true"
          ></span>
          {sseLive ? "接続中" : "待機"} · {overview.agents.length}
        </span>
        <div
          class="seg-group view-mode-toggle"
          role="group"
          aria-label="一覧の並び方"
        >
          <button
            type="button"
            class="seg"
            class:active={groupMode === "workspace"}
            onclick={() => (groupMode = "workspace")}
          >
            WS別
          </button>
          <button
            type="button"
            class="seg"
            class:active={groupMode === "priority"}
            onclick={() => (groupMode = "priority")}
          >
            優先順
          </button>
        </div>
      </div>
    {/if}
  </div>

  <div class="pane-list-scroll" role="list" aria-label="pane 一覧">
    {#if filtered.length === 0}
      <p class="list-empty">該当する pane はありません。</p>
    {:else if groupMode === "workspace" && !compact}
      {#each workspaceGroups as group (group.heading.id)}
        <section
          class="ws-section"
          aria-label={group.heading.label || group.heading.id}
        >
          <div class="section-label-row">
            <span class="section-label">
              {group.heading.label || group.heading.id}
              <span class="mono section-count">{group.members.length}</span>
            </span>
            {#if onmanageworkspace}
              <button
                type="button"
                class="ws-manage-btn"
                aria-label={`${group.heading.label || group.heading.id} を管理`}
                onclick={() => onmanageworkspace(group.heading)}
              >
                <Icon name="settings" />
              </button>
            {/if}
          </div>
          <div class="pane-stack">
            {#each group.members as agent (agent.pane_id)}
              <div role="listitem">
                {@render paneRow(agent, false)}
              </div>
            {/each}
          </div>
        </section>
      {/each}
    {:else}
      {#if blockedList.length > 0}
        <section class="priority-section" aria-label="承認待ち">
          <div class="section-label-row danger">
            <span class="section-label">
              <span class="status-dot danger" aria-hidden="true"></span>
              承認待ち
            </span>
            <span class="mono section-count">{blockedList.length}</span>
          </div>
          <div class="pane-stack">
            {#each blockedList as agent (agent.pane_id)}
              <div role="listitem">{@render paneRow(agent, true)}</div>
            {/each}
          </div>
        </section>
      {/if}

      {#if activeList.length > 0}
        <section class="priority-section" aria-label="稼働中">
          <div class="section-label-row sub">
            <span class="section-label">
              <span class="status-spinner" aria-hidden="true"></span>
              稼働中（子 / 実行中）
            </span>
            <span class="mono section-count">{activeList.length}</span>
          </div>
          <div class="pane-stack">
            {#each activeList as agent (agent.pane_id)}
              <div role="listitem">{@render paneRow(agent, true)}</div>
            {/each}
          </div>
        </section>
      {/if}

      {#if doneList.length > 0}
        <section class="priority-section" aria-label="完了">
          <div class="section-label-row done">
            <span class="section-label">
              <span class="status-dot done" aria-hidden="true"></span>
              完了・人間の出番
            </span>
            <span class="mono section-count">{doneList.length}</span>
          </div>
          <div class="pane-stack">
            {#each doneList as agent (agent.pane_id)}
              <div role="listitem">{@render paneRow(agent, true)}</div>
            {/each}
          </div>
        </section>
      {/if}

      {#if idleList.length > 0}
        <section class="priority-section" aria-label="待機中">
          {#if compact && hasNonIdle && filter !== "idle"}
            <button
              type="button"
              class="idle-collapse-btn"
              aria-expanded={idleExpanded}
              onclick={() => (idleExpanded = !idleExpanded)}
            >
              <span>
                <Icon name={idleExpanded ? "chevron-down" : "chevron-right"} />
                待機中（<span class="mono">{idleList.length}</span>件）
              </span>
              <span class="idle-names">
                {idleList
                  .slice(0, 3)
                  .map((a) => a.name)
                  .join(", ")}{idleList.length > 3 ? " 他" : ""}
              </span>
            </button>
          {:else}
            <div class="section-label-row">
              <span class="section-label">待機中</span>
              <span class="mono section-count">{idleList.length}</span>
            </div>
          {/if}
          {#if showIdleItems}
            <div class="pane-stack">
              {#each idleList as agent (agent.pane_id)}
                <div role="listitem">{@render paneRow(agent, true)}</div>
              {/each}
            </div>
          {/if}
        </section>
      {/if}
    {/if}
  </div>
</div>

<style>
  .pane-list-shell {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
  }
  .filter-bar {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }
  .filter-chips {
    display: flex;
    gap: var(--sp-1);
    overflow-x: auto;
    scrollbar-width: none;
    width: 100%;
  }
  .filter-chips::-webkit-scrollbar {
    display: none;
  }
  .sidebar-meta-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  .sse-indicator {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--fs-caption);
    color: var(--muted);
    white-space: nowrap;
  }
  .pane-list-scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
  }
  .pane-list-shell:not(.compact) .pane-list-scroll {
    padding: 0 0 var(--sp-3);
    gap: var(--sp-2);
  }
  .pane-list-shell.compact .pane-list-scroll {
    padding: var(--sp-3);
    gap: var(--sp-4);
  }
  .ws-section,
  .priority-section {
    display: flex;
    flex-direction: column;
  }
  .pane-list-shell.compact .priority-section {
    gap: var(--sp-2);
  }
  .section-label-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    font-size: var(--fs-caption);
    font-weight: 600;
    line-height: 1.4;
    color: var(--muted);
  }
  .pane-list-shell:not(.compact) .section-label-row {
    padding: var(--sp-2) var(--sp-3);
    border-bottom: 1px solid var(--border-subtle);
  }
  .pane-list-shell.compact .section-label-row {
    padding: 0 var(--sp-1);
  }
  .section-label-row.danger {
    color: var(--danger);
  }
  .section-label-row.sub {
    color: var(--primary);
  }
  .section-label-row.done {
    color: var(--success);
  }
  .section-label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .section-count {
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .ws-manage-btn {
    display: inline-flex;
    width: 28px;
    height: 28px;
    align-items: center;
    justify-content: center;
    border: 0;
    border-radius: var(--radius-sm);
    color: var(--muted);
    background: transparent;
    cursor: pointer;
    flex-shrink: 0;
  }
  .ws-manage-btn:hover {
    color: var(--on-surface);
    background: var(--hover);
  }
  .ws-manage-btn:active {
    background: var(--active);
  }
  .pane-stack {
    display: flex;
    flex-direction: column;
  }
  .pane-list-shell.compact .pane-stack {
    gap: var(--sp-2);
  }

  /* Desktop: Herdr-inspired 1px border-subtle divider list */
  .pane-list-shell:not(.compact) .pane-item {
    border-bottom: 1px solid var(--border-subtle);
    border-left: 3px solid transparent;
    background: transparent;
  }
  .pane-list-shell:not(.compact) .pane-item.selected {
    background: var(--surface-raised);
    border-left-color: var(--primary);
  }
  .pane-list-shell:not(.compact) .pane-item.blocked {
    background: var(--danger-subtle);
    border-left-color: var(--danger);
  }

  /* Mobile: single-column card list */
  .pane-list-shell.compact .pane-item {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    overflow: hidden;
  }
  .pane-list-shell.compact .pane-item.selected {
    border-color: var(--primary);
    border-left: 3px solid var(--primary);
  }
  .pane-list-shell.compact .pane-item.blocked {
    border-color: var(--danger);
    border-left: 3px solid var(--danger);
    background: var(--danger-subtle);
  }

  .pane-row-btn {
    display: flex;
    width: 100%;
    min-height: 44px;
    flex-direction: column;
    gap: var(--sp-1);
    padding: 10px var(--sp-3);
    border: 0;
    color: var(--on-surface);
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  .pane-row-btn:hover {
    background: var(--hover);
  }
  .pane-row-btn:active {
    background: var(--active);
  }
  .pane-row-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    width: 100%;
  }
  .pane-name-wrap {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    flex: 1;
  }
  .pane-name {
    font-size: var(--fs-label);
    font-weight: 500;
    line-height: 1.3;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pane-item.selected .pane-name {
    font-weight: 600;
  }
  .pane-ws {
    font-size: var(--fs-caption);
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex-shrink: 1;
  }
  .pane-meta-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    padding-left: 16px;
  }
  .status-tag {
    font-size: var(--fs-caption);
    font-weight: 500;
    line-height: 1.4;
    white-space: nowrap;
    flex-shrink: 0;
  }
  .status-tag.danger {
    color: var(--danger);
  }
  .status-tag.sub {
    color: var(--primary);
  }
  .status-tag.work {
    color: var(--warning);
  }
  .status-tag.done {
    color: var(--success);
  }
  .status-tag.idle {
    color: var(--muted);
  }
  .pane-preview {
    padding-left: 16px;
    font-size: var(--fs-caption);
    line-height: 1.4;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    width: 100%;
  }
  .pane-preview.danger {
    color: var(--danger);
    font-family: var(--mono);
  }
  .blocked-actions {
    display: flex;
    gap: var(--sp-2);
    padding: 0 var(--sp-3) 10px;
  }
  .blocked-actions .btn {
    flex: 1;
  }
  .idle-collapse-btn {
    display: flex;
    width: 100%;
    min-height: 44px;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    color: var(--muted);
    font-size: var(--fs-label);
    font-weight: 500;
    cursor: pointer;
  }
  .idle-collapse-btn:hover {
    background-image: linear-gradient(var(--hover), var(--hover));
    color: var(--on-surface);
  }
  .idle-collapse-btn > span:first-child {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
  .idle-names {
    font-size: var(--fs-caption);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .list-empty {
    margin: var(--sp-5) var(--sp-3);
    text-align: center;
    font-size: var(--fs-body-sm);
    color: var(--muted);
  }
</style>
