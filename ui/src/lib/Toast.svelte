<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";

  let visible = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  $effect(() => {
    if (!store.toast) return;
    void store.toast.seq;
    visible = true;
    clearTimeout(timer);
    timer = setTimeout(() => (visible = false), store.toast.tone === "warn" ? 4000 : 1600);
  });
</script>

{#if store.toast}
  <div class="toast {store.toast.tone}" class:visible role="status" aria-live="polite">
    <Icon name={store.toast.tone === "warn" ? "alert" : "check"} size={14} />
    {store.toast.text}
  </div>
{/if}

<style>
  .toast {
    position: fixed;
    left: 50%;
    bottom: 42px;
    z-index: 70;
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: min(560px, calc(100% - 32px));
    padding: 8px 14px;
    border-radius: 10px;
    background: var(--bg-raised);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow);
    font-size: 12.5px;
    pointer-events: none;
    opacity: 0;
    transform: translate(-50%, 8px);
    transition: opacity 0.18s, transform 0.18s;
  }
  .toast.visible {
    opacity: 1;
    transform: translate(-50%, 0);
  }
  .toast.ok :global(svg) {
    color: var(--accent);
  }
  .toast.warn :global(svg) {
    color: var(--warn);
  }
</style>
