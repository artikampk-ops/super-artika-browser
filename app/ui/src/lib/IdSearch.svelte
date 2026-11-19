<script lang="ts">
  // Two search bars, X IDs and Discord IDs (1.3.x hierarchy search). The list comes from
  // the app and holds only what the signed-in user may reach: their own IDs, a manager's
  // whole branch, everyone's for admins. Matches the ID name, the username or the person's name.
  import { onMount } from 'svelte';
  import { api, errorText, pageKey, type IndexEntry, type PageKind, type Role } from './api';
  import Icon from './Icon.svelte';
  import { roleLabel } from './roles';

  let { me, liveKeys = [], onOpen }: { me: number; liveKeys?: string[]; onOpen: (entry: IndexEntry) => void | Promise<void> } = $props();

  let index = $state<IndexEntry[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let queries = $state<Record<PageKind, string>>({ x: '', discord: '' });
  let openList = $state<PageKind | null>(null);

  async function load() {
    loading = true;
    try {
      index = await api.searchIndex();
      error = null;
    } catch (e) {
      error = errorText(e);
    } finally {
      loading = false;
    }
  }

  function results(kind: PageKind): IndexEntry[] {
    const q = queries[kind].trim().toLowerCase();
    if (!q) return [];
    const words = q.split(/s+/);
    return index
      .filter(e => e.kind === kind)
      .filter(e => {
        const text = `${e.name} ${e.owner_username} ${e.owner_name ?? ''}`.toLowerCase();
        return words.every(w => text.includes(w));
      })
      .sort((a, b) => Number(b.name.toLowerCase().startsWith(q)) - Number(a.name.toLowerCase().startsWith(q)) || a.name.localeCompare(b.name))
      .slice(0, 40);
  }

  async function pick(e: IndexEntry) {
    openList = null;
    queries[e.kind] = '';
    try {
      await onOpen(e);
    } catch (err) {
      error = errorText(err);
    }
  }

  onMount(() => void load());
</script>

<div class="id-search">
  {#each ['x', 'discord'] as const as kind (kind)}
    {@const list = openList === kind ? results(kind) : []}
    <div class="bar">
      <label class="box">
        <span class="dot {kind}"><Icon name={kind === 'x' ? 'x' : 'discord'} size={11} /></span>
        <input placeholder={kind === 'x' ? 'Search X IDs, usernames, agents' : 'Search Discord IDs, usernames, agents'} bind:value={queries[kind]}
          onfocus={() => (openList = kind)} oninput={() => (openList = kind)} onblur={() => setTimeout(() => { if (openList === kind) openList = null; }, 150)}
          onkeydown={ev => { if (ev.key === 'Escape') { queries[kind] = ''; openList = null; } else if (ev.key === 'Enter' && list[0]) void pick(list[0]); }} />
        {#if loading}<span class="muted small">…</span>{/if}
      </label>
      {#if openList === kind && queries[kind].trim()}
        <div class="hits" role="listbox">
          {#each list as e (e.kind + e.profile + '-' + e.owner)}
            <button class="hit" role="option" aria-selected="false" onmousedown={ev => ev.preventDefault()} onclick={() => pick(e)}>
              <span class="nm">{e.name}</span>
              <span class="muted small">{e.owner === me ? 'You' : (e.owner_name || e.owner_username)}{e.owner !== me ? ` · ${e.owner_username} · ${roleLabel(e.owner_role as Role)}` : ''}</span>
              {#if liveKeys.includes(pageKey(e.owner, e.kind, e.profile))}<span class="live" title="Online"></span>{/if}
            </button>
          {:else}
            <p class="muted small none">{loading ? 'Loading…' : 'No matching ID.'}</p>
          {/each}
        </div>
      {/if}
    </div>
  {/each}
  {#if error}<span class="err small" title={error}>{error}</span>{/if}
</div>

<style>
  .id-search { display: flex; gap: 10px; flex-wrap: wrap; align-items: center; }
  .bar { position: relative; flex: 1 1 240px; min-width: 200px; }
  .box { display: flex; align-items: center; gap: 8px; height: 38px; padding: 0 10px; border: 1px solid var(--line-2); border-radius: 10px; background: var(--field); }
  .box input { flex: 1; min-width: 0; border: 0; background: transparent; outline: none; color: var(--text); }
  .dot { flex: none; width: 20px; height: 20px; border-radius: 6px; display: grid; place-items: center; color: #fff; }
  .dot.x { background: #111; }
  .dot.discord { background: #5865f2; }
  .hits { position: absolute; z-index: 20; top: 42px; left: 0; right: 0; max-height: 320px; overflow: auto; border: 1px solid var(--line); border-radius: 10px; background: var(--card); box-shadow: var(--shadow-h); padding: 4px; }
  .hit { width: 100%; display: grid; grid-template-columns: 1fr auto; align-items: center; gap: 2px 8px; padding: 7px 10px; border: 0; border-radius: 8px; background: none; text-align: left; color: var(--text); }
  .hit:hover { background: var(--hover); }
  .hit .nm { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .hit .small { grid-column: 1; }
  .hit .live { grid-row: 1 / span 2; grid-column: 2; width: 7px; height: 7px; border-radius: 50%; background: var(--ok); }
  .none { margin: 8px 10px; }
  .small { font-size: 11px; }
  .err { color: var(--danger); max-width: 260px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
