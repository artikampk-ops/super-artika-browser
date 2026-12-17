<script lang="ts">
  // A small stroke icon set (24 × 24 grid).
  let { name, size = 18 }: { name: string; size?: number } = $props();
  const paths: Record<string, string> = {
    home: 'M3 11.5 12 4l9 7.5M5.5 9.5V20h13V9.5',
    back: 'M15 18l-6-6 6-6',
    menu: 'M4 6h16M4 12h16M4 18h16',
    pin: 'M9 4h6l-1 6 3 3H7l3-3-1-6zM12 13v7',
    chat: 'M21 12a8 8 0 0 1-11.6 7.1L4 20.5l1.4-4.9A8 8 0 1 1 21 12z',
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
    users: 'M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM2 21v-1a6 6 0 0 1 6-6h2a6 6 0 0 1 6 6v1M16 3.5a4 4 0 0 1 0 7.5M22 21v-1a6 6 0 0 0-4-5.6',
    layers: 'M12 3 2 8l10 5 10-5-10-5zM2 13l10 5 10-5M2 18l10 5 10-5',
    plus: 'M12 5v14M5 12h14',
    minus: 'M5 12h14',
    edit: 'M4 20h4L19 9a2.8 2.8 0 0 0-4-4L4 16v4zM13.5 6.5l4 4',
    trash: 'M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3',
    lock: 'M6 11h12v10H6zM8.5 11V7.5a3.5 3.5 0 0 1 7 0V11',
    unlock: 'M6 11h12v10H6zM8.5 11V7.5a3.5 3.5 0 0 1 6.8-1.2',
    key: 'M15 9a4 4 0 1 0-3.5 4L4 20.5V22h3v-2h2v-2h2l1.5-1.5M16 8h.01',
    close: 'M6 6l12 12M18 6 6 18',
    chevron: 'M9 6l6 6-6 6',
    open: 'M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5',
    bell: 'M6 16V11a6 6 0 1 1 12 0v5l2 2H4l2-2zM10 20a2 2 0 0 0 4 0',
    check: 'M5 12.5 10 17l9-10',
    send: 'M21 3 10 14M21 3l-7 18-4-7-7-4 18-7z',
    download: 'M12 3v12M7 10l5 5 5-5M4 21h16',
    image: 'M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4M15 9h.01',
    restore: 'M3 12a9 9 0 1 0 3-6.7M3 4v5h5',
    zap: 'M13 2 4 14h7l-1 8 9-12h-7l1-8z',
  };
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  <path d={paths[name] ?? ''} />
</svg>
