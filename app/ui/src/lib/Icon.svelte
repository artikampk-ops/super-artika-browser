<script lang="ts">
  // A small stroke icon set (24 × 24 grid).
  let { name, size = 18 }: { name: string; size?: number } = $props();
  const paths: Record<string, string> = {
    home: 'M3 11.5 12 4l9 7.5M5.5 9.5V20h13V9.5',
    back: 'M15 18l-6-6 6-6',
    forward: 'M9 6l6 6-6 6',
    reload: 'M20 11a8 8 0 1 0-2.3 5.6M20 5v6h-6',
    logout: 'M15 4h3a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-3M10 16l-4-4 4-4M6 12h10',
    sun: 'M12 4V2M12 22v-2M4 12H2M22 12h-2M5.6 5.6 4.2 4.2M19.8 19.8l-1.4-1.4M5.6 18.4l-1.4 1.4M19.8 4.2l-1.4 1.4M12 16a4 4 0 1 0 0-8 4 4 0 0 0 0 8z',
    moon: 'M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z',
    eye: 'M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z',
    eyeOff: 'M3 3l18 18M10.6 5.1A10 10 0 0 1 12 5c6.5 0 10 7 10 7a17 17 0 0 1-3.2 4.2M6.6 6.6C3.9 8.4 2 12 2 12s3.5 7 10 7a9.6 9.6 0 0 0 5.4-1.6M9.9 9.9a3 3 0 0 0 4.2 4.2',
    x: 'M4 4l16 16M20 4 4 20',
    discord: 'M8 7.5a14 14 0 0 1 8 0M7 16.5a14 14 0 0 0 10 0M6.5 6.5C5 8.5 4 11.5 4 15c1.5 1.5 3.5 2.5 5 3l1-2M17.5 6.5c1.5 2 2.5 5 2.5 8.5-1.5 1.5-3.5 2.5-5 3l-1-2M9.5 12.5h.01M14.5 12.5h.01',
    search: 'M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM20 20l-4-4',
  };
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  <path d={paths[name] ?? ''} />
</svg>
