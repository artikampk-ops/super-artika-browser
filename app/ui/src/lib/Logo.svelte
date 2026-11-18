<script lang="ts">
  let { height = 28 }: { height?: number } = $props();
</script>

<span class="logo" style:height="{height}px">
  <img class="light" src="/artika-logo-light.png" alt="ARTIKA" style:height="{height}px" />
  <img class="dark" src="/artika-logo-dark.png" alt="ARTIKA" style:height="{height}px" />
</span>

<style>
  .logo { display: inline-flex; align-items: center; }
  img { width: auto; display: block; }
  .dark { display: none; }
  :global([data-theme='dark']) .light { display: none; }
  :global([data-theme='dark']) .dark { display: block; }
</style>
