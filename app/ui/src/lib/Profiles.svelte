<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, type AdminData, type AdminProfile } from './api';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import MoveDialog from './MoveDialog.svelte';
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import TextDialog from './TextDialog.svelte';
  import { byRank, displayName, ROLE_RANK, roleLabel } from './roles';

  // Admins: every X profile, who it is assigned to, and create / rename / assign / delete
  // (1.3.14's ProfileManager).
  let data = $state<AdminData | null>(null);
  let error = $state<string | null>(null);
  let note = $state<string | null>(null);
  let query = $state('');

  type Dialog =
    | { kind: 'create' }
    | { kind: 'rename'; profile: AdminProfile }
    | { kind: 'delete'; profile: AdminProfile }
    | { kind: 'assign'; profile: AdminProfile }
    | { kind: 'move'; profile: AdminProfile };
  let dialog = $state<Dialog | null>(null);

  // Assign dialog state
  let chosen = $state<number[]>([]);
  let assignQuery = $state('');
  let saving = $state(false);
  let assignError = $state<string | null>(null);

  const users = $derived(new Map((data?.users ?? []).map(u => [u.id, u])));
  const rows = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return (data?.profiles ?? []).filter(
      p => !q || p.name.toLowerCase().includes(q) || p.user_ids.some(id => { const u = users.get(id); return u && (u.username.toLowerCase().includes(q) || (u.employee_name ?? '').toLowerCase().includes(q)); }),
    );
  });
  const assignable = $derived.by(() => {
    const q = assignQuery.trim().toLowerCase();
    return [...(data?.users ?? [])].filter(u => !q || u.username.toLowerCase().includes(q) || (u.employee_name ?? '').toLowerCase().includes(q)).sort(byRank);
  });
  const groups = $derived.by(() => {
    const out: { role: string; people: typeof assignable }[] = [];
    for (const u of assignable) {
      const g = out.find(x => x.role === u.role);
      if (g) g.people.push(u);
      else out.push({ role: u.role, people: [u] });
    }
    return out.sort((a, b) => (ROLE_RANK[b.role] ?? -1) - (ROLE_RANK[a.role] ?? -1));
  });

  async function load() {
    try {
      data = await api.adminData();
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  function done(message: string) {
    note = message;
    dialog = null;
    setTimeout(() => note === message && (note = null), 5000);
  }

  function openAssign(profile: AdminProfile) {
    chosen = [...profile.user_ids];
    assignQuery = '';
    assignError = null;
    dialog = { kind: 'assign', profile };
  }

  async function saveAssign(profile: AdminProfile) {
    saving = true;
    assignError = null;
    try {
      await api.adminAction({ action: 'assign', profile_id: profile.id, user_ids: chosen });
      await load();
      done(`“${profile.name}” is now assigned to ${chosen.length} ${chosen.length === 1 ? 'person' : 'people'}.`);
    } catch (e) {
      assignError = errorText(e);
    } finally {
      saving = false;
    }
  }

  function toggle(id: number) {
    chosen = chosen.includes(id) ? chosen.filter(x => x !== id) : [...chosen, id];
  }

  onMount(() => {
    void load();
  });
</script>

<section class="profiles">
  <header>
    <div>
      <h2>X profiles</h2>
      <p class="muted">{data ? `${data.profiles.length} profiles · ${data.users.length} people` : 'Loading…'}</p>
    </div>
    <div class="tools">
      <label class="search-box"><Icon name="search" size={15} /><input placeholder="Search profile or person" bind:value={query} /></label>
      <button class="btn primary" onclick={() => (dialog = { kind: 'create' })}><Icon name="plus" size={16} /> New profile</button>
    </div>
  </header>

  {#if note}<div class="ok-note" role="status">{note}</div>{/if}
  {#if error}<div class="error">{error}</div>{/if}

  {#if data}
    <div class="table">
      <div class="tr th"><span>Profile</span><span>Assigned to</span><span></span></div>
      {#each rows as p (p.id)}
        {@const names = p.user_ids.map(id => users.get(id)).filter(u => !!u).map(u => displayName(u!))}
        <div class="tr">
          <span class="nm"><span class="dot"><Icon name="x" size={12} /></span>{p.name}</span>
          <span class="who" title={names.join(', ')}>
            {#if names.length === 0}<span class="muted">Reserve Accounts</span>
            {:else}{names.slice(0, 3).join(', ')}{#if names.length > 3}<span class="muted"> +{names.length - 3} more</span>{/if}{/if}
          </span>
          <span class="acts">
            <button class="btn small" onclick={() => openAssign(p)}><Icon name="users" size={15} /> Assign</button>
            <button class="btn small" title="Move to another agent or to Reserve Accounts, with its sign-in" onclick={() => (dialog = { kind: 'move', profile: p })}><Icon name="send" size={15} /> Move</button>
            <button class="icon-btn" title="Rename" aria-label="Rename {p.name}" onclick={() => (dialog = { kind: 'rename', profile: p })}><Icon name="edit" size={16} /></button>
            <button class="icon-btn" title="Delete" aria-label="Delete {p.name}" onclick={() => (dialog = { kind: 'delete', profile: p })}><Icon name="trash" size={16} /></button>
          </span>
        </div>
      {:else}
        <p class="muted pad">{query ? 'Nothing matches.' : 'No profiles yet. Create the first one.'}</p>
      {/each}
    </div>
  {/if}
</section>

{#if dialog?.kind === 'create'}
  <TextDialog title="New X profile" label="Profile name" submitLabel="Create" hint="Assign it to people afterwards, or create it from a person’s page in People."
    onClose={() => (dialog = null)}
    onSubmit={async name => { await api.adminAction({ action: 'profile', name, user_ids: [] }); await load(); done(`Profile “${name}” was created.`); }} />
{:else if dialog?.kind === 'rename'}
  {@const profile = dialog.profile}
  <TextDialog title="Rename X profile" label="Profile name" value={profile.name} submitLabel="Rename" onClose={() => (dialog = null)}
    onSubmit={async name => { await api.adminAction({ action: 'profile', id: profile.id, name }); await load(); done(`Renamed to “${name}”.`); }} />
{:else if dialog?.kind === 'delete'}
  {@const profile = dialog.profile}
  <ConfirmDialog title="Delete “{profile.name}”?" confirmLabel="Delete profile"
    text="This removes the profile from everyone it is assigned to and deletes its saved sessions on the server. This cannot be undone."
    onClose={() => (dialog = null)}
    onConfirm={async () => { await api.adminAction({ action: 'delete-profile', id: profile.id }); await load(); done(`“${profile.name}” was deleted.`); }} />
{:else if dialog?.kind === 'move' && data}
  <MoveDialog profile={dialog.profile} users={data.users} onClose={() => (dialog = null)} onDone={async m => { await load(); done(m); }} />
{:else if dialog?.kind === 'assign'}
  {@const profile = dialog.profile}
  <Modal title="Assign “{profile.name}”" wide onClose={() => (dialog = null)}>
    <label class="search-box"><Icon name="search" size={15} /><input placeholder="Search people" bind:value={assignQuery} /></label>
    <div class="pick">
      {#each groups as g (g.role)}
        <div class="grp">{roleLabel(g.role)} <span class="muted">{g.people.length}</span></div>
        {#each g.people as u (u.id)}
          <label class="opt">
            <input type="checkbox" checked={chosen.includes(u.id)} onchange={() => toggle(u.id)} />
            <span class="nm">{displayName(u)}</span>
            {#if displayName(u) !== u.username}<span class="muted">{u.username}</span>{/if}
          </label>
        {/each}
      {:else}<p class="muted">No one matches.</p>{/each}
    </div>
    <p class="muted small">{chosen.length} selected. People you untick lose this profile and its saved session for them.</p>
    {#if assignError}<div class="error">{assignError}</div>{/if}
    <div class="actions">
      <button class="btn" onclick={() => (dialog = null)}>Cancel</button>
      <button class="btn primary" disabled={saving} onclick={() => saveAssign(profile)}>{saving ? 'Saving…' : 'Save'}</button>
    </div>
  </Modal>
{/if}

<style>
  .profiles { height: 100%; overflow: auto; padding: 26px 30px; display: grid; align-content: start; gap: 16px; }
  header { display: flex; align-items: end; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
  header h2 { font-size: 22px; }
  header p { margin: 4px 0 0; }
  .tools { display: flex; gap: 10px; align-items: center; }
  .tools .search-box { width: 260px; }
  .table { border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); box-shadow: var(--shadow); overflow: hidden; }
  .tr { display: grid; grid-template-columns: minmax(180px, 1.1fr) 2fr auto; align-items: center; gap: 14px; padding: 8px 12px 8px 16px; border-top: 1px solid var(--line); }
  .tr:first-child { border-top: 0; }
  .th { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); background: var(--chrome); padding-top: 10px; padding-bottom: 10px; }
  .nm { display: flex; align-items: center; gap: 10px; font-weight: 600; min-width: 0; }
  .who { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .acts { display: flex; align-items: center; gap: 4px; }
  .dot { flex: none; width: 24px; height: 24px; border-radius: 7px; display: grid; place-items: center; color: #fff; background: #111; }
  .pad { padding: 16px; margin: 0; }
  .pick { max-height: 46vh; overflow: auto; border: 1px solid var(--line); border-radius: 10px; padding: 6px; }
  .grp { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); padding: 10px 8px 4px; }
  .opt { display: flex; align-items: center; gap: 10px; padding: 7px 8px; border-radius: 8px; cursor: pointer; }
  .opt:hover { background: var(--hover); }
  .opt .nm { flex: 1; }
  .opt input { accent-color: var(--accent); width: 16px; height: 16px; }
  .small { font-size: 12px; margin: 0; }
</style>
