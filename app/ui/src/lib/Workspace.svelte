<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, events, pageKey, type DirectoryUser, type PageKind, type PagesView, type SessionView, type Workspace as WorkspaceData } from './api';
  import Home from './Home.svelte';
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';
  import People from './People.svelte';
  import Profiles from './Profiles.svelte';
  import ThemeSwitch from './ThemeSwitch.svelte';
  import { canManage, displayName, isAdmin, roleLabel } from './roles';

  let { session, version, online, onSignOut }: { session: SessionView; version: string; online: boolean; onSignOut: () => void } = $props();

  type View = 'home' | 'people' | 'profiles';
  let view = $state<View>('home');
  let pages = $state<PagesView>({ active: null, live: [] });
  let content: HTMLElement | undefined = $state();
  let error = $state<string | null>(null);
  let opening = $state<string | null>(null);
  /** Other people's workspaces opened from People, for naming their pages. */
  let others = $state<Record<number, { name: string; workspace: WorkspaceData }>>({});

  const me = $derived(session.user);
  const showPeople = $derived(isAdmin(me.role) || canManage(me.role));
  const showProfiles = $derived(isAdmin(me.role));
  const discord = $derived(session.workspace.discord_accounts.length ? session.workspace.discord_accounts : [{ id: 0, user_id: me.id, name: 'Discord' }]);
  const entries = $derived([
    ...session.workspace.profiles.map(p => ({ kind: 'x' as PageKind, id: p.id, name: p.name })),
    ...discord.map(d => ({ kind: 'discord' as PageKind, id: d.id, name: d.name })),
  ]);
  const teamPages = $derived(
    pages.live
      .filter(p => p.owner !== me.id)
      .map(p => {
        const o = others[p.owner];
        const name = p.kind === 'x' ? o?.workspace.profiles.find(x => x.id === p.id)?.name : (o?.workspace.discord_accounts.find(a => a.id === p.id)?.name ?? 'Discord');
        return { ...p, name: name ?? 'Profile', ownerName: o?.name ?? `User ${p.owner}` };
      }),
  );
  const active = $derived.by(() => {
    if (!pages.active) return null;
    const own = entries.find(e => pageKey(me.id, e.kind, e.id) === pages.active);
    if (own) return { ...own, ownerName: null as string | null };
    const team = teamPages.find(t => t.key === pages.active);
    return team ? { kind: team.kind, id: team.id, name: team.name, ownerName: team.ownerName } : null;
  });
  const liveKeys = $derived(pages.live.map(p => p.key));
  const name = $derived(displayName(me));

  function reportBounds() {
    if (!content) return;
    const r = content.getBoundingClientRect();
    void api.setPageBounds(r.left, r.top, r.width, r.height);
  }

  async function open(kind: PageKind, id: number, owner?: number) {
    const key = pageKey(owner ?? me.id, kind, id);
    error = null;
    opening = key;
    try {
      reportBounds();
      await api.openProfile(kind, id, owner);
    } catch (e) {
      error = errorText(e);
    } finally {
      opening = null;
    }
  }

  function openForPerson(kind: PageKind, id: number, person: DirectoryUser, workspace: WorkspaceData) {
    if (person.id === me.id) return open(kind, id);
    others[person.id] = { name: displayName(person), workspace };
    return open(kind, id, person.id);
  }

  async function show(next: View) {
    view = next;
    error = null;
    if (pages.active) await api.showHome();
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
        void show('home');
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
    <button class="brand" onclick={() => show('home')} title="Home (Ctrl+H)"><Logo height={24} /></button>
    <div class="nav">
      <button class="item" class:on={!pages.active && view === 'home'} onclick={() => show('home')}><Icon name="home" /> Home</button>
      {#if showPeople}<button class="item" class:on={!pages.active && view === 'people'} onclick={() => show('people')}><Icon name="users" /> People</button>{/if}
      {#if showProfiles}<button class="item" class:on={!pages.active && view === 'profiles'} onclick={() => show('profiles')}><Icon name="layers" /> X profiles</button>{/if}
    </div>
    <div class="list">
      <div class="group">My profiles</div>
      {#each entries as entry, i (entry.kind + entry.id)}
        {@const key = pageKey(me.id, entry.kind, entry.id)}
        <button class="item" class:on={pages.active === key} onclick={() => open(entry.kind, entry.id)} title={i < 9 ? `Ctrl+${i + 1}` : ''}>
          <span class="dot {entry.kind}"><Icon name={entry.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
          <span class="label">{entry.name}</span>
          {#if opening === key}<span class="muted small">…</span>{:else if liveKeys.includes(key)}<span class="live" title="Loaded"></span>{/if}
        </button>
      {/each}
      {#if teamPages.length}
        <div class="group">Team pages</div>
        {#each teamPages as t (t.key)}
          <button class="item two" class:on={pages.active === t.key} onclick={() => open(t.kind, t.id, t.owner)}>
            <span class="dot {t.kind}"><Icon name={t.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
            <span class="label"><span>{t.name}</span><span class="muted small">{t.ownerName}</span></span>
            <span class="live" title="Loaded"></span>
          </button>
        {/each}
      {/if}
    </div>
    <div class="me">
      <div class="who">
        <strong>{name}</strong>
        <span class="muted small">{roleLabel(me.role)} · v{version}</span>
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
        {#if active}
          <strong>{active.name}</strong><span class="muted">{active.kind === 'x' ? 'X' : 'Discord'}</span>
          {#if active.ownerName}<span class="chip accent">{active.ownerName}’s workspace</span>{/if}
        {:else}
          <strong>{view === 'people' ? 'People' : view === 'profiles' ? 'X profiles' : 'Home'}</strong>
        {/if}
      </div>
      {#if !online}<span class="chip warn">Offline · retrying</span>{/if}
      {#if error}<span class="chip warn" title={error}>{error}</span>{/if}
    </div>
    <div class="content" bind:this={content}>
      {#if !pages.active}
        {#if view === 'people' && showPeople}
          <People {session} {liveKeys} onOpen={openForPerson} />
        {:else if view === 'profiles' && showProfiles}
          <Profiles />
        {:else}
          <Home {session} {liveKeys} onOpen={open} />
        {/if}
      {/if}
    </div>
  </section>
</div>

<style>
  .frame { display: grid; grid-template-columns: 248px 1fr; height: 100%; }
  .side { display: grid; grid-template-rows: auto auto 1fr auto; gap: 4px; padding: 14px 10px; background: var(--side); border-right: 1px solid var(--line); min-height: 0; }
  .brand { border: 0; background: none; padding: 6px 10px 14px; text-align: left; }
  .nav { display: grid; gap: 2px; }
  .group { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); padding: 14px 10px 6px; }
  .list { overflow: auto; display: grid; align-content: start; gap: 2px; min-height: 0; }
  .item { display: flex; align-items: center; gap: 10px; height: 38px; padding: 0 10px; border: 0; border-radius: 9px; background: transparent; text-align: left; color: var(--text); font-weight: 600; }
  .item.two { height: 44px; }
  .item:hover { background: var(--hover); }
  .item.on { background: var(--accent-soft); color: var(--accent); }
  .item .label { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; display: grid; }
  .item .label span { overflow: hidden; text-overflow: ellipsis; }
  .dot { flex: none; width: 22px; height: 22px; border-radius: 6px; display: grid; place-items: center; color: #fff; }
  .dot.x { background: #111; }
  .dot.discord { background: #5865f2; }
  .live { flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--ok); }
  .me { display: flex; align-items: center; gap: 4px; border-top: 1px solid var(--line); padding: 12px 4px 0; }
  .who { flex: 1; display: grid; min-width: 0; padding-left: 6px; }
  .who strong { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .small { font-size: 11px; font-weight: 500; }
  .main { display: grid; grid-template-rows: 48px 1fr; min-width: 0; min-height: 0; }
  .toolbar { display: flex; align-items: center; gap: 4px; padding: 0 10px; border-bottom: 1px solid var(--line); background: var(--side); }
  .title { flex: 1; display: flex; align-items: center; gap: 8px; padding-left: 8px; min-width: 0; }
  .title strong { font-family: var(--disp); }
  .content { position: relative; min-height: 0; background: var(--bg); }
</style>
