<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import {
    createPreset,
    deletePreset,
    errorReason,
    fetchKinds,
    fetchProjects,
    startAgent,
    updatePreset,
    type Agent,
    type LaunchPreset,
    type Overview,
    type Placement,
    type ProjectCandidate,
  } from "./api";
  import Icon from "./Icon.svelte";
  import {
    defaultPlacementWhere,
    deriveBaseNameFromCwd,
    filterProjects,
    findMatchingProjectByCwd,
    mergeWithFallbackProjects,
    readLastLaunchWorkspace,
    saveLastLaunchWorkspace,
    suggestPaneName,
  } from "./launch";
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
  const LISTBOX_ID = "start-project-listbox";

  function candidateKey(item: ProjectCandidate): string {
    return `${item.cwd ?? ""}::${item.project ?? item.name}`;
  }

  const initialExistingNames = untrack(() =>
    overview.agents.map((a) => a.name).filter(Boolean),
  );
  const initialCwd = untrack(
    () => beside?.cwd || overview.agents[0]?.cwd || presets[0]?.cwd || "",
  );
  const initialAutoName = suggestPaneName(
    deriveBaseNameFromCwd(initialCwd),
    initialExistingNames,
  );
  const initialWhere = untrack(() =>
    defaultPlacementWhere(overview, beside, readLastLaunchWorkspace()),
  );

  let tab = $state<"launch" | "presets">("launch");
  let selectedPresetId = $state<string>(untrack(() => presets[0]?.id ?? ""));
  let kinds = $state<string[]>([]);
  let kind = $state(untrack(() => presets[0]?.kind ?? "agy"));
  let otherKind = $state("");
  let argsText = $state(untrack(() => presets[0]?.args.join(" ") ?? ""));
  let cwd = $state(initialCwd);
  let where = $state(initialWhere);
  let name = $state(initialAutoName);
  let autoSuggestedName = $state(initialAutoName);
  let nameEditedByUser = $state(false);
  let cwdEditedByUser = $state(false);
  let starting = $state(false);
  let failure = $state("");
  let notStarted = $state<{ pane: string; message: string } | null>(null);

  // Project picker state.
  let serverProjects = $state<ProjectCandidate[]>([]);
  let projectsLoading = $state(true);
  let projectsFallbackNote = $state("");
  let projectQuery = $state("");
  let selectedProjectKey = $state<string | null>(null);
  let projectListOpen = $state(true);
  let activeProjectIndex = $state(0);
  let comboboxEl = $state<HTMLElement | undefined>();
  let projectInputEl = $state<HTMLInputElement | undefined>();

  // Preset CRUD state.
  let editingPresetId = $state<string | null>(null);
  let pName = $state("");
  let pKind = $state("agy");
  let pArgs = $state("");
  let pCwd = $state("");
  let pOrder = $state(10);
  let pBusy = $state(false);

  const existingPaneNames = $derived(
    overview.agents.map((a) => a.name).filter(Boolean),
  );
  const allProjects = $derived(
    mergeWithFallbackProjects(serverProjects, overview, presets),
  );
  const filteredProjects = $derived(filterProjects(allProjects, projectQuery));
  const directories = $derived([
    ...new Set([
      ...allProjects.map((p) => p.cwd).filter((d): d is string => Boolean(d)),
      ...overview.agents.map((a) => a.cwd).filter(Boolean),
    ]),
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
  const matchedProject = $derived(
    allProjects.find((p) => candidateKey(p) === selectedProjectKey) ??
      findMatchingProjectByCwd(allProjects, cwd),
  );

  $effect(() => {
    if (activeProjectIndex >= filteredProjects.length) {
      activeProjectIndex = Math.max(0, filteredProjects.length - 1);
    }
  });

  function updateAutoName(baseName: string, force = false) {
    if (
      !force &&
      nameEditedByUser &&
      name.trim() !== "" &&
      name !== autoSuggestedName
    ) {
      return;
    }
    const next = suggestPaneName(baseName, existingPaneNames);
    name = next;
    autoSuggestedName = next;
    if (force) nameEditedByUser = false;
  }

  function applyProject(candidate: ProjectCandidate) {
    selectedProjectKey = candidateKey(candidate);
    projectQuery = candidate.project || candidate.name;
    projectListOpen = false;
    if (candidate.cwd) {
      cwd = candidate.cwd;
      cwdEditedByUser = true;
    }
    const shouldUpdateName =
      !nameEditedByUser || !name.trim() || name === autoSuggestedName;
    if (shouldUpdateName) {
      updateAutoName(candidate.name, true);
    }
  }

  function clearProjectSearch() {
    projectQuery = "";
    selectedProjectKey = null;
    projectListOpen = true;
    activeProjectIndex = 0;
    void tick().then(() => projectInputEl?.focus());
  }

  function onProjectInput(event: Event) {
    projectQuery = (event.currentTarget as HTMLInputElement).value;
    selectedProjectKey = null;
    projectListOpen = true;
    activeProjectIndex = 0;
  }

  function onProjectKeydown(event: KeyboardEvent) {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (!projectListOpen) {
        projectListOpen = true;
        activeProjectIndex = 0;
      } else if (filteredProjects.length > 0) {
        activeProjectIndex = (activeProjectIndex + 1) % filteredProjects.length;
      }
      scrollActiveOptionIntoView();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (!projectListOpen) {
        projectListOpen = true;
        activeProjectIndex = Math.max(0, filteredProjects.length - 1);
      } else if (filteredProjects.length > 0) {
        activeProjectIndex =
          (activeProjectIndex - 1 + filteredProjects.length) %
          filteredProjects.length;
      }
      scrollActiveOptionIntoView();
    } else if (event.key === "Enter" && projectListOpen) {
      const active = filteredProjects[activeProjectIndex];
      if (active) {
        event.preventDefault();
        applyProject(active);
      }
    } else if (event.key === "Escape" && projectListOpen) {
      event.preventDefault();
      event.stopPropagation();
      projectListOpen = false;
    } else if (event.key === "Tab") {
      projectListOpen = false;
    }
  }

  function scrollActiveOptionIntoView() {
    void tick().then(() => {
      const option = comboboxEl?.querySelector<HTMLElement>(
        `#${LISTBOX_ID}-opt-${activeProjectIndex}`,
      );
      if (option && typeof option.scrollIntoView === "function") {
        option.scrollIntoView({ block: "nearest" });
      }
    });
  }

  function onCwdInput(event: Event) {
    cwd = (event.currentTarget as HTMLInputElement).value;
    cwdEditedByUser = true;
    selectedProjectKey = null;
    updateAutoName(deriveBaseNameFromCwd(cwd));
  }

  function onNameInput(event: Event) {
    name = (event.currentTarget as HTMLInputElement).value;
    nameEditedByUser = true;
  }

  function selectPreset(preset: LaunchPreset | null) {
    const prevPresetCwd = selectedPreset?.cwd ?? null;
    if (!preset) {
      selectedPresetId = "";
      return;
    }
    selectedPresetId = preset.id;
    kind = preset.kind;
    argsText = preset.args.join(" ");
    if (
      preset.cwd &&
      (!cwd.trim() ||
        (!cwdEditedByUser && !beside && preset.cwd !== prevPresetCwd))
    ) {
      cwd = preset.cwd;
      updateAutoName(deriveBaseNameFromCwd(preset.cwd));
    }
  }

  onMount(async () => {
    const [kindsResult, projectsResult] = await Promise.allSettled([
      fetchKinds(),
      fetchProjects(),
    ]);

    if (kindsResult.status === "fulfilled") {
      kinds = kindsResult.value;
      if (!selectedPreset && !kinds.includes(kind)) kind = kinds[0] ?? OTHER;
    } else if (!selectedPreset) {
      failure = `CLI の種類を読めません: ${errorReason(kindsResult.reason)}。名前で指定できます。`;
      kind = OTHER;
    }

    projectsLoading = false;
    if (projectsResult.status === "fulfilled") {
      serverProjects = projectsResult.value;
      projectsFallbackNote = "";
    } else {
      projectsFallbackNote =
        "プロジェクト一覧を取得できませんでした。稼働中 pane や自由入力で起動できます。";
    }
  });

  function placement(): Placement {
    if (where === "workspace") return { kind: "workspace" };
    const [mode, ...rest] = where.split(":");
    const value = rest.join(":");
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
      const targetPlacement = placement();
      const parsedArgs = argsText.trim().split(/\s+/).filter(Boolean);
      const launch = await startAgent({
        placement: targetPlacement,
        preset_id: selectedPreset ? selectedPreset.id : null,
        cwd: cwd.trim(),
        kind: chosenKind,
        args: parsedArgs,
        name: name.trim() || null,
      });
      if (targetPlacement.kind === "tab") {
        saveLastLaunchWorkspace(targetPlacement.workspace_id);
      }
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
      await onpresetschanged?.();
      editingPresetId = null;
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
    <div class="tabs" role="tablist" aria-label="起動タブ">
      <button
        type="button"
        class="tab"
        role="tab"
        aria-selected={tab === "launch"}
        onclick={() => (tab = "launch")}
      >
        起動
      </button>
      <button
        type="button"
        class="tab"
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
    <form class="manage-form" onsubmit={submit}>
      {#if presets.length > 0}
        <section class="launch-section" aria-label="起動プリセット">
          <div class="preset-grid" role="group" aria-label="起動プリセット">
            {#each presets as preset (preset.id)}
              <button
                type="button"
                class="preset-card"
                class:selected={selectedPresetId === preset.id}
                aria-pressed={selectedPresetId === preset.id}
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
              aria-pressed={selectedPresetId === ""}
              onclick={() => selectPreset(null)}
            >
              <div class="preset-top">
                <strong>カスタム起動</strong>
                <span class="pill pill-muted">自由指定</span>
              </div>
              <span class="preset-sub">CLI 種別と引数を手動で指定</span>
            </button>
          </div>
        </section>
      {/if}

      {#if !selectedPreset}
        <section class="launch-section custom-cli-section">
          <label class="field">
            <span>CLI の種類</span>
            <select
              value={kind}
              onchange={(event) => (kind = event.currentTarget.value)}
            >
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
              class="mono"
              autocomplete="off"
              autocapitalize="off"
              spellcheck="false"
              placeholder="例: --dangerously-skip-permissions"
            />
          </label>
        </section>
      {/if}

      <section
        class="launch-section project-picker"
        bind:this={comboboxEl}
        aria-label="プロジェクト選択"
      >
        <div class="project-field-head">
          <label class="field-label" for="start-project-search">
            プロジェクト
          </label>
          {#if projectsLoading && allProjects.length === 0}
            <span class="field-meta" role="status">候補を取得中…</span>
          {:else if matchedProject}
            <span class="field-meta mono">
              {matchedProject.project || matchedProject.name}
            </span>
          {/if}
        </div>

        <div class="combobox-row">
          <input
            id="start-project-search"
            bind:this={projectInputEl}
            type="text"
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={projectListOpen}
            aria-controls={LISTBOX_ID}
            aria-activedescendant={projectListOpen &&
            filteredProjects[activeProjectIndex]
              ? `${LISTBOX_ID}-opt-${activeProjectIndex}`
              : undefined}
            value={projectQuery}
            oninput={onProjectInput}
            onkeydown={onProjectKeydown}
            onclick={() => (projectListOpen = true)}
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            placeholder="プロジェクト名・owner/repo・パスで絞り込み"
            data-autofocus
          />
          {#if projectQuery}
            <button
              type="button"
              class="icon-btn-sm combo-clear"
              aria-label="プロジェクト検索をクリア"
              onclick={clearProjectSearch}
            >
              <Icon name="x" />
            </button>
          {/if}
          <button
            type="button"
            class="icon-btn-sm combo-toggle"
            aria-label={projectListOpen
              ? "プロジェクト候補を閉じる"
              : "プロジェクト候補を開く"}
            aria-expanded={projectListOpen}
            aria-controls={LISTBOX_ID}
            onclick={() => (projectListOpen = !projectListOpen)}
          >
            <Icon name={projectListOpen ? "chevron-down" : "chevron-right"} />
          </button>
        </div>

        {#if projectsFallbackNote}
          <p class="field-hint" role="status">{projectsFallbackNote}</p>
        {/if}

        {#if projectListOpen}
          {#if filteredProjects.length > 0}
            <div
              id={LISTBOX_ID}
              class="project-listbox"
              role="listbox"
              aria-label="プロジェクト候補"
            >
              {#each filteredProjects as item, index (candidateKey(item))}
                {@const isSelected =
                  matchedProject !== null &&
                  candidateKey(matchedProject) === candidateKey(item)}
                {@const isActive = index === activeProjectIndex}
                <button
                  type="button"
                  id={`${LISTBOX_ID}-opt-${index}`}
                  role="option"
                  tabindex="-1"
                  aria-selected={isSelected}
                  class="project-option"
                  class:active={isActive}
                  class:selected={isSelected}
                  onmouseenter={() => (activeProjectIndex = index)}
                  onmousedown={(event) => event.preventDefault()}
                  onclick={() => applyProject(item)}
                >
                  <span class="project-option-top">
                    <span class="project-option-title">
                      <span class="project-option-name">{item.name}</span>
                      {#if item.project && item.project !== item.name}
                        <span class="project-option-repo mono">
                          {item.project}
                        </span>
                      {/if}
                    </span>
                    {#if item.ready_tasks > 0 || item.active_panes > 0}
                      <span class="project-option-badges">
                        {#if item.ready_tasks > 0}
                          <span class="pill pill-primary mono">
                            ready {item.ready_tasks}
                          </span>
                        {/if}
                        {#if item.active_panes > 0}
                          <span class="pill pill-done mono">
                            稼働 {item.active_panes}
                          </span>
                        {/if}
                      </span>
                    {/if}
                  </span>
                  <span class="project-option-cwd mono">
                    {item.cwd ?? "作業ディレクトリ未解決（下で指定）"}
                  </span>
                </button>
              {/each}
            </div>
          {:else if !projectsLoading}
            <p class="field-hint">
              一致するプロジェクトはありません。下の作業ディレクトリを直接入力できます。
            </p>
          {/if}
        {/if}
      </section>

      <section class="launch-section target-section">
        <label class="field">
          <span>作業ディレクトリ</span>
          <input
            value={cwd}
            oninput={onCwdInput}
            class="mono"
            list="start-directories"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            placeholder="/home/user/projects/..."
          />
        </label>
        <datalist id="start-directories">
          {#each directories as directory (directory)}
            <option value={directory}></option>
          {/each}
        </datalist>

        <div class="field-row">
          <label class="field">
            <span>pane 名</span>
            <input
              value={name}
              oninput={onNameInput}
              autocomplete="off"
              placeholder="プロジェクト名やディレクトリ名"
            />
          </label>

          <label class="field">
            <span>置き場所</span>
            <select
              value={where}
              onchange={(event) => (where = event.currentTarget.value)}
            >
              {#each overview.workspaces as workspace (workspace.id)}
                <option value={`tab:${workspace.id}`}>
                  {workspace.label || workspace.id} に新しいタブ
                </option>
              {/each}
              {#if beside}
                <option value="split:right">{beside.name} の右に分ける</option>
                <option value="split:down">{beside.name} の下に分ける</option>
              {/if}
              <option value="workspace">新しい workspace</option>
            </select>
          </label>
        </div>
      </section>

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
          class="mono"
          placeholder="--dangerously-skip-permissions"
        />
      </label>
      <label class="field">
        <span>既定の作業ディレクトリ（任意）</span>
        <input
          bind:value={pCwd}
          class="mono"
          placeholder="/home/user/projects/..."
        />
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
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    margin-bottom: var(--sp-3);
    border-bottom: 1px solid var(--border-subtle);
  }
  .launch-section {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    min-width: 0;
  }
  .custom-cli-section,
  .target-section {
    padding-top: var(--sp-3);
    border-top: 1px solid var(--border-subtle);
  }
  .preset-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(156px, 100%), 1fr));
    gap: var(--sp-2);
  }
  .preset-card {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    padding: var(--sp-2) 10px;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-md);
    background-color: var(--surface);
    color: var(--on-surface);
    text-align: left;
    cursor: pointer;
  }
  .preset-card:hover {
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .preset-card:active {
    background-image: linear-gradient(var(--active), var(--active));
  }
  .preset-card.selected {
    border-color: var(--primary);
    background-color: var(--surface);
    background-image: linear-gradient(
      var(--primary-subtle),
      var(--primary-subtle)
    );
  }
  .preset-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    min-width: 0;
    font-size: var(--fs-label);
  }
  .preset-top strong {
    font-weight: 500;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .preset-args {
    font-family: var(--mono);
    font-size: var(--fs-caption);
    color: var(--primary);
    overflow-wrap: anywhere;
  }
  .preset-sub {
    font-size: var(--fs-caption);
    color: var(--muted);
  }

  .project-picker {
    padding-top: var(--sp-3);
    border-top: 1px solid var(--border-subtle);
  }
  .project-field-head {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--sp-2);
    min-width: 0;
  }
  .field-label {
    font-size: var(--fs-caption);
    font-weight: 500;
    color: var(--muted);
  }
  .field-meta {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .combobox-row {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    min-width: 0;
    padding: 0 var(--sp-1) 0 0;
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    background: var(--surface-sunken);
  }
  .combobox-row:focus-within {
    border-color: var(--primary);
    outline: 2px solid var(--primary);
    outline-offset: 2px;
  }
  .combobox-row input {
    flex: 1;
    min-width: 0;
    min-height: 36px;
    padding: 6px 10px;
    border: 0;
    background: transparent;
    color: var(--on-surface);
    font-size: var(--fs-body);
  }
  .combobox-row input:focus-visible {
    outline: none;
  }
  .combo-clear,
  .combo-toggle {
    flex-shrink: 0;
  }
  .field-hint {
    margin: 0;
    font-size: var(--fs-caption);
    line-height: 1.45;
    color: var(--muted);
  }
  .project-listbox {
    margin: 0;
    padding: var(--sp-1);
    max-height: 136px;
    overflow-y: auto;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--surface);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .project-option {
    display: flex;
    width: 100%;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    padding: 6px 10px;
    border: 1px solid transparent;
    border-left: 3px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--on-surface);
    text-align: left;
    cursor: pointer;
  }
  .project-option.active {
    background: var(--hover);
    border-left-color: var(--border-control);
  }
  .project-option.selected {
    background: var(--primary-subtle);
    border-left-color: var(--primary);
  }
  .project-option-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    min-width: 0;
  }
  .project-option-title {
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
    flex: 1;
  }
  .project-option-name {
    font-size: var(--fs-label);
    font-weight: 500;
    color: var(--on-surface);
    flex-shrink: 0;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .project-option-repo {
    font-size: var(--fs-caption);
    color: var(--muted);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .project-option-badges {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    flex-shrink: 0;
  }
  .project-option-cwd {
    font-size: var(--fs-caption);
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .field-row {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--sp-3);
  }
  @media (max-width: 519px) {
    .field-row {
      grid-template-columns: minmax(0, 1fr);
    }
    .project-option-repo {
      display: none;
    }
    .preset-card {
      padding: 6px var(--sp-2);
    }
  }

  .preset-manage-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .preset-manage-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-2) 10px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--surface);
  }
  .preset-manage-info {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .preset-manage-meta {
    font-size: var(--fs-caption);
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .preset-manage-actions {
    display: flex;
    gap: var(--sp-1);
    flex-shrink: 0;
  }
</style>
