<script lang="ts">
  import { untrack } from 'svelte';
  import { errorText } from './api';
  import Modal from './Modal.svelte';

  // One text field (a profile or Discord name, a new password) and a save button.
  let { title, label, value = '', type = 'text', min = 1, max = 200, hint = '', submitLabel = 'Save', onSubmit, onClose }: {
    title: string;
    label: string;
    value?: string;
    type?: 'text' | 'password';
    min?: number;
    max?: number;
    hint?: string;
    submitLabel?: string;
    onSubmit: (value: string) => Promise<void>;
    onClose: () => void;
  } = $props();

  let text = $state(untrack(() => value));
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    const v = type === 'password' ? text : text.trim();
    if (v.length < min || v.length > max) return (error = `Enter ${min} to ${max} characters.`);
    busy = true;
    error = null;
    try {
      await onSubmit(v);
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
      <label for="td-input">{label}</label>
      <!-- svelte-ignore a11y_autofocus -->
      <input id="td-input" {type} bind:value={text} maxlength={max} autofocus autocomplete={type === 'password' ? 'new-password' : 'off'} />
      {#if hint}<span class="hint">{hint}</span>{/if}
    </div>
    {#if error}<div class="error" role="alert">{error}</div>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy}>{busy ? 'Saving…' : submitLabel}</button>
    </div>
  </form>
</Modal>

<style>
  .form { display: grid; gap: 14px; }
</style>
