<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, type DirectoryUser, type FollowCounts, type IndexEntry, type SessionView } from './api';
  import IdSearch from './IdSearch.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import Icon from './Icon.svelte';
  import PersonForm from './PersonForm.svelte';
  import Profiles from './Profiles.svelte';
  import SavedLogins from './SavedLogins.svelte';
  import TextDialog from './TextDialog.svelte';
  import { byRank, canDelete, canEdit, canManage, displayName, isAdmin, outranks, roleLabel } from './roles';

  // The 1.3.x dashboards, as they were:
  // - admins: "Command Center" — stat cards, then User Management / Hierarchy View /
  //   Profiles / Saved Logins, with the Directory on the left;
  // - sale head, team leads, assistant team leads: their Team Dashboard — the Directory,
  //   where the arrow beside a name opens that person's workspace.
  let { session, onOpenPerson, onOpenId, liveKeys = [] }: { session: SessionView; onOpenPerson: (p: DirectoryUser) => void; onOpenId: (e: IndexEntry) => void | Promise<void>; liveKeys?: string[] } = $props();

  const me = $derived(session.user);
  const admin = $derived(isAdmin(me.role));
  const superAdmin = $derived(me.role === 'super_admin');
  const title = $derived(admin ? 'Command Center' : me.role === 'sales_head' ? 'Sale Head Dashboard' : me.role === 'team_lead' ? 'Team Dashboard' : 'Assistant Dashboard');

  type Tab = 'users' | 'hierarchy' | 'following' | 'profiles' | 'logins';
  let tab = $state<Tab>('users');
  let people = $state<DirectoryUser[]>([]);
  // Following counter: follows made in X through Super ARTIKA by the team (everyone, for admins).
  let follows = $state<FollowCounts | null>(null);
  let followsError = $state<string | null>(null);
  const followRows = $derived.by(() => {
    const counts = new Map((follows?.members ?? []).map(m => [m.user_id, m]));
    return people
      .filter(p => !isAdmin(p.role) || counts.has(p.id))
      .map(p => ({ person: p, today: counts.get(p.id)?.today ?? 0, total: counts.get(p.id)?.total ?? 0 }))
      .sort((a, b) => b.today - a.today || b.total - a.total || byRank(a.person, b.person));
  });
  // The last 14 local days, oldest first, with days without follows as 0.
  const followDays = $derived.by(() => {
    const byDay = new Map((follows?.days ?? []).map(d => [d.day, d.count]));
    const pad = (n: number) => String(n).padStart(2, '0');
    return Array.from({ length: 14 }, (_, i) => {
      const d = new Date();
      d.setDate(d.getDate() - (13 - i));
      const day = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
      return { day, label: d.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' }), short: d.toLocaleDateString(undefined, { weekday: 'short' }), count: byDay.get(day) ?? 0 };
    });
  });
  const followPeak = $derived(Math.max(1, ...followDays.map(d => d.count)));

  async function loadFollows() {
    try {
      follows = await api.followCounts();
      followsError = null;
    } catch (e) {
      followsError = errorText(e);
    }
  }
  let profileCount = $state<number | null>(null);
  let error = $state<string | null>(null);
  let note = $state<string | null>(null);
  let expanded = $state<Record<number, boolean>>({});
  let search = $state('');
  let tableQuery = $state('');

  type Dialog =
    | { kind: 'person'; editing: DirectoryUser | null }
    | { kind: 'password'; target: DirectoryUser }
    | { kind: 'confirm'; title: string; text: string; label: string; danger: boolean; run: () => Promise<void> };
  let dialog = $state<Dialog | null>(null);

  const byId = $derived(new Map(people.map(p => [p.id, p])));
  const childrenOf = (id: number | null) => people.filter(p => (p.parent_id ?? null) === id || (id === null && p.parent_id != null && !byId.has(p.parent_id))).sort(byRank);
  const roots = $derived(admin ? childrenOf(null) : people.filter(p => p.id === me.id));
  const counts = $derived(Object.fromEntries(['sales_head', 'team_lead', 'assistant_team_lead', 'employee'].map(r => [r, people.filter(p => p.role === r).length])));
  const searchHits = $derived.by(() => {
    const q = search.trim().toLowerCase();
    if (!q) return [];
    return people.filter(p => `${p.username} ${p.employee_name ?? ''} ${roleLabel(p.role)}`.toLowerCase().includes(q)).sort(byRank).slice(0, 8);
  });
  // User Management lists everyone you can see (admins: yourself too, as in 1.3.14).
  const rows = $derived.by(() => {
    const q = tableQuery.trim().toLowerCase();
    return people
      .filter(p => admin || p.id !== me.id)
      .filter(p => {
        if (!q) return true;
        const parent = byId.get(p.parent_id ?? -1);
        return [p.username, p.employee_name ?? '', roleLabel(p.role), parent?.username ?? '', parent?.employee_name ?? ''].some(v => v.toLowerCase().includes(q));
      })
      .sort(byRank);
  });

  async function load() {
    try {
      people = await api.teamUsers();
      if (!Object.keys(expanded).length) expanded = { [me.id]: true, ...Object.fromEntries(roots.map(r => [r.id, true])) };
      error = null;
    } catch (e) {
      error = errorText(e);
    }
    if (admin) profileCount = await api.adminData().then(d => d.profiles.length).catch(() => profileCount);
  }

  function done(message: string) {
    note = message;
    dialog = null;
    setTimeout(() => note === message && (note = null), 5000);
  }

  // A name opens that person's workspace; an admin's own row only folds open (1.3.14).
  function nameClick(p: DirectoryUser) {
    if (isAdmin(p.role)) expanded[p.id] = !expanded[p.id];
    else onOpenPerson(p);
  }

  function lock(p: DirectoryUser) {
    dialog = {
      kind: 'confirm',
      title: p.maintenance ? `Release ${displayName(p)}'s workspace?` : `Lock ${displayName(p)}'s workspace?`,
      text: p.maintenance ? 'They can sign in and use their workspace again.' : 'They are signed out everywhere at once and cannot sign in until you release it.',
      label: p.maintenance ? 'Release workspace' : 'Lock workspace',
      danger: !p.maintenance,
      run: async () => {
        await api.userAction({ action: 'maintenance', user_id: p.id, locked: !p.maintenance });
        await load();
        done(`${p.maintenance ? 'Workspace released for' : 'Workspace locked for'} ${p.username}.`);
      },
    };
  }

  function remove(p: DirectoryUser) {
    dialog = {
      kind: 'confirm',
      title: `Delete ${displayName(p)}?`,
      text: `This deletes the account ${p.username}. People who report to them move up to their manager. This cannot be undone.`,
      label: 'Delete',
      danger: true,
      run: async () => {
        await api.userAction({ action: 'delete-user', user_id: p.id });
        await load();
        done(`${p.username} was deleted.`);
      },
    };
  }

  onMount(() => {
    void load();
    const timer = setInterval(load, 30_000);
    // Follows are reported within seconds of being made; refresh the counter often.
    let followTimer: ReturnType<typeof setInterval> | undefined;
    if (admin || canManage(me.role)) {
      void loadFollows();
      followTimer = setInterval(loadFollows, 15_000);
    }
    return () => { clearInterval(timer); if (followTimer) clearInterval(followTimer); };
  });
</script>

{#snippet node(p: DirectoryUser, depth: number)}
  {@const kids = childrenOf(p.id)}
  <div class="dir-item" style:padding-left="{10 + Math.min(depth, 3) * 14}px">
    {#if kids.length}
      <button class="arrow" class:open={expanded[p.id]} onclick={() => (expanded[p.id] = !expanded[p.id])} aria-label={expanded[p.id] ? `Collapse ${p.username}` : `Expand ${p.username}`} aria-expanded={!!expanded[p.id]}><Icon name="chevron" size={13} /></button>
    {:else}<span class="arrow"></span>{/if}
    <span class="status-dot" class:on={p.online} title={p.online ? 'Online' : 'Offline'}></span>
    <button class="name" title="{displayName(p)} ({p.username})" onclick={() => nameClick(p)}>{displayName(p)}{#if p.id === me.id}<span class="muted"> (you)</span>{/if}</button>
    {#if p.maintenance}<span class="lock" title="Workspace locked"><Icon name="lock" size={12} /></span>{/if}
    {#if !isAdmin(p.role)}<button class="go" onclick={() => onOpenPerson(p)} aria-label="Open {p.username} workspace" title="Open workspace"><Icon name="open" size={14} /></button>{/if}
  </div>
  {#if expanded[p.id]}{#each kids as k (k.id)}{@render node(k, depth + 1)}{/each}{/if}
{/snippet}

{#snippet tree(p: DirectoryUser, depth: number)}
  {@const kids = childrenOf(p.id)}
  <div class="h-node" style:margin-left="{depth * 24}px">
    <span class="badge {p.role}">{roleLabel(p.role)}</span>
    <span>{p.employee_name ? `${p.employee_name} (${p.username})` : p.username}</span>
  </div>
  {#each kids as k (k.id)}{@render tree(k, depth + 1)}{/each}
{/snippet}

<section class="dash">
  <header class="top">
    <div class="who">
      <h2>{title}</h2>
      <span class="badge {me.role}">{roleLabel(me.role)}</span>
    </div>
    <div class="finder">
      <label class="search-box"><Icon name="search" size={15} /><input placeholder="Search people" bind:value={search} /></label>
      {#if searchHits.length}
        <div class="hits">
          {#each searchHits as p (p.id)}
            <button onclick={() => { search = ''; if (isAdmin(p.role)) return; onOpenPerson(p); }} disabled={isAdmin(p.role)}>
              <span class="status-dot" class:on={p.online}></span>
              <span class="hit-name">{displayName(p)}</span><span class="muted">{roleLabel(p.role)}</span>
            </button>
          {/each}
        </div>
      {/if}
    </div>
  </header>
  <div class="ids"><IdSearch me={me.id} {liveKeys} onOpen={onOpenId} /></div>

  <div class="body">
    <aside class="directory">
      <h3>Directory</h3>
      <div class="dir-tree">
        {#each roots as r (r.id)}{@render node(r, 0)}{/each}
        {#if !people.length && !error}<p class="muted pad">Loading…</p>{/if}
      </div>
    </aside>

    <div class="main">
      {#if error}<div class="error">{error}</div>{/if}
      {#if note}<div class="ok-note" role="status">{note}</div>{/if}

      {#if admin}
        <div class="stats">
          <div class="stat"><span>Total Users</span><strong>{people.length}</strong></div>
          <div class="stat"><span>X.com Profiles</span><strong>{profileCount ?? '–'}</strong></div>
          <div class="stat"><span>Sale Head</span><strong>{counts.sales_head}</strong></div>
          <div class="stat"><span>Team Leads</span><strong>{counts.team_lead}</strong></div>
          <div class="stat"><span>Assistant TLs</span><strong>{counts.assistant_team_lead}</strong></div>
          <div class="stat"><span>Employees</span><strong>{counts.employee}</strong></div>
        </div>
      {/if}

      {#if admin || canManage(me.role)}
        <div class="stats follow-panel" aria-label="Following counter">
          <div class="stat follow"><span>Following Today</span><strong>{follows ? follows.today : '–'}</strong></div>
          <div class="stat follow"><span>Total Following</span><strong>{follows ? follows.total : '–'}</strong></div>
          {#if followsError}<p class="muted follow-note">{followsError}</p>{/if}
        </div>
        <nav class="tabs">
          <button class:on={tab === 'users'} onclick={() => (tab = 'users')}>User Management</button>
          <button class:on={tab === 'hierarchy'} onclick={() => (tab = 'hierarchy')}>Hierarchy View</button>
          <button class:on={tab === 'following'} onclick={() => (tab = 'following')}>Following</button>
          {#if admin}<button class:on={tab === 'profiles'} onclick={() => (tab = 'profiles')}>X Profiles</button>{/if}
          {#if superAdmin}<button class:on={tab === 'logins'} onclick={() => (tab = 'logins')}>Saved Logins</button>{/if}
        </nav>
      {/if}

      {#if !admin && !canManage(me.role)}
        <div class="empty"><h3>Select a workspace</h3><p class="muted">Open a person’s workspace using the arrow beside their name in the directory.</p></div>
      {:else if tab === 'users'}
        <div class="section-head">
          <h3>User Management</h3>
          {#if canManage(me.role)}<button class="btn small primary" onclick={() => (dialog = { kind: 'person', editing: null })}><Icon name="plus" size={15} /> Add New User</button>{/if}
        </div>
        <label class="search-box narrow"><Icon name="search" size={15} /><input placeholder="Search users by name, role or manager" bind:value={tableQuery} /></label>
        <div class="table-wrap">
          <table>
            <thead><tr><th>Username</th><th>Employee Name</th><th>Role</th><th>Reports To</th><th>Created</th><th>Actions</th></tr></thead>
            <tbody>
              {#each rows as u (u.id)}
                {@const parent = byId.get(u.parent_id ?? -1)}
                <tr class:locked={u.maintenance}>
                  <td class="nowrap"><span class="status-dot" class:on={u.online}></span> {u.username}</td>
                  <td>{u.employee_name || '–'}</td>
                  <td><span class="badge {u.role}">{roleLabel(u.role)}</span></td>
                  <td>{parent ? parent.username : '–'}</td>
                  <td>{u.created_at ? new Date(u.created_at.replace(' ', 'T') + 'Z').toLocaleDateString() : '–'}</td>
                  <td><div class="acts">
                    {#if !isAdmin(u.role)}<button class="act" title="Open {u.username}'s profiles" onclick={() => onOpenPerson(u)}>Profiles</button>{/if}
                    {#if canEdit(me, u)}<button class="act" title="Edit {u.username}" onclick={() => (dialog = { kind: 'person', editing: u })}>Edit</button>{/if}
                    {#if outranks(me, u)}<button class="act" title="Reset {u.username}'s password" onclick={() => (dialog = { kind: 'password', target: u })}>Password</button>{/if}
                    {#if outranks(me, u) && !isAdmin(u.role)}<button class="act" title={u.maintenance ? 'Release the workspace' : 'Lock the workspace (signs them out)'} onclick={() => lock(u)}>{u.maintenance ? 'Release' : 'Lock'}</button>{/if}
                    {#if canDelete(me, u)}<button class="act danger" title="Delete {u.username}" onclick={() => remove(u)}>Delete</button>{/if}
                  </div></td>
                </tr>
              {:else}
                <tr><td colspan="6" class="muted">No matching users.</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else if tab === 'hierarchy'}
        <h3>Organization Hierarchy</h3>
        <div class="hierarchy">{#each roots as r (r.id)}{@render tree(r, 0)}{/each}</div>
      {:else if tab === 'following'}
        <h3>Following</h3>
        <p class="muted">Follows made in X through Super ARTIKA{admin ? '' : ' by you and your team'}. Following the same account again from the same ID within a day counts once.</p>
        <div class="days" aria-label="Follows per day, last 14 days">
          {#each followDays as d (d.day)}
            <div class="day" title="{d.label}: {d.count}">
              <span class="day-count">{d.count}</span>
              <span class="bar" style:height="{Math.round((d.count / followPeak) * 100)}%"></span>
              <span class="day-label">{d.short}</span>
            </div>
          {/each}
        </div>
        <div class="table-wrap">
          <table>
            <thead><tr><th>Name</th><th>Role</th><th class="num">Today</th><th class="num">Total</th></tr></thead>
            <tbody>
              {#each followRows as r (r.person.id)}
                <tr>
                  <td class="nowrap"><span class="status-dot" class:on={r.person.online}></span> {displayName(r.person)}{#if r.person.id === me.id}<span class="muted"> (you)</span>{/if}</td>
                  <td><span class="badge {r.person.role}">{roleLabel(r.person.role)}</span></td>
                  <td class="num">{r.today}</td>
                  <td class="num">{r.total}</td>
                </tr>
              {:else}
                <tr><td colspan="4" class="muted">No one to show yet.</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else if tab === 'profiles' && admin}
        <div class="embedded"><Profiles /></div>
      {:else if tab === 'logins' && superAdmin}
        <div class="embedded"><SavedLogins /></div>
      {/if}
    </div>
  </div>
</section>

{#if dialog?.kind === 'person'}
  <PersonForm actor={me} {people} editing={dialog.editing} onClose={() => (dialog = null)} onDone={async message => { await load(); done(message); }} />
{:else if dialog?.kind === 'password'}
  {@const target = dialog.target}
  <TextDialog title="Reset Password for {target.username}" label="New Password" type="password" min={8} max={256} submitLabel="Reset Password"
    hint="At least 8 characters. They are signed out on every other PC."
    onClose={() => (dialog = null)}
    onSubmit={async password => { await api.userAction({ action: 'reset-password', user_id: target.id, password }); done(`Password reset for ${target.username}.`); }} />
{:else if dialog?.kind === 'confirm'}
  <ConfirmDialog title={dialog.title} text={dialog.text} confirmLabel={dialog.label} danger={dialog.danger} onConfirm={dialog.run} onClose={() => (dialog = null)} />
{/if}

<style>
  .dash { height: 100%; display: grid; grid-template-rows: auto auto 1fr; min-height: 0; }
  .ids { padding: 10px 24px; border-bottom: 1px solid var(--line); background: var(--side); }
  .top { display: flex; align-items: center; justify-content: space-between; gap: 16px; padding: 14px 24px; border-bottom: 1px solid var(--line); background: var(--side); }
  .who { display: flex; align-items: center; gap: 12px; }
  .who h2 { font-size: 20px; }
  .finder { position: relative; width: 340px; }
  .hits { position: absolute; z-index: 5; top: 44px; left: 0; right: 0; display: grid; padding: 6px; border: 1px solid var(--line); border-radius: 12px; background: var(--card); box-shadow: 0 20px 40px -20px rgba(0, 0, 0, 0.4); }
  .hits button { display: flex; align-items: center; gap: 8px; padding: 8px; border: 0; border-radius: 8px; background: none; text-align: left; color: var(--text); }
  .hits button:hover:not(:disabled) { background: var(--hover); }
  .hit-name { flex: 1; font-weight: 600; }
  .body { display: grid; grid-template-columns: 250px 1fr; min-height: 0; }
  .directory { border-right: 1px solid var(--line); padding: 16px 10px; display: grid; grid-template-rows: auto 1fr; min-height: 0; background: var(--side); }
  .directory h3 { font-size: 12px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); padding: 0 10px 8px; font-family: var(--body); }
  .dir-tree { overflow: auto; }
  .dir-item { display: flex; align-items: center; gap: 6px; height: 34px; padding-right: 6px; border-radius: 8px; }
  .dir-item:hover { background: var(--hover); }
  .arrow { flex: none; width: 20px; height: 20px; display: grid; place-items: center; border: 0; background: none; padding: 0; color: var(--muted); transition: transform 0.12s; }
  .arrow.open { transform: rotate(90deg); }
  .name { flex: 1; min-width: 0; border: 0; background: none; text-align: left; padding: 0; color: var(--text); font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lock { color: var(--warn); display: grid; }
  .go { flex: none; width: 26px; height: 26px; display: grid; place-items: center; border: 0; border-radius: 6px; background: none; color: var(--accent); }
  .go:hover { background: var(--accent-soft); }
  .main { overflow: auto; padding: 20px 24px; display: grid; align-content: start; gap: 14px; min-width: 0; }
  .stats { display: grid; grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); gap: 10px; }
  .stat { display: grid; gap: 4px; padding: 12px 14px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  .stat span { font-size: 12px; color: var(--muted); font-weight: 600; }
  .stat strong { font-family: var(--disp); font-size: 24px; }
  .tabs { display: flex; gap: 4px; border-bottom: 1px solid var(--line); }
  .tabs button { border: 0; background: none; padding: 10px 14px; font-weight: 700; color: var(--muted); border-bottom: 2px solid transparent; }
  .tabs button.on { color: var(--accent); border-bottom-color: var(--accent); }
  .section-head { display: flex; align-items: center; justify-content: space-between; }
  .search-box.narrow { max-width: 360px; }
  .table-wrap { overflow: auto; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  table { width: 100%; border-collapse: collapse; font-size: 13px; }
  th { text-align: left; font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--muted); background: var(--chrome); padding: 10px 12px; white-space: nowrap; }
  td { padding: 8px 12px; border-top: 1px solid var(--line); vertical-align: middle; }
  tr.locked td { background: color-mix(in srgb, var(--warn) 6%, transparent); }
  .acts { display: flex; flex-wrap: wrap; gap: 4px; }
  .act { border: 1px solid var(--line); background: var(--surface, transparent); color: var(--text); border-radius: 6px; padding: 3px 9px; font-size: 12px; font-weight: 600; white-space: nowrap; cursor: pointer; }
  .act:hover { border-color: var(--accent); color: var(--accent); }
  .act.danger { color: var(--danger, #e5484d); }
  .act.danger:hover { border-color: var(--danger, #e5484d); }
  td.nowrap { white-space: nowrap; }
  .badge { display: inline-block; padding: 2px 9px; border-radius: 999px; font-size: 11px; font-weight: 700; background: var(--accent-soft); color: var(--accent); white-space: nowrap; }
  .hierarchy { display: grid; gap: 6px; }
  .h-node { display: flex; align-items: center; gap: 10px; padding: 8px 12px; border: 1px solid var(--line); border-radius: 10px; background: var(--card); }
  .empty { margin-top: 12vh; text-align: center; display: grid; gap: 8px; }
  .embedded :global(.profiles), .embedded :global(.logins) { padding: 0; height: auto; overflow: visible; }
  .pad { padding: 10px; }
  .follow-panel { grid-template-columns: repeat(2, minmax(160px, 220px)) 1fr; align-items: center; }
  .stat.follow strong { color: var(--accent); }
  .follow-note { font-size: 12px; }
  .days { display: grid; grid-template-columns: repeat(14, 1fr); gap: 6px; height: 140px; padding: 12px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  .day { display: grid; grid-template-rows: auto 1fr auto; justify-items: center; gap: 4px; min-width: 0; }
  .day-count { font-size: 11px; font-weight: 700; color: var(--muted); }
  .bar { align-self: end; width: 70%; min-height: 2px; border-radius: 4px 4px 0 0; background: var(--accent); }
  .day-label { font-size: 10px; color: var(--muted); white-space: nowrap; }
  th.num, td.num { text-align: right; font-variant-numeric: tabular-nums; }
</style>
