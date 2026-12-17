<script lang="ts">
  import { onMount } from 'svelte';
  import type { FollowCounts, IndexEntry, PageKind, SessionView } from './api';
  import IdSearch from './IdSearch.svelte';
  import { api, pageKey } from './api';
  import Icon from './Icon.svelte';

  let { session, liveKeys, onOpen }: { session: SessionView; liveKeys: string[]; onOpen: (kind: PageKind, id: number) => void } = $props();

  // Your own follows in X through Super ARTIKA (the same count your team leader sees).
  let follows = $state<FollowCounts | null>(null);
  const mine = $derived(follows?.members.find(m => m.user_id === session.user.id) ?? { today: 0, total: 0 });
  // Per X ID (the ID-wise counter): every assigned ID, also those without follows yet.
  const byId = $derived.by(() => {
    const counted = (follows?.profiles ?? []).filter(p => p.user_id === session.user.id);
    const rows = session.workspace.profiles.map(p => {
      const c = counted.find(x => x.profile_id === p.id);
      return { key: `p${p.id}`, name: p.name, today: c?.today ?? 0, total: c?.total ?? 0 };
    });
    for (const c of counted) if (!session.workspace.profiles.some(p => p.id === c.profile_id)) rows.push({ key: `o${c.profile_id}`, name: c.name, today: c.today, total: c.total });
    return rows.sort((a, b) => b.total - a.total);
  });
  onMount(() => {
    const load = () => api.followCounts().then(f => (follows = f), () => {});
    void load();
    const timer = setInterval(load, 15_000);
    return () => clearInterval(timer);
  });

  let query = $state('');
  const name = $derived(session.user.employee_name || session.user.username);
  const discord = $derived(session.workspace.discord_accounts.length ? session.workspace.discord_accounts : [{ id: 0, user_id: session.user.id, name: 'Discord' }]);
  const cards = $derived(
    [
      ...session.workspace.profiles.map(p => ({ kind: 'x' as PageKind, id: p.id, name: p.name })),
      ...discord.map(d => ({ kind: 'discord' as PageKind, id: d.id, name: d.name })),
    ].filter(c => c.name.toLowerCase().includes(query.trim().toLowerCase())),
  );
  const greeting = (() => {
    const h = new Date().getHours();
    return h < 12 ? 'Good morning' : h < 18 ? 'Good afternoon' : 'Good evening';
  })();
</script>

<section class="home">
  <header>
    <div>
      <h1>{greeting}, {name}.</h1>
      <p class="muted">{session.workspace.profiles.length} X {session.workspace.profiles.length === 1 ? 'profile' : 'profiles'} · {discord.length} Discord</p>
    </div>
    {#if follows}
      <div class="follows" aria-label="Your following counter">
        <div class="follow"><span>Following Today</span><strong>{mine.today}</strong></div>
        <details class="by-id">
          <summary>Following by ID</summary>
          <table>
            <thead><tr><th>X ID</th><th>Today</th><th>Total</th></tr></thead>
            <tbody>
              {#each byId as row (row.key)}
                <tr><td>{row.name}</td><td>{row.today}</td><td>{row.total}</td></tr>
              {:else}
                <tr><td colspan="3" class="muted">No X IDs yet.</td></tr>
              {/each}
            </tbody>
            <tfoot><tr><th>Total Following</th><th>{mine.today}</th><th>{mine.total}</th></tr></tfoot>
          </table>
        </details>
      </div>
    {/if}
  </header>
  <div class="ids"><IdSearch me={session.user.id} {liveKeys} onOpen={(e: IndexEntry) => onOpen(e.kind, e.profile)} /></div>

  {#if cards.length === 0}
    <p class="empty muted">{query ? 'No profile matches.' : 'No profiles are assigned to you yet. Ask your admin.'}</p>
  {:else}
    <div class="grid">
      {#each cards as card (card.kind + card.id)}
        {@const live = liveKeys.includes(pageKey(session.user.id, card.kind, card.id))}
        <button class="card" onclick={() => onOpen(card.kind, card.id)}>
          <span class="cover {card.kind}"><Icon name={card.kind === 'x' ? 'x' : 'discord'} size={22} /></span>
          <span class="body">
            <strong>{card.name}</strong>
            <span class="muted">{card.kind === 'x' ? 'X profile' : 'Discord'}</span>
          </span>
          {#if live}<span class="chip live">Open</span>{/if}
        </button>
      {/each}
    </div>
  {/if}
</section>

<style>
  .home { height: 100%; overflow: auto; padding: 32px 36px; }
  header { display: flex; align-items: end; justify-content: space-between; gap: 20px; margin-bottom: 26px; }
  h1 { font-size: 26px; }
  header p { margin: 6px 0 0; }
  .ids { margin: -12px 0 22px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 14px; }
  .card { position: relative; display: flex; align-items: center; gap: 14px; text-align: left; padding: 16px; border-radius: var(--radius); border: 1px solid var(--line); background: var(--card); box-shadow: var(--shadow); transition: box-shadow 0.15s, border-color 0.15s, transform 0.15s; }
  .card:hover { border-color: var(--accent-line); box-shadow: var(--shadow-h); transform: translateY(-1px); }
  .cover { flex: none; width: 46px; height: 46px; border-radius: 12px; display: grid; place-items: center; color: #fff; }
  .cover.x { background: #111; }
  .cover.discord { background: #5865f2; }
  .body { display: grid; min-width: 0; }
  .body strong { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .body span { font-size: 12px; }
  .live { position: absolute; top: 10px; right: 10px; background: var(--accent-soft); color: var(--accent); }
  .empty { margin-top: 40px; text-align: center; }
  .follows { display: grid; gap: 8px; justify-items: end; }
  .by-id { min-width: 260px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); padding: 8px 12px; font-size: 13px; }
  .by-id summary { cursor: pointer; font-weight: 600; color: var(--accent); }
  .by-id table { width: 100%; border-collapse: collapse; margin-top: 8px; }
  .by-id th, .by-id td { text-align: left; padding: 4px 6px; border-bottom: 1px solid var(--line); }
  .by-id td + td, .by-id th + th { text-align: right; }
  .by-id tfoot th { border-bottom: 0; color: var(--accent); }
  .follow { display: grid; gap: 2px; min-width: 130px; padding: 10px 14px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  .follow span { font-size: 12px; color: var(--muted); font-weight: 600; }
  .follow strong { font-family: var(--disp); font-size: 22px; color: var(--accent); }
</style>
