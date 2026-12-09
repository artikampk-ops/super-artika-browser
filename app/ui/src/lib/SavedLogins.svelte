<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, type AdminData, type PageKind, type SavedLogin } from './api';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import Icon from './Icon.svelte';
  import LoginDialog from './LoginDialog.svelte';
  import { displayName } from './roles';

  // Super admins: the X and Discord logins saved on this PC, grouped by the team of the
  // people each profile belongs to (1.3.14's Saved Logins).
  let logins = $state<SavedLogin[]>([]);
  let data = $state<AdminData | null>(null);
  let query = $state('');
  // X logins and Discord logins are kept apart, as two lists (1.3.14 had separate options).
  let service = $state<PageKind>('x');
  const counts = $derived({ x: logins.filter(l => l.service === 'x').length, discord: logins.filter(l => l.service === 'discord').length });
  let error = $state<string | null>(null);
  let note = $state<string | null>(null);
  let shown = $state<{ key: string; password: string } | null>(null);
  let editing = $state<SavedLogin | null>(null);
  let removing = $state<SavedLogin | null>(null);
  let hideTimer: ReturnType<typeof setTimeout> | undefined;

  const users = $derived(new Map((data?.users ?? []).map(u => [u.id, u])));
  function pathFor(id: number) {
    const names: string[] = [];
    const seen = new Set<number>();
    let person = users.get(id);
    while (person && !seen.has(person.id)) {
      seen.add(person.id);
      names.unshift(displayName(person));
      person = person.parent_id != null ? users.get(person.parent_id) : undefined;
    }
    return names.join(' / ') || 'Unassigned';
  }
  function profileName(l: SavedLogin) {
    return l.service === 'x' ? (data?.profiles.find(p => p.id === l.profile)?.name ?? `X profile ${l.profile}`) : (data?.discord_accounts.find(a => a.id === l.profile)?.name ?? `Discord ${l.profile}`);
  }
  function owners(l: SavedLogin): number[] {
    if (l.service === 'x') return data?.profiles.find(p => p.id === l.profile)?.user_ids ?? [];
    const account = data?.discord_accounts.find(a => a.id === l.profile);
    return account ? [account.user_id] : [];
  }
  const groups = $derived.by(() => {
    const out = new Map<string, SavedLogin[]>();
    const q = query.trim().toLowerCase();
    for (const l of logins) {
      if (l.service !== service) continue;
      const paths = owners(l).length ? owners(l).map(pathFor) : ['Unassigned'];
      for (const path of paths) {
        if (q && !`${profileName(l)} ${l.username} ${path}`.toLowerCase().includes(q)) continue;
        out.set(path, [...(out.get(path) ?? []), l]);
      }
    }
    return [...out].sort(([a], [b]) => a.localeCompare(b));
  });

  async function load() {
    try {
      [logins, data] = await Promise.all([api.savedLogins(), api.adminData()]);
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  async function reveal(l: SavedLogin) {
    const key = `${l.service}-${l.profile}`;
    if (shown?.key === key) return (shown = null);
    try {
      shown = { key, password: await api.revealSavedLogin(l.service, l.profile) };
      clearTimeout(hideTimer);
      hideTimer = setTimeout(() => (shown = null), 15_000);
    } catch (e) {
      error = errorText(e);
    }
  }

  onMount(() => {
    void load();
    return () => clearTimeout(hideTimer);
  });
</script>

<section class="logins">
  <header>
    <div>
      <h2>Saved logins</h2>
      <p class="muted">Kept encrypted on this PC. Send them with a sign-in from People, so a person’s PC can sign in again by itself.</p>
    </div>
    <div class="tools">
      <label class="search-box"><Icon name="search" size={15} /><input placeholder="Search ID, login, person or team" bind:value={query} /></label>
    </div>
  </header>
  <div class="svc-tabs" role="tablist" aria-label="Service">
    <button role="tab" class:on={service === 'x'} aria-selected={service === 'x'} onclick={() => (service = 'x')}><span class="dot x"><Icon name="x" size={11} /></span> X logins <span class="n">{counts.x}</span></button>
    <button role="tab" class:on={service === 'discord'} aria-selected={service === 'discord'} onclick={() => (service = 'discord')}><span class="dot discord"><Icon name="discord" size={11} /></span> Discord logins <span class="n">{counts.discord}</span></button>
  </div>
  {#if note}<div class="ok-note" role="status">{note}</div>{/if}
  {#if error}<div class="error">{error}</div>{/if}
  {#if data && groups.length === 0}<p class="muted">{counts[service] ? 'Nothing matches.' : `No ${service === 'x' ? 'X' : 'Discord'} logins saved yet. Save one with “Save ${service === 'x' ? 'X' : 'Discord'} login” beside a profile on a person’s page.`}</p>{/if}
  {#each groups as [path, items] (path)}
    <section class="group">
      <h3>{path}</h3>
      {#each items as l (l.service + l.profile)}
        {@const key = `${l.service}-${l.profile}`}
        <div class="row">
          <span class="dot {l.service}"><Icon name={l.service === 'x' ? 'x' : 'discord'} size={12} /></span>
          <span class="text"><strong>{profileName(l)}</strong><span class="muted">{l.username} · <span class="mono">{shown?.key === key ? shown.password : '••••••••'}</span></span></span>
          <button class="btn small" onclick={() => reveal(l)}><Icon name={shown?.key === key ? 'eyeOff' : 'eye'} size={15} /> {shown?.key === key ? 'Hide' : 'Show'}</button>
          <button class="icon-btn" title="Update" aria-label="Update {profileName(l)}" onclick={() => (editing = l)}><Icon name="edit" size={15} /></button>
          <button class="icon-btn" title="Remove" aria-label="Remove {profileName(l)}" onclick={() => (removing = l)}><Icon name="trash" size={15} /></button>
        </div>
      {/each}
    </section>
  {/each}
</section>

{#if editing}
  {@const l = editing}
  <LoginDialog title="Update {profileName(l)}" username={l.username} twoFactor={l.service === 'x'} onClose={() => (editing = null)}
    onSubmit={async (username, password, totp) => { await api.saveLogin(l.service, l.profile, username, password, totp); editing = null; shown = null; await load(); note = 'Saved on this PC. This does not change the password on X or Discord; send it with a sign-in to share it.'; }} />
{/if}
{#if removing}
  {@const l = removing}
  <ConfirmDialog title="Remove the saved login for {profileName(l)}?" confirmLabel="Remove" text="Only this PC's copy is removed. Logins already sent to other PCs stay there."
    onClose={() => (removing = null)} onConfirm={async () => { await api.forgetLogin(l.service, l.profile); removing = null; await load(); }} />
{/if}

<style>
  .svc-tabs { display: flex; gap: 6px; margin: 4px 0 12px; }
  .svc-tabs button { display: flex; align-items: center; gap: 8px; height: 34px; padding: 0 12px; border: 1px solid var(--line); border-radius: 9px; background: none; color: var(--text); font-weight: 600; }
  .svc-tabs button.on { background: var(--accent-soft); color: var(--accent); border-color: var(--accent-line); }
  .svc-tabs .dot { width: 18px; height: 18px; }
  .svc-tabs .n { font-size: 11px; color: var(--muted); }
  .logins { height: 100%; overflow: auto; padding: 26px 30px; display: grid; align-content: start; gap: 16px; }
  header { display: flex; align-items: end; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
  header h2 { font-size: 22px; }
  header p { margin: 4px 0 0; max-width: 560px; }
  .tools { display: flex; gap: 10px; }
  .tools .search-box { width: 280px; }
  .pick { height: 38px; border-radius: 10px; border: 1px solid var(--line-2); background: var(--field); padding: 0 10px; font: inherit; color: inherit; }
  .group { display: grid; gap: 6px; max-width: 860px; }
  .group h3 { font-size: 13px; color: var(--muted); font-family: var(--body); font-weight: 700; margin-top: 6px; }
  .row { display: flex; align-items: center; gap: 10px; padding: 10px 12px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  .text { flex: 1; min-width: 0; display: grid; }
  .text span { font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .mono { font-family: ui-monospace, Consolas, monospace; }
  .dot { flex: none; width: 24px; height: 24px; border-radius: 7px; display: grid; place-items: center; color: #fff; }
  .dot.x { background: #111; }
  .dot.discord { background: #5865f2; }
</style>
