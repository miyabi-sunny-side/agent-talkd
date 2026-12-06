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
        <span
          class="status-dot"
          class:sub={running.length > 0}
          class:done={running.length === 0}
        ></span>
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
              <span
                class="status-dot"
                class:sub={item.status === "running"}
                class:done={item.status === "done"}
                class:danger={item.status === "error"}
              ></span>
              <strong class="xray-role">↳ {item.role || "Subagent"}</strong>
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
    gap: 8px;
    margin-bottom: 12px;
  }
  .xray-summary-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 11px;
    font-weight: 700;
    color: var(--muted);
    letter-spacing: 0.04em;
  }
  .xray-title {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .xray-counts {
    font-size: 11px;
  }
  .xray-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .xray-card {
    border: 1px solid var(--border);
    border-left: 3px solid var(--done);
    border-radius: 9px;
    background: var(--surface-raised);
    overflow: hidden;
  }
  .xray-card.running {
    border-color: var(--sub-border);
    border-left-color: var(--sub);
    background: var(--sub-surface);
  }
  .xray-card.error {
    border-color: var(--danger-border);
    border-left-color: var(--danger);
    background: var(--danger-subtle);
  }
  .xray-head {
    display: flex;
    width: 100%;
    min-height: 40px;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 12px;
    border: 0;
    color: var(--on-surface);
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  .xray-head:hover {
    background: var(--surface-hover);
  }
  .xray-head-left {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    flex-wrap: wrap;
  }
  .xray-role {
    font-size: 13px;
    font-weight: 700;
  }
  .xray-card.running .xray-role {
    color: var(--sub);
  }
  .xray-head-right {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    color: var(--muted);
    flex-shrink: 0;
  }
  .xray-meta {
    font-size: 11px;
    color: var(--muted);
  }
  .xray-card.running .xray-meta {
    color: var(--sub);
  }
  .xray-body {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 0 12px 10px;
  }
  .xray-tool {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 7px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--terminal-bg);
    color: var(--terminal-fg);
    font-size: 11.5px;
    overflow-x: auto;
  }
  .xray-tool-label {
    font-size: 10px;
    color: #9ba8b8;
  }
  .xray-tool code {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .xray-text {
    margin: 0;
    font-size: 12.5px;
    line-height: 1.5;
    color: var(--on-surface-sub);
    overflow-wrap: anywhere;
  }
  .xray-collapsed-line {
    margin: 0;
    padding: 0 12px 8px;
    font-size: 12px;
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
