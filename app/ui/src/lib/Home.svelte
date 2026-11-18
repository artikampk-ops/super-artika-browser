<script lang="ts">
  import type { PageKind, SessionView } from './api';
  import { pageKey } from './api';
  import Icon from './Icon.svelte';

  let { session, liveKeys, onOpen }: { session: SessionView; liveKeys: string[]; onOpen: (kind: PageKind, id: number) => void } = $props();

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
    <label class="search">
      <Icon name="search" size={16} />
      <input placeholder="Find a profile" bind:value={query} />
    </label>
  </header>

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
  .search { display: flex; align-items: center; gap: 8px; height: 40px; padding: 0 12px; border: 1px solid var(--line-2); border-radius: 10px; background: var(--field); color: var(--muted); width: 260px; }
  .search input { border: 0; background: transparent; outline: none; flex: 1; color: var(--text); }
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
</style>
