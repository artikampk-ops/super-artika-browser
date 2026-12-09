<script lang="ts">
  import { untrack } from 'svelte';
  import { errorText } from './api';
  import Modal from './Modal.svelte';

  // A profile's X or Discord username and password (saved logins, super admins). X logins
  // can carry the 2FA secret too, and are kept in the central account records.
  let { title, username = '', twoFactor = false, onSubmit, onClose }: {
    title: string;
    username?: string;
    /** X: also ask for the 2FA secret. */
    twoFactor?: boolean;
    onSubmit: (username: string, password: string, totp: string) => Promise<void>;
    onClose: () => void;
  } = $props();

  let user = $state(untrack(() => username));
  let password = $state('');
  let totp = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!user.trim() || !password) return (error = 'Enter a username and password.');
    busy = true;
    error = null;
    try {
      await onSubmit(user.trim(), password, totp.trim());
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
    </div>
    {#if twoFactor}
      <div class="field">
        <label for="ld-totp">2FA secret <span class="hint">(optional)</span></label>
        <input id="ld-totp" bind:value={totp} maxlength="200" spellcheck="false" placeholder="The setup key from X’s two-factor settings" />
        <span class="hint">With it, ARTIKA enters X’s 6-digit code by itself when the account signs in.</span>
      </div>
    {/if}
    <span class="hint">{twoFactor ? 'Kept encrypted in ARTIKA’s central account records.' : 'Kept encrypted on this PC only.'} This does not change the password on X or Discord.</span>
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
