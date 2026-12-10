<script lang="ts">
  import { tick } from "svelte";
  import Icon from "./Icon.svelte";
  import Modal from "./Modal.svelte";
  import { loadTheme, saveTheme, type ThemeChoice } from "./theme";

  let { onclose }: { onclose: () => void } = $props();

  let choice = $state<ThemeChoice>(loadTheme());
  let groupEl = $state<HTMLElement | undefined>();

  const options: { value: ThemeChoice; label: string; icon: string }[] = [
    { value: "system", label: "自動（システム）", icon: "monitor" },
    { value: "light", label: "ライト（Yuki）", icon: "sun" },
    { value: "dark", label: "ダーク（Sumi）", icon: "moon" },
  ];

  // 選択してもモーダルは閉じない: テーマの変化をその場で目視確認させる。
  function choose(value: ThemeChoice) {
    choice = value;
    saveTheme(value);
  }

  function onkeydown(event: KeyboardEvent, index: number) {
    let nextIndex: number | null = null;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      nextIndex = (index + 1) % options.length;
    } else if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      nextIndex = (index - 1 + options.length) % options.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = options.length - 1;
    }
    if (nextIndex === null) return;
    event.preventDefault();
    const nextOption = options[nextIndex]!;
    choose(nextOption.value);
    void tick().then(() => {
      const radios = groupEl?.querySelectorAll<HTMLElement>("[role='radio']");
      radios?.[nextIndex]?.focus();
    });
  }
</script>

<Modal title="テーマ設定" {onclose}>
  <div
    class="options"
    role="radiogroup"
    aria-label="テーマ"
    bind:this={groupEl}
  >
    {#each options as option, index (option.value)}
      <button
        class="option"
        class:selected={choice === option.value}
        type="button"
        role="radio"
        aria-checked={choice === option.value}
        tabindex={choice === option.value ? 0 : -1}
        data-autofocus={choice === option.value ? "" : undefined}
        onclick={() => choose(option.value)}
        onkeydown={(e) => onkeydown(e, index)}
      >
        <Icon name={option.icon} />
        <span>{option.label}</span>
      </button>
    {/each}
  </div>
</Modal>

<style>
  .options {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .option {
    display: flex;
    min-height: 44px;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--border-control);
    border-radius: var(--radius-sm);
    color: var(--on-surface);
    background-color: var(--surface-raised);
    font-size: var(--fs-label);
    font-weight: 500;
    line-height: 1.3;
    cursor: pointer;
  }
  .option:hover {
    background-image: linear-gradient(var(--hover), var(--hover));
  }
  .option:active {
    background-image: linear-gradient(var(--active), var(--active));
  }
  .option.selected {
    border-color: var(--primary);
    background-color: var(--surface-raised);
    background-image: linear-gradient(
      var(--primary-subtle),
      var(--primary-subtle)
    );
  }
</style>
