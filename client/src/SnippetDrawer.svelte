<script lang="ts">
  import { untrack } from "svelte";
  import {
    createSnippet,
    deleteSnippet,
    errorReason,
    updateSnippet,
    type Agent,
    type Overview,
    type Snippet,
    type TaskSummaryResponse,
  } from "./api";
  import {
    extractVariables,
    interpolateSnippet,
    variableSuggestions,
  } from "./cockpit";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";

  let {
    snippets,
    selectedAgent = null,
    overview,
    tasksSummary = null,
    initialMode = "pick",
    sheet = false,
    onclose,
    oninsert,
    onsend,
    onchanged,
  }: {
    snippets: Snippet[];
    selectedAgent?: Agent | null;
    overview: Overview;
    tasksSummary?: TaskSummaryResponse | null;
    initialMode?: "pick" | "manage";
    sheet?: boolean;
    onclose: () => void;
    oninsert?: (text: string) => void;
    onsend?: (text: string) => void;
    onchanged: () => Promise<void> | void;
  } = $props();

  let mode = $state<"pick" | "manage">(untrack(() => initialMode));
  let selectedId = $state<string>(untrack(() => snippets[0]?.id ?? ""));
  let categoryFilter = $state<string>("all");
  let values = $state<Record<string, string>>({});

  // Management form state.
  let editingId = $state<string | null>(null);
  let formTitle = $state("");
  let formCategory = $state("");
  let formBody = $state("");
  let formOrder = $state(0);
  let busy = $state(false);
  let failure = $state("");

  const categories = $derived([
    ...new Set(snippets.map((s) => s.category).filter(Boolean)),
  ]);
  const visibleSnippets = $derived(
    categoryFilter === "all"
      ? snippets
      : snippets.filter((s) => s.category === categoryFilter),
  );
  const chosen = $derived(
    visibleSnippets.find((s) => s.id === selectedId) ??
      visibleSnippets[0] ??
      null,
  );
  const vars = $derived(chosen ? extractVariables(chosen.body) : []);
  const preview = $derived(
    chosen ? interpolateSnippet(chosen.body, values) : "",
  );
  const projectNames = $derived(
    (tasksSummary?.projects ?? []).map((p) => p.name),
  );
  const tagNames = $derived((tasksSummary?.tags ?? []).map((t) => t.name));

  // Pre-fill default variable values when the chosen snippet or agent changes.
  $effect(() => {
    if (!chosen) return;
    const next = { ...values };
    let changed = false;
    for (const v of extractVariables(chosen.body)) {
      if (!next[v]) {
        const list = variableSuggestions(
          v,
          selectedAgent,
          overview,
          projectNames,
          tagNames,
        );
        if (list[0]) {
          next[v] = list[0];
          changed = true;
        }
      }
    }
    if (changed) values = next;
  });

  function startCreate() {
    editingId = "";
    formTitle = "";
    formCategory = "タスク";
    formBody = "";
    formOrder = (snippets.length + 1) * 10;
    failure = "";
  }

  function startEdit(snippet: Snippet) {
    editingId = snippet.id;
    formTitle = snippet.title;
    formCategory = snippet.category;
    formBody = snippet.body;
    formOrder = snippet.order;
    failure = "";
  }

  async function saveSnippet(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !formTitle.trim() || !formBody.trim()) return;
    busy = true;
    failure = "";
    try {
      const payload = {
        title: formTitle.trim(),
        body: formBody,
        category: formCategory.trim(),
        order: Number(formOrder) || 0,
      };
      if (editingId) {
        await updateSnippet(editingId, payload);
      } else {
        const created = await createSnippet(payload);
        selectedId = created.id;
      }
      editingId = null;
      await onchanged();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      busy = false;
    }
  }

  async function removeSnippet(id: string) {
    if (busy) return;
    busy = true;
    failure = "";
    try {
      await deleteSnippet(id);
      if (editingId === id) editingId = null;
      await onchanged();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      busy = false;
    }
  }
</script>

<Modal
  title={mode === "pick" ? "スニペットから投入" : "スニペット管理"}
  wide={!sheet}
  {sheet}
  {onclose}
>
  <div class="drawer-top">
    <div class="tabs" role="tablist" aria-label="スニペット表示切替">
      {#if oninsert || onsend}
        <button
          type="button"
          class="tab"
          role="tab"
          aria-selected={mode === "pick"}
          onclick={() => (mode = "pick")}
        >
          投入
        </button>
      {/if}
      <button
        type="button"
        class="tab"
        role="tab"
        aria-selected={mode === "manage"}
        onclick={() => (mode = "manage")}
      >
        管理 ({snippets.length})
      </button>
    </div>
    {#if mode === "manage" && editingId === null}
      <button type="button" class="btn sm primary" onclick={startCreate}>
        <Icon name="plus" /> 新規作成
      </button>
    {/if}
  </div>

  {#if mode === "pick"}
    {#if categories.length > 1}
      <div class="cat-chips" role="group" aria-label="カテゴリ絞込">
        <button
          type="button"
          class="chip"
          class:active={categoryFilter === "all"}
          onclick={() => (categoryFilter = "all")}
        >
          すべて
        </button>
        {#each categories as cat (cat)}
          <button
            type="button"
            class="chip"
            class:active={categoryFilter === cat}
            onclick={() => (categoryFilter = cat)}
          >
            {cat}
          </button>
        {/each}
      </div>
    {/if}

    <div class="snippet-list" role="listbox" aria-label="スニペット一覧">
      {#each visibleSnippets as snippet (snippet.id)}
        <button
          type="button"
          class="snippet-card"
          class:selected={chosen?.id === snippet.id}
          role="option"
          aria-selected={chosen?.id === snippet.id}
          onclick={() => (selectedId = snippet.id)}
        >
          <div class="snippet-card-top">
            <strong>{snippet.title}</strong>
            {#if snippet.category}
              <span class="pill pill-muted">{snippet.category}</span>
            {/if}
          </div>
          <span class="snippet-card-body">{snippet.body}</span>
        </button>
      {:else}
        <p class="empty-note">
          スニペットがありません。「管理」から追加できます。
        </p>
      {/each}
    </div>

    {#if chosen}
      {#if vars.length > 0}
        <div class="vars-section">
          {#each vars as varName (varName)}
            {@const suggestions = variableSuggestions(
              varName,
              selectedAgent,
              overview,
              projectNames,
              tagNames,
            )}
            <div class="var-block">
              <label class="var-label" for={`snip-var-${varName}`}>
                差し込み変数 <code class="mono">{`{{${varName}}}`}</code>
              </label>
              {#if suggestions.length > 0}
                <div class="var-chips">
                  {#each suggestions as item (item)}
                    <button
                      type="button"
                      class="vchip"
                      class:active={values[varName] === item}
                      onclick={() => (values = { ...values, [varName]: item })}
                    >
                      {item}
                    </button>
                  {/each}
                </div>
              {/if}
              <input
                id={`snip-var-${varName}`}
                class="var-input"
                type="text"
                value={values[varName] ?? ""}
                oninput={(e) =>
                  (values = {
                    ...values,
                    [varName]: (e.currentTarget as HTMLInputElement).value,
                  })}
                placeholder={`${varName} を入力…`}
              />
            </div>
          {/each}
        </div>
      {/if}

      <div class="preview-box" aria-label="展開プレビュー">
        <span class="preview-label">展開プレビュー</span>
        <p>{preview}</p>
      </div>

      <div class="picker-actions">
        {#if oninsert}
          <button
            type="button"
            class="btn"
            onclick={() => {
              oninsert(preview);
              onclose();
            }}
          >
            入力欄へ挿入
          </button>
        {/if}
        {#if onsend}
          <button
            type="button"
            class="btn primary"
            onclick={() => {
              onsend(preview);
              onclose();
            }}
          >
            このまま送信
          </button>
        {/if}
      </div>
    {/if}
  {:else}
    {#if editingId !== null}
      <form class="manage-form" onsubmit={saveSnippet}>
        <label class="field">
          <span>タイトル</span>
          <input
            bind:value={formTitle}
            data-autofocus
            required
            placeholder="例: リポジトリ全タスク完走"
          />
        </label>
        <div class="field-row">
          <label class="field">
            <span>カテゴリ</span>
            <input bind:value={formCategory} placeholder="タスク / レビュー" />
          </label>
          <label class="field narrow">
            <span>表示順</span>
            <input type="number" bind:value={formOrder} />
          </label>
        </div>
        <label class="field">
          <span>本文（<code>{`{{repo}}`}</code> などの変数を使えます）</span>
          <textarea
            rows="4"
            bind:value={formBody}
            required
            placeholder={"{{repo}} のタスクを全て片付けてください。"}
          ></textarea>
        </label>
        {#if extractVariables(formBody).length > 0}
          <p class="detected-vars mono">
            検出変数: {extractVariables(formBody)
              .map((v) => `{{${v}}}`)
              .join(", ")}
          </p>
        {/if}
        {#if failure}
          <p class="manage-failure" role="alert">{failure}</p>
        {/if}
        <div class="form-actions">
          <button
            type="button"
            class="btn"
            disabled={busy}
            onclick={() => (editingId = null)}
          >
            戻る
          </button>
          <button
            type="submit"
            class="btn primary"
            disabled={busy || !formTitle.trim() || !formBody.trim()}
          >
            {busy ? "保存中…" : "保存"}
          </button>
        </div>
      </form>
    {:else}
      {#if failure}
        <p class="manage-failure" role="alert">{failure}</p>
      {/if}
      <ul class="manage-list">
        {#each snippets as snippet (snippet.id)}
          <li class="manage-row">
            <div class="manage-row-info">
              <strong>{snippet.title}</strong>
              <span class="manage-row-sub">{snippet.body}</span>
            </div>
            <div class="manage-row-actions">
              <button
                type="button"
                class="icon-btn-sm"
                aria-label={`${snippet.title} を編集`}
                onclick={() => startEdit(snippet)}
              >
                <Icon name="edit" />
              </button>
              <button
                type="button"
                class="icon-btn-sm danger"
                aria-label={`${snippet.title} を削除`}
                disabled={busy}
                onclick={() => removeSnippet(snippet.id)}
              >
                <Icon name="trash" />
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</Modal>

<style>
  .drawer-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    margin-bottom: var(--sp-3);
    border-bottom: 1px solid var(--border-subtle);
  }
  .cat-chips {
    display: flex;
    gap: 6px;
    overflow-x: auto;
    margin-bottom: var(--sp-2);
    padding-bottom: 2px;
  }
  .snippet-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 210px;
    overflow-y: auto;
    margin-bottom: var(--sp-3);
  }
  .snippet-card {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: var(--sp-2) 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-md);
    background-color: var(--surface);
    color: var(--on-surface);
    text-align: left;
    cursor: pointer;
  }
  .snippet-card:hover {
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .snippet-card.selected {
    border-color: var(--primary);
    background-color: var(--surface);
    background-image: linear-gradient(
      var(--primary-subtle),
      var(--primary-subtle)
    );
  }
  .snippet-card-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    font-size: var(--fs-label);
  }
  .snippet-card-top strong {
    font-weight: 500;
  }
  .snippet-card-body {
    font-size: var(--fs-caption);
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .vars-section {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    margin-bottom: var(--sp-3);
  }
  .var-block {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .var-label {
    font-size: var(--fs-caption);
    font-weight: 500;
    color: var(--muted);
  }
  .var-label code {
    color: var(--primary);
  }
  .var-chips {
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
    font-weight: 500;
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
  .var-input {
    min-height: 36px;
    padding: 0 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
    color: var(--on-surface);
    font-size: var(--fs-body);
  }
  .preview-box {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--surface-sunken);
    margin-bottom: var(--sp-3);
  }
  .preview-label {
    font-size: var(--fs-caption);
    font-weight: 500;
    color: var(--muted);
  }
  .preview-box p {
    margin: 0;
    font-size: var(--fs-body-sm);
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .picker-actions {
    display: flex;
    gap: var(--sp-2);
    justify-content: flex-end;
  }
  .picker-actions .btn {
    flex: 1;
    min-height: 40px;
  }
  .field-row {
    display: grid;
    grid-template-columns: 1fr 96px;
    gap: var(--sp-2);
  }
  .detected-vars {
    margin: 0;
    font-size: var(--fs-caption);
    color: var(--primary);
  }
  .manage-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .manage-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-2) 10px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
  .manage-row-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .manage-row-info strong {
    font-size: var(--fs-label);
    font-weight: 500;
  }
  .manage-row-sub {
    font-size: var(--fs-caption);
    color: var(--muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .manage-row-actions {
    display: flex;
    gap: var(--sp-1);
    flex-shrink: 0;
  }
  .empty-note {
    margin: var(--sp-2) 0;
    font-size: var(--fs-body-sm);
    color: var(--muted);
  }
</style>
