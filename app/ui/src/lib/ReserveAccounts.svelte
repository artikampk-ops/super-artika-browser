<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, type AdminData, type AdminProfile } from './api';
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import MoveDialog from './MoveDialog.svelte';
  import TextDialog from './TextDialog.svelte';
  import { displayName } from './roles';

  // Super Admin's Reserve Accounts: X profiles assigned to nobody, their sign-ins kept for
  // the admins. Assign one to an agent (by agent ID, name or phone) or bring one back here
  // from any agent; the sign-in moves along each time.
  let data = $state<AdminData | null>(null);
  let error = $state<string | null>(null);
  let note = $state<string | null>(null);
  let query = $state('');
  let addQuery = $state('');
  let dialog = $state<{ kind: 'move'; profile: AdminProfile } | { kind: 'add' } | { kind: 'create' } | null>(null);

  const users = $derived(new Map((data?.users ?? []).map(u => [u.id, u])));
  const reserve = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return (data?.profiles ?? []).filter(p => p.user_ids.length === 0 && (!q || p.name.toLowerCase().includes(q)));
  });
  const assigned = $derived.by(() => {
    const q = addQuery.trim().toLowerCase();
    return (data?.profiles ?? [])
      .filter(p => p.user_ids.length > 0)
      .filter(p => !q || p.name.toLowerCase().includes(q) || p.user_ids.some(id => { const u = users.get(id); return !!u && (u.username.toLowerCase().includes(q) || (u.employee_name ?? '').toLowerCase().includes(q)); }))
      .slice(0, 80);
  });
  const owners = (p: AdminProfile) => p.user_ids.map(id => users.get(id)).filter(u => !!u).map(u => displayName(u!)).join(', ');

  async function load() {
    try {
      data = await api.adminData();
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  async function done(message: string) {
    dialog = null;
    note = message;
    await load();
    setTimeout(() => note === message && (note = null), 8000);
  }

  onMount(() => {
    void load();
  });
</script>

<section class="reserve">
  <header>
    <div>
      <h2>Reserve Accounts</h2>
      <p class="muted">{data ? `${reserve.length} ${reserve.length === 1 ? 'ID' : 'IDs'} in reserve` : 'Loading…'} · assigned to nobody, sign-ins kept for admins</p>
    </div>
    <div class="tools">
      <label class="search-box"><Icon name="search" size={15} /><input placeholder="Search reserve" bind:value={query} /></label>
      <button class="btn" onclick={() => { addQuery = ''; dialog = { kind: 'add' }; }}><Icon name="back" size={16} /> Take from an agent</button>
      <button class="btn primary" onclick={() => (dialog = { kind: 'create' })}><Icon name="plus" size={16} /> New ID</button>
    </div>
  </header>

  {#if note}<div class="ok-note" role="status">{note}</div>{/if}
  {#if error}<div class="error">{error}</div>{/if}

  {#if data}
    <div class="table">
      <div class="tr th"><span>ID</span><span></span></div>
      {#each reserve as p (p.id)}
        <div class="tr">
          <span class="nm"><span class="dot"><Icon name="x" size={12} /></span>{p.name}</span>
          <span class="acts"><button class="btn small primary" onclick={() => (dialog = { kind: 'move', profile: p })}><Icon name="send" size={14} /> Assign to agent</button></span>
        </div>
      {:else}
        <p class="muted pad">{query ? 'Nothing matches.' : 'No IDs in reserve. Use “Take from an agent” to move one here, or create a new ID.'}</p>
      {/each}
    </div>
  {/if}
</section>

{#if dialog?.kind === 'move' && data}
  <MoveDialog profile={dialog.profile} users={data.users} onClose={() => (dialog = null)} onDone={done} />
{:else if dialog?.kind === 'create'}
  <TextDialog title="New reserve ID" label="ID name" submitLabel="Create" hint="It starts in Reserve Accounts. Open it from an admin PC to sign in, then assign it."
    onClose={() => (dialog = null)}
    onSubmit={async name => { await api.adminAction({ action: 'profile', name, user_ids: [] }); await done(`“${name}” was added to Reserve Accounts.`); }} />
{:else if dialog?.kind === 'add' && data}
  <Modal title="Take an ID from an agent" wide onClose={() => (dialog = null)}>
    <label class="search-box"><Icon name="search" size={15} /><input placeholder="ID, agent ID or agent name" bind:value={addQuery} /></label>
    <div class="pick">
      {#each assigned as p (p.id)}
        <div class="row">
          <span class="nm">{p.name}</span>
          <span class="muted who">{owners(p)}</span>
          <button class="btn small" onclick={() => (dialog = { kind: 'move', profile: p })}>Move…</button>
        </div>
      {:else}<p class="muted">Nothing matches.</p>{/each}
    </div>
  </Modal>
{/if}

<style>
  .reserve { height: 100%; overflow: auto; padding: 26px 30px; display: grid; align-content: start; gap: 16px; }
  header { display: flex; align-items: end; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
  header h2 { font-size: 22px; }
  header p { margin: 4px 0 0; }
  .tools { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
  .tools .search-box { width: 220px; }
  .table { border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); box-shadow: var(--shadow); overflow: hidden; }
  .tr { display: grid; grid-template-columns: 1fr auto; align-items: center; gap: 14px; padding: 8px 12px 8px 16px; border-top: 1px solid var(--line); }
  .tr:first-child { border-top: 0; }
  .th { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); background: var(--chrome); padding-top: 10px; padding-bottom: 10px; }
  .nm { display: flex; align-items: center; gap: 10px; font-weight: 600; min-width: 0; }
  .dot { flex: none; width: 24px; height: 24px; border-radius: 7px; display: grid; place-items: center; color: #fff; background: #111; }
  .acts { display: flex; gap: 4px; }
  .pad { padding: 16px; margin: 0; }
  .pick { max-height: 50vh; overflow: auto; border: 1px solid var(--line); border-radius: 10px; padding: 6px; margin-top: 10px; }
  .row { display: grid; grid-template-columns: minmax(120px, 1fr) 1.4fr auto; gap: 10px; align-items: center; padding: 7px 8px; border-radius: 8px; }
  .row:hover { background: var(--hover); }
  .who { font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
</style>
