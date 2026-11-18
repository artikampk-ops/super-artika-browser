<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';

  // A dialog in the shell. Pages are hidden while the People and Profiles screens are
  // shown, so nothing covers it.
  let { title, onClose, children, wide = false }: { title: string; onClose: () => void; children: Snippet; wide?: boolean } = $props();

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Escape') onClose();
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="backdrop" role="presentation" onmousedown={e => e.target === e.currentTarget && onClose()}>
  <div class="dialog" class:wide role="dialog" aria-modal="true" aria-label={title}>
    <header>
      <h3>{title}</h3>
      <button class="icon-btn" onclick={onClose} aria-label="Close"><Icon name="close" /></button>
    </header>
    {@render children()}
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; z-index: 50; display: grid; place-items: center; padding: 24px; background: rgba(16, 16, 20, 0.42); }
  .dialog { width: min(440px, 100%); max-height: calc(100vh - 48px); overflow: auto; display: grid; gap: 16px; padding: 20px 22px 22px; border-radius: 16px; background: var(--card); border: 1px solid var(--line); box-shadow: 0 30px 80px -30px rgba(0, 0, 0, 0.45); }
  .dialog.wide { width: min(560px, 100%); }
  header { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
  h3 { font-size: 17px; }
</style>
