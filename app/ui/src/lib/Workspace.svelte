<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, events, pageKey, type PageKind, type PagesView, type SessionView } from './api';
  import Home from './Home.svelte';
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';
  import ThemeSwitch from './ThemeSwitch.svelte';

  let { session, version, online, onSignOut }: { session: SessionView; version: string; online: boolean; onSignOut: () => void } = $props();

  let pages = $state<PagesView>({ active: null, live: [] });
  let content: HTMLElement | undefined = $state();
  let error = $state<string | null>(null);
  let opening = $state<string | null>(null);

  const discord = $derived(session.workspace.discord_accounts.length ? session.workspace.discord_accounts : [{ id: 0, user_id: session.user.id, name: 'Discord' }]);
  const entries = $derived([
    ...session.workspace.profiles.map(p => ({ kind: 'x' as PageKind, id: p.id, name: p.name })),
    ...discord.map(d => ({ kind: 'discord' as PageKind, id: d.id, name: d.name })),
  ]);
  const activeEntry = $derived(entries.find(e => pageKey(session.user.id, e.kind, e.id) === pages.active) ?? null);
  const liveKeys = $derived(pages.live.map(p => p.key));
  const name = $derived(session.user.employee_name || session.user.username);

  function reportBounds() {
    if (!content) return;
    const r = content.getBoundingClientRect();
    void api.setPageBounds(r.left, r.top, r.width, r.height);
  }

  async function open(kind: PageKind, id: number) {
    const key = pageKey(session.user.id, kind, id);
    error = null;
    opening = key;
    try {
      reportBounds();
      await api.openProfile(kind, id);
    } catch (e) {
      error = errorText(e);
    } finally {
      opening = null;
    }
  }

  async function goHome() {
    await api.showHome();
  }

  onMount(() => {
    const observer = new ResizeObserver(reportBounds);
    if (content) observer.observe(content);
    window.addEventListener('resize', reportBounds);
    reportBounds();
    const unlisten = [events.pages(v => (pages = v))];
    // Ctrl+1..9 opens the Nth profile, Ctrl+H goes Home (while the shell has focus).
    const onKey = (e: KeyboardEvent) => {
      if (!e.ctrlKey) return;
      if (/^[1-9]$/.test(e.key)) {
        const entry = entries[Number(e.key) - 1];
        if (entry) {
          e.preventDefault();
          void open(entry.kind, entry.id);
        }
      } else if (e.key.toLowerCase() === 'h') {
        e.preventDefault();
        void goHome();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', reportBounds);
      window.removeEventListener('keydown', onKey);
      unlisten.forEach(p => p.then(f => f()));
    };
  });
</script>

<div class="frame">
  <nav class="side">
    <button class="brand" onclick={goHome} title="Home (Ctrl+H)"><Logo height={24} /></button>
    <button class="item" class:on={!pages.active} onclick={goHome}><Icon name="home" /> Home</button>
    <div class="group">Profiles</div>
    <div class="list">
      {#each entries as entry, i (entry.kind + entry.id)}
        {@const key = pageKey(session.user.id, entry.kind, entry.id)}
        <button class="item" class:on={pages.active === key} onclick={() => open(entry.kind, entry.id)} title={i < 9 ? `Ctrl+${i + 1}` : ''}>
          <span class="dot {entry.kind}"><Icon name={entry.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
          <span class="label">{entry.name}</span>
          {#if opening === key}<span class="muted small">…</span>{:else if liveKeys.includes(key)}<span class="live" title="Loaded"></span>{/if}
        </button>
      {/each}
    </div>
    <div class="me">
      <div class="who">
        <strong>{name}</strong>
        <span class="muted small"><span class="role">{session.user.role.replaceAll('_', ' ')}</span> · v{version}</span>
      </div>
      <ThemeSwitch />
      <button class="icon-btn" onclick={onSignOut} title="Sign out" aria-label="Sign out"><Icon name="logout" /></button>
    </div>
  </nav>

  <section class="main">
    <div class="toolbar">
      <button class="icon-btn" disabled={!pages.active} onclick={() => api.pageAction('back')} aria-label="Back"><Icon name="back" /></button>
      <button class="icon-btn" disabled={!pages.active} onclick={() => api.pageAction('forward')} aria-label="Forward"><Icon name="forward" /></button>
      <button class="icon-btn" disabled={!pages.active} onclick={() => api.pageAction('reload')} aria-label="Reload"><Icon name="reload" /></button>
      <div class="title">
        {#if activeEntry}
          <strong>{activeEntry.name}</strong><span class="muted">{activeEntry.kind === 'x' ? 'X' : 'Discord'}</span>
        {:else}
          <strong>Home</strong>
        {/if}
      </div>
      {#if !online}<span class="chip warn">Offline · retrying</span>{/if}
      {#if error}<span class="chip warn" title={error}>{error}</span>{/if}
    </div>
    <div class="content" bind:this={content}>
      {#if !pages.active}
        <Home {session} {liveKeys} onOpen={open} />
      {/if}
    </div>
  </section>
</div>

<style>
  .frame { display: grid; grid-template-columns: 248px 1fr; height: 100%; }
  .side { display: grid; grid-template-rows: auto auto auto 1fr auto; gap: 4px; padding: 14px 10px; background: var(--side); border-right: 1px solid var(--line); min-height: 0; }
  .brand { border: 0; background: none; padding: 6px 10px 14px; text-align: left; }
  .group { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); padding: 14px 10px 6px; }
  .list { overflow: auto; display: grid; align-content: start; gap: 2px; }
  .item { display: flex; align-items: center; gap: 10px; height: 38px; padding: 0 10px; border: 0; border-radius: 9px; background: transparent; text-align: left; color: var(--text); font-weight: 600; }
  .item:hover { background: var(--hover); }
  .item.on { background: var(--accent-soft); color: var(--accent); }
  .item .label { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .dot { flex: none; width: 22px; height: 22px; border-radius: 6px; display: grid; place-items: center; color: #fff; }
  .dot.x { background: #111; }
  .dot.discord { background: #5865f2; }
  .live { width: 7px; height: 7px; border-radius: 50%; background: var(--ok); }
  .me { display: flex; align-items: center; gap: 4px; border-top: 1px solid var(--line); padding: 12px 4px 0; }
  .who { flex: 1; display: grid; min-width: 0; padding-left: 6px; }
  .who strong { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .small { font-size: 11px; }
  .role { text-transform: capitalize; }
  .main { display: grid; grid-template-rows: 48px 1fr; min-width: 0; min-height: 0; }
  .toolbar { display: flex; align-items: center; gap: 4px; padding: 0 10px; border-bottom: 1px solid var(--line); background: var(--side); }
  .title { flex: 1; display: flex; align-items: baseline; gap: 8px; padding-left: 8px; min-width: 0; }
  .title strong { font-family: var(--disp); }
  .content { position: relative; min-height: 0; background: var(--bg); }
</style>
