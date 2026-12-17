<script lang="ts">
  import { onMount } from 'svelte';
  import { api, pageKey, type IndexEntry, type InboxView, type Notice } from './api';
  import Icon from './Icon.svelte';
  import { NOTICE_TYPE_LABEL, noticeType, passesNoticeFilter, type NoticeFilter } from './noticeFilter';

  // Notifications from all profiles, shown as a screen of its own (pages are drawn above
  // the shell): X and Discord apart, each with its own unread count. Team leaders, sales
  // heads and admins also get their team's IDs here and choose what they see and what
  // pops up: their own IDs only, all rooms, one agent or one ID; Sale Heads and admins
  // also one room or one team leader's agents.
  let { inbox, profileName, onOpen, onBack, me, manager, wide, platform = $bindable(), filter = $bindable() }: {
    inbox: InboxView;
    profileName: (n: Notice) => string;
    onOpen: (n: Notice) => void;
    onBack: () => void;
    me: number;
    manager: boolean;
    /** Sale Head or admin: room and team leader filters too. */
    wide: boolean;
    platform: 'x' | 'discord';
    filter: NoticeFilter;
  } = $props();

  const passing = $derived(inbox.items.filter(n => passesNoticeFilter(n, filter, me)));
  const shown = $derived(passing.filter(n => (platform === 'x' ? n.kind === 'x' : n.kind !== 'x')));
  const unread = $derived(shown.filter(n => !n.read).length);
  const unreadOf = (p: 'x' | 'discord') => passing.filter(n => !n.read && (p === 'x' ? n.kind === 'x' : n.kind !== 'x')).length;

  // Choices for the room / team leader / agent filters, from the team's notifications.
  const team = $derived(inbox.items.filter(n => n.team));
  const rooms = $derived([...new Set(team.map(n => n.room).filter(Boolean))].sort());
  const leads = $derived(
    [...new Map(team.filter(n => n.team_lead_id !== null).map(n => [n.team_lead_id as number, { id: n.team_lead_id as number, name: n.team_lead || `Team Leader ${n.team_lead_id}` }])).values()].sort((a, b) => a.name.localeCompare(b.name)),
  );
  const persons = $derived(
    [...new Map(team.map(n => [n.owner, { id: n.owner, name: `${n.owner_name || 'Agent'}${n.room ? ` · ${n.room}` : ''}` }])).values()].sort((a, b) => a.name.localeCompare(b.name)),
  );

  // IDs for "Specific ID": own and the team's, as the ID search knows them.
  let ids = $state<IndexEntry[]>([]);
  const pickable = $derived(ids.filter(e => (e.kind === 'x' ? filter.x : filter.discord)));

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

  /** Marks read only the notifications shown now. */
  function readShown() {
    for (const n of shown) if (!n.read) void api.inboxRead(n.id);
  }

  onMount(() => {
    if (manager) void api.searchIndex().then(list => (ids = list)).catch(() => {});
  });
</script>

<section class="inbox">
  <header>
    <button class="btn small" onclick={onBack} title="Back to where you were"><Icon name="back" size={15} /> Back</button>
    <div>
      <h2>Notifications</h2>
      <p class="muted">{unread ? `${unread} unread` : 'All caught up'} · {platform === 'x' ? 'X' : 'Discord'} · {manager ? ({ mine: 'my IDs only', all: 'all rooms', id: 'one ID', room: 'one room', lead: 'one team leader', person: 'one agent' })[filter.mode] : 'from every profile'}</p>
    </div>
    <div class="tools">
      <button class="btn small" disabled={!unread} onclick={readShown}><Icon name="check" size={15} /> Mark all read</button>
      <button class="btn small" disabled={!inbox.items.length} onclick={() => api.inboxClear()}><Icon name="trash" size={15} /> Clear</button>
    </div>
  </header>

  <div class="seg platforms" role="tablist" aria-label="X or Discord">
    <button role="tab" class="x" class:on={platform === 'x'} aria-selected={platform === 'x'} onclick={() => (platform = 'x')}><Icon name="x" size={13} /> X notifications{#if unreadOf('x')}<span class="count">{unreadOf('x')}</span>{/if}</button>
    <button role="tab" class="discord" class:on={platform === 'discord'} aria-selected={platform === 'discord'} onclick={() => (platform = 'discord')}><Icon name="discord" size={13} /> Discord notifications{#if unreadOf('discord')}<span class="count">{unreadOf('discord')}</span>{/if}</button>
  </div>

  <div class="filters" aria-label="Which notifications to show and pop up">
    {#if manager}
      <div class="seg" role="group" aria-label="Whose IDs">
        <button class:on={filter.mode === 'mine'} onclick={() => (filter = { ...filter, mode: 'mine' })}>My IDs only</button>
        <button class:on={filter.mode === 'all'} onclick={() => (filter = { ...filter, mode: 'all' })}>All rooms</button>
        {#if wide}
          <button class:on={filter.mode === 'room'} onclick={() => (filter = { ...filter, mode: 'room' })}>Room</button>
          <button class:on={filter.mode === 'lead'} onclick={() => (filter = { ...filter, mode: 'lead' })}>Team Leader</button>
        {/if}
        <button class:on={filter.mode === 'person'} onclick={() => (filter = { ...filter, mode: 'person' })}>Agent</button>
        <button class:on={filter.mode === 'id'} onclick={() => (filter = { ...filter, mode: 'id' })}>Specific ID</button>
      </div>
      {#if filter.mode === 'id'}
        <select aria-label="ID" value={filter.id} onchange={e => (filter = { ...filter, id: e.currentTarget.value })}>
          <option value="">Choose an ID…</option>
          {#each pickable as e (pageKey(e.owner, e.kind, e.profile))}
            <option value={pageKey(e.owner, e.kind, e.profile)}>{e.kind === 'x' ? 'X' : 'Discord'} · {e.name}{e.owner === me ? '' : ` · ${e.owner_name || e.owner_username}`}</option>
          {/each}
        </select>
      {:else if filter.mode === 'room'}
        <select aria-label="Room" value={filter.room} onchange={e => (filter = { ...filter, room: e.currentTarget.value })}>
          <option value="">Choose a room…</option>
          {#each rooms as r (r)}<option value={r}>{r}</option>{/each}
        </select>
      {:else if filter.mode === 'lead'}
        <select aria-label="Team Leader" value={filter.lead ?? ''} onchange={e => (filter = { ...filter, lead: e.currentTarget.value ? Number(e.currentTarget.value) : null })}>
          <option value="">Choose a Team Leader…</option>
          {#each leads as l (l.id)}<option value={l.id}>{l.name}</option>{/each}
        </select>
      {:else if filter.mode === 'person'}
        <select aria-label="Agent" value={filter.person ?? ''} onchange={e => (filter = { ...filter, person: e.currentTarget.value ? Number(e.currentTarget.value) : null })}>
          <option value="">Choose an agent…</option>
          {#each persons as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
        </select>
      {/if}
    {/if}
    <div class="seg" role="group" aria-label="Pop-ups">
      <button class:on={filter.x} title="Show X notifications and pop-ups" onclick={() => (filter = { ...filter, x: !filter.x })}><Icon name="x" size={13} /> X pop-ups</button>
      <button class:on={filter.discord} title="Show Discord notifications and pop-ups" onclick={() => (filter = { ...filter, discord: !filter.discord })}><Icon name="discord" size={13} /> Discord pop-ups</button>
    </div>
    <div class="seg" role="group" aria-label="Types">
      <button class:on={filter.message} onclick={() => (filter = { ...filter, message: !filter.message })}>Messages</button>
      <button class:on={filter.follow} onclick={() => (filter = { ...filter, follow: !filter.follow })}>Follows</button>
      <button class:on={filter.other} onclick={() => (filter = { ...filter, other: !filter.other })}>Other</button>
    </div>
  </div>

  {#if shown.length === 0}
    <div class="empty">
      <Icon name="bell" size={34} />
      <p class="muted">
        {#if inbox.items.length}Nothing matches this choice.
        {:else}Nothing yet. New X and Discord notifications appear here, also from profiles that aren’t open{manager ? ', and from your team’s IDs' : ''}.{/if}
      </p>
    </div>
  {:else}
    <ul>
      {#each shown as n (n.id)}
        <li class:unread={!n.read}>
          <button class="main" onclick={() => open(n)}>
            <span class="dot {n.kind}"><Icon name={n.kind === 'x' ? 'x' : 'discord'} size={12} /></span>
            <span class="text">
              <span class="top"><span class="type {noticeType(n)}">{NOTICE_TYPE_LABEL[noticeType(n)]}</span><strong>{profileName(n)}</strong>{#if n.team}<span class="chip">{n.room || 'Team'}</span>{/if}<span class="muted">{ago(n.at)}</span></span>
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
  .filters { display: flex; gap: 10px; flex-wrap: wrap; align-items: center; }
  .platforms { align-self: start; }
  .platforms button { padding: 9px 16px; font-size: 14px; }
  .platforms button.x.on { background: #111; color: #fff; }
  .platforms button.discord.on { background: #5865f2; color: #fff; }
  .count { margin-left: 6px; min-width: 18px; padding: 0 6px; border-radius: 99px; background: #e5484d; color: #fff; font-size: 11px; font-weight: 700; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: 10px; overflow: hidden; }
  .seg button { border: 0; background: var(--card); color: var(--muted); padding: 7px 12px; font-size: 13px; display: inline-flex; gap: 6px; align-items: center; cursor: pointer; }
  .seg button + button { border-left: 1px solid var(--line-2); }
  .seg button.on { background: var(--accent-soft); color: var(--accent); font-weight: 600; }
  .filters select { height: 34px; border-radius: 10px; border: 1px solid var(--line-2); background: var(--field); color: var(--text); padding: 0 10px; max-width: 360px; }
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
  .type { font-size: 11px; font-weight: 700; padding: 1px 7px; border-radius: 99px; background: var(--accent-soft); color: var(--accent); }
  .type.message { background: #e6f4ea; color: #137333; }
  .type.follow { background: #e8f0fe; color: #1a56c4; }
  .body { font-size: 13px; overflow: hidden; text-overflow: ellipsis; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; }
</style>
