<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, events, pageKey, type DirectoryUser, type FollowCounts, type PageKind, type SessionView, type TransferProgress, type Workspace } from './api';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import LoginDialog from './LoginDialog.svelte';
  import Icon from './Icon.svelte';
  import PersonForm from './PersonForm.svelte';
  import MoveDialog from './MoveDialog.svelte';
  import TextDialog from './TextDialog.svelte';
  import { byRank, canDelete, canEdit, canManage, displayName, isAdmin, outranks, roleLabel } from './roles';

  // People: the directory (everyone for admins, else your own team) and one person's
  // details, workspace and the actions you may take on them. Replaces 1.3.14's Directory,
  // SearchBar, User Management, Team Dashboard and the per-user Profiles/Discord screens.
  // With `focus`, only that person's page is shown (no directory), with a Back button:
  // the 1.3.x "<name>'s profiles" page opened from the dashboards.
  let { session, liveKeys, onOpen, focus = null, onBack }: {
    session: SessionView;
    liveKeys: string[];
    onOpen: (kind: PageKind, id: number, owner: DirectoryUser, workspace: Workspace) => void;
    focus?: number | null;
    onBack?: () => void;
  } = $props();

  const me = $derived(session.user);
  const admin = $derived(isAdmin(me.role));
  const superAdmin = $derived(me.role === 'super_admin');
  // Super admins: which profiles have a saved login, and whether sends include them.
  let saved = $state<string[]>([]);
  async function loadSaved() {
    if (superAdmin) saved = (await api.savedLogins().catch(() => [])).map(l => `${l.service}-${l.profile}`);
  }

  let people = $state<DirectoryUser[]>([]);
  let loaded = $state(false);
  let query = $state('');
  let expanded = $state<Record<number, boolean>>({});
  let selectedId = $state<number | null>(null);
  let workspace = $state<Workspace | null>(null);
  let workspaceError = $state<string | null>(null);
  let listError = $state<string | null>(null);
  let note = $state<string | null>(null);
  let sending = $state<string | null>(null);
  let progress = $state<TransferProgress | null>(null);
  let sendError = $state<string | null>(null);

  // Admins: send the sign-in stored on this PC for one profile, or for all of them.
  async function send(kind: PageKind, profile: number, name: string, p: DirectoryUser, withLogin = false) {
    sending = `${kind}-${profile}${withLogin ? '-login' : ''}`;
    sendError = null;
    try {
      const r = await api.sendSession(kind, p.id, profile, withLogin);
      done(`Sent “${name}”${withLogin ? ' with its login' : ''} to ${r.devices} ${r.devices === 1 ? 'device' : 'devices'}.`);
    } catch (e) {
      sendError = `${name}: ${errorText(e)}`;
    } finally {
      sending = null;
    }
  }

  function busyLabel(id: string, label: string) {
    return sending === id && progress ? `Sending ${progress.done}/${progress.total}…` : label;
  }

  async function sendAll(p: DirectoryUser, service: PageKind, withLogin = false) {
    sending = `all-${service}${withLogin ? '-login' : ''}`;
    sendError = null;
    progress = { done: 0, total: 0, sent: 0, failed: [] };
    const stop = await events.transferProgress(v => (progress = v));
    try {
      const r = await api.sendAllSessions(p.id, withLogin, service);
      done(`${service === 'x' ? 'X' : 'Discord'}: sent ${r.sent} of ${r.total} sessions${withLogin ? ' (with saved logins where saved)' : ''} for ${displayName(p)}.`);
      if (r.failed.length) sendError = r.failed.join(' · ');
    } catch (e) {
      sendError = errorText(e);
    } finally {
      stop();
      sending = null;
      progress = null;
    }
  }

  type Dialog =
    | { kind: 'person'; editing: DirectoryUser | null }
    | { kind: 'password'; target: DirectoryUser }
    | { kind: 'confirm'; title: string; text: string; label: string; danger: boolean; run: () => Promise<void> }
    | { kind: 'name'; title: string; label: string; value: string; submit: string; run: (v: string) => Promise<void> }
    | { kind: 'login'; service: PageKind; profile: number; name: string }
    | { kind: 'move'; profile: { id: number; name: string; user_ids: number[] } };
  let dialog = $state<Dialog | null>(null);

  const byId = $derived(new Map(people.map(p => [p.id, p])));
  const selected = $derived(selectedId === null ? null : (byId.get(selectedId) ?? null));
  const childrenOf = (id: number | null) => people.filter(p => (p.parent_id ?? null) === id || (id === null && p.parent_id != null && !byId.has(p.parent_id))).sort(byRank);
  const roots = $derived(admin ? childrenOf(null) : people.filter(p => p.id === me.id));

  // Following counter for the selected person: their own follows, and their team's if
  // anyone reports to them (the server counts the viewer's whole branch; this picks it out).
  let follows = $state<FollowCounts | null>(null);
  async function loadFollows() {
    follows = await api.followCounts().catch(() => follows);
  }
  const personFollows = $derived.by(() => {
    if (!follows || !selected) return null;
    const counts = new Map(follows.members.map(m => [m.user_id, m]));
    const team: number[] = [];
    const stack = childrenOf(selected.id).map(k => k.id);
    while (stack.length) {
      const id = stack.pop()!;
      if (team.includes(id)) continue;
      team.push(id);
      stack.push(...childrenOf(id).map(k => k.id));
    }
    const own = counts.get(selected.id);
    const sum = (key: 'today' | 'total') => team.reduce((n, id) => n + (counts.get(id)?.[key] ?? 0), own?.[key] ?? 0);
    return { today: own?.today ?? 0, total: own?.total ?? 0, team: team.length ? { today: sum('today'), total: sum('total') } : null };
  });

  const matches = $derived.by(() => {
    const q = query.trim().toLowerCase();
    if (!q) return [];
    return people
      .filter(p => [p.username, p.employee_name ?? '', roleLabel(p.role), displayName(byId.get(p.parent_id ?? -1) ?? { username: '' })].some(v => v.toLowerCase().includes(q)))
      .sort(byRank);
  });
  const stats = $derived({
    total: people.length,
    online: people.filter(p => p.online).length,
    locked: people.filter(p => p.maintenance).length,
  });

  async function load() {
    try {
      people = await api.teamUsers();
      listError = null;
      if (!loaded) {
        expanded = { [me.id]: true, ...Object.fromEntries(roots.map(r => [r.id, true])) };
        loaded = true;
      }
    } catch (e) {
      listError = errorText(e);
    }
  }

  async function select(person: DirectoryUser) {
    selectedId = person.id;
    workspace = null;
    workspaceError = null;
    try {
      const ws = person.id === me.id ? session.workspace : await api.userWorkspace(person.id);
      if (selectedId === person.id) workspace = ws;
    } catch (e) {
      if (selectedId === person.id) workspaceError = errorText(e);
    }
  }

  async function refreshSelected() {
    if (selected) await select(selected);
  }

  function done(message: string) {
    note = message;
    dialog = null;
    setTimeout(() => note === message && (note = null), 5000);
  }

  function reveal(id: number) {
    let cur = byId.get(id);
    while (cur?.parent_id != null) {
      expanded[cur.parent_id] = true;
      cur = byId.get(cur.parent_id);
    }
  }

  // ---- actions on a person ----
  function lock(p: DirectoryUser) {
    dialog = {
      kind: 'confirm',
      title: p.maintenance ? `Unlock ${displayName(p)}?` : `Lock ${displayName(p)}?`,
      text: p.maintenance ? 'They can sign in and use their workspace again.' : 'They are signed out everywhere at once and cannot sign in until you unlock them.',
      label: p.maintenance ? 'Unlock' : 'Lock',
      danger: !p.maintenance,
      run: async () => {
        await api.userAction({ action: 'maintenance', user_id: p.id, locked: !p.maintenance });
        await load();
        done(`${displayName(p)} was ${p.maintenance ? 'unlocked' : 'locked'}.`);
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
        selectedId = null;
        workspace = null;
        await load();
        done(`${displayName(p)} was deleted.`);
        onBack?.();
      },
    };
  }

  // ---- admin: profiles and Discord accounts of the selected person ----
  function addProfile(p: DirectoryUser) {
    dialog = {
      kind: 'name', title: `New X profile for ${displayName(p)}`, label: 'Profile name', value: '', submit: 'Create',
      run: async name => {
        await api.adminAction({ action: 'profile', name, user_ids: [p.id] });
        await refreshSelected();
        done(`Profile “${name}” was created.`);
      },
    };
  }

  function renameProfile(id: number, current: string) {
    dialog = {
      kind: 'name', title: 'Rename X profile', label: 'Profile name', value: current, submit: 'Rename',
      run: async name => {
        await api.adminAction({ action: 'profile', id, name });
        await refreshSelected();
        done(`Profile renamed to “${name}”.`);
      },
    };
  }

  function unassignProfile(p: DirectoryUser, id: number, name: string) {
    dialog = {
      kind: 'confirm', title: `Remove “${name}” from ${displayName(p)}?`,
      text: 'They lose access to this X profile and its saved session for them is deleted. The profile stays for everyone else.',
      label: 'Remove', danger: true,
      run: async () => {
        const data = await api.adminData();
        const profile = data.profiles.find(x => x.id === id);
        if (!profile) throw new Error('This profile no longer exists.');
        await api.adminAction({ action: 'assign', profile_id: id, user_ids: profile.user_ids.filter(u => u !== p.id) });
        await refreshSelected();
        done(`“${name}” was removed from ${displayName(p)}.`);
      },
    };
  }

  function discordName(p: DirectoryUser, id: number | null, current = '') {
    dialog = {
      kind: 'name', title: id ? 'Rename Discord account' : `Add a Discord account for ${displayName(p)}`, label: 'Discord account name', value: current, submit: id ? 'Rename' : 'Add',
      run: async name => {
        await api.adminAction({ action: 'discord-account', user_id: p.id, id, name });
        await refreshSelected();
        done(id ? 'Discord account renamed.' : `Discord account “${name}” was added.`);
      },
    };
  }

  function removeDiscord(p: DirectoryUser, id: number, name: string) {
    dialog = {
      kind: 'confirm', title: `Remove “${name}”?`,
      text: `${displayName(p)} loses this Discord profile in ARTIKA. The Discord account itself is not deleted.`,
      label: 'Remove', danger: true,
      run: async () => {
        await api.adminAction({ action: 'delete-discord-account', user_id: p.id, id });
        await refreshSelected();
        done(`“${name}” was removed.`);
      },
    };
  }

  onMount(() => {
    void loadSaved();
    void load().then(() => {
      const first = people.find(p => p.id === (focus ?? me.id));
      if (first && (focus != null || !admin)) void select(first);
    });
    // Online dots: the server counts anyone seen in the last 75 s.
    const timer = setInterval(load, 30_000);
    void loadFollows();
    const followTimer = setInterval(loadFollows, 15_000);
    return () => { clearInterval(timer); clearInterval(followTimer); };
  });
</script>

{#snippet node(p: DirectoryUser, depth: number)}
  {@const kids = childrenOf(p.id)}
  <div class="row" class:on={selectedId === p.id} style:padding-left="{8 + Math.min(depth, 4) * 16}px">
    {#if kids.length}
      <button class="twist" class:open={expanded[p.id]} onclick={() => (expanded[p.id] = !expanded[p.id])} aria-label={expanded[p.id] ? 'Collapse' : 'Expand'} aria-expanded={!!expanded[p.id]}><Icon name="chevron" size={14} /></button>
    {:else}<span class="twist"></span>{/if}
    <button class="who" onclick={() => select(p)} title={p.username}>
      <span class="status-dot" class:on={p.online}></span>
      <span class="nm">{displayName(p)}{#if p.id === me.id}<span class="muted"> (you)</span>{/if}</span>
      {#if p.maintenance}<Icon name="lock" size={13} />{/if}
      <span class="rl">{roleLabel(p.role)}</span>
    </button>
  </div>
  {#if expanded[p.id]}{#each kids as k (k.id)}{@render node(k, depth + 1)}{/each}{/if}
{/snippet}

<section class="people" class:focused={focus != null}>
  {#if focus == null}
  <aside class="dir">
    <div class="dir-head">
      <h2>People</h2>
      {#if canManage(me.role)}<button class="btn small primary" onclick={() => (dialog = { kind: 'person', editing: null })}><Icon name="plus" size={15} /> Add</button>{/if}
    </div>
    <div class="stats muted">{stats.total} {stats.total === 1 ? 'person' : 'people'} · <span class="status-dot on"></span> {stats.online} online{#if stats.locked} · {stats.locked} locked{/if}</div>
    <label class="search-box"><Icon name="search" size={15} /><input placeholder="Search name, username or role" bind:value={query} /></label>
    <div class="tree">
      {#if listError}<div class="error">{listError}</div>{/if}
      {#if !loaded && !listError}<p class="muted pad">Loading…</p>{/if}
      {#if query.trim()}
        {#each matches as p (p.id)}
          <div class="row" class:on={selectedId === p.id}>
            <button class="who" onclick={() => { reveal(p.id); select(p); }}>
              <span class="status-dot" class:on={p.online}></span>
              <span class="nm">{displayName(p)}</span>
              <span class="rl">{roleLabel(p.role)}</span>
            </button>
          </div>
        {:else}<p class="muted pad">No one matches.</p>{/each}
      {:else}
        {#each roots as r (r.id)}{@render node(r, 0)}{/each}
      {/if}
    </div>
  </aside>
  {/if}

  <div class="detail">
    {#if onBack}<button class="btn small back" onclick={onBack}><Icon name="back" size={15} /> Back</button>{/if}
    {#if note}<div class="ok-note" role="status">{note}</div>{/if}
    {#if !selected && focus != null}
      <p class="muted">Loading…</p>
    {:else if !selected}
      <div class="empty">
        <Icon name="users" size={34} />
        <h3>Choose a person</h3>
        <p class="muted">See their profiles, open their workspace{canManage(me.role) ? ', or manage their account' : ''}.</p>
      </div>
    {:else}
      {@const p = selected}
      {@const manager = byId.get(p.parent_id ?? -1)}
      <header class="card head">
        <div class="avatar">{displayName(p).slice(0, 1).toUpperCase()}</div>
        <div class="id">
          <h2>{displayName(p)}</h2>
          <div class="meta">
            {#if displayName(p) !== p.username}<span class="muted">{p.username}</span>{/if}
            <span class="chip accent">{roleLabel(p.role)}</span>
            <span class="chip" class:ok={p.online}>{p.online ? 'Online' : 'Offline'}</span>
            {#if p.maintenance}<span class="chip warn"><Icon name="lock" size={12} /> Locked</span>{/if}
          </div>
          {#if manager}<p class="muted small">Reports to {displayName(manager)} · {roleLabel(manager.role)}</p>{/if}
        </div>
        <div class="tools">
          {#if canEdit(me, p)}<button class="btn small" onclick={() => (dialog = { kind: 'person', editing: p })}><Icon name="edit" size={15} /> Edit</button>{/if}
          {#if outranks(me, p)}
            <button class="btn small" onclick={() => (dialog = { kind: 'password', target: p })}><Icon name="key" size={15} /> Reset password</button>
            {#if !isAdmin(p.role)}<button class="btn small" onclick={() => lock(p)}><Icon name={p.maintenance ? 'unlock' : 'lock'} size={15} /> {p.maintenance ? 'Unlock' : 'Lock'}</button>{/if}
          {/if}
          {#if canDelete(me, p)}<button class="btn small danger" onclick={() => remove(p)}><Icon name="trash" size={15} /> Delete</button>{/if}
        </div>
      </header>

      {#if personFollows}
        <div class="follow-cards" aria-label="Following counter for {displayName(p)}">
          <div class="follow-card"><span>Following Today</span><strong>{personFollows.today}</strong></div>
          {#if personFollows.team}
            <div class="follow-card team"><span>Team Today</span><strong>{personFollows.team.today}</strong></div>
            <div class="follow-card team"><span>Team Total</span><strong>{personFollows.team.total}</strong></div>
          {/if}
        </div>
        {@const ids = (follows?.profiles ?? []).filter(x => x.user_id === p.id)}
        <details class="by-id">
          <summary>Following by ID · {displayName(p)}</summary>
          <table>
            <thead><tr><th>X ID</th><th>Today</th><th>Total</th><th>Last follow</th></tr></thead>
            <tbody>
              {#each ids as row (row.profile_id ?? row.name)}
                <tr><td>{row.name}</td><td>{row.today}</td><td>{row.total}</td><td>{row.last_at ? new Date(row.last_at * 1000).toLocaleString() : '–'}</td></tr>
              {:else}
                <tr><td colspan="4" class="muted">No follows yet.</td></tr>
              {/each}
            </tbody>
            <tfoot><tr><th>Total Following</th><th>{personFollows.today}</th><th>{personFollows.total}</th><th></th></tr></tfoot>
          </table>
        </details>
      {/if}

      <section class="card">
        <div class="sec-head">
          <h3>{p.id === me.id ? 'Your workspace' : 'Workspace'}</h3>
        </div>
        {#if sendError}<div class="error send-error">{sendError}</div>{/if}
        {#if workspaceError}<div class="error">{workspaceError}</div>
        {:else if !workspace}<p class="muted">Loading…</p>
        {:else}
          {@const ws = workspace}
          {@const discord = ws.discord_accounts.length ? ws.discord_accounts : [{ id: 0, user_id: p.id, name: 'Discord' }]}
          <div class="svc-head">
            <h4><span class="dot x"><Icon name="x" size={11} /></span> X profiles</h4>
            {#if admin}
              <div class="tools">
                <button class="btn small" disabled={!!sending} onclick={() => sendAll(p, 'x')} title="Send every X profile signed in on this PC to {displayName(p)}’s devices"><Icon name="send" size={15} /> {busyLabel('all-x', 'Send all X sessions')}</button>
                {#if superAdmin}<button class="btn small" disabled={!!sending} onclick={() => sendAll(p, 'x', true)} title="Also send each X profile's saved login, so their PC can sign in again by itself"><Icon name="key" size={15} /> {busyLabel('all-x-login', 'Send all X with login')}</button>{/if}
                <button class="btn small" onclick={() => addProfile(p)}><Icon name="plus" size={15} /> X profile</button>
              </div>
            {/if}
          </div>
          {#if ws.profiles.length === 0}<p class="muted small">No X profiles assigned{admin ? '' : ' — ask an admin'}.</p>{/if}
          <ul class="items">
            {#each ws.profiles as x (x.id)}
              <li>
                <span class="dot x"><Icon name="x" size={12} /></span>
                <span class="nm">{x.name}</span>
                {#if liveKeys.includes(pageKey(p.id, 'x', x.id))}<span class="chip accent">Open</span>{/if}
                {#if admin}
                  <button class="btn small" title="Send this X session to {displayName(p)}’s devices" disabled={!!sending} onclick={() => send('x', x.id, x.name, p)}><Icon name={sending === `x-${x.id}` ? 'reload' : 'send'} size={14} /> Send</button>
                  {#if superAdmin}
                    <button class="btn small" title={saved.includes(`x-${x.id}`) ? 'Send this X session with its saved login' : 'Save the X login first'} disabled={!!sending || !saved.includes(`x-${x.id}`)} onclick={() => send('x', x.id, x.name, p, true)}><Icon name={sending === `x-${x.id}-login` ? 'reload' : 'send'} size={14} /> With login</button>
                    <button class="btn small login-btn" class:has={saved.includes(`x-${x.id}`)} title={saved.includes(`x-${x.id}`) ? 'Update the saved X login' : 'Save this profile’s X login'} onclick={() => (dialog = { kind: 'login', service: 'x', profile: x.id, name: x.name })}><Icon name="key" size={14} /> {saved.includes(`x-${x.id}`) ? 'X login saved' : 'Save X login'}</button>
                  {/if}
                  <button class="icon-btn" title="Rename" aria-label="Rename {x.name}" onclick={() => renameProfile(x.id, x.name)}><Icon name="edit" size={15} /></button>
                  <button class="btn small" title="Move to another agent or to Reserve Accounts, with its sign-in" onclick={() => (dialog = { kind: 'move', profile: { id: x.id, name: x.name, user_ids: [p.id] } })}><Icon name="send" size={14} /> Move</button>
                  <button class="icon-btn" title="Remove from {displayName(p)}" aria-label="Remove {x.name}" onclick={() => unassignProfile(p, x.id, x.name)}><Icon name="trash" size={15} /></button>
                {/if}
                <button class="btn small" onclick={() => onOpen('x', x.id, p, ws)}><Icon name="open" size={14} /> Open</button>
              </li>
            {/each}
          </ul>
          <div class="svc-head">
            <h4><span class="dot discord"><Icon name="discord" size={11} /></span> Discord</h4>
            {#if admin}
              <div class="tools">
                <button class="btn small" disabled={!!sending} onclick={() => sendAll(p, 'discord')} title="Send every Discord account signed in on this PC to {displayName(p)}’s devices"><Icon name="send" size={15} /> {busyLabel('all-discord', 'Send all Discord sessions')}</button>
                {#if superAdmin}<button class="btn small" disabled={!!sending} onclick={() => sendAll(p, 'discord', true)} title="Also send each Discord account's saved login"><Icon name="key" size={15} /> {busyLabel('all-discord-login', 'Send all Discord with login')}</button>{/if}
                <button class="btn small" onclick={() => discordName(p, null)}><Icon name="plus" size={15} /> Discord</button>
              </div>
            {/if}
          </div>
          <ul class="items">
            {#each discord as d (d.id)}
              <li>
                <span class="dot discord"><Icon name="discord" size={12} /></span>
                <span class="nm">{d.name}</span>
                {#if liveKeys.includes(pageKey(p.id, 'discord', d.id))}<span class="chip accent">Open</span>{/if}
                {#if admin}
                  <button class="btn small" title="Send this Discord session to {displayName(p)}’s devices" disabled={!!sending} onclick={() => send('discord', d.id, d.name, p)}><Icon name={sending === `discord-${d.id}` ? 'reload' : 'send'} size={14} /> Send</button>
                {/if}
                {#if superAdmin && d.id !== 0}
                  <button class="btn small" title={saved.includes(`discord-${d.id}`) ? 'Send this Discord session with its saved login' : 'Save the Discord login first'} disabled={!!sending || !saved.includes(`discord-${d.id}`)} onclick={() => send('discord', d.id, d.name, p, true)}><Icon name={sending === `discord-${d.id}-login` ? 'reload' : 'send'} size={14} /> With login</button>
                  <button class="btn small login-btn" class:has={saved.includes(`discord-${d.id}`)} title={saved.includes(`discord-${d.id}`) ? 'Update the saved Discord login' : 'Save this Discord login'} onclick={() => (dialog = { kind: 'login', service: 'discord', profile: d.id, name: d.name })}><Icon name="key" size={14} /> {saved.includes(`discord-${d.id}`) ? 'Discord login saved' : 'Save Discord login'}</button>
                {/if}
                {#if admin && d.id !== 0}
                  <button class="icon-btn" title="Rename" aria-label="Rename {d.name}" onclick={() => discordName(p, d.id, d.name)}><Icon name="edit" size={15} /></button>
                  <button class="icon-btn" title="Remove" aria-label="Remove {d.name}" onclick={() => removeDiscord(p, d.id, d.name)}><Icon name="trash" size={15} /></button>
                {/if}
                <button class="btn small" onclick={() => onOpen('discord', d.id, p, ws)}><Icon name="open" size={14} /> Open</button>
              </li>
            {/each}
          </ul>
          {#if p.id !== me.id}<p class="muted small">Pages you open here use {displayName(p)}’s own sign-ins, as on their PC.{#if admin} Sign in here, then send a sign-in to put it on their PC.{/if}</p>{/if}
        {/if}
      </section>
    {/if}
  </div>
</section>

{#if dialog?.kind === 'person'}
  <PersonForm actor={me} {people} editing={dialog.editing} onClose={() => (dialog = null)}
    onDone={async (message, id) => { await load(); done(message); const p = id != null ? byId.get(id) : null; if (p) { reveal(p.id); void select(p); } }} />
{:else if dialog?.kind === 'password'}
  {@const target = dialog.target}
  <TextDialog title="Reset password for {displayName(target)}" label="New password" type="password" min={8} max={256} submitLabel="Reset password"
    hint="They are signed out on every other PC. Share the new password privately."
    onClose={() => (dialog = null)}
    onSubmit={async password => { await api.userAction({ action: 'reset-password', user_id: target.id, password }); done(`Password reset for ${displayName(target)}.`); }} />
{:else if dialog?.kind === 'confirm'}
  <ConfirmDialog title={dialog.title} text={dialog.text} confirmLabel={dialog.label} danger={dialog.danger} onConfirm={dialog.run} onClose={() => (dialog = null)} />
{:else if dialog?.kind === 'move'}
  <MoveDialog profile={dialog.profile} users={people} onClose={() => (dialog = null)} onDone={async m => { await refreshSelected(); done(m); }} />
{:else if dialog?.kind === 'login'}
  {@const target = dialog}
  <LoginDialog title="Saved login for {target.name}" twoFactor={target.service === 'x'} onClose={() => (dialog = null)}
    onSubmit={async (username, password, totp) => { await api.saveLogin(target.service, target.profile, username, password, totp); await loadSaved(); done(`Login saved for “${target.name}”.`); }} />
{:else if dialog?.kind === 'name'}
  <TextDialog title={dialog.title} label={dialog.label} value={dialog.value} submitLabel={dialog.submit} onSubmit={dialog.run} onClose={() => (dialog = null)} />
{/if}

<style>
  .people { height: 100%; display: grid; grid-template-columns: 320px 1fr; min-height: 0; }
  .people.focused { grid-template-columns: 1fr; }
  .follow-cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 10px; }
  .by-id { border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); padding: 10px 14px; font-size: 13px; }
  .by-id summary { cursor: pointer; font-weight: 600; color: var(--accent); }
  .by-id table { width: 100%; border-collapse: collapse; margin-top: 8px; }
  .by-id th, .by-id td { text-align: left; padding: 5px 8px; border-bottom: 1px solid var(--line); }
  .by-id tfoot th { border-bottom: 0; color: var(--accent); }
  .follow-card { display: grid; gap: 4px; padding: 12px 14px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  .follow-card span { font-size: 12px; color: var(--muted); font-weight: 600; }
  .follow-card strong { font-family: var(--disp); font-size: 24px; color: var(--accent); }
  .follow-card.team strong { color: var(--text); }
  .back { justify-self: start; }
  .dir { display: grid; grid-template-rows: auto auto auto 1fr; gap: 10px; padding: 22px 14px 12px 20px; border-right: 1px solid var(--line); min-height: 0; }
  .dir-head { display: flex; align-items: center; justify-content: space-between; }
  .dir-head h2 { font-size: 20px; }
  .stats { font-size: 12px; display: flex; align-items: center; gap: 5px; flex-wrap: wrap; }
  .tree { overflow: auto; min-height: 0; margin: 0 -6px; padding: 0 6px; }
  .pad { padding: 8px; }
  .row { display: flex; align-items: center; gap: 2px; border-radius: 9px; }
  .row:hover { background: var(--hover); }
  .row.on { background: var(--accent-soft); }
  .twist { flex: none; width: 22px; height: 22px; display: grid; place-items: center; border: 0; background: none; color: var(--muted); padding: 0; transition: transform 0.12s; }
  .twist.open { transform: rotate(90deg); }
  .who { flex: 1; min-width: 0; display: flex; align-items: center; gap: 8px; height: 34px; padding: 0 8px 0 4px; border: 0; background: none; text-align: left; color: var(--text); }
  .row.on .who { color: var(--accent); }
  .who .nm { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-weight: 600; }
  .who .rl { flex: none; font-size: 11px; color: var(--muted); }
  .detail { overflow: auto; padding: 22px 26px; display: grid; align-content: start; gap: 14px; }
  .empty { margin-top: 12vh; display: grid; justify-items: center; gap: 8px; text-align: center; color: var(--muted); }
  .empty h3 { color: var(--text); }
  .card { border: 1px solid var(--line); background: var(--card); border-radius: var(--radius); padding: 18px; box-shadow: var(--shadow); }
  .head { display: flex; align-items: center; gap: 16px; flex-wrap: wrap; }
  .avatar { flex: none; width: 52px; height: 52px; border-radius: 14px; display: grid; place-items: center; font: 700 22px var(--disp); color: var(--accent); background: var(--accent-soft); }
  .id { flex: 1; min-width: 220px; display: grid; gap: 4px; }
  .id h2 { font-size: 20px; }
  .meta { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .small { font-size: 12px; margin: 0; }
  .tools { display: flex; gap: 8px; flex-wrap: wrap; }
  .sec-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; margin-bottom: 10px; }
  .sec-head h3 { font-size: 15px; }
  .items { list-style: none; margin: 0 0 10px; padding: 0; display: grid; gap: 4px; }
  .items li { display: flex; align-items: center; gap: 10px; padding: 6px 6px 6px 8px; border-radius: 10px; }
  .items li:hover { background: var(--hover); }
  .items .nm { flex: 1; min-width: 0; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .send-error { margin-bottom: 10px; }
  .svc-head { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; margin: 12px 0 6px; padding-top: 10px; border-top: 1px solid var(--line); }
  .svc-head h4 { display: flex; align-items: center; gap: 8px; font-size: 13px; margin: 0; }
  .svc-head .dot { width: 20px; height: 20px; }
  .login-btn.has { color: var(--accent); border-color: var(--accent-line); }
  .dot { flex: none; width: 24px; height: 24px; border-radius: 7px; display: grid; place-items: center; color: #fff; }
  .dot.x { background: #111; }
  .dot.discord { background: #5865f2; }
</style>
