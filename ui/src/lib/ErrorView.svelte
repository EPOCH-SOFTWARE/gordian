<script lang="ts">
  import Icon from "./Icon.svelte";
  import { store } from "./store.svelte";

  const e = $derived(store.error);
  const name = $derived(e ? (e.path.split(/[\\/]/).pop() ?? e.path) : "");
  const title = $derived(
    e?.error.kind === "syntax" ? "This file isn't valid JSON" : e?.error.kind === "empty" ? "This file is empty" : "Couldn't open this file",
  );
</script>

{#if e}
  <div class="wrap">
    <div class="card">
      <div class="head">
        <span class="icon"><Icon name="alert" size={18} /></span>
        <div>
          <h2>{title}</h2>
          <p class="file">{name}</p>
        </div>
      </div>
      <p class="msg">
        {e.error.message.charAt(0).toUpperCase() + e.error.message.slice(1)}{#if e.error.line !== null}<span class="pos">
            &nbsp;· line {e.error.line}, column {e.error.column}</span
          >{/if}
      </p>
      {#if e.error.snippet.length > 0}
        <pre class="snippet">{#each e.error.snippet as l (l.number)}<span class="ln">{l.number}</span><span
              class:bad={l.caret !== null}>{l.text}</span
            >
{#if l.caret !== null}<span class="ln"></span><span class="caret">{" ".repeat(l.caret)}^</span>
{/if}{/each}</pre>
      {/if}
      <div class="actions">
        <button class="btn" onclick={() => (store.error = null)}>Back</button>
        <button class="btn primary" onclick={() => store.pickAndOpen()}>Open another file</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .wrap {
    height: 100%;
    display: grid;
    place-items: center;
    padding: 24px;
  }
  .card {
    width: min(720px, 100%);
    padding: 22px 24px;
    border-radius: 14px;
    background: var(--bg-raised);
    border: 1px solid var(--border);
    box-shadow: var(--shadow);
  }
  .head {
    display: flex;
    gap: 12px;
    align-items: center;
  }
  .icon {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    border-radius: 10px;
    color: var(--danger);
    background: color-mix(in srgb, var(--danger) 14%, transparent);
  }
  h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 620;
  }
  .file {
    margin: 2px 0 0;
    color: var(--text-faint);
    font-size: 12.5px;
  }
  .msg {
    margin: 16px 0 12px;
    color: var(--text);
  }
  .pos {
    color: var(--text-muted);
  }
  .snippet {
    margin: 0 0 18px;
    padding: 12px 14px;
    border-radius: var(--radius);
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    font-family: var(--font-mono);
    font-size: 12px;
    line-height: 1.6;
    overflow-x: auto;
    user-select: text;
    -webkit-user-select: text;
  }
  .ln {
    display: inline-block;
    width: 5ch;
    margin-right: 14px;
    text-align: right;
    color: var(--text-faint);
  }
  .bad {
    color: var(--text);
  }
  .caret {
    color: var(--danger);
    font-weight: 700;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
