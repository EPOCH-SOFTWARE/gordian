<script lang="ts">
  import { formatBytes } from "./format";
  import { store } from "./store.svelte";

  const o = $derived(store.opening);
  const name = $derived(o ? (o.path.split(/[\\/]/).pop() ?? o.path) : "");
  const pct = $derived(o && o.total > 0 ? o.done / o.total : 0);
  let now = $state(performance.now());

  $effect(() => {
    const t = setInterval(() => (now = performance.now()), 100);
    return () => clearInterval(t);
  });
  const rate = $derived(o && o.done > 0 ? o.done / ((now - o.startedAt) / 1000) : 0);
</script>

{#if o}
  <div class="overlay">
    <div class="card" role="status" aria-live="polite">
      <div class="title">Opening <b>{name}</b></div>
      <div class="track"><div class="fill" class:indeterminate={pct === 0} style:width="{pct * 100}%"></div></div>
      <div class="row">
        <span>
          {#if o.total > 0}{formatBytes(o.done)} of {formatBytes(o.total)}{:else}Indexing…{/if}
        </span>
        {#if rate > 0}<span>{formatBytes(rate)}/s</span>{/if}
      </div>
      <button class="btn" onclick={() => store.cancelOpen()}>Cancel</button>
    </div>
  </div>
{/if}

<style>
  .overlay {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: color-mix(in srgb, var(--bg) 70%, transparent);
    backdrop-filter: blur(6px);
    z-index: 50;
  }
  .card {
    width: 380px;
    padding: 22px 22px 18px;
    border-radius: 14px;
    background: var(--bg-raised);
    border: 1px solid var(--border);
    box-shadow: var(--shadow);
    display: grid;
    gap: 12px;
  }
  .title {
    font-size: 13.5px;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .title b {
    color: var(--text);
    font-weight: 600;
  }
  .track {
    height: 6px;
    border-radius: 3px;
    background: var(--bg-sunken);
    overflow: hidden;
  }
  .fill {
    height: 100%;
    background: var(--accent);
    border-radius: 3px;
    transition: width 0.15s;
  }
  .fill.indeterminate {
    width: 30% !important;
    animation: slide 1.1s ease-in-out infinite;
  }
  @keyframes slide {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(340%);
    }
  }
  .row {
    display: flex;
    justify-content: space-between;
    font-size: 12px;
    color: var(--text-faint);
    font-variant-numeric: tabular-nums;
  }
  .btn {
    justify-self: end;
  }
</style>
