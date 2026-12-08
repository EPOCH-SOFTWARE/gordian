<script lang="ts">
  import Icon from "./Icon.svelte";
  import type { Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();

  let bar = $state<HTMLElement>();
  const crumbs = $derived(tab.detail?.crumbs ?? []);

  // Keep the deepest crumb in view when the trail is wider than the window.
  $effect(() => {
    void crumbs;
    if (bar) bar.scrollLeft = bar.scrollWidth;
  });
</script>

<nav class="crumbs" bind:this={bar} aria-label="Path to the selected node">
  <span class="file">{tab.doc.name}</span>
  {#each crumbs as c, i (c.id)}
    <Icon name="chevron" size={11} stroke={2.2} />
    <button class:last={i === crumbs.length - 1} onclick={() => tab.jump(c.id)} title="Go to {c.label}">
      {c.label}
    </button>
  {/each}
</nav>

<style>
  .crumbs {
    display: flex;
    align-items: center;
    gap: 4px;
    height: 34px;
    padding: 0 14px;
    border-bottom: 1px solid var(--border);
    background: var(--bg);
    color: var(--text-faint);
    font-family: var(--font-mono);
    font-size: 12px;
    white-space: nowrap;
    overflow-x: auto;
    scrollbar-width: none;
  }
  .crumbs::-webkit-scrollbar {
    display: none;
  }
  .file {
    font-family: var(--font-ui);
    color: var(--text-muted);
    font-weight: 500;
  }
  button {
    padding: 2px 6px;
    border-radius: 5px;
    color: var(--text-muted);
    flex: none;
  }
  button:hover {
    background: var(--hover);
    color: var(--text);
  }
  button.last {
    color: var(--tk-key);
    font-weight: 600;
  }
</style>
