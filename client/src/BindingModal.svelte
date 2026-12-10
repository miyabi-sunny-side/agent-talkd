<script lang="ts">
  import { onMount, untrack } from "svelte";
  import {
    deleteBinding,
    errorReason,
    fetchTasksSummary,
    putBinding,
    type Agent,
    type TaskBrief,
    type TaskSummaryResponse,
  } from "./api";
  import Modal from "./Modal.svelte";

  let {
    agent,
    onclose,
    onchanged,
    oninsert,
  }: {
    agent: Agent;
    onclose: () => void;
    onchanged: () => Promise<void> | void;
    oninsert?: (text: string) => void;
  } = $props();

  let targetMode = $state<"name" | "pane">(
    untrack(() =>
      agent.tasks?.target === agent.pane_id || !agent.name ? "pane" : "name",
    ),
  );
  let project = $state(untrack(() => agent.tasks?.project ?? ""));
  let tag = $state(untrack(() => agent.tasks?.tag ?? ""));
  let summary = $state<TaskSummaryResponse | null>(null);
  let loading = $state(true);
  let busy = $state(false);
  let failure = $state("");

  const effectiveTarget = $derived(
    targetMode === "name" && agent.name ? agent.name : agent.pane_id,
  );
  const readyTasks = $derived<TaskBrief[]>(agent.tasks?.ready_tasks ?? []);

  onMount(async () => {
    try {
      summary = await fetchTasksSummary();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      loading = false;
    }
  });

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (busy || (!project.trim() && !tag.trim())) return;
    busy = true;
    failure = "";
    try {
      await putBinding(
        effectiveTarget,
        project.trim() || null,
        tag.trim() || null,
      );
      await onchanged();
      onclose();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      busy = false;
    }
  }

  async function unlink() {
    if (busy || !agent.tasks) return;
    busy = true;
    failure = "";
    try {
      await deleteBinding(agent.tasks.target);
      await onchanged();
      onclose();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      busy = false;
    }
  }

  function insertTask(task: TaskBrief) {
    oninsert?.(
      `task-server のタスク ${task.id}（「${task.title}」）を完走してください。`,
    );
    onclose();
  }

  function insertAllBound() {
    const label = [agent.tasks?.project, agent.tasks?.tag]
      .filter(Boolean)
      .join(" / ");
    oninsert?.(`${label || agent.name} のタスクを全て片付けてください。`);
    onclose();
  }
</script>

<Modal title="task-server 紐付け・タスク投入" wide {onclose}>
  {#if readyTasks.length > 0 && oninsert}
    <section class="ready-box" aria-label="実行可能な ready タスク">
      <div class="ready-head">
        <strong
          >ready タスク ({agent.tasks?.ready_count ??
            readyTasks.length}件)</strong
        >
        <button type="button" class="btn sm" onclick={insertAllBound}>
          全タスク完走を投入
        </button>
      </div>
      <ul class="ready-list">
        {#each readyTasks as task (task.id)}
          <li class="ready-row">
            <div class="ready-info">
              <span class="ready-title">{task.title}</span>
              <span class="mono ready-id">{task.id}</span>
            </div>
            <button
              type="button"
              class="btn sm"
              onclick={() => insertTask(task)}
            >
              投入
            </button>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <form class="manage-form" onsubmit={save}>
    <div class="target-toggle">
      <span class="field-label">紐付けキー</span>
      <div class="seg-group">
        {#if agent.name}
          <button
            type="button"
            class="seg"
            class:active={targetMode === "name"}
            onclick={() => (targetMode = "name")}
          >
            名前 ({agent.name})
          </button>
        {/if}
        <button
          type="button"
          class="seg"
          class:active={targetMode === "pane"}
          onclick={() => (targetMode = "pane")}
        >
          この pane 固定
        </button>
      </div>
    </div>

    <label class="field">
      <span>project</span>
      <input
        bind:value={project}
        data-autofocus
        autocomplete="off"
        placeholder="例: sunny-side/agent-talkd"
      />
    </label>
    {#if summary && summary.projects.length > 0}
      <div class="suggest-chips" aria-label="project 候補">
        {#each summary.projects.slice(0, 10) as item (item.name)}
          <button
            type="button"
            class="vchip"
            class:active={project === item.name}
            onclick={() => (project = item.name)}
          >
            {item.name} ({item.ready})
          </button>
        {/each}
      </div>
    {/if}

    <label class="field">
      <span>tag</span>
      <input bind:value={tag} autocomplete="off" placeholder="例: agent-talk" />
    </label>
    {#if summary && summary.tags.length > 0}
      <div class="suggest-chips" aria-label="tag 候補">
        {#each summary.tags.slice(0, 10) as item (item.name)}
          <button
            type="button"
            class="vchip"
            class:active={tag === item.name}
            onclick={() => (tag = item.name)}
          >
            #{item.name} ({item.ready})
          </button>
        {/each}
      </div>
    {/if}

    {#if !loading && summary && !summary.configured}
      <p class="hint-note">
        TASK_SERVER_URL
        が未設定のため件数取得は無効ですが、紐付け設定自体は保存できます。
      </p>
    {:else if !loading && summary && !summary.available}
      <p class="hint-note">
        task-server へ接続できませんでした。手動入力で保存できます。
      </p>
    {/if}

    {#if failure}
      <p class="manage-failure" role="alert">{failure}</p>
    {/if}

    <div class="form-actions">
      {#if agent.tasks}
        <button
          type="button"
          class="btn danger"
          disabled={busy}
          onclick={unlink}
        >
          紐付け解除
        </button>
      {/if}
      <button
        type="submit"
        class="btn primary"
        disabled={busy || (!project.trim() && !tag.trim())}
      >
        {busy ? "保存中…" : "紐付けを保存"}
      </button>
    </div>
  </form>
</Modal>

<style>
  .ready-box {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: 10px var(--sp-3);
    margin-bottom: var(--sp-4);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
  .ready-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    font-size: var(--fs-label);
  }
  .ready-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .ready-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding-top: 6px;
    border-top: 1px solid var(--border-subtle);
  }
  .ready-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .ready-title {
    font-size: var(--fs-body-sm);
    font-weight: 500;
  }
  .ready-id {
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .target-toggle {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  .field-label {
    font-size: var(--fs-caption);
    font-weight: 500;
    color: var(--muted);
  }
  .suggest-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .vchip {
    padding: 4px 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background-color: var(--surface);
    color: var(--on-surface);
    font-family: var(--mono);
    font-size: var(--fs-caption);
    cursor: pointer;
  }
  .vchip:hover {
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .vchip.active {
    background-color: var(--surface);
    background-image: linear-gradient(
      var(--primary-subtle),
      var(--primary-subtle)
    );
    border-color: var(--primary);
    color: var(--primary);
  }
  .hint-note {
    margin: 0;
    font-size: var(--fs-caption);
    color: var(--muted);
  }
</style>
