<script lang="ts">
  import Icon from './Icon.svelte';
  let theme = $state(document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light');
  function toggle() {
    theme = theme === 'dark' ? 'light' : 'dark';
    document.documentElement.dataset.theme = theme;
    try {
      localStorage.setItem('artika-theme', theme);
    } catch {
      /* storage unavailable */
    }
  }
</script>

<button class="icon-btn" onclick={toggle} title={theme === 'dark' ? 'Switch to light' : 'Switch to dark'} aria-label="Switch theme">
  <Icon name={theme === 'dark' ? 'sun' : 'moon'} />
</button>
