<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon from "./Icon.svelte";

  let {
    title,
    wide = false,
    sheet = false,
    onclose,
    children,
  }: {
    title: string;
    wide?: boolean;
    sheet?: boolean;
    onclose: () => void;
    children: Snippet;
  } = $props();

  let dialog = $state<HTMLElement | undefined>();

  $effect(() => {
    const autofocus = dialog?.querySelector<HTMLElement>("[data-autofocus]");
    (autofocus ?? dialog)?.focus();
  });

  function onkeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopImmediatePropagation();
      onclose();
      return;
    }
    if (event.key !== "Tab" || !dialog) {
      return;
    }
    const focusables = dialog.querySelectorAll<HTMLElement>(
      "button:not([disabled]), a[href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])",
    );
    if (focusables.length === 0) {
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last?.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first?.focus();
    }
  }
</script>

<svelte:window {onkeydown} />

<button class="scrim" type="button" aria-label="閉じる" onclick={onclose}
></button>
<div
  class="modal"
  class:wide
  class:sheet
  role="dialog"
  aria-modal="true"
  aria-label={title}
  tabindex="-1"
  bind:this={dialog}
>
  {#if sheet}<div class="sheet-handle" aria-hidden="true"></div>{/if}
  <div class="modal-head">
    <h2>{title}</h2>
    <button
      class="icon-btn"
      type="button"
      aria-label="閉じる"
      onclick={onclose}
    >
      <Icon name="x" />
    </button>
  </div>
  {@render children()}
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 40;
    padding: 0;
    border: none;
    background: var(--scrim);
    cursor: default;
  }
  .modal {
    position: fixed;
    top: 50%;
    left: 50%;
    z-index: 41;
    width: min(400px, calc(100vw - 24px));
    max-height: 85dvh;
    padding: 16px;
    overflow-y: auto;
    border: 1px solid var(--border-strong);
    border-radius: 12px;
    background: var(--surface-raised);
    color: var(--on-surface);
    box-shadow: 0 12px 36px rgba(0, 0, 0, 0.32);
    transform: translate(-50%, -50%);
  }
  .modal.wide {
    width: min(560px, calc(100vw - 24px));
  }
  .modal.sheet {
    top: auto;
    bottom: 0;
    left: 50%;
    width: min(600px, 100vw);
    max-height: 84dvh;
    border-radius: 18px 18px 0 0;
    border-bottom: 0;
    padding-bottom: calc(16px + env(safe-area-inset-bottom, 0px));
    transform: translateX(-50%);
  }
  .sheet-handle {
    width: 38px;
    height: 4px;
    margin: -4px auto 10px;
    border-radius: 999px;
    background: var(--border-strong);
  }
  .modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 12px;
  }
  .modal-head h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 700;
    line-height: 1.3;
    letter-spacing: 0.01em;
  }
  .icon-btn {
    display: grid;
    width: 36px;
    height: 36px;
    place-items: center;
    padding: 0;
    border: 0;
    border-radius: 8px;
    color: var(--muted);
    background: transparent;
    cursor: pointer;
  }
  .icon-btn:hover {
    color: var(--on-surface);
    background: var(--surface-hover);
  }
</style>
