<script lang="ts">
  import { onMount, untrack } from "svelte";
  import {
    createPreset,
    deletePreset,
    errorReason,
    fetchKinds,
    startAgent,
    updatePreset,
    type Agent,
    type LaunchPreset,
    type Overview,
    type Placement,
  } from "./api";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";

  let {
    overview,
    presets = [],
    beside,
    onclose,
    onopen,
    onpresetschanged,
  }: {
    overview: Overview;
    presets?: LaunchPreset[];
    beside: Agent | null;
    onclose: () => void;
    onopen: (pane: string, started: boolean) => void;
    onpresetschanged?: () => Promise<void> | void;
  } = $props();

  const OTHER = "";
  let tab = $state<"launch" | "presets">("launch");
  let selectedPresetId = $state<string>(untrack(() => presets[0]?.id ?? ""));
  let kinds = $state<string[]>([]);
  let kind = $state("agy");
  let otherKind = $state("");
  let argsText = $state("");
  let cwd = $state(untrack(() => beside?.cwd || overview.agents[0]?.cwd || ""));
  let where = $state(untrack(() => (beside ? "split:right" : "workspace")));
  let name = $state("");
  let starting = $state(false);
  let failure = $state("");
  let notStarted = $state<{ pane: string; message: string } | null>(null);

  // Preset CRUD state.
  let editingPresetId = $state<string | null>(null);
  let pName = $state("");
  let pKind = $state("agy");
  let pArgs = $state("");
  let pCwd = $state("");
  let pOrder = $state(10);
  let pBusy = $state(false);

  const directories = $derived([
    ...new Set(overview.agents.map((a) => a.cwd).filter(Boolean)),
  ]);
  const selectedPreset = $derived(
    presets.find((p) => p.id === selectedPresetId) ?? null,
  );
  const chosenKind = $derived(
    selectedPreset
      ? selectedPreset.kind
      : kind === OTHER
        ? otherKind.trim()
        : kind,
  );

  function selectPreset(preset: LaunchPreset | null) {
    if (!preset) {
      selectedPresetId = "";
      return;
    }
    selectedPresetId = preset.id;
    kind = preset.kind;
    argsText = preset.args.join(" ");
    if (!beside && preset.cwd) cwd = preset.cwd;
  }

  onMount(async () => {
    if (presets[0]) {
      selectPreset(presets[0]);
    }
    try {
      kinds = await fetchKinds();
      if (!selectedPreset && !kinds.includes(kind)) kind = kinds[0] ?? OTHER;
    } catch (error) {
      if (!selectedPreset) {
        failure = `CLI の種類を読めません: ${errorReason(error)}。名前で指定できます。`;
        kind = OTHER;
      }
    }
  });

  function placement(): Placement {
    if (where === "workspace") return { kind: "workspace" };
    const [mode, value] = where.split(":") as [string, string];
    if (mode === "split" && beside) {
      return {
        kind: "split",
        pane_id: beside.pane_id,
        direction: value === "down" ? "down" : "right",
      };
    }
    return { kind: "tab", workspace_id: value };
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (starting || !chosenKind || !cwd.trim()) return;
    starting = true;
    failure = "";
    notStarted = null;
    try {
      const parsedArgs = argsText.trim().split(/\s+/).filter(Boolean);
      const launch = await startAgent({
        placement: placement(),
        preset_id: selectedPreset ? selectedPreset.id : null,
        cwd: cwd.trim(),
        kind: chosenKind,
        args: parsedArgs,
        name: name.trim() || null,
      });
      if (launch.started) onopen(launch.pane_id, true);
      else
        notStarted = {
          pane: launch.pane_id,
          message: launch.message ?? "",
        };
    } catch (error) {
      failure = errorReason(error);
    } finally {
      starting = false;
    }
  }

  function startNewPreset() {
    editingPresetId = "";
    pName = "";
    pKind = "agy";
    pArgs = "";
    pCwd = cwd || "";
    pOrder = (presets.length + 1) * 10;
    failure = "";
  }

  function startEditPreset(preset: LaunchPreset) {
    editingPresetId = preset.id;
    pName = preset.name;
    pKind = preset.kind;
    pArgs = preset.args.join(" ");
    pCwd = preset.cwd ?? "";
    pOrder = preset.order;
    failure = "";
  }

  async function savePresetForm(event: SubmitEvent) {
    event.preventDefault();
    if (pBusy || !pName.trim() || !pKind.trim()) return;
    pBusy = true;
    failure = "";
    try {
      const payload = {
        name: pName.trim(),
        kind: pKind.trim(),
        args: pArgs.trim().split(/\s+/).filter(Boolean),
        cwd: pCwd.trim() || null,
        order: Number(pOrder) || 0,
      };
      if (editingPresetId) {
        await updatePreset(editingPresetId, payload);
      } else {
        const created = await createPreset(payload);
        selectedPresetId = created.id;
      }
      editingPresetId = null;
      await onpresetschanged?.();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      pBusy = false;
    }
  }

  async function removePreset(id: string) {
    if (pBusy) return;
    pBusy = true;
    failure = "";
    try {
      await deletePreset(id);
      if (selectedPresetId === id) selectedPresetId = "";
      await onpresetschanged?.();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      pBusy = false;
    }
  }
</script>

<Modal title="新しい agent を起動" wide {onclose}>
  <div class="start-tabs">
    <div class="seg-group" role="tablist" aria-label="起動タブ">
      <button
        type="button"
        class="seg"
        class:active={tab === "launch"}
        role="tab"
        aria-selected={tab === "launch"}
        onclick={() => (tab = "launch")}
      >
        起動
      </button>
      <button
        type="button"
        class="seg"
        class:active={tab === "presets"}
        role="tab"
        aria-selected={tab === "presets"}
        onclick={() => (tab = "presets")}
      >
        プリセット管理 ({presets.length})
      </button>
    </div>
    {#if tab === "presets" && editingPresetId === null}
      <button type="button" class="btn sm primary" onclick={startNewPreset}>
        <Icon name="plus" /> プリセット追加
      </button>
    {/if}
  </div>

  {#if tab === "launch"}
    {#if presets.length > 0}
      <div class="preset-grid" role="group" aria-label="起動プリセット">
        {#each presets as preset (preset.id)}
          <button
            type="button"
            class="preset-card"
            class:selected={selectedPresetId === preset.id}
            onclick={() => selectPreset(preset)}
          >
            <div class="preset-top">
              <strong>{preset.name}</strong>
              <span class="pill pill-muted mono">{preset.kind}</span>
            </div>
            {#if preset.args.length > 0}
              <code class="preset-args">{preset.args.join(" ")}</code>
            {/if}
          </button>
        {/each}
        <button
          type="button"
          class="preset-card custom"
          class:selected={selectedPresetId === ""}
          onclick={() => selectPreset(null)}
        >
          <div class="preset-top">
            <strong>カスタム起動</strong>
            <span class="pill pill-muted">自由指定</span>
          </div>
          <span class="preset-sub">CLI 種別と引数を手動で指定</span>
        </button>
      </div>
    {/if}

    <form class="manage-form" onsubmit={submit}>
      {#if !selectedPreset}
        <label class="field">
          <span>CLI の種類</span>
          <select bind:value={kind} data-autofocus>
            {#each kinds as option (option)}
              <option value={option}>{option}</option>
            {/each}
            <option value={OTHER}>その他（名前で指定）</option>
          </select>
        </label>
        {#if kind === OTHER}
          <label class="field">
            <span>種類の名前</span>
            <input
              bind:value={otherKind}
              autocomplete="off"
              autocapitalize="off"
              spellcheck="false"
              placeholder="omp など"
            />
          </label>
        {/if}
        <label class="field">
          <span>追加引数（任意・スペース区切り）</span>
          <input
            bind:value={argsText}
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            placeholder="例: --dangerously-skip-permissions"
          />
        </label>
      {/if}

      <label class="field">
        <span>作業ディレクトリ</span>
        <input
          bind:value={cwd}
          list="start-directories"
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          data-autofocus={selectedPreset ? "" : undefined}
        />
      </label>
      <datalist id="start-directories">
        {#each directories as directory (directory)}
          <option value={directory}></option>
        {/each}
      </datalist>

      <label class="field">
        <span>置き場所</span>
        <select bind:value={where}>
          {#if beside}
            <option value="split:right">{beside.name} の右に分ける</option>
            <option value="split:down">{beside.name} の下に分ける</option>
          {/if}
          <option value="workspace">新しい workspace</option>
          {#each overview.workspaces as workspace (workspace.id)}
            <option value={`tab:${workspace.id}`}>
              {workspace.label || workspace.id} に新しいタブ
            </option>
          {/each}
        </select>
      </label>

      <label class="field">
        <span>名前（任意）</span>
        <input
          bind:value={name}
          autocomplete="off"
          placeholder="空なら種類と pane の番号"
        />
      </label>

      {#if failure}
        <p class="manage-failure" role="alert">{failure}</p>
      {/if}
      {#if notStarted}
        <p class="manage-failure" role="alert">
          pane は作りましたが、agent が起きませんでした: {notStarted.message}
        </p>
        <button
          type="button"
          class="btn"
          onclick={() => notStarted && onopen(notStarted.pane, false)}
        >
          その pane を開く
        </button>
      {/if}

      <div class="form-actions">
        <button
          type="submit"
          class="btn primary"
          disabled={starting || !chosenKind || !cwd.trim()}
        >
          {starting ? "起動しています…" : "起動する"}
        </button>
      </div>
    </form>
  {:else if editingPresetId !== null}
    <form class="manage-form" onsubmit={savePresetForm}>
      <label class="field">
        <span>プリセット名</span>
        <input
          bind:value={pName}
          data-autofocus
          required
          placeholder="例: Claude Code (権限確認なし)"
        />
      </label>
      <label class="field">
        <span>CLI 種別</span>
        <input bind:value={pKind} required placeholder="agy / codex / claude" />
      </label>
      <label class="field">
        <span>追加引数（スペース区切り）</span>
        <input
          bind:value={pArgs}
          placeholder="--dangerously-skip-permissions"
        />
      </label>
      <label class="field">
        <span>既定の作業ディレクトリ（任意）</span>
        <input bind:value={pCwd} placeholder="/home/miyabi/projects/..." />
      </label>
      {#if failure}
        <p class="manage-failure" role="alert">{failure}</p>
      {/if}
      <div class="form-actions">
        <button
          type="button"
          class="btn"
          disabled={pBusy}
          onclick={() => (editingPresetId = null)}
        >
          戻る
        </button>
        <button type="submit" class="btn primary" disabled={pBusy}>
          {pBusy ? "保存中…" : "保存"}
        </button>
      </div>
    </form>
  {:else}
    {#if failure}
      <p class="manage-failure" role="alert">{failure}</p>
    {/if}
    <ul class="preset-manage-list">
      {#each presets as preset (preset.id)}
        <li class="preset-manage-row">
          <div class="preset-manage-info">
            <strong>{preset.name}</strong>
            <span class="mono preset-manage-meta">
              {preset.kind}
              {preset.args.length ? preset.args.join(" ") : ""}
            </span>
          </div>
          <div class="preset-manage-actions">
            <button
              type="button"
              class="icon-btn-sm"
              aria-label={`${preset.name} を編集`}
              onclick={() => startEditPreset(preset)}
            >
              <Icon name="edit" />
            </button>
            <button
              type="button"
              class="icon-btn-sm danger"
              aria-label={`${preset.name} を削除`}
              disabled={pBusy}
              onclick={() => removePreset(preset.id)}
            >
              <Icon name="trash" />
            </button>
          </div>
        </li>
      {/each}
    </ul>
  {/if}
</Modal>

<style>
  .start-tabs {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 12px;
  }
  .preset-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(190px, 1fr));
    gap: 8px;
    margin-bottom: 12px;
  }
  .preset-card {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 9px 10px;
    border: 1px solid var(--border);
    border-radius: 9px;
    background: var(--surface);
    color: var(--on-surface);
    text-align: left;
    cursor: pointer;
  }
  .preset-card.selected {
    border-color: var(--accent);
    background: var(--accent-subtle);
  }
  .preset-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    font-size: 12.5px;
  }
  .preset-args {
    font-family: var(--mono);
    font-size: 10.5px;
    color: var(--accent);
    overflow-wrap: anywhere;
  }
  .preset-sub {
    font-size: 11px;
    color: var(--muted);
  }
  .preset-manage-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .preset-manage-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
  }
  .preset-manage-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .preset-manage-meta {
    font-size: 11px;
    color: var(--muted);
  }
  .preset-manage-actions {
    display: flex;
    gap: 4px;
    flex-shrink: 0;
  }
</style>
