<script module lang="ts">
  // Kept across visits, so Back from an ID returns to the same filters.
  let lastQuery = '';
  let lastRoom = '';
  let lastKind: '' | 'Active' | 'Reserve' | 'Deleted' = '';
</script>

<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, type AccountRecord, type AccountsView, type AccountSecrets, type DirectoryUser, type IndexEntry } from './api';
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import MoveDialog from './MoveDialog.svelte';
  import TextDialog from './TextDialog.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';

  // Reserve Accounts (Command Center): every X account in one place: who holds it (room, agent), its X username,
  // 2FA, status, active or reserve. Super admins keep the login details here (encrypted
  // on the server, never in the Google Sheet) and see each account's history.
  let { onOpenId }: { onOpenId: (e: IndexEntry) => void | Promise<void> } = $props();

  let view = $state<AccountsView | null>(null);
  let users = $state<DirectoryUser[]>([]);
  let error = $state<string | null>(null);
  let note = $state<string | null>(null);
  let query = $state(lastQuery);
  let room = $state(lastRoom);
  let kind = $state<'' | 'Active' | 'Reserve' | 'Deleted'>(lastKind);
  $effect(() => { lastQuery = query; lastRoom = room; lastKind = kind; });

  type Dialog =
    | { kind: 'edit'; account: AccountRecord }
    | { kind: 'show'; account: AccountRecord; secrets: AccountSecrets }
    | { kind: 'history'; account: AccountRecord; events: { at: number; actor: string; action: string; details: string }[] }
    | { kind: 'move'; account: AccountRecord }
    | { kind: 'create' }
    | { kind: 'delete'; account: AccountRecord };
  let dialog = $state<Dialog | null>(null);

  // Edit form
  let form = $state({ x_username: '', x_password: '', totp: '', removeTotp: false, status: 'Working' });
  let busy = $state(false);
  let formError = $state<string | null>(null);

  const rooms = $derived([...new Set((view?.accounts ?? []).flatMap(a => a.agents.map(g => g.room)).filter(Boolean))].sort());
  const rows = $derived.by(() => {
    const q = query.trim().toLowerCase().replace(/^@/, '');
    return (view?.accounts ?? []).filter(a =>
      (!kind ? a.type !== 'Deleted' : a.type === kind)
      && (!room || a.agents.some(g => g.room === room))
      && (!q || a.name.toLowerCase().includes(q) || a.x_username.toLowerCase().includes(q) || a.discord_username.toLowerCase().includes(q)
        || a.agents.some(g => g.username.toLowerCase().includes(q) || g.employee_name.toLowerCase().includes(q))));
  });
  const counts = $derived({
    active: (view?.accounts ?? []).filter(a => a.type === 'Active').length,
    reserve: (view?.accounts ?? []).filter(a => a.type === 'Reserve').length,
  });
  const canEdit = $derived(!!view?.can_edit);

  async function load() {
    try {
      const [v, data] = await Promise.all([api.accounts(), api.adminData()]);
      view = v;
      users = data.users;
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  function done(message: string) {
    dialog = null;
    note = message;
    void load();
    setTimeout(() => note === message && (note = null), 8000);
  }

  function openEdit(a: AccountRecord) {
    form = { x_username: a.x_username, x_password: '', totp: '', removeTotp: false, status: a.status || 'Working' };
    formError = null;
    dialog = { kind: 'edit', account: a };
  }

  async function saveEdit(a: AccountRecord) {
    busy = true;
    formError = null;
    try {
      await api.saveAccount(a.profile_id, {
        x_username: form.x_username.trim(),
        status: form.status,
        ...(form.x_password ? { x_password: form.x_password } : {}),
        ...(form.removeTotp ? { totp_secret: '' } : form.totp.trim() ? { totp_secret: form.totp.trim() } : {}),
      });
      done(`Saved the login details of “${a.name}”.`);
    } catch (e) {
      formError = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function show(a: AccountRecord) {
    try {
      dialog = { kind: 'show', account: a, secrets: await api.revealAccount(a.profile_id) };
    } catch (e) {
      error = errorText(e);
    }
  }

  async function history(a: AccountRecord) {
    try {
      dialog = { kind: 'history', account: a, events: await api.accountHistory(a.profile_id) };
    } catch (e) {
      error = errorText(e);
    }
  }

  function open(a: AccountRecord) {
    // A reserve ID opens in the reserve's own browser profile on this PC: sign in there,
    // then Move takes that sign-in along.
    if (a.type === 'Reserve') {
      void onOpenId({ kind: 'x', profile: a.profile_id, name: a.name, owner: 0, owner_username: 'reserve', owner_name: 'Reserve', owner_role: 'admin' });
      return;
    }
    const g = a.agents[0];
    const owner = users.find(u => u.id === g.user_id);
    void onOpenId({ kind: 'x', profile: a.profile_id, name: a.name, owner: g.user_id, owner_username: g.username, owner_name: g.employee_name || null, owner_role: owner?.role ?? 'employee' });
  }

  const when = (at: number) => (at ? new Date(at * 1000).toLocaleString() : '–');

  onMount(() => {
    void load();
  });
</script>

<section class="accounts">
  <header>
    <div>
      <h2>Reserve Accounts</h2>
      <p class="muted">{view ? `All X IDs: ${counts.active} with agents · ${counts.reserve} in reserve` : 'Loading…'}</p>
    </div>
    {#if view}
      <span class="sheet" class:bad={!!view.sheet.error} title={view.sheet.error || view.sheet.service_account}>
        {#if !view.sheet.configured}Google Sheet not connected
        {:else if view.sheet.error}Google Sheet: {view.sheet.error}
        {:else if view.sheet.last_sync}Google Sheet synced {new Date(view.sheet.last_sync * 1000).toLocaleTimeString()} · {view.sheet.rows} rows
        {:else}Google Sheet connecting…{/if}
      </span>
    {/if}
  </header>

  <div class="filters">
    <label class="search-box"><Icon name="search" size={15} /><input placeholder="Agent name or code, X username, ID" bind:value={query} /></label>
    <select bind:value={room} aria-label="Room">
      <option value="">All rooms</option>
      {#each rooms as r (r)}<option value={r}>{r}</option>{/each}
    </select>
    <select bind:value={kind} aria-label="Type">
      <option value="">Active and reserve</option>
      <option value="Active">Active only</option>
      <option value="Reserve">Reserve only</option>
      <option value="Deleted">Deleted IDs</option>
    </select>
    <button class="icon-btn" title="Refresh" aria-label="Refresh" onclick={load}><Icon name="reload" size={16} /></button>
    <button class="btn primary" onclick={() => (dialog = { kind: 'create' })}><Icon name="plus" size={16} /> New ID</button>
  </div>

  {#if note}<div class="ok-note" role="status">{note}</div>{/if}
  {#if error}<div class="error">{error}</div>{/if}

  {#if view}
    <div class="table-wrap">
      <table>
        <thead><tr><th>Room</th><th>Agent</th><th>ID</th><th>X username</th><th>2FA</th><th>Status</th><th>Type</th><th></th></tr></thead>
        <tbody>
          {#each rows as a (a.profile_id)}
            <tr class:dim={a.type === 'Deleted'}>
              <td>{[...new Set(a.agents.map(g => g.room).filter(Boolean))].join(', ') || '–'}</td>
              <td>{#each a.agents as g (g.user_id)}<div>{g.employee_name || g.username} <span class="muted">{g.username}</span></div>{:else}<span class="muted">–</span>{/each}</td>
              <td class="strong">{a.name}</td>
              <td>{a.x_username ? `@${a.x_username}` : '–'}{#if a.has_x_password}<Icon name="lock" size={12} />{/if}</td>
              <td>{#if a.has_2fa}<span class="chip ok">On</span>{:else}<span class="muted">Off</span>{/if}</td>
              <td><span class="chip" class:warn={a.status !== 'Working'}>{a.status}</span></td>
              <td><span class="chip" class:reserve={a.type === 'Reserve'}>{a.type}</span></td>
              <td><div class="acts">
                {#if canEdit && a.type !== 'Deleted'}<button class="act" onclick={() => openEdit(a)}>Login</button>{/if}
                {#if canEdit && (a.has_x_password || a.has_discord_password || a.has_2fa)}<button class="act" onclick={() => show(a)}>Show</button>{/if}
                {#if a.type === 'Reserve'}<button class="act" title="Open it in a browser on this PC, to sign in before moving it" onclick={() => open(a)}>Open browser</button>{:else if a.type === 'Active'}<button class="act" title="Open it signed in, as {a.agents[0].username}" onclick={() => open(a)}>Open</button>{/if}
                {#if a.type !== 'Deleted'}<button class="act" onclick={() => (dialog = { kind: 'move', account: a })}>Move</button>{/if}
                <button class="act" onclick={() => history(a)}>History</button>
                {#if canEdit && a.type !== 'Deleted'}<button class="act danger" onclick={() => (dialog = { kind: 'delete', account: a })}>Delete</button>{/if}
              </div></td>
            </tr>
          {:else}
            <tr><td colspan="8" class="muted">{query || room || kind ? 'Nothing matches.' : 'No accounts yet.'}</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</section>

{#if dialog?.kind === 'edit'}
  {@const a = dialog.account}
  <Modal title="Login details · {a.name}" onClose={() => (dialog = null)}>
    <form class="form" autocomplete="off" onsubmit={e => { e.preventDefault(); void saveEdit(a); }}>
      <div class="two">
        <div class="field"><label for="ac-xu">X username</label><input id="ac-xu" bind:value={form.x_username} maxlength="100" spellcheck="false" /></div>
        <div class="field"><label for="ac-xp">X password</label><input id="ac-xp" type="password" bind:value={form.x_password} maxlength="4096" autocomplete="new-password" placeholder={a.has_x_password ? 'Saved; type to change' : ''} /></div>
      </div>
      <div class="field">
        <label for="ac-totp">2FA secret (X)</label>
        <input id="ac-totp" bind:value={form.totp} maxlength="200" spellcheck="false" disabled={form.removeTotp} placeholder={a.has_2fa ? 'Saved; type to replace' : 'The setup key from X’s two-factor settings'} />
        {#if a.has_2fa}<label class="check"><input type="checkbox" bind:checked={form.removeTotp} /> Remove the saved 2FA secret</label>{/if}
        <span class="hint">With it, ARTIKA enters X’s 6-digit code by itself when the account signs in.</span>
      </div>
      <div class="field">
        <label for="ac-status">Account status</label>
        <select id="ac-status" bind:value={form.status}>{#each view?.statuses ?? [] as s (s)}<option value={s}>{s}</option>{/each}</select>
      </div>
      <span class="hint">Passwords and the 2FA secret are kept encrypted on the ARTIKA server. The Google Sheet only shows that they are saved.</span>
      {#if formError}<div class="error" role="alert">{formError}</div>{/if}
      <div class="actions">
        <button type="button" class="btn" onclick={() => (dialog = null)}>Cancel</button>
        <button type="submit" class="btn primary" disabled={busy}>{busy ? 'Saving…' : 'Save'}</button>
      </div>
    </form>
  </Modal>
{:else if dialog?.kind === 'show'}
  {@const s = dialog.secrets}
  <Modal title="Login · {dialog.account.name}" onClose={() => (dialog = null)}>
    <dl class="secrets">
      <dt>X username</dt><dd>{s.x_username || '–'}</dd>
      <dt>X password</dt><dd class="mono">{s.x_password || '–'}</dd>
      {#if s.discord_username || s.discord_password}<dt>Discord username</dt><dd>{s.discord_username || '–'}</dd>
      <dt>Discord password</dt><dd class="mono">{s.discord_password || '–'}</dd>{/if}
      <dt>2FA secret</dt><dd class="mono">{s.totp_secret || '–'}</dd>
      {#if s.code}<dt>2FA code now</dt><dd class="mono code">{s.code} <span class="muted">({s.code_seconds}s left)</span></dd>{/if}
    </dl>
    <p class="muted small">Viewing is recorded in this account’s history.</p>
    <div class="actions"><button class="btn" onclick={() => (dialog = null)}>Close</button></div>
  </Modal>
{:else if dialog?.kind === 'history'}
  <Modal title="History · {dialog.account.name}" wide onClose={() => (dialog = null)}>
    <div class="events">
      {#each dialog.events as e, i (i)}
        <div class="event"><span class="muted when">{when(e.at)}</span><span>{e.details}</span><span class="muted">{e.actor}</span></div>
      {:else}<p class="muted">Nothing recorded yet. Changes are recorded from this version on.</p>{/each}
    </div>
  </Modal>
{:else if dialog?.kind === 'move'}
  {@const a = dialog.account}
  <MoveDialog profile={{ id: a.profile_id, name: a.name, user_ids: a.agents.map(g => g.user_id) }} {users} onClose={() => (dialog = null)} onDone={done} />
{:else if dialog?.kind === 'create'}  <TextDialog title="New reserve ID" label="ID name" submitLabel="Create" hint="It starts in Reserve Accounts. Save its login with Login, then move it to an agent."    onClose={() => (dialog = null)}    onSubmit={async name => { await api.adminAction({ action: 'profile', name, user_ids: [] }); done(`“${name}” was added to Reserve Accounts.`); }} />
{:else if dialog?.kind === 'delete'}
  {@const a = dialog.account}
  <ConfirmDialog title="Delete “{a.name}”?" confirmLabel="Delete ID"
    text="{a.agents.length ? `${a.agents.map(g => g.employee_name || g.username).join(', ')} lose${a.agents.length === 1 ? 's' : ''} this ID, and its` : 'Its'} sign-ins saved on the server are deleted. The account on X is not touched. Its record and history stay under “Deleted IDs”."
    onClose={() => (dialog = null)}
    onConfirm={async () => { await api.adminAction({ action: 'delete-profile', id: a.profile_id }); done(`“${a.name}” was deleted.`); }} />
{/if}

<style>
  .accounts { display: grid; gap: 14px; align-content: start; }
  header { display: flex; align-items: end; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
  header h2 { font-size: 22px; }
  header p { margin: 4px 0 0; }
  .sheet { font-size: 12px; padding: 4px 10px; border-radius: 99px; background: var(--hover); max-width: 420px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .sheet.bad { color: var(--danger); }
  .filters { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
  .filters .search-box { flex: 1; min-width: 240px; }
  .filters select { height: 38px; border-radius: 10px; border: 1px solid var(--line-2); background: var(--field); color: var(--text); padding: 0 10px; }
  .table-wrap { overflow: auto; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  table { width: 100%; border-collapse: collapse; font-size: 13px; }
  th { text-align: left; font-size: 11px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); background: var(--chrome); padding: 9px 10px; white-space: nowrap; }
  td { padding: 8px 10px; border-top: 1px solid var(--line); vertical-align: top; }
  tr.dim td { opacity: 0.55; }
  .strong { font-weight: 600; }
  .acts { display: flex; gap: 4px; flex-wrap: wrap; justify-content: flex-end; }
  .act { border: 1px solid var(--line-2); background: var(--card); border-radius: 7px; padding: 3px 8px; font-size: 12px; cursor: pointer; color: inherit; }
  .act:hover { background: var(--hover); }
  .act.danger { color: var(--danger); }
  .chip { font-size: 11px; padding: 2px 8px; border-radius: 99px; background: var(--hover); white-space: nowrap; }
  .chip.ok { color: var(--ok); }
  .chip.warn { color: var(--danger); }
  .chip.reserve { background: color-mix(in srgb, var(--accent) 18%, transparent); }
  .form { display: grid; gap: 12px; }
  .two { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; }
  .check { display: flex; gap: 8px; align-items: center; font-size: 13px; margin-top: 6px; }
  .field select { height: 38px; border-radius: 10px; border: 1px solid var(--line-2); background: var(--field); color: var(--text); padding: 0 10px; }
  .secrets { display: grid; grid-template-columns: max-content 1fr; gap: 8px 16px; margin: 0; }
  .secrets dt { color: var(--muted); }
  .secrets dd { margin: 0; user-select: text; word-break: break-all; }
  .mono { font-family: ui-monospace, Consolas, monospace; }
  .code { font-size: 18px; letter-spacing: 0.1em; }
  .small { font-size: 12px; }
  .events { max-height: 60vh; overflow: auto; display: grid; gap: 2px; }
  .event { display: grid; grid-template-columns: 170px 1fr auto; gap: 12px; padding: 7px 4px; border-top: 1px solid var(--line); font-size: 13px; }
  .when { white-space: nowrap; }
</style>
