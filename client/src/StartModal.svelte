<script lang="ts">
  import { onMount, untrack } from "svelte";
  import Modal from "./Modal.svelte";
  import {
    errorReason,
    fetchKinds,
    startAgent,
    type Agent,
    type Overview,
    type Placement,
  } from "./api";
  let {
    overview,
    beside,
    onclose,
    onopen,
  }: {
    overview: Overview;
    /** The pane the request came from; offers splitting it. */
    beside: Agent | null;
    onclose: () => void;
    /** Open a pane; `started` asks to wait until Herdr lists its agent. */
    onopen: (pane: string, started: boolean) => void;
  } = $props();
  const OTHER = "";
  let kinds = $state<string[]>([]);
  let kind = $state("claude");
  let otherKind = $state("");
  // The form starts from the pane it was opened beside.
  let cwd = $state(untrack(() => beside?.cwd || overview.agents[0]?.cwd || ""));
  let where = $state(untrack(() => (beside ? "split:right" : "workspace")));
  let name = $state("");
  let starting = $state(false);
  let failure = $state("");
  let notStarted = $state<{ pane: string; message: string } | null>(null);
  const directories = $derived([
    ...new Set(overview.agents.map((a) => a.cwd).filter(Boolean)),
  ]);
  const chosenKind = $derived(kind === OTHER ? otherKind.trim() : kind);
  onMount(async () => {
    try {
      kinds = await fetchKinds();
      if (!kinds.includes(kind)) kind = kinds[0] ?? OTHER;
    } catch (error) {
      failure = `CLI の種類を読めません: ${errorReason(error)}。名前で指定できます。`;
      kind = OTHER;
    }
  });
  function placement(): Placement {
    if (where === "workspace") return { kind: "workspace" };
    const [mode, value] = where.split(":") as [string, string];
    if (mode === "split" && beside)
      return {
        kind: "split",
        pane_id: beside.pane_id,
        direction: value === "down" ? "down" : "right",
      };
    return { kind: "tab", workspace_id: value };
  }
  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (starting || !chosenKind || !cwd.trim()) return;
    starting = true;
    failure = "";
    notStarted = null;
    try {
      const launch = await startAgent(
        placement(),
        cwd.trim(),
        chosenKind,
        name.trim() || null,
      );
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
</script>

<Modal title="新しい agent" {onclose}>
  <form class="manage-form" onsubmit={submit}>
    <label
      >CLI の種類<select bind:value={kind} data-autofocus
        >{#each kinds as option (option)}<option value={option}>{option}</option
          >{/each}<option value={OTHER}>その他（名前で指定）</option></select
      ></label
    >
    {#if kind === OTHER}<label
        >種類の名前<input
          bind:value={otherKind}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          placeholder="omp など"
        /></label
      >{/if}
    <label
      >作業ディレクトリ<input
        bind:value={cwd}
        list="start-directories"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
      /></label
    >
    <datalist id="start-directories"
      >{#each directories as directory (directory)}<option value={directory}
        ></option>{/each}</datalist
    >
    <label
      >置き場所<select bind:value={where}
        >{#if beside}<option value="split:right"
            >{beside.name} の右に分ける</option
          ><option value="split:down">{beside.name} の下に分ける</option
          >{/if}<option value="workspace">新しい workspace</option
        >{#each overview.workspaces as workspace (workspace.id)}<option
            value={`tab:${workspace.id}`}
            >{workspace.label || workspace.id} に新しいタブ</option
          >{/each}</select
      ></label
    >
    <label
      >名前（任意）<input
        bind:value={name}
        autocomplete="off"
        placeholder="空なら種類と pane の番号"
      /></label
    >
    {#if failure}<p class="manage-failure" role="alert">{failure}</p>{/if}
    {#if notStarted}<p class="manage-failure" role="alert">
        pane は作りましたが、agent が起きませんでした: {notStarted.message}
      </p>
      <button
        type="button"
        class="quiet-button"
        onclick={() => notStarted && onopen(notStarted.pane, false)}
        >その pane を開く</button
      >{/if}
    <button
      type="submit"
      class="primary-button"
      disabled={starting || !chosenKind || !cwd.trim()}
      >{starting ? "起こしています…" : "起こす"}</button
    >
  </form>
</Modal>
