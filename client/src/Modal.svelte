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
    const opener = document.activeElement as HTMLElement | null;
    const autofocus = dialog?.querySelector<HTMLElement>("[data-autofocus]");
    (autofocus ?? dialog)?.focus();
    return () => {
      if (opener && opener.isConnected) {
        opener.focus();
      }
    };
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
    max-height: 80dvh;
    padding: var(--sp-4);
    overflow-y: auto;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-lg);
    background: var(--surface-raised);
    color: var(--on-surface);
    box-shadow: 0 8px 32px rgba(0, 0, 0, 0.25);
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
    max-height: 80dvh;
    border-radius: var(--radius-lg) var(--radius-lg) 0 0;
    border-bottom: 0;
    padding-bottom: calc(var(--sp-4) + env(safe-area-inset-bottom, 0px));
    transform: translateX(-50%);
  }
  .sheet-handle {
    width: 36px;
    height: 4px;
    margin: -4px auto var(--sp-2);
    border-radius: var(--radius-full);
    background: var(--border-control);
  }
  .modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    margin-bottom: var(--sp-3);
  }
  .modal-head h2 {
    margin: 0;
    font-size: var(--fs-h2);
    font-weight: 600;
    line-height: 1.35;
  }
</style>
