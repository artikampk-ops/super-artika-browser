<script lang="ts">
  import { onMount } from 'svelte';
  import { api, events, pageKey, type PageKind, type PagesView, type SessionView } from './api';
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';

  // The ID Manager window (Alt+Space): the signed-in user's profiles, to open or close.
  let session = $state<SessionView | null>(null);
  let pages = $state<PagesView>({ active: null, tabs: [], can_reopen: false });

  const entries = $derived.by(() => {
    if (!session) return [];
    const discord = session.workspace.discord_accounts.length ? session.workspace.discord_accounts : [{ id: 0, user_id: session.user.id, name: 'Discord' }];
    return [
      ...session.workspace.profiles.map(p => ({ kind: 'x' as PageKind, id: p.id, name: p.name })),
      ...discord.map(d => ({ kind: 'discord' as PageKind, id: d.id, name: d.name })),
    ];
  });
  const openKeys = $derived(new Set(pages.tabs.map(t => t.key)));

  async function refresh() {
    session = await api.currentView();
    void api.pagesView();
  }

  async function open(kind: PageKind, id: number) {
    await api.openProfile(kind, id);
    await api.focusMain();
    await api.toggleIdManager();
  }

  onMount(() => {
    void refresh();
    const unlisten = [events.pages(v => (pages = v)), events.session(v => (session = v)), events.forcedLogout(() => (session = null))];
    const onFocus = () => void refresh();
    window.addEventListener('focus', onFocus);
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && void api.toggleIdManager();
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('keydown', onKey);
      unlisten.forEach(p => p.then(f => f()));
    };
  });
</script>

<div class="idm">
  <header data-tauri-drag-region>
    <Logo height={18} />
    <span class="title" data-tauri-drag-region>ID Manager</span>
    <span class="chip">Alt+Space</span>
    <button class="icon-btn" onclick={() => api.toggleIdManager()} aria-label="Close"><Icon name="close" size={16} /></button>
  </header>
  <div class="list">
    {#if !session}
      <p class="muted empty">Sign in to ARTIKA to see your profiles.</p>
    {:else}
      {#each entries as e (e.kind + e.id)}
        {@const key = pageKey(session.user.id, e.kind, e.id)}
        <div class="row">
          <span class="dot {e.kind}"><Icon name={e.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
          <span class="name">{e.name}</span>
          <button class="btn small" onclick={() => open(e.kind, e.id)}>{openKeys.has(key) ? 'Resume' : 'Open'}</button>
          {#if openKeys.has(key)}<button class="icon-btn" title="Close its tabs" aria-label="Close {e.name}" onclick={() => api.closeProfile(key)}><Icon name="close" size={14} /></button>{/if}
        </div>
      {/each}
    {/if}
  </div>
  <footer class="muted">Open a profile, or press Alt+Space again to hide.</footer>
</div>

<style>
  .idm { height: 100%; display: grid; grid-template-rows: auto 1fr auto; border: 1px solid var(--accent-line); border-radius: 14px; overflow: hidden; background: var(--side); }
  header { display: flex; align-items: center; gap: 8px; padding: 10px 10px 10px 14px; border-bottom: 1px solid var(--line); background: var(--chrome); }
  .title { flex: 1; font-weight: 700; font-size: 13px; }
  .list { overflow: auto; padding: 8px; display: grid; align-content: start; gap: 2px; }
  .row { display: flex; align-items: center; gap: 10px; padding: 7px 8px; border-radius: 10px; }
  .row:hover { background: var(--hover); }
  .name { flex: 1; min-width: 0; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .dot { flex: none; width: 24px; height: 24px; border-radius: 7px; display: grid; place-items: center; color: #fff; }
  .dot.x { background: #111; }
  .dot.discord { background: #5865f2; }
  .empty { padding: 30px 10px; text-align: center; }
  footer { padding: 8px 12px; font-size: 11px; text-align: center; border-top: 1px solid var(--line); }
</style>
