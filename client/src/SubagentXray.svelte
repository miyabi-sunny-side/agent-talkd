<script lang="ts">
  import { onMount } from "svelte";
  import type { SubagentSummary } from "./api";
  import { formatElapsed } from "./cockpit";
  import Icon from "./Icon.svelte";

  let { subagents }: { subagents: SubagentSummary[] } = $props();

  // Track explicitly toggled conversation IDs; running cards default open, completed default collapsed.
  let toggled = $state<Record<string, boolean>>({});
  let nowTick = $state(Date.now());

  const running = $derived(subagents.filter((s) => s.status === "running"));
  const finished = $derived(subagents.filter((s) => s.status !== "running"));

  function isExpanded(item: SubagentSummary): boolean {
    const explicit = toggled[item.conversation_id];
    if (explicit !== undefined) return explicit;
    return item.status === "running";
  }

  function toggleCard(id: string, current: boolean) {
    toggled = { ...toggled, [id]: !current };
  }

  function liveElapsed(item: SubagentSummary): string {
    if (item.status === "running" && item.started_at) {
      const startedMs = Date.parse(item.started_at);
      if (!Number.isNaN(startedMs)) {
        return formatElapsed(
          Math.max(0, Math.floor((nowTick - startedMs) / 1000)),
        );
      }
    }
    return formatElapsed(item.elapsed_secs);
  }

  function subStatusLabel(status: string): string {
    if (status === "running") return "稼働中";
    if (status === "done") return "完了";
    if (status === "error") return "エラー";
    return status;
  }

  onMount(() => {
    const interval = setInterval(() => {
      if (running.length > 0) nowTick = Date.now();
    }, 1000);
    return () => clearInterval(interval);
  });
</script>

{#if subagents.length > 0}
  <section class="xray-region" aria-label="サブエージェント稼働状況">
    <div class="xray-summary-bar">
      <span class="xray-title">
        {#if running.length > 0}
          <span class="status-spinner" aria-hidden="true"></span>
        {:else}
          <span class="status-dot done" aria-hidden="true"></span>
        {/if}
        サブエージェント
      </span>
      <span class="mono xray-counts">
        {#if running.length > 0}
          稼働 {running.length} / 計 {subagents.length}
        {:else}
          全 {subagents.length} 件完了
        {/if}
      </span>
    </div>

    <div class="xray-list">
      {#each [...running, ...finished] as item (item.conversation_id)}
        {@const open = isExpanded(item)}
        {@const elapsed = liveElapsed(item)}
        <article
          class="xray-card"
          class:running={item.status === "running"}
          class:error={item.status === "error"}
        >
          <button
            type="button"
            class="xray-head"
            aria-expanded={open}
            onclick={() => toggleCard(item.conversation_id, open)}
          >
            <span class="xray-head-left">
              {#if item.status === "running"}
                <span class="status-spinner" aria-hidden="true"></span>
              {:else}
                <span
                  class="status-dot"
                  class:done={item.status === "done"}
                  class:danger={item.status === "error"}
                  aria-hidden="true"
                ></span>
              {/if}
              <strong class="xray-role">{item.role || "Subagent"}</strong>
              <span
                class="pill"
                class:pill-sub={item.status === "running"}
                class:pill-done={item.status === "done"}
                class:pill-danger={item.status === "error"}
              >
                {subStatusLabel(item.status)}
              </span>
            </span>
            <span class="xray-head-right">
              {#if item.latest_step != null}
                <span class="mono xray-meta">Step {item.latest_step}</span>
              {/if}
              {#if elapsed}
                <span class="mono xray-meta">{elapsed}</span>
              {/if}
              <Icon name={open ? "chevron-down" : "chevron-right"} />
            </span>
          </button>

          {#if open}
            <div class="xray-body">
              {#if item.latest_tool}
                <div class="xray-tool mono">
                  <span class="xray-tool-label">実行中/直近ツール</span>
                  <code>{item.latest_tool}</code>
                </div>
              {/if}
              {#if item.summary}
                <p class="xray-text">{item.summary}</p>
              {:else if item.prompt}
                <p class="xray-text">{item.prompt}</p>
              {/if}
            </div>
          {:else if item.latest_tool || item.summary}
            <p class="xray-collapsed-line">
              {item.summary || item.latest_tool}
            </p>
          {/if}
        </article>
      {/each}
    </div>
  </section>
{/if}

<style>
  .xray-region {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    margin-bottom: var(--sp-3);
  }
  .xray-summary-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    font-size: var(--fs-caption);
    font-weight: 600;
    color: var(--muted);
  }
  .xray-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .xray-counts {
    font-size: var(--fs-caption);
  }
  .xray-list {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .xray-card {
    border: 1px solid var(--border-subtle);
    border-left: 3px solid var(--success);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    overflow: hidden;
  }
  .xray-card.running {
    border-left-color: var(--primary);
  }
  .xray-card.error {
    border-color: var(--danger);
    border-left-color: var(--danger);
    background: var(--danger-subtle);
  }
  .xray-head {
    display: flex;
    width: 100%;
    min-height: 40px;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    border: 0;
    color: var(--on-surface);
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  .xray-head:hover {
    background: var(--hover);
  }
  .xray-head:active {
    background: var(--active);
  }
  .xray-head-left {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    flex-wrap: wrap;
  }
  .xray-role {
    font-size: var(--fs-label);
    font-weight: 500;
  }
  .xray-head-right {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--muted);
    flex-shrink: 0;
  }
  .xray-meta {
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .xray-body {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: 0 var(--sp-3) 10px;
  }
  .xray-tool {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2) 10px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    color: var(--on-surface);
    font-size: var(--fs-caption);
    overflow-x: auto;
  }
  .xray-tool-label {
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .xray-tool code {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .xray-text {
    margin: 0;
    font-size: var(--fs-body-sm);
    line-height: 1.5;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .xray-collapsed-line {
    margin: 0;
    padding: 0 var(--sp-3) var(--sp-2);
    font-size: var(--fs-caption);
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
