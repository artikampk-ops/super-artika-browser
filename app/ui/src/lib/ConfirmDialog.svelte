<script lang="ts">
  import { errorText } from './api';
  import Modal from './Modal.svelte';

  let { title, text, confirmLabel, danger = true, onConfirm, onClose }: {
    title: string;
    text: string;
    confirmLabel: string;
    danger?: boolean;
    onConfirm: () => Promise<void>;
    onClose: () => void;
  } = $props();

  let busy = $state(false);
  let error = $state<string | null>(null);

  async function go() {
    busy = true;
    error = null;
    try {
      await onConfirm();
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<Modal {title} {onClose}>
  <p class="text">{text}</p>
  {#if error}<div class="error" role="alert">{error}</div>{/if}
  <div class="actions">
    <button class="btn" onclick={onClose}>Cancel</button>
    <button class="btn {danger ? 'danger solid' : 'primary'}" disabled={busy} onclick={go}>{busy ? 'Working…' : confirmLabel}</button>
  </div>
</Modal>

<style>
  .text { margin: 0; color: var(--muted); }
</style>
