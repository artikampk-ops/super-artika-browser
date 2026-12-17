<script module lang="ts">
  // The ID-wise following counter: a dropdown beside the Following count, listing each X ID
  // with its follows today and in all, and the combined total at the bottom.
  export interface IdRow {
    key: string;
    name: string;
    /** The agent, when the list covers a team. */
    agent?: string;
    today: number;
    total: number;
    /** Seconds since 1970. */
    last_at?: number | null;
  }
</script>

<script lang="ts">
  import Icon from './Icon.svelte';

  let { rows, today, total }: { rows: IdRow[]; today: number; total: number } = $props();

  let open = $state(false);
  let box: HTMLElement | undefined = $state();
  const team = $derived(rows.some(r => r.agent));

  function outside(e: MouseEvent) {
    if (open && box && !box.contains(e.target as Node)) open = false;
  }
</script>

<svelte:window onclick={outside} />

<div class="by-id" bind:this={box}>
  <button class="btn small" class:on={open} onclick={() => (open = !open)} aria-expanded={open} title="Following on each X ID">
    By ID <Icon name="chevron" size={13} />
  </button>
  {#if open}
    <div class="panel" role="dialog" aria-label="Following by ID">
      <table>
        <thead>
          <tr>{#if team}<th>Agent</th>{/if}<th>X ID</th><th class="n">Today</th><th class="n">Total</th><th>Last follow</th></tr>
        </thead>
        <tbody>
          {#each rows as r (r.key)}
            <tr>
              {#if team}<td>{r.agent ?? ''}</td>{/if}
              <td>{r.name}</td>
              <td class="n">{r.today}</td>
              <td class="n">{r.total}</td>
              <td class="muted">{r.last_at ? new Date(r.last_at * 1000).toLocaleString([], { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) : '–'}</td>
            </tr>
          {:else}
            <tr><td colspan={team ? 5 : 4} class="muted">No X IDs yet.</td></tr>
          {/each}
        </tbody>
        <tfoot>
          <tr>{#if team}<th></th>{/if}<th>Total Following</th><th class="n">{today}</th><th class="n">{total}</th><th></th></tr>
        </tfoot>
      </table>
    </div>
  {/if}
</div>

<style>
  .by-id { position: relative; align-self: center; }
  .btn.on { border-color: var(--accent-line); color: var(--accent); }
  .panel { position: absolute; right: 0; top: calc(100% + 6px); z-index: 30; min-width: 360px; max-height: 60vh; overflow: auto; padding: 8px 10px; border: 1px solid var(--line-2); border-radius: var(--radius); background: var(--card); box-shadow: var(--shadow-h); }
  table { width: 100%; border-collapse: collapse; font-size: 13px; }
  th, td { text-align: left; padding: 6px 8px; border-bottom: 1px solid var(--line); white-space: nowrap; }
  .n { text-align: right; }
  thead th { font-size: 12px; color: var(--muted); }
  tfoot th { border-bottom: 0; color: var(--accent); }
</style>
