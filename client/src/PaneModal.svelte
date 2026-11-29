<script lang="ts">
  import { untrack } from "svelte";
  import Modal from "./Modal.svelte";
  import { closePane, errorReason, rename, type Agent } from "./api";
  let {
    agent,
    onclose,
    onrenamed,
    onclosed,
  }: {
    agent: Agent;
    onclose: () => void;
    onrenamed: () => void;
    onclosed: () => void;
  } = $props();
  // The form starts from the pane as it was opened.
  let label = $state(untrack(() => agent.name));
  let busy = $state(false);
  let failure = $state("");
  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    busy = true;
    failure = "";
    try {
      // The agent's name labels an agent pane; a shell pane keeps its own label.
      await rename(
        agent.harness
          ? {
              kind: "agent",
              pane_id: agent.pane_id,
              session_id: agent.session_id,
              name: label.trim(),
            }
          : {
              kind: "pane",
              pane_id: agent.pane_id,
              session_id: agent.session_id,
              label: label.trim(),
            },
      );
      onrenamed();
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
      await closePane(agent.pane_id, agent.session_id);
      onclosed();
    } catch (error) {
      failure = errorReason(error);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title="この pane" {onclose}>
  <form class="manage-form" onsubmit={save}>
    <label
      >名前<input
        bind:value={label}
        data-autofocus
        autocomplete="off"
        placeholder="空にすると Herdr の既定の表示"
      /></label
    >
    <button type="submit" class="quiet-button" disabled={busy}
      >名前を保存</button
    >
  </form>
  {#if failure}<p class="manage-failure" role="alert">{failure}</p>{/if}
  <div class="danger-zone">
    <p>
      {agent.harness || "端末"}・{agent.cwd} の pane を閉じます。中の処理は終わり、元に戻せません。
    </p>
    <button
      type="button"
      class="danger-button"
      disabled={busy}
      onclick={closeIt}>この pane を閉じる</button
    >
  </div>
</Modal>
