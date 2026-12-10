<script lang="ts">
  import { untrack } from "svelte";
  import Modal from "./Modal.svelte";
  import { closePane, errorReason, rename, type Agent } from "./api";

  let {
    agent,
    initialConfirmClose = false,
    onclose,
    onrenamed,
    onclosed,
  }: {
    agent: Agent;
    initialConfirmClose?: boolean;
    onclose: () => void;
    onrenamed: () => void;
    onclosed: () => void;
  } = $props();

  let label = $state(untrack(() => agent.name));
  let confirmingClose = $state(untrack(() => initialConfirmClose));
  let busy = $state(false);
  let failure = $state("");

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (busy) return;
    busy = true;
    failure = "";
    try {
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

  async function closeConfirmed() {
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

<Modal
  title={confirmingClose ? "pane を閉じる確認" : "この pane の設定"}
  {onclose}
>
  {#if !confirmingClose}
    <form class="manage-form" onsubmit={save}>
      <label class="field">
        <span>名前</span>
        <input
          bind:value={label}
          data-autofocus
          autocomplete="off"
          placeholder="空にすると Herdr の既定の表示"
        />
      </label>
      <div class="form-actions">
        <button type="submit" class="btn primary" disabled={busy}>
          名前を保存
        </button>
      </div>
    </form>

    {#if failure}
      <p class="manage-failure" role="alert">{failure}</p>
    {/if}

    <div class="danger-zone">
      <p>
        {agent.name}（{agent.harness || "端末"}）の pane
        を終了します。実行中の処理は停止し、元に戻せません。
      </p>
      <button
        type="button"
        class="btn danger"
        disabled={busy}
        onclick={() => (confirmingClose = true)}
      >
        この pane を閉じる…
      </button>
    </div>
  {:else}
    <div class="confirm-close-box">
      <p class="confirm-warning">
        <strong>{agent.name}</strong>（{agent.harness || "端末"}・<code
          >{agent.cwd}</code
        >）を本当に閉じますか？
      </p>
      <p class="confirm-note">中の処理は終了し、元に戻せません。</p>
      {#if failure}
        <p class="manage-failure" role="alert">{failure}</p>
      {/if}
      <div class="confirm-actions">
        <button
          type="button"
          class="btn"
          data-autofocus
          disabled={busy}
          onclick={() => {
            if (initialConfirmClose) onclose();
            else confirmingClose = false;
          }}
        >
          キャンセル
        </button>
        <button
          type="button"
          class="btn danger"
          disabled={busy}
          onclick={closeConfirmed}
        >
          {busy ? "閉じています…" : "この pane を閉じる"}
        </button>
      </div>
    </div>
  {/if}
</Modal>

<style>
  .confirm-close-box {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .confirm-warning {
    margin: 0;
    font-size: var(--fs-body);
    line-height: 1.5;
  }
  .confirm-warning code {
    font-family: var(--mono);
    font-size: var(--fs-caption);
    color: var(--muted);
  }
  .confirm-note {
    margin: 0;
    font-size: var(--fs-body-sm);
    color: var(--danger);
  }
  .confirm-actions {
    display: flex;
    gap: var(--sp-2);
    justify-content: flex-end;
    margin-top: var(--sp-1);
  }
</style>
