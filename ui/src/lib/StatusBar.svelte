<script lang="ts">
  import { formatBytes, formatCompact, formatCount, formatDuration } from "./format";
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";

  const t = $derived(store.tab);
  const d = $derived(t?.doc ?? null);
</script>

<footer class="status">
  {#if d}
    <span class="ok" title="Time to validate and index the whole file">
      <span class="dot"></span> Indexed in {formatDuration(d.indexMs)}
    </span>
    <span title="{formatCount(d.size)} bytes">{formatBytes(d.size)}</span>
    <span title="{formatCount(d.values)} values">{formatCompact(d.values)} values</span>
    <span title="Memory used by the index: {formatCount(d.indexBytes)} bytes">index {formatBytes(d.indexBytes)}</span>
    {#if d.multi}<span class="badge">JSON Lines</span>{/if}
    <span class="spacer"></span>
    <span class="pos">Row {formatCount(Math.min((t?.selected ?? 0) + 1, t?.total ?? 0))} of {formatCount(t?.total ?? 0)}</span>
  {:else}
    <span class="spacer"></span>
  {/if}
  <button class="theme" title="Switch to {store.theme === 'dark' ? 'light' : 'dark'} theme" onclick={() => store.toggleTheme()}>
    <Icon name={store.theme === "dark" ? "sun" : "moon"} size={13} />
  </button>
</footer>

<style>
  .status {
    display: flex;
    align-items: center;
    gap: 16px;
    height: 26px;
    padding: 0 6px 0 14px;
    border-top: 1px solid var(--border);
    background: var(--bg-raised);
    color: var(--text-faint);
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    overflow: hidden;
  }
  .ok {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-muted);
  }
  .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--accent);
  }
  .badge {
    padding: 0 6px;
    border-radius: 4px;
    color: var(--accent);
    background: var(--accent-soft);
  }
  .spacer {
    flex: 1;
  }
  .pos {
    color: var(--text-muted);
  }
  .theme {
    display: grid;
    place-items: center;
    width: 22px;
    height: 20px;
    border-radius: 5px;
  }
  .theme:hover {
    background: var(--hover);
    color: var(--text);
  }
</style>
