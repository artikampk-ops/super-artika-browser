<script lang="ts">
  import { untrack } from 'svelte';
  import { errorText } from './api';
  import Modal from './Modal.svelte';

  // A profile's X or Discord username and password (saved logins, super admins).
  let { title, username = '', onSubmit, onClose }: {
    title: string;
    username?: string;
    onSubmit: (username: string, password: string) => Promise<void>;
    onClose: () => void;
  } = $props();

  let user = $state(untrack(() => username));
  let password = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!user.trim() || !password) return (error = 'Enter a username and password.');
    busy = true;
    error = null;
    try {
      await onSubmit(user.trim(), password);
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<Modal {title} {onClose}>
  <form class="form" onsubmit={submit} autocomplete="off">
    <div class="field">
      <label for="ld-user">Username, email or phone</label>
      <!-- svelte-ignore a11y_autofocus -->
      <input id="ld-user" bind:value={user} maxlength="512" autofocus spellcheck="false" />
    </div>
    <div class="field">
      <label for="ld-pass">Password</label>
      <input id="ld-pass" type="password" bind:value={password} maxlength="4096" autocomplete="new-password" />
      <span class="hint">Kept encrypted on this PC only. This does not change the password on X or Discord.</span>
    </div>
    {#if error}<div class="error" role="alert">{error}</div>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy}>{busy ? 'Saving…' : 'Save login'}</button>
    </div>
  </form>
</Modal>

<style>
  .form { display: grid; gap: 14px; }
</style>
