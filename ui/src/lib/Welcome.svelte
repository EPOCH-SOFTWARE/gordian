<script lang="ts">
  import iconUrl from "../assets/icon.png";
  import { formatBytes } from "./format";
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";

  function ago(t: number): string {
    const m = Math.round((Date.now() - t) / 60000);
    if (m < 1) return "just now";
    if (m < 60) return `${m} min ago`;
    const h = Math.round(m / 60);
    if (h < 24) return `${h} h ago`;
    return `${Math.round(h / 24)} d ago`;
  }
</script>

<div class="welcome">
  <div class="hero">
    <img class="icon" src={iconUrl} alt="" width="104" height="104" />
    <h1>Gordian</h1>
    <p class="tag">The JSON viewer that cuts through files of any size.</p>

    <button class="drop" class:active={store.dragging} onclick={() => store.pickAndOpen()}>
      <Icon name="open" size={22} stroke={1.6} />
      <span class="big">Drop a file here or click to open</span>
      <span class="small">JSON, JSON Lines, NDJSON, GeoJSON · <kbd>⌘</kbd> <kbd>O</kbd> · or paste JSON with <kbd>⌘</kbd> <kbd>V</kbd></span>
    </button>

    {#if store.recent.length > 0}
      <div class="recent">
        <div class="recent-head">Recent</div>
        {#each store.recent as r (r.path)}
          <div class="recent-row">
            <button class="recent-open" onclick={() => store.open(r.path)} title={r.path}>
              <Icon name="file" size={15} />
              <span class="name">{r.name}</span>
              <span class="dir">{r.path.slice(0, r.path.length - r.name.length - 1)}</span>
              <span class="size">{formatBytes(r.size)}</span>
              <span class="when">{ago(r.openedAt)}</span>
            </button>
            <button class="icon-btn forget" title="Remove from recent" onclick={() => store.forgetRecent(r.path)}>
              <Icon name="close" size={12} />
            </button>
          </div>
        {/each}
      </div>
    {/if}

    <ul class="facts">
      <li><Icon name="bolt" size={14} /> Indexes at ~800 MB/s: a 500 MB file is ready in about a second</li>
      <li><Icon name="target" size={14} /> About 30 MB of memory for a 500 MB file, with no size limit</li>
      <li><Icon name="search" size={14} /> Searches whole files at several GB/s, with regex</li>
      <li><Icon name="command" size={14} /> Press <kbd>⌘</kbd> <kbd>K</kbd> for everything; <kbd>⌘</kbd> <kbd>L</kbd> jumps to a path</li>
    </ul>
  </div>
</div>

<style>
  .welcome {
    height: 100%;
    display: grid;
    place-items: center;
    overflow: auto;
    background: var(--bg);
  }
  .hero {
    width: min(620px, calc(100% - 48px));
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: 48px 0;
  }
  .icon {
    margin-bottom: 10px;
    -webkit-user-drag: none;
  }
  h1 {
    margin: 0;
    font-size: 30px;
    font-weight: 650;
    letter-spacing: -0.02em;
  }
  .tag {
    margin: 6px 0 28px;
    color: var(--text-muted);
    font-size: 14px;
  }

  .drop {
    width: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 32px 20px;
    border-radius: 14px;
    border: 1.5px dashed var(--border-strong);
    background: var(--bg-raised);
    color: var(--text-muted);
    transition: border-color 0.15s, background 0.15s, transform 0.15s;
    cursor: pointer;
  }
  .drop:hover,
  .drop.active {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--text);
  }
  .drop.active {
    transform: scale(1.01);
  }
  .big {
    font-size: 14px;
    font-weight: 550;
    color: var(--text);
  }
  .small {
    font-size: 12px;
  }

  .recent {
    width: 100%;
    margin-top: 26px;
  }
  .recent-head {
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-faint);
    padding: 0 10px 6px;
  }
  .recent-row {
    display: flex;
    align-items: center;
    border-radius: var(--radius-sm);
  }
  .recent-row:hover {
    background: var(--hover);
  }
  .recent-open {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 7px 10px;
    text-align: left;
    color: var(--text-faint);
    cursor: pointer;
  }
  .name {
    color: var(--text);
    font-weight: 500;
    flex: none;
  }
  .dir {
    flex: 1;
    min-width: 0;
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .size,
  .when {
    font-size: 12px;
    flex: none;
    font-variant-numeric: tabular-nums;
  }
  .forget {
    opacity: 0;
  }
  .recent-row:hover .forget {
    opacity: 1;
  }

  .facts {
    list-style: none;
    padding: 0;
    margin: 30px 0 0;
    display: grid;
    gap: 8px;
    color: var(--text-faint);
    font-size: 12.5px;
  }
  .facts li {
    display: flex;
    align-items: center;
    gap: 8px;
  }
</style>
