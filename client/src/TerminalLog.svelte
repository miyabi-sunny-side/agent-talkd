<script lang="ts">
  import { tick, untrack, type Snippet } from "svelte";
  import { fetchTerminal, errorReason } from "./api";
  import {
    displayRows,
    isRule,
    mergeTail,
    pollFrom,
    prependOlder,
    type TerminalLog,
  } from "./terminal";
  let {
    pane,
    terminal,
    session,
    active,
    available,
    connected,
    changed,
    status = $bindable(""),
    behind = $bindable(false),
    children,
  }: {
    pane: string;
    terminal: string;
    session: string;
    active: boolean;
    available: boolean;
    connected: boolean;
    changed: boolean;
    status?: string;
    behind?: boolean;
    children?: Snippet;
  } = $props();
  let log = $state<TerminalLog | null>(null);
  let failure = $state("");
  let paging = $state(false);
  let visible = $state(document.visibilityState === "visible");
  let viewport: HTMLElement;
  let atBottom = true;
  let fetching = false;
  let disposed = false;
  let generation = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const canRead = $derived(
    active && visible && available && connected && !changed,
  );
  $effect(() => {
    status = failure
      ? `端末の出力を更新できません: ${failure}`
      : paging
        ? "前の出力を読み込んでいます…"
        : behind
          ? "新しい出力があります。"
          : "";
  });
  function track() {
    atBottom =
      viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 64;
    if (atBottom) behind = false;
  }
  async function follow(toBottom: boolean) {
    await tick();
    if (!viewport) return;
    if (toBottom) viewport.scrollTop = viewport.scrollHeight;
    track();
  }
  /** Read the latest rows, or splice the changed tail into the log. */
  export async function poll() {
    if (!canRead || fetching) return;
    const id = generation;
    fetching = true;
    try {
      const current = log;
      if (current) {
        const tail = await fetchTerminal(pane, terminal, session, {
          from: pollFrom(current),
        });
        if (id !== generation || log !== current) return;
        const merged = mergeTail(current, tail);
        if (merged) {
          const grew = merged.rows.join("\n") !== current.rows.join("\n");
          const stay = atBottom;
          log = merged;
          if (grew && !stay) behind = true;
          await follow(stay);
          failure = "";
          return;
        }
      }
      const latest = await fetchTerminal(pane, terminal, session);
      if (id !== generation) return;
      log = { start: latest.start, rows: latest.rows, live: latest.live };
      behind = false;
      failure = "";
      await follow(true);
    } catch (error) {
      if (id === generation) failure = errorReason(error);
    } finally {
      if (id === generation) fetching = false;
    }
  }
  /** Return to the newest output. */
  export async function latest() {
    log = null;
    generation++;
    fetching = false;
    await poll();
  }
  async function older() {
    const current = log;
    if (!current || paging || !canRead) return;
    paging = true;
    const id = generation;
    try {
      const page = await fetchTerminal(pane, terminal, session, {
        to: current.start,
      });
      if (id !== generation || log !== current) return;
      const previous = viewport.scrollHeight;
      const merged = prependOlder(current, page);
      if (!merged) return void (await latest());
      log = merged;
      failure = "";
      await tick();
      viewport.scrollTop += viewport.scrollHeight - previous;
    } catch (error) {
      if (id === generation) failure = errorReason(error);
    } finally {
      paging = false;
    }
  }
  function schedule() {
    if (timer) clearTimeout(timer);
    if (disposed) return;
    if (canRead)
      timer = setTimeout(() => {
        void poll().finally(schedule);
      }, 2000);
  }
  $effect(() => {
    disposed = false;
    if (canRead) untrack(() => void poll().finally(schedule));
    return () => {
      disposed = true;
      generation++;
      fetching = false;
      if (timer) clearTimeout(timer);
    };
  });
</script>

<svelte:document
  onvisibilitychange={() => {
    visible = document.visibilityState === "visible";
  }}
/>
<!-- svelte-ignore a11y_no_noninteractive_tabindex (Scrollable output needs keyboard scrolling.) -->
<section
  class="conversation-panel"
  hidden={!active}
  aria-label="会話・報告"
  bind:this={viewport}
  onscroll={track}
  tabindex="0"
>
  {@render children?.()}
  {#if log}
    {#if log.start > 0}<button
        class="btn sm history-page"
        disabled={paging || !canRead}
        onclick={older}>前の出力</button
      >{:else}<p class="conversation-cwd">端末の出力の先頭です。</p>{/if}
    <!-- A ruled row is its own clipped block, so a narrow screen never wraps it. -->
    {@const shown = displayRows(log.rows)}
    <pre
      class="terminal-log"
      data-testid="terminal-log">{#each shown as row, index}{#if isRule(row)}<span
            class="rule">{row}</span
          >{:else}{row}{#if index + 1 < shown.length && !isRule(shown[index + 1]!)}{"\n"}{/if}{/if}{/each}</pre>
  {:else if !failure}<div class="panel-state" aria-busy="true">
      <span class="spinner" aria-hidden="true"></span>
      <p>端末の出力を読み込んでいます</p>
    </div>{/if}
</section>
