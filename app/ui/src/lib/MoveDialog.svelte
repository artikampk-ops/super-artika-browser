<script lang="ts">
  import { api, errorText, type DirectoryUser } from './api';
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import { byRank, displayName, isAdmin, roleLabel } from './roles';

  // Reserve Accounts: move one X profile to an agent or to the reserve. Its sign-in goes
  // along (move_profile), so the agent doesn't sign in again.
  let { profile, users, onDone, onClose }: {
    profile: { id: number; name: string; user_ids: number[] };
    users: DirectoryUser[];
    onDone: (message: string) => void;
    onClose: () => void;
  } = $props();

  let query = $state('');
  let target = $state<DirectoryUser | 'reserve' | null>(null);
  let busy = $state(false);
  let error = $state<string | null>(null);
  /** This PC could not reach a sign-in: ask before moving without one. */
  let noSignIn = $state(false);

  const holders = $derived(profile.user_ids.map(id => users.find(u => u.id === id)).filter((u): u is DirectoryUser => !!u));
  const inReserve = $derived(profile.user_ids.length === 0);
  const digits = (s: string) => s.replace(/\D/g, '');
  const matches = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const qd = digits(q);
    return users
      .filter(u => !isAdmin(u.role))
      .filter(u => !q || u.username.toLowerCase().includes(q) || (u.employee_name ?? '').toLowerCase().includes(q) || (qd.length >= 3 && digits(u.phone ?? '').includes(qd)))
      .sort(byRank)
      .slice(0, 60);
  });
  const targetName = $derived(target === 'reserve' ? 'Reserve Accounts' : target ? displayName(target) : '');

  async function move(withoutSignIn = false) {
    if (!target) return;
    busy = true;
    error = null;
    try {
      const to = target === 'reserve' ? null : target.id;
      const result = await api.moveProfile(profile.id, to, withoutSignIn);
      const signIn = result.signed_in ? (to === null ? ' Its sign-in is kept.' : ` Its sign-in was sent to ${result.devices} ${result.devices === 1 ? 'device' : 'devices'}.`) : ' No sign-in went along.';
      onDone(`“${profile.name}” moved to ${targetName}.${signIn}${result.note ? ' ' + result.note : ''}`);
    } catch (e) {
      const text = errorText(e);
      if (text === 'NO_SIGN_IN') noSignIn = true;
      else error = text;
    } finally {
      busy = false;
    }
  }
</script>

<Modal title="Move “{profile.name}”" wide {onClose}>
  <p class="now">
    {#if inReserve}<span class="chip">In Reserve Accounts</span>
    {:else}Now with <strong>{holders.map(u => displayName(u)).join(', ') || 'someone else'}</strong>{/if}
  </p>

  {#if noSignIn}
    <div class="warn">
      <strong>This PC can’t reach a sign-in for “{profile.name}”.</strong>
      Open the ID once on this PC (or have it sent to this PC), then move it again so the sign-in goes along.
      If you move it now, {target === 'reserve' ? 'the next agent' : targetName} will have to sign in to X.
    </div>
    {#if error}<div class="error">{error}</div>{/if}
    <div class="actions">
      <button class="btn" onclick={() => (noSignIn = false)} disabled={busy}>Back</button>
      <button class="btn primary" onclick={() => move(true)} disabled={busy}>{busy ? 'Moving…' : 'Move without sign-in'}</button>
    </div>
  {:else}
    {#if !inReserve}
      <button class="opt reserve" class:on={target === 'reserve'} onclick={() => (target = 'reserve')}>
        <Icon name="layers" size={16} /> <span class="nm">Reserve Accounts</span><span class="muted">Remove it from {holders.length === 1 ? displayName(holders[0]) : 'its agents'} and keep it here</span>
      </button>
    {/if}
    <label class="search-box"><Icon name="search" size={15} /><input placeholder="Agent ID, name or phone number" bind:value={query} /></label>
    <div class="pick">
      {#each matches as u (u.id)}
        {@const current = profile.user_ids.length === 1 && profile.user_ids[0] === u.id}
        <button class="opt" class:on={target !== 'reserve' && target?.id === u.id} disabled={current} onclick={() => (target = u)}>
          <span class="nm">{displayName(u)}</span>
          <span class="muted">{u.username}{u.phone ? ` · ${u.phone}` : ''} · {roleLabel(u.role)}{current ? ' · has it now' : ''}</span>
        </button>
      {:else}<p class="muted">No one matches.</p>{/each}
    </div>
    <p class="muted small">The ID disappears from its current agent’s panel. Its X sign-in moves with it, so nobody signs in again.</p>
    {#if error}<div class="error">{error}</div>{/if}
    <div class="actions">
      <button class="btn" onclick={onClose}>Cancel</button>
      <button class="btn primary" disabled={!target || busy} onclick={() => move()}>{busy ? 'Moving…' : target ? `Move to ${targetName}` : 'Choose where'}</button>
    </div>
  {/if}
</Modal>

<style>
  .now { margin: 0 0 12px; }
  .pick { max-height: 42vh; overflow: auto; border: 1px solid var(--line); border-radius: 10px; padding: 6px; margin-top: 10px; display: grid; gap: 2px; }
  .opt { display: flex; align-items: center; gap: 10px; width: 100%; padding: 8px 10px; border: 1px solid transparent; border-radius: 8px; background: none; color: inherit; text-align: left; cursor: pointer; font: inherit; }
  .opt:hover:not(:disabled) { background: var(--hover); }
  .opt.on { border-color: var(--accent); background: var(--hover); }
  .opt:disabled { opacity: 0.55; cursor: default; }
  .opt .nm { font-weight: 600; }
  .opt .muted { margin-left: auto; font-size: 12px; }
  .reserve { border-color: var(--line); margin-bottom: 10px; }
  .warn { border: 1px solid #d9a400; background: color-mix(in srgb, #d9a400 12%, transparent); border-radius: 10px; padding: 12px; display: grid; gap: 6px; }
  .small { font-size: 12px; margin: 10px 0 0; }
  .chip { font-size: 12px; padding: 2px 8px; border-radius: 99px; background: var(--hover); }
</style>
