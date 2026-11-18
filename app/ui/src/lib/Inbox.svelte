<script lang="ts">
  import { api, type InboxView, type Notice } from './api';
  import Icon from './Icon.svelte';

  // Notifications from all profiles (1.3.14's bell). Shown as a screen of its own, since
  // pages are drawn above the shell.
  let { inbox, profileName, onOpen }: {
    inbox: InboxView;
    profileName: (n: Notice) => string;
    onOpen: (n: Notice) => void;
  } = $props();

  const unread = $derived(inbox.items.filter(n => !n.read).length);

  function ago(at: number) {
    const s = Math.max(0, Math.round((Date.now() - at) / 1000));
    if (s < 60) return 'just now';
    if (s < 3600) return `${Math.floor(s / 60)} min ago`;
    if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
    return new Date(at).toLocaleDateString();
  }

  function open(n: Notice) {
    void api.inboxRead(n.id);
    onOpen(n);
  }
</script>

<section class="inbox">
  <header>
    <div>
      <h2>Notifications</h2>
      <p class="muted">{unread ? `${unread} unread` : 'All caught up'} · from every profile</p>
    </div>
    <div class="tools">
      <button class="btn small" disabled={!unread} onclick={() => api.inboxRead()}><Icon name="check" size={15} /> Mark all read</button>
      <button class="btn small" disabled={!inbox.items.length} onclick={() => api.inboxClear()}><Icon name="trash" size={15} /> Clear</button>
    </div>
  </header>

  {#if inbox.items.length === 0}
    <div class="empty">
      <Icon name="bell" size={34} />
      <p class="muted">Nothing yet. New X and Discord notifications appear here, also from profiles that aren’t open.</p>
    </div>
  {:else}
    <ul>
      {#each inbox.items as n (n.id)}
        <li class:unread={!n.read}>
          <button class="main" onclick={() => open(n)}>
            <span class="dot {n.kind}"><Icon name={n.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
            <span class="text">
              <span class="top"><strong>{profileName(n)}</strong><span class="muted">{ago(n.at)}</span></span>
              <span class="title">{n.title}</span>
              {#if n.body}<span class="muted body">{n.body}</span>{/if}
            </span>
          </button>
          <button class="icon-btn" onclick={() => api.inboxDismiss(n.id)} aria-label="Dismiss" title="Dismiss"><Icon name="close" size={14} /></button>
        </li>
      {/each}
    </ul>
  {/if}
</section>

<style>
  .inbox { height: 100%; overflow: auto; padding: 26px 30px; display: grid; align-content: start; gap: 16px; }
  header { display: flex; align-items: end; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
  header h2 { font-size: 22px; }
  header p { margin: 4px 0 0; }
  .tools { display: flex; gap: 8px; }
  .empty { margin-top: 10vh; display: grid; justify-items: center; gap: 10px; text-align: center; color: var(--muted); }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; max-width: 760px; }
  li { display: flex; align-items: center; gap: 6px; padding-right: 8px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  li.unread { border-color: var(--accent-line); box-shadow: inset 3px 0 0 var(--accent); }
  .main { flex: 1; min-width: 0; display: flex; align-items: start; gap: 12px; padding: 12px 6px 12px 14px; border: 0; background: none; text-align: left; color: var(--text); }
  .dot { flex: none; width: 26px; height: 26px; border-radius: 7px; display: grid; place-items: center; color: #fff; }
  .dot.x { background: #111; }
  .dot.discord { background: #5865f2; }
  .text { display: grid; gap: 2px; min-width: 0; }
  .top { display: flex; gap: 10px; align-items: baseline; font-size: 12px; }
  .title { font-weight: 600; }
  .body { font-size: 13px; overflow: hidden; text-overflow: ellipsis; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; }
</style>
