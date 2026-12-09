<script lang="ts">
  import { untrack } from 'svelte';
  import { api, errorText, type DirectoryUser, type User } from './api';
  import Modal from './Modal.svelte';
  import { creatableRoles, displayName, isAdmin, parentChoices, roleLabel } from './roles';

  // Create a person, or edit one (name, username, role, manager). Same rules as 1.3.14's
  // User Management; the server checks them again.
  let { actor, people, editing = null, onDone, onClose }: {
    actor: User;
    people: DirectoryUser[];
    editing?: DirectoryUser | null;
    onDone: (message: string, id?: number | null) => void;
    onClose: () => void;
  } = $props();

  // The form starts from the person being edited; later prop changes don't reset it.
  const start = untrack(() => ({
    username: editing?.username ?? '',
    employeeName: editing?.employee_name ?? '',
    role: editing?.application_role && editing.application_role !== editing.role ? editing.application_role : (editing?.role ?? 'employee'),
    parentId: editing ? (editing.parent_id ?? null) : null,
    phone: editing?.phone ?? '',
  }));
  let username = $state(start.username);
  let employeeName = $state(start.employeeName);
  let password = $state('');
  let role = $state(start.role);
  let parentId = $state<number | null>(start.parentId);
  // Admins only: Reserve Accounts finds agents by it.
  let phone = $state(start.phone);
  const askPhone = $derived(isAdmin(actor.role));
  let busy = $state(false);
  let error = $state<string | null>(null);

  const roles = $derived.by(() => {
    const list = creatableRoles(actor.role, username);
    return list.includes(role) ? list : [role, ...list];
  });
  const parents = $derived(parentChoices(role, people, editing));

  // Keep "Reports to" valid when the role changes; default to the actor when allowed.
  $effect(() => {
    if (parentId !== null && parents.some(p => p.id === parentId)) return;
    parentId = (parents.find(p => p.id === actor.id) ?? parents[0])?.id ?? null;
  });

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    error = null;
    if (username.trim().length < 3) return (error = 'Username must be at least 3 characters.');
    if (!editing && password.length < 8) return (error = 'Password must be at least 8 characters.');
    busy = true;
    try {
      if (editing) {
        await api.userAction({ action: 'update-user', user_id: editing.id, username: username.trim(), employee_name: employeeName.trim(), role, parent_id: parentId, ...(askPhone ? { phone: phone.trim() } : {}) });
        onDone(`${displayName({ username: username.trim(), employee_name: employeeName })} was updated.`, editing.id);
      } else {
        const result = await api.userAction({ action: 'create-user', username: username.trim(), employee_name: employeeName.trim(), password, role, parent_id: parentId, ...(askPhone ? { phone: phone.trim() } : {}) });
        onDone(`${displayName({ username: username.trim(), employee_name: employeeName })} was added.`, result.id);
      }
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title={editing ? `Edit ${displayName(editing)}` : 'Add a person'} {onClose}>
  <form class="form" onsubmit={submit} autocomplete="off">
    <div class="field">
      <label for="pf-username">Username</label>
      <input id="pf-username" bind:value={username} spellcheck="false" placeholder="e.g. ST-02SE003" required minlength="3" maxlength="128" />
    </div>
    <div class="field">
      <label for="pf-name">Employee name</label>
      <input id="pf-name" bind:value={employeeName} maxlength="200" />
    </div>
    {#if askPhone}
      <div class="field">
        <label for="pf-phone">Phone number <span class="hint">(optional)</span></label>
        <input id="pf-phone" type="tel" bind:value={phone} maxlength="32" placeholder="e.g. +92 300 1234567" />
      </div>
    {/if}
    {#if !editing}
      <div class="field">
        <label for="pf-password">Password</label>
        <input id="pf-password" type="password" bind:value={password} autocomplete="new-password" required minlength="8" />
        <span class="hint">At least 8 characters. Share it with the person privately.</span>
      </div>
    {/if}
    <div class="field">
      <label for="pf-role">Role</label>
      <select id="pf-role" bind:value={role}>
        {#each roles as r (r)}<option value={r}>{roleLabel(r)}</option>{/each}
      </select>
    </div>
    <div class="field">
      <label for="pf-parent">Reports to</label>
      <select id="pf-parent" bind:value={parentId}>
        {#if parents.length === 0}<option value={null}>Nobody available</option>{/if}
        {#each parents as p (p.id)}<option value={p.id}>{displayName(p)} · {roleLabel(p.role)}{p.id === actor.id ? ' (you)' : ''}</option>{/each}
      </select>
    </div>
    {#if error}<div class="error" role="alert">{error}</div>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy}>{busy ? 'Saving…' : editing ? 'Save changes' : 'Add person'}</button>
    </div>
  </form>
</Modal>

<style>
  .form { display: grid; gap: 14px; }
</style>
