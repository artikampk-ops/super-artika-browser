<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, events, pageKey, type DirectoryUser, type DownloadView, type IndexEntry, type InboxView, type Notice, type UpdateReady, type PageKind, type PagesView, type SessionView, type Workspace as WorkspaceData } from './api';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import Dashboard from './Dashboard.svelte';
  import Home from './Home.svelte';
  import Inbox from './Inbox.svelte';
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';
  import People from './People.svelte';
  import Profiles from './Profiles.svelte';
  import SavedLogins from './SavedLogins.svelte';
  import ThemeSwitch from './ThemeSwitch.svelte';
  import { canManage, displayName, isAdmin, roleLabel } from './roles';
  import { loadNoticeFilter, NOTICE_TYPE_LABEL, noticeType, passesNoticeFilter, saveNoticeFilter, type NoticeFilter } from './noticeFilter';

  let { session, version, online, onSignOut, onBoost }: { session: SessionView; version: string; online: boolean; onSignOut: () => void; onBoost: () => Promise<void> } = $props();
  let boostAsk = $state(false);
  let update = $state<UpdateReady | null>(null);
  let updating = $state(false);
  async function restartToUpdate() {
    updating = true;
    try {
      await api.installUpdate();
    } catch (e) {
      error = errorText(e);
      updating = false;
    }
  }

  type View = 'home' | 'people' | 'profiles' | 'inbox' | 'logins' | 'person';
  let view = $state<View>('home');
  let pages = $state<PagesView>({ active: null, tabs: [], can_reopen: false });
  let address: HTMLInputElement | undefined = $state();
  let typed = $state<string | null>(null);
  let inbox = $state<InboxView>({ items: [], counts: {} });
  // Which notifications show and pop up (Team Leader panel: own IDs, all rooms, one ID; X
  // and Discord separately). Kept on this PC.
  let noticeFilter = $state<NoticeFilter>(loadNoticeFilter());
  $effect(() => saveNoticeFilter(noticeFilter));
  const manager = $derived(['sales_head', 'team_lead', 'assistant_team_lead', 'admin', 'super_admin'].includes(session.user.role));
  // Two separate rings: X and Discord, each with its unread count and its own panel.
  const unreadShown = $derived(inbox.items.filter(n => !n.read && passesNoticeFilter(n, noticeFilter, session.user.id)));
  const unreadX = $derived(unreadShown.filter(n => n.kind === 'x').length);
  const unreadDiscord = $derived(unreadShown.filter(n => n.kind !== 'x').length);
  let inboxPlatform = $state<'x' | 'discord'>('x');
  // The pop-ups in the top bar, one for X and one for Discord: the newest notification of
  // each that passes the filter, with its type (message, follow, ...), for 10 s.
  type Pop = { n: Notice; more: number };
  let popups = $state<{ x: Pop | null; discord: Pop | null }>({ x: null, discord: null });
  const popupTimers: Record<string, ReturnType<typeof setTimeout> | undefined> = {};
  function showPopup(n: Notice) {
    if (!passesNoticeFilter(n, noticeFilter, session.user.id)) return;
    const kind = n.kind === 'x' ? 'x' : 'discord';
    const before = popups[kind];
    popups[kind] = { n, more: before ? before.more + 1 : 0 };
    clearTimeout(popupTimers[kind]);
    popupTimers[kind] = setTimeout(() => (popups[kind] = null), 10000);
    // Also a Windows notification when the window is closed to the tray or in the background.
    const site = kind === 'x' ? 'X' : 'Discord';
    void api.desktopNotify(`${site} · ${NOTICE_TYPE_LABEL[noticeType(n)]} · ${profileName(n)}`, n.body ? `${n.title} — ${n.body}` : n.title).catch(() => {});
  }
  let content: HTMLElement | undefined = $state();
  let error = $state<string | null>(null);
  let opening = $state<string | null>(null);
  // The last downloaded file, shown for a few seconds.
  let downloaded = $state<DownloadView | null>(null);
  let downloadTimer: ReturnType<typeof setTimeout> | undefined;
  function showDownload(d: DownloadView) {
    downloaded = d;
    clearTimeout(downloadTimer);
    downloadTimer = setTimeout(() => (downloaded = null), 8000);
  }
  // The left bar (as 1.3.x): while a page is shown it hides to a thin edge and slides out
  // when the mouse touches the left edge; the menu button pins it open.
  function loadPinned() {
    try {
      return localStorage.getItem('artika.sidebarPinned') === '1';
    } catch {
      return false;
    }
  }
  let sidePinned = $state(loadPinned());
  let sideHover = $state(false);
  let sideTimer: ReturnType<typeof setTimeout> | undefined;
  function setPinned(v: boolean) {
    sidePinned = v;
    try {
      localStorage.setItem('artika.sidebarPinned', v ? '1' : '0');
    } catch {
      /* not remembered */
    }
  }
  function sideEnter() {
    clearTimeout(sideTimer);
    sideHover = true;
  }
  function sideLeave() {
    clearTimeout(sideTimer);
    sideTimer = setTimeout(() => (sideHover = false), 250);
  }
  /** Other people's workspaces opened from People, for naming their pages. */
  let others = $state<Record<number, { name: string; workspace: WorkspaceData }>>({});

  const me = $derived(session.user);
  // Admins and managers get the 1.3.x dashboards (Command Center / Team Dashboard) as
  // their home; People, X profiles and Saved logins live in its tabs, as before.
  const dashboard = $derived(isAdmin(me.role) || canManage(me.role));
  const showPeople = false;
  const showProfiles = false;
  const showLogins = false;
  // A person's workspace opened from the dashboard (1.3.x "<name>'s profiles").
  let person = $state<DirectoryUser | null>(null);
  // Tab strip drag and drop.
  let dragging = $state<number | null>(null);
  let dropOn = $state<number | null>(null);
  let dropAfter = $state(false);
  const personEntries = $derived.by(() => {
    if (!person || person.id === me.id) return [];
    const ws = others[person.id]?.workspace;
    if (!ws) return [];
    const discord = ws.discord_accounts.length ? ws.discord_accounts : [{ id: 0, user_id: person.id, name: 'Discord' }];
    return [...ws.profiles.map(p => ({ kind: 'x' as PageKind, id: p.id, name: p.name })), ...discord.map(d => ({ kind: 'discord' as PageKind, id: d.id, name: d.name }))];
  });

  async function openPerson(p: DirectoryUser) {
    person = p;
    await show('person');
    if (p.id === me.id) return;
    try {
      others[p.id] = { name: displayName(p), workspace: await api.userWorkspace(p.id) };
    } catch (e) {
      error = errorText(e);
    }
  }

  /** A profile picked in the X/Discord ID search: own, or a team member's (whose
   *  workspace is fetched first, so it can be opened and named in the sidebar). */
  async function openId(e: IndexEntry) {
    if (e.owner === me.id) return open(e.kind, e.profile);
    // A reserve ID (assigned to nobody), opened by an admin to sign in before moving it.
    if (e.owner === 0) {
      const profiles = (others[0]?.workspace.profiles ?? []).filter(p => p.id !== e.profile);
      others[0] = { name: 'Reserve', workspace: { user_id: 0, actor_role: me.role, username: 'reserve', employee_name: 'Reserve', maintenance: false, profiles: [...profiles, { id: e.profile, name: e.name }], discord_accounts: [] } };
      return open(e.kind, e.profile, 0);
    }
    const workspace = others[e.owner]?.workspace ?? (await api.userWorkspace(e.owner));
    others[e.owner] = { name: e.owner_name || e.owner_username, workspace };
    return open(e.kind, e.profile, e.owner);
  }

  function backToDashboard() {
    person = null;
    void show('home');
  }
  const discord = $derived(session.workspace.discord_accounts.length ? session.workspace.discord_accounts : [{ id: 0, user_id: me.id, name: 'Discord' }]);
  const entries = $derived([
    ...session.workspace.profiles.map(p => ({ kind: 'x' as PageKind, id: p.id, name: p.name })),
    ...discord.map(d => ({ kind: 'discord' as PageKind, id: d.id, name: d.name })),
  ]);
  const activeTab = $derived(pages.tabs.find(t => t.id === pages.active) ?? null);
  const activeKey = $derived(activeTab?.key ?? null);
  /** Profiles with at least one tab, and those with a loaded tab. */
  const openKeys = $derived([...new Set(pages.tabs.map(t => t.key))]);
  const liveKeys = $derived([...new Set(pages.tabs.filter(t => t.live).map(t => t.key))]);
  const strip = $derived(activeTab ? pages.tabs.filter(t => t.key === activeTab.key) : []);
  // Names of team profiles opened before (restored tabs, sign-ins received for the team):
  // the search index knows every profile in reach.
  let indexNames = $state<Map<string, { name: string; ownerName: string }>>(new Map());
  async function loadIndexNames() {
    try {
      const entries = await api.searchIndex();
      indexNames = new Map(entries.map(e => [pageKey(e.owner, e.kind, e.profile), { name: e.name, ownerName: e.owner_name || e.owner_username }]));
    } catch {
      /* names fall back to generic labels */
    }
  }
  const teamPages = $derived(
    [...new Map(pages.tabs.filter(t => t.owner !== me.id).map(t => [t.key, t])).values()].map(t => {
      const o = others[t.owner];
      const known = indexNames.get(t.key);
      const name = t.kind === 'x' ? o?.workspace.profiles.find(x => x.id === t.profile)?.name : (o?.workspace.discord_accounts.find(a => a.id === t.profile)?.name ?? (t.profile === 0 ? 'Discord' : undefined));
      return { ...t, name: name ?? known?.name ?? 'Profile', ownerName: o?.name ?? known?.ownerName ?? (t.owner === 0 ? 'Reserve' : `User ${t.owner}`) };
    }),
  );
  // Look names up again when a team page shows up that is not named yet.
  // (once per profile, so a page update never triggers another fetch)
  const indexTried = new Set<string>();
  $effect(() => {
    const missing = pages.tabs.filter(t => t.owner !== me.id && !others[t.owner] && !indexNames.has(t.key) && !indexTried.has(t.key));
    if (!missing.length) return;
    missing.forEach(t => indexTried.add(t.key));
    void loadIndexNames();
  });
  const active = $derived.by(() => {
    if (!activeTab) return null;
    const own = entries.find(e => pageKey(me.id, e.kind, e.id) === activeTab.key);
    if (own) return { ...own, ownerName: null as string | null };
    const team = teamPages.find(t => t.key === activeTab.key);
    return team ? { kind: team.kind, id: team.profile, name: team.name, ownerName: team.ownerName } : null;
  });
  const addressText = $derived(typed ?? activeTab?.url ?? '');
  // The signed-in user's other IDs of the shown tab's site, for "Open in another ID".
  const otherIds = $derived(activeTab && activeTab.owner === me.id ? entries.filter(e => e.kind === activeTab.kind && pageKey(me.id, e.kind, e.id) !== activeTab.key) : []);
  function openInOther(e: Event & { currentTarget: HTMLSelectElement }) {
    const pick = otherIds[Number(e.currentTarget.value)];
    e.currentTarget.value = '';
    if (pick) void run(() => api.openInProfile(pick.kind, pick.id));
  }

  function tabLabel(t: { title: string; url: string }) {
    const title = t.title.replace(/\s*[/|]\s*(X|Discord)$/i, '').trim();
    if (title) return title;
    try {
      return new URL(t.url).host;
    } catch {
      return 'New tab';
    }
  }

  async function run(action: () => Promise<void>) {
    error = null;
    try {
      await action();
    } catch (e) {
      error = errorText(e);
    }
  }

  async function go(e: SubmitEvent) {
    e.preventDefault();
    const text = typed;
    if (!text) return;
    await run(async () => {
      if (activeTab) await api.navigate(text);
      typed = null;
      address?.blur();
    });
  }

  function focusAddress() {
    if (!activeTab || !address) return;
    address.focus();
    address.select();
  }

  function profileName(n: Notice) {
    if (n.owner === me.id) return entries.find(e => e.kind === n.kind && e.id === n.profile)?.name ?? 'Profile';
    const o = others[n.owner];
    const name = n.profile_name || (n.kind === 'x' ? o?.workspace.profiles.find(x => x.id === n.profile)?.name : o?.workspace.discord_accounts.find(a => a.id === n.profile)?.name);
    return `${name ?? 'Profile'} · ${n.owner_name || o?.name || 'team'}`;
  }

  function openNotice(n: Notice) {
    void api.inboxRead(n.id);
    if (n.owner === me.id) return void open(n.kind, n.profile);
    // A team member's ID: their workspace is fetched first (as from the ID search).
    void openId({ kind: n.kind, profile: n.profile, name: n.profile_name, owner: n.owner, owner_username: n.owner_name, owner_name: n.owner_name || null, owner_role: 'employee' });
  }

  function shortcut(name: string) {
    if (name === 'home') void show('home');
    else if (name === 'address') focusAddress();
    else if (name.startsWith('profile-')) {
      const entry = entries[Number(name.slice(8)) - 1];
      if (entry) void open(entry.kind, entry.id);
    }
  }
  const name = $derived(displayName(me));

  function reportBounds() {
    if (!content) return;
    const r = content.getBoundingClientRect();
    // devicePixelRatio includes any zoom of the shell (Windows' "Make text bigger" setting
    // zooms it), so the app can turn these CSS pixels into window units.
    void api.setPageBounds(r.left, r.top, r.width, r.height, window.devicePixelRatio);
  }

  async function open(kind: PageKind, id: number, owner?: number) {
    const key = pageKey(owner ?? me.id, kind, id);
    error = null;
    clearTimeout(sideTimer);
    sideHover = false;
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

  // Google image search: a picture in the shown page, or one from the PC (opens Google
  // Lens in a new tab of the shown ID, with matching images and the sites they are on).
  let imageMenu = $state(false);
  let imageFile: HTMLInputElement | undefined = $state();
  async function uploadForSearch(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = '';
    if (!file) return;
    imageMenu = false;
    if (file.size > 20_000_000) {
      error = 'That picture is too big (20 MB at most).';
      return;
    }
    const data = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result).replace(/^data:[^,]*,/, ''));
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });
    await run(() => api.imageSearchUpload(file.name, file.type || 'image/jpeg', data));
  }

  // Restore Tabs: brings back the tabs closed lately (each where it was, still signed in).
  let restoredNote = $state<string | null>(null);
  async function restoreTabs() {
    try {
      const n = await api.restoreTabs();
      restoredNote = `${n} tab${n === 1 ? '' : 's'} restored`;
    } catch (e) {
      restoredNote = errorText(e);
    }
    setTimeout(() => (restoredNote = null), 5000);
  }

  // Where the bell was opened from (a page, or another screen), for the inbox's Back.
  let beforeInbox = $state<{ tab: number | null; view: View } | null>(null);

  async function show(next: View) {
    if (next === 'inbox' && view !== 'inbox') beforeInbox = { tab: pages.active, view };
    view = next;
    error = null;
    if (pages.active) await api.showHome();
  }

  /** The inbox's Back: to the page or screen the bell was opened from. */
  async function leaveInbox() {
    const back = beforeInbox ?? { tab: null, view: 'home' as View };
    beforeInbox = null;
    view = back.view;
    if (back.tab !== null && pages.tabs.some(t => t.id === back.tab)) await run(() => api.showTab(back.tab!));
  }

  onMount(() => {
    const observer = new ResizeObserver(reportBounds);
    if (content) observer.observe(content);
    window.addEventListener('resize', reportBounds);
    // A zoom change (Windows text size, display scale) can land after the resize that came
    // with it, so report again whenever devicePixelRatio itself changes.
    let ratioQuery: MediaQueryList | null = null;
    const watchRatio = () => {
      ratioQuery?.removeEventListener('change', onRatio);
      ratioQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      ratioQuery.addEventListener('change', onRatio);
    };
    const onRatio = () => {
      reportBounds();
      watchRatio();
    };
    watchRatio();
    reportBounds();
    const unlisten = [events.pages(v => (pages = v)), events.shortcut(shortcut), events.inbox(v => (inbox = v)), events.updateReady(v => (update = v)), events.download(showDownload), events.noticePopup(showPopup)];
    void api.updateReady().then(v => (update = v));
    void api.inbox().then(v => (inbox = v));
    // The same shortcuts as inside the pages (inject.js), while the shell has the keyboard.
    const onKey = (e: KeyboardEvent) => {
      const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
      if (k === 'F5' && !e.ctrlKey) {
        e.preventDefault();
        if (activeTab) void api.pageAction('reload');
        return;
      }
      if (!e.ctrlKey || e.altKey) return;
      if (/^[1-9]$/.test(k)) shortcut(`profile-${k}`);
      else if (k === 'h') shortcut('home');
      else if (k === 'l') focusAddress();
      else if (k === 't' && e.shiftKey) void run(() => api.reopenTab());
      else if (k === 't' && activeTab) void run(() => api.newTab());
      else if (k === 'w' && activeTab) void run(() => api.closeTab(activeTab.id));
      else if (k === 'Tab' && activeTab) void run(() => api.cycleTab(!e.shiftKey));
      else if ((k === '=' || k === '+') && activeTab) void run(() => api.zoomPage('in'));
      else if ((k === '-' || k === '_') && activeTab) void run(() => api.zoomPage('out'));
      else if (k === '0' && activeTab) void run(() => api.zoomPage('reset'));
      else return;
      e.preventDefault();
    };
    window.addEventListener('keydown', onKey);
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', reportBounds);
      ratioQuery?.removeEventListener('change', onRatio);
      window.removeEventListener('keydown', onKey);
      unlisten.forEach(p => p.then(f => f()));
    };
  });
</script>

<div class="frame" class:collapsed={!!pages.active && !sidePinned && !sideHover}>
  <nav class="side" onmouseenter={sideEnter} onmouseleave={sideLeave}>
    <button class="brand" onclick={() => show('home')} title="Home (Ctrl+H)"><Logo height={24} /></button>
    <div class="nav">
      <button class="item" class:on={!pages.active && view === 'home'} onclick={backToDashboard}><Icon name={dashboard ? 'users' : 'home'} /> {dashboard ? 'Dashboard' : 'Home'}</button>
      {#if showPeople}<button class="item" class:on={!pages.active && view === 'people'} onclick={() => show('people')}><Icon name="users" /> People</button>{/if}
      {#if showProfiles}<button class="item" class:on={!pages.active && view === 'profiles'} onclick={() => show('profiles')}><Icon name="layers" /> X profiles</button>{/if}
      {#if showLogins}<button class="item" class:on={!pages.active && view === 'logins'} onclick={() => show('logins')}><Icon name="key" /> Saved logins</button>{/if}
    </div>
    <div class="list">
      <div class="group">My profiles</div>
      {#each entries as entry, i (entry.kind + entry.id)}
        {@const key = pageKey(me.id, entry.kind, entry.id)}
        <button class="item" class:on={activeKey === key} onclick={() => open(entry.kind, entry.id)} title={i < 9 ? `Ctrl+${i + 1}` : ''}>
          <span class="dot {entry.kind}"><Icon name={entry.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
          <span class="label">{entry.name}</span>
          {#if inbox.counts[key]}<span class="count" title="Unread">{inbox.counts[key] > 99 ? '99+' : inbox.counts[key]}</span>{/if}
          {#if opening === key}<span class="muted small">…</span>{:else if liveKeys.includes(key)}<span class="live" title="Online: loaded, switching is instant"></span>{:else if openKeys.includes(key)}<span class="live off" title="Offline: its tabs are kept and reload when you open it"></span>{/if}
        </button>
      {/each}
      {#if person && personEntries.length}
        <div class="group person-head"><span>{displayName(person)}’s profiles</span></div>
        {#each personEntries as entry (entry.kind + entry.id)}
          {@const key = pageKey(person.id, entry.kind, entry.id)}
          <button class="item" class:on={activeKey === key} onclick={() => person && open(entry.kind, entry.id, person.id)}>
            <span class="dot {entry.kind}"><Icon name={entry.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
            <span class="label">{entry.name}</span>
            {#if liveKeys.includes(key)}<span class="live" title="Online"></span>{:else if openKeys.includes(key)}<span class="live off" title="Offline: reloads when opened"></span>{/if}
          </button>
        {/each}
        <button class="item back-item" onclick={backToDashboard}><Icon name="back" size={15} /> Back to {isAdmin(me.role) ? 'Command Center' : 'team'}</button>
      {/if}
      {#if teamPages.filter(t => t.owner !== person?.id).length}
        <div class="group">Team pages</div>
        {#each teamPages.filter(t => t.owner !== person?.id) as t (t.key)}
          <button class="item two" class:on={activeKey === t.key} onclick={() => open(t.kind, t.profile, t.owner)}>
            <span class="dot {t.kind}"><Icon name={t.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
            <span class="label"><span>{t.name}</span><span class="muted small">{t.ownerName}</span></span>
            {#if liveKeys.includes(t.key)}<span class="live" title="Online"></span>{:else}<span class="live off" title="Offline: reloads when opened"></span>{/if}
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
    <div class="strip">
      {#if active}
        <button class="btn small back-page" onclick={() => show(view)} title={view === 'person' && person ? `Back to ${displayName(person)}’s page` : 'Back to the page you opened this ID from'}><Icon name="back" size={15} /> Back</button>
        <button class="icon-btn pin" class:on={sidePinned} onclick={() => setPinned(!sidePinned)} aria-label={sidePinned ? 'Unpin the left bar' : 'Pin the left bar open'} title={sidePinned ? 'Unpin the left bar (it then opens when the mouse touches the left edge)' : 'Keep the left bar open'}><Icon name={sidePinned ? 'pin' : 'menu'} size={16} /></button>
        <span class="who-tab"><span class="dot {active.kind}"><Icon name={active.kind === 'x' ? 'x' : 'discord'} size={11} /></span>{active.name}{#if active.ownerName}<span class="chip accent">{active.ownerName}</span>{/if}</span>
        <div class="tabs" role="tablist">
          {#each strip as t (t.id)}
            <div class="tab" class:on={t.id === pages.active} class:asleep={!t.live} class:drop-before={dropOn === t.id && !dropAfter} class:drop-after={dropOn === t.id && dropAfter}
              role="tab" tabindex="-1" aria-selected={t.id === pages.active} title={t.url} draggable="true"
              ondragstart={e => { dragging = t.id; e.dataTransfer?.setData('text/plain', String(t.id)); if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move'; }}
              ondragover={e => { if (dragging == null || dragging === t.id) return; e.preventDefault(); const r = e.currentTarget.getBoundingClientRect(); dropOn = t.id; dropAfter = e.clientX > r.left + r.width / 2; }}
              ondragleave={() => { if (dropOn === t.id) dropOn = null; }}
              ondrop={e => { e.preventDefault(); const id = dragging; const after = dropAfter; dragging = null; dropOn = null; if (id != null && id !== t.id) void run(() => api.moveTab(id, t.id, after)); }}
              ondragend={() => { dragging = null; dropOn = null; }}
              onauxclick={e => { if (e.button === 1) { e.preventDefault(); void run(() => api.closeTab(t.id)); } }}>
              <button class="tab-main" onclick={() => run(() => api.showTab(t.id))}>{tabLabel(t)}</button>
              <button class="tab-x" onclick={() => run(() => api.closeTab(t.id))} aria-label="Close tab" title="Close tab (Ctrl+W)"><Icon name="close" size={12} /></button>
            </div>
          {/each}
          <button class="icon-btn new" onclick={() => run(() => api.newTab())} aria-label="New tab" title="New tab (Ctrl+T)"><Icon name="plus" size={16} /></button>
          {#if pages.can_reopen}<button class="icon-btn new" onclick={() => run(() => api.reopenTab())} aria-label="Reopen closed tab" title="Reopen the tab you closed last (Ctrl+Shift+T)"><Icon name="back" size={15} /></button>{/if}
          {#if pages.can_reopen}<button class="btn small" onclick={restoreTabs} title="Restore Tabs: bring back every tab closed lately, where it was and still signed in"><Icon name="restore" size={14} /> Restore tabs</button>{/if}
          {#if restoredNote}<span class="chip">{restoredNote}</span>{/if}
        </div>
      {:else}
        <strong class="screen">{view === 'person' && person ? `${displayName(person)}’s profiles` : ({ people: 'People', profiles: 'X profiles', inbox: 'Notifications', logins: 'Saved logins', person: 'Profiles', home: dashboard ? (isAdmin(me.role) ? 'Command Center' : 'Team Dashboard') : 'Home' })[view]}</strong>
      {/if}
    </div>
    <div class="toolbar">
      <button class="icon-btn" disabled={!activeTab} onclick={() => api.pageAction('back')} aria-label="Back"><Icon name="back" /></button>
      <button class="icon-btn" disabled={!activeTab} onclick={() => api.pageAction('forward')} aria-label="Forward"><Icon name="forward" /></button>
      <button class="icon-btn" disabled={!activeTab} onclick={() => api.pageAction('reload')} aria-label="Reload" title="Reload (F5)"><Icon name="reload" /></button>
      {#if activeTab?.kind === 'x'}<button class="btn small chat-btn" onclick={() => api.pageAction('chat')} title="Open X Chat in this tab, without reloading"><Icon name="chat" size={15} /> Chat</button>{/if}
      <form class="address" onsubmit={go}>
        <input bind:this={address} value={addressText} disabled={!activeTab} placeholder={activeTab ? '' : 'Open a profile to browse'} spellcheck="false" aria-label="Address (Ctrl+L)"
          oninput={e => (typed = e.currentTarget.value)} onblur={() => (typed = null)} onkeydown={e => e.key === 'Escape' && (typed = null, address?.blur())} />
      </form>
      {#if activeTab && Math.abs(activeTab.zoom - 1) > 0.001}
        <span class="zoom" role="group" aria-label="Page zoom">
          <button class="zoom-step" onclick={() => run(() => api.zoomPage('out'))} aria-label="Zoom out" title="Zoom out (Ctrl+minus)"><Icon name="minus" size={13} /></button>
          <button class="zoom-level" onclick={() => run(() => api.zoomPage('reset'))} title="Page zoom for this site. Click to reset to 100% (Ctrl+0)">{Math.round(activeTab.zoom * 100)}%</button>
          <button class="zoom-step" onclick={() => run(() => api.zoomPage('in'))} aria-label="Zoom in" title="Zoom in (Ctrl+plus)"><Icon name="plus" size={13} /></button>
        </span>
      {/if}
      {#if otherIds.length}
        <select class="other-id" onchange={openInOther} aria-label="Open this page in another ID" title="Open this page in another of your IDs, in a new tab">
          <option value="" selected>Open in…</option>
          {#each otherIds as o, i (o.kind + o.id)}<option value={String(i)}>{o.name}</option>{/each}
        </select>
      {/if}
      {#each (['x', 'discord'] as const) as kind (kind)}
        {#if popups[kind]}
          {@const pop = popups[kind]!}
          {@const p = pop.n}
          <button class="notice-pop {kind} {noticeType(p)}" title="{p.title}{p.body ? ` — ${p.body}` : ''}" onclick={() => { openNotice(p); popups[kind] = null; }}>
            <span class="pop-dot"><Icon name={kind === 'x' ? 'x' : 'discord'} size={11} /></span>
            <span class="pop-type">{NOTICE_TYPE_LABEL[noticeType(p)]}</span>
            <span class="pop-text"><strong>{profileName(p)}</strong> {p.title}{p.body ? ` — ${p.body}` : ''}</span>
            {#if pop.more}<span class="chip">+{pop.more}</span>{/if}
          </button>
        {/if}
      {/each}
      {#if downloaded}<span class="chip" class:warn={!downloaded.success} title={downloaded.name}>{downloaded.success ? (downloaded.opened ? `Opened ${downloaded.name}` : `Saved ${downloaded.name} to Downloads`) : `Download failed${downloaded.name ? `: ${downloaded.name}` : ''}`}</span>{/if}
      {#if !online}<span class="chip warn">Offline · retrying</span>{/if}
      {#if error}<span class="chip warn" title={error}>{error}</span>{/if}
      {#if update}<button class="btn small primary" disabled={updating} onclick={restartToUpdate} title="Version {update.version} is downloaded. Your tabs come back after the restart.">{updating ? 'Restarting…' : `Restart to update (${update.version})`}</button>{/if}
      {#if imageMenu}
        <span class="image-menu" role="group" aria-label="Google image search">
          <button class="btn small" disabled={!activeTab} title={activeTab ? 'Then click a picture in the page' : 'Open an ID first'} onclick={() => { imageMenu = false; void run(() => api.pageAction('image-pick')); }}>Picture on this page</button>
          <button class="btn small" title="Choose a picture from this PC" onclick={() => imageFile?.click()}>From PC</button>
          <button class="icon-btn" aria-label="Close" onclick={() => (imageMenu = false)}><Icon name="close" size={14} /></button>
        </span>
      {/if}
      {#if pages.can_reopen && !activeTab}<button class="btn small" onclick={restoreTabs} title="Restore Tabs: bring back every tab closed lately, where it was and still signed in"><Icon name="restore" size={14} /> Restore tabs</button>{/if}
      {#if restoredNote && !activeTab}<span class="chip">{restoredNote}</span>{/if}
      <input type="file" accept="image/*" hidden bind:this={imageFile} onchange={uploadForSearch} />
      <button class="icon-btn" class:on={imageMenu} onclick={() => (imageMenu = !imageMenu)} aria-label="Google image search" title="Google image search: find where a picture appears online"><Icon name="image" /></button>
      <button class="icon-btn" onclick={async () => { await show(view); boostAsk = true; }} aria-label="Booster" title="Booster: clear caches, keep X and Discord sign-ins"><Icon name="zap" /></button>
      {#each (['x', 'discord'] as const) as ring (ring)}
        {@const count = ring === 'x' ? unreadX : unreadDiscord}
        <button class="icon-btn bell ring-{ring}" class:on={!activeTab && view === 'inbox' && inboxPlatform === ring} onclick={() => { inboxPlatform = ring; void show('inbox'); }} aria-label="{ring === 'x' ? 'X' : 'Discord'} notifications" title="{ring === 'x' ? 'X' : 'Discord'} notifications">
          <Icon name={ring === 'x' ? 'x' : 'discord'} size={17} />{#if count}<span class="badge">{count > 99 ? '99+' : count}</span>{/if}
        </button>
      {/each}
    </div>
    <div class="content" bind:this={content}>
      {#if !pages.active}
        {#if view === 'people' && showPeople}
          <People {session} liveKeys={openKeys} onOpen={openForPerson} />
        {:else if view === 'profiles' && showProfiles}
          <Profiles />
        {:else if view === 'logins' && showLogins}
          <SavedLogins />
        {:else if view === 'inbox'}
          <Inbox {inbox} {profileName} onOpen={openNotice} onBack={leaveInbox} me={me.id} {manager} wide={isAdmin(me.role) || me.role === 'sales_head'} bind:platform={inboxPlatform} bind:filter={noticeFilter} />
        {:else if view === 'person' && person}
          {#key person.id}
            <People {session} liveKeys={openKeys} onOpen={openForPerson} focus={person.id} onBack={backToDashboard} />
          {/key}
        {:else if dashboard}
          <Dashboard {session} onOpenPerson={openPerson} onOpenId={openId} liveKeys={liveKeys} />
        {:else}
          <Home {session} liveKeys={openKeys} onOpen={open} />
        {/if}
      {/if}
    </div>
  </section>
</div>

{#if boostAsk}
  <ConfirmDialog title="Clear caches and start fresh?" confirmLabel="Run Booster" danger={false}
    text="Booster closes every tab, signs you out of ARTIKA, and clears caches and other sites' cookies in every profile on this PC. Your X and Discord IDs stay signed in."
    onClose={() => (boostAsk = false)} onConfirm={async () => { await onBoost(); boostAsk = false; }} />
{/if}

<style>
  .frame { display: grid; grid-template-columns: 248px 1fr; height: 100%; }
  .frame.collapsed { grid-template-columns: 10px 1fr; }
  .frame.collapsed .side { padding: 0; overflow: hidden; background: var(--side); border-right: 2px solid var(--accent-line); cursor: e-resize; }
  .frame.collapsed .side > * { visibility: hidden; }
  .pin { flex: none; align-self: center; width: 30px; height: 30px; }
  .pin.on { color: var(--accent); }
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
  .back-item { color: var(--accent); }
  .live { flex: none; width: 7px; height: 7px; border-radius: 50%; background: var(--ok); }
  .live.off { background: transparent; box-shadow: inset 0 0 0 1.5px var(--idle, #b9b9c6); }
  .tab[draggable='true'] { cursor: grab; }
  .tab.drop-before { box-shadow: inset 3px 0 0 var(--accent); }
  .tab.drop-after { box-shadow: inset -3px 0 0 var(--accent); }
  .chat-btn { margin-left: 4px; }
  .other-id { flex: none; height: 30px; max-width: 150px; border: 1px solid var(--line); border-radius: 999px; background: var(--chrome); color: var(--text); padding: 0 10px; font-size: 12px; font-weight: 600; }
  .count { flex: none; min-width: 20px; height: 18px; padding: 0 6px; border-radius: 999px; background: var(--accent); color: var(--accent-ink); font-size: 11px; font-weight: 700; display: grid; place-items: center; }
  .notice-pop { display: inline-flex; align-items: center; gap: 8px; max-width: 420px; padding: 5px 10px 5px 6px; border: 1px solid var(--accent-line); border-radius: 99px; background: var(--accent-soft); color: var(--text); font-size: 12px; cursor: pointer; animation: pop-in 0.18s ease-out; }
  .notice-pop .pop-dot { flex: none; width: 20px; height: 20px; border-radius: 6px; display: grid; place-items: center; color: #fff; background: #111; }
  .notice-pop.discord .pop-dot { background: #5865f2; }
  .notice-pop .pop-text { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .notice-pop .pop-type { flex: none; font-size: 11px; font-weight: 700; padding: 1px 7px; border-radius: 99px; background: var(--card); color: var(--accent); }
  .notice-pop.message .pop-type { color: #137333; }
  .notice-pop.follow .pop-type { color: #1a56c4; }
  .notice-pop.x { border-color: #555; }
  .notice-pop.discord { border-color: #5865f2; background: rgba(88, 101, 242, 0.12); }
  @keyframes pop-in { from { transform: translateY(-4px); opacity: 0; } to { transform: none; opacity: 1; } }
  .bell { position: relative; }
  .image-menu { display: inline-flex; gap: 6px; align-items: center; }
  .bell.on { color: var(--accent); background: var(--accent-soft); }
  .ring-x .badge { background: #111; }
  .ring-discord .badge { background: #5865f2; }
  .ring-discord { color: #5865f2; }
  .badge { position: absolute; top: 2px; right: 0; min-width: 16px; height: 16px; padding: 0 4px; border-radius: 999px; background: var(--accent); color: var(--accent-ink); font-size: 10px; font-weight: 700; display: grid; place-items: center; }
  .me { display: flex; align-items: center; gap: 4px; border-top: 1px solid var(--line); padding: 12px 4px 0; }
  .who { flex: 1; display: grid; min-width: 0; padding-left: 6px; }
  .who strong { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .small { font-size: 11px; font-weight: 500; }
  .main { display: grid; grid-template-rows: 40px 46px 1fr; min-width: 0; min-height: 0; }
  .strip { display: flex; align-items: end; gap: 10px; padding: 0 10px 0 14px; background: var(--chrome); min-width: 0; }
  .screen { font-family: var(--disp); align-self: center; }
  .back-page { flex: none; align-self: center; }
  .who-tab { flex: none; align-self: center; display: flex; align-items: center; gap: 8px; font-weight: 700; max-width: 260px; white-space: nowrap; overflow: hidden; }
  .who-tab .dot { width: 20px; height: 20px; }
  .tabs { flex: 1; min-width: 0; display: flex; align-items: end; gap: 2px; overflow: hidden; }
  .tab { flex: 0 1 200px; min-width: 70px; height: 33px; display: flex; align-items: center; border-radius: 9px 9px 0 0; color: var(--muted); }
  .tab:hover { background: var(--hover); }
  .tab.on { background: var(--side); color: var(--text); box-shadow: 0 -1px 0 var(--line) inset; }
  .tab.asleep .tab-main { font-style: italic; }
  .tab-main { flex: 1; min-width: 0; height: 100%; border: 0; background: none; padding: 0 4px 0 12px; text-align: left; font-size: 13px; font-weight: 600; color: inherit; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .tab-x { flex: none; width: 22px; height: 22px; margin-right: 6px; border: 0; border-radius: 6px; background: none; display: grid; place-items: center; color: var(--muted); }
  .tab-x:hover { background: var(--line); color: var(--text); }
  .new { flex: none; width: 30px; height: 30px; margin-bottom: 2px; }
  .toolbar { display: flex; align-items: center; gap: 4px; padding: 0 10px; border-bottom: 1px solid var(--line); background: var(--side); }
  .address { flex: 1; min-width: 0; margin: 0 6px; }
  .address input { width: 100%; height: 32px; border-radius: 999px; border: 1px solid var(--line); background: var(--chrome); padding: 0 14px; font-size: 13px; color: var(--text); }
  .address input:focus { outline: none; border-color: var(--accent-line); box-shadow: 0 0 0 3px var(--accent-soft); background: var(--field); }
  .address input:disabled { opacity: 0.6; }
  .zoom { display: inline-flex; align-items: center; height: 30px; border: 1px solid var(--line); border-radius: 999px; background: var(--chrome); overflow: hidden; flex-shrink: 0; }
  .zoom button { height: 100%; border: 0; background: transparent; color: var(--text); cursor: pointer; display: inline-flex; align-items: center; justify-content: center; }
  .zoom button:hover { background: var(--accent-soft); }
  .zoom-step { width: 28px; }
  .zoom-level { min-width: 48px; padding: 0 4px; font-size: 12px; font-variant-numeric: tabular-nums; border-left: 1px solid var(--line) !important; border-right: 1px solid var(--line) !important; }
  .content { position: relative; min-height: 0; background: var(--bg); }
</style>
