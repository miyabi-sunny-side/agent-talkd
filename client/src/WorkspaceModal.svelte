<script lang="ts">
  import { untrack } from "svelte";
  import Modal from "./Modal.svelte";
  import {
    closeWorkspace,
    errorReason,
    rename,
    type Agent,
    type Heading,
  } from "./api";
  let {
    workspace,
    tabs,
    panes,
    onclose,
    onchanged,
    onclosed,
  }: {
    workspace: Heading;
    tabs: Heading[];
    panes: Agent[];
    onclose: () => void;
    onchanged: () => void;
    onclosed: () => void;
  } = $props();
  // The form starts from the workspace as it was opened.
  let label = $state(untrack(() => workspace.label));
  let tabLabels = $state(
    untrack(() => Object.fromEntries(tabs.map((tab) => [tab.id, tab.label]))),
  );
  let busy = $state(false);
  let failure = $state("");
  let saved = $state("");
  async function run(action: () => Promise<void>, done: string) {
    if (busy) return;
    busy = true;
    failure = "";
    saved = "";
    try {
      await action();
      saved = done;
      onchanged();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      busy = false;
    }
  }
  async function closeIt() {
    if (busy) return;
    busy = true;
    failure = "";
    try {
      await closeWorkspace(
        workspace.id,
        panes.map((pane) => pane.terminal_id),
      );
      onclosed();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title="作業先" {onclose}>
  <form
    class="manage-form"
    onsubmit={(event) => {
      event.preventDefault();
      void run(
        () =>
          rename({
            kind: "workspace",
            workspace_id: workspace.id,
            label: label.trim(),
          }),
        "workspace の名前を保存しました。",
      );
    }}
  >
    <label class="field"
      ><span>workspace の名前</span><input
        bind:value={label}
        data-autofocus
        autocomplete="off"
      /></label
    >
    <div class="form-actions">
      <button type="submit" class="btn" disabled={busy || !label.trim()}
        >保存</button
      >
    </div>
  </form>
  {#each tabs as tab (tab.id)}
    <form
      class="manage-form"
      onsubmit={(event) => {
        event.preventDefault();
        void run(
          () =>
            rename({
              kind: "tab",
              tab_id: tab.id,
              label: (tabLabels[tab.id] ?? "").trim(),
            }),
          "タブの名前を保存しました。",
        );
      }}
    >
      <label class="field"
        ><span>タブ {tab.id.split(":t")[1]} の名前</span><input
          bind:value={tabLabels[tab.id]}
          autocomplete="off"
        /></label
      >
      <div class="form-actions">
        <button
          type="submit"
          class="btn"
          disabled={busy || !(tabLabels[tab.id] ?? "").trim()}>保存</button
        >
      </div>
    </form>
  {/each}
  <output class="manage-saved" aria-live="polite">{saved}</output>
  {#if failure}<p class="manage-failure" role="alert">{failure}</p>{/if}
  <div class="danger-zone">
    <p>
      この workspace の pane {panes.length} 個をすべて閉じます。中の処理は終わり、元に戻せません。
    </p>
    <button type="button" class="btn danger" disabled={busy} onclick={closeIt}
      >workspace を閉じる</button
    >
  </div>
</Modal>
