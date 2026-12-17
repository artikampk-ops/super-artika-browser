<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, type FollowReport } from './api';
  import Icon from './Icon.svelte';
  import { displayName, roleLabel } from './roles';

  // Following Calendar & History: one work day's follows (11:00 to 11:00, named after the
  // evening the 7 PM - 11 AM shift starts on), per agent with their IDs, per room and per
  // team leader. The server limits it to the viewer's team (everyone for admins).
  let { days = [] }: { days?: { day: string; count: number }[] } = $props();

  const pad = (n: number) => String(n).padStart(2, '0');
  const iso = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  /** The work day running now, in Pakistan time (UTC+5) as on the server: before 11:00 it is
   *  still yesterday's shift. A PC with a wrong time zone does not change it. */
  const currentDay = () => {
    const d = new Date(Date.now() + (5 - 11) * 3600_000);
    return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
  };
  const shiftDay = (day: string, by: number) => {
    const [y, m, d] = day.split('-').map(Number);
    return iso(new Date(y, m - 1, d + by));
  };
  const longDate = (day: string) => {
    const [y, m, d] = day.split('-').map(Number);
    return new Date(y, m - 1, d).toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
  };

  let date = $state(currentDay());
  let report = $state<FollowReport | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let room = $state('all');
  let lead = $state('all');
  let open = $state<Record<number, boolean>>({});

  const today = $derived(currentDay());
  const leadsById = $derived(new Map((report?.team_leads ?? []).map(l => [l.user_id, l])));
  const leadName = (id: number | null) => {
    const l = id == null ? null : leadsById.get(id);
    return l ? l.employee_name || l.username : '–';
  };
  const rows = $derived(
    (report?.members ?? []).filter(m => (room === 'all' || m.room === room) && (lead === 'all' || String(m.team_lead_id) === lead)),
  );
  const shownTotal = $derived(rows.reduce((n, m) => n + m.total, 0));
  const roomTotals = $derived.by(() => {
    const totals = new Map<string, number>();
    for (const m of rows) totals.set(m.room, (totals.get(m.room) ?? 0) + m.total);
    return [...totals].sort(([a], [b]) => a.localeCompare(b));
  });
  const rooms = $derived((report?.rooms ?? []).map(r => r.room));

  // The day's records as a spreadsheet file (kept for history after the daily reset).
  let saved = $state<string | null>(null);
  async function exportCsv() {
    const cell = (v: string | number) => `"${String(v).replace(/"/g, '""')}"`;
    const lines = [['Date', 'Agent Name', 'Agent Code', 'Room', 'Team Leader', 'X ID', 'Following Count', 'Last Follow (date and time)'].map(cell).join(',')];
    for (const m of rows) {
      for (const p of m.profiles) {
        const last = p.last_at ? new Date(p.last_at * 1000).toLocaleString() : '';
        lines.push([date, m.employee_name || m.username, m.username, m.room, leadName(m.team_lead_id), p.name, p.count, last].map(cell).join(','));
      }
    }
    try {
      saved = `Saved to ${await api.saveExport(`ARTIKA following ${date}.csv`, lines.join('\r\n'))}`;
    } catch (e) {
      saved = errorText(e);
    }
  }

  async function load() {
    const asked = date;
    loading = true;
    try {
      const r = await api.followReport(asked);
      if (asked !== date) return;
      report = r;
      error = null;
      if (room !== 'all' && !r.rooms.some(x => x.room === room)) room = 'all';
      if (lead !== 'all' && !r.team_leads.some(l => String(l.user_id) === lead)) lead = 'all';
    } catch (e) {
      if (asked === date) error = errorText(e);
    } finally {
      if (asked === date) loading = false;
    }
  }

  function choose(day: string) {
    if (!day || day > today) return;
    date = day;
    open = {};
    void load();
  }

  onMount(() => {
    void load();
    // The running day keeps counting: refresh it; past days don't change.
    const timer = setInterval(() => date === currentDay() && load(), 20_000);
    return () => clearInterval(timer);
  });
</script>

<div class="report">
  <div class="bar-row">
    <div class="pick">
      <button class="btn small" onclick={() => choose(shiftDay(date, -1))} aria-label="Previous day"><Icon name="back" size={14} /></button>
      <input type="date" value={date} max={today} onchange={e => choose((e.currentTarget as HTMLInputElement).value)} aria-label="Report date" />
      <button class="btn small" onclick={() => choose(shiftDay(date, 1))} disabled={date >= today} aria-label="Next day"><Icon name="forward" size={14} /></button>
      {#if date !== today}<button class="btn small" onclick={() => choose(today)}>Today</button>{/if}
      <button class="btn small" disabled={!rows.length} onclick={exportCsv} title="Save this day's records (agent, code, room, team leader, X ID, count, date and time) to Downloads"><Icon name="download" size={14} /> Download CSV</button>
      {#if saved}<span class="muted small">{saved}</span>{/if}
    </div>
    <label class="filter">Room
      <select bind:value={room}>
        <option value="all">All rooms</option>
        {#each rooms as r (r)}<option value={r}>{r || 'No room'}</option>{/each}
      </select>
    </label>
    {#if (report?.team_leads.length ?? 0) > 1}
      <label class="filter">Team Leader
        <select bind:value={lead}>
          <option value="all">All team leaders</option>
          {#each report?.team_leads ?? [] as l (l.user_id)}<option value={String(l.user_id)}>{l.employee_name || l.username}</option>{/each}
        </select>
      </label>
    {/if}
  </div>

  <p class="muted when">{longDate(date)} · 11:00 AM to 11:00 AM next day{date === today ? ' · running now' : ''}{#if loading} · loading…{/if}</p>

  {#if days.length}
    <div class="days" aria-label="Follows per work day, last 14">
      {#each days as d (d.day)}
        <button class="day" class:on={d.day === date} onclick={() => choose(d.day)} title="{longDate(d.day)}: {d.count}">
          <span class="n">{d.count}</span>
          <span class="col" style:height="{Math.round((d.count / Math.max(1, ...days.map(x => x.count))) * 100)}%"></span>
          <span class="lbl">{d.day.slice(8)}</span>
        </button>
      {/each}
    </div>
  {/if}

  {#if error}<div class="error">{error}</div>{/if}

  <div class="table-wrap">
    <table>
      <thead><tr><th></th><th>Agent Name</th><th>Agent Code</th><th>Room</th><th>Team Leader</th><th class="num">Following</th></tr></thead>
      <tbody>
        {#each rows as m (m.user_id)}
          <tr class:open={open[m.user_id]}>
            <td class="tw">
              {#if m.profiles.length}
                <button class="twist" class:on={open[m.user_id]} onclick={() => (open[m.user_id] = !open[m.user_id])} aria-expanded={!!open[m.user_id]} aria-label="IDs used by {m.username}"><Icon name="chevron" size={13} /></button>
              {/if}
            </td>
            <td>{displayName({ username: m.username, employee_name: m.employee_name })}{#if m.role !== 'employee'} <span class="badge {m.role}">{roleLabel(m.role)}</span>{/if}</td>
            <td class="code">{m.username}</td>
            <td>{m.room || '–'}</td>
            <td>{leadName(m.team_lead_id)}</td>
            <td class="num strong">{m.total}</td>
          </tr>
          {#if open[m.user_id]}
            {#each m.profiles as p (p.profile_id ?? p.name)}
              <tr class="sub"><td></td><td colspan="4"><Icon name="x" size={12} /> {p.name}</td><td class="num">{p.count}</td></tr>
            {/each}
          {/if}
        {:else}
          <tr><td colspan="6" class="muted">{report ? 'No one in this selection.' : 'Loading…'}</td></tr>
        {/each}
      </tbody>
      {#if rows.length}
        <tfoot>
          {#each roomTotals as [r, t] (r)}
            <tr class="room-total"><td></td><td colspan="4">Room {r || '(no room)'} total</td><td class="num">{t}</td></tr>
          {/each}
          <tr class="grand"><td></td><td colspan="4">Total following</td><td class="num">{shownTotal}</td></tr>
        </tfoot>
      {/if}
    </table>
  </div>
</div>

<style>
  .report { display: grid; gap: 12px; }
  .bar-row { display: flex; flex-wrap: wrap; align-items: end; gap: 12px; }
  .pick { display: flex; align-items: center; gap: 6px; }
  .pick input { padding: 6px 8px; border: 1px solid var(--line); border-radius: 8px; background: var(--card); color: var(--text); }
  .filter { display: grid; gap: 4px; font-size: 12px; font-weight: 600; color: var(--muted); }
  .filter select { padding: 6px 8px; border: 1px solid var(--line); border-radius: 8px; background: var(--card); color: var(--text); min-width: 170px; }
  .when { margin: 0; font-size: 13px; }
  .days { display: grid; grid-template-columns: repeat(14, 1fr); gap: 6px; height: 120px; padding: 10px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  .day { display: grid; grid-template-rows: auto 1fr auto; justify-items: center; gap: 3px; min-width: 0; border: 0; background: none; padding: 2px; border-radius: 6px; cursor: pointer; }
  .day:hover, .day.on { background: var(--accent-soft); }
  .n { font-size: 11px; font-weight: 700; color: var(--muted); }
  .col { align-self: end; width: 70%; min-height: 2px; border-radius: 4px 4px 0 0; background: var(--accent); }
  .lbl { font-size: 10px; color: var(--muted); }
  .table-wrap { overflow: auto; border: 1px solid var(--line); border-radius: var(--radius); background: var(--card); }
  table { width: 100%; border-collapse: collapse; font-size: 13px; }
  th { text-align: left; font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--muted); background: var(--chrome); padding: 10px 12px; white-space: nowrap; }
  td { padding: 8px 12px; border-top: 1px solid var(--line); vertical-align: middle; }
  .num { text-align: right; font-variant-numeric: tabular-nums; }
  .strong { font-weight: 700; }
  .code { font-family: ui-monospace, monospace; font-size: 12px; }
  .tw { width: 28px; padding-right: 0; }
  .twist { width: 22px; height: 22px; display: grid; place-items: center; border: 0; background: none; color: var(--muted); border-radius: 6px; transition: transform 0.12s; }
  .twist.on { transform: rotate(90deg); }
  .twist:hover { background: var(--hover); }
  tr.sub td { background: var(--side); font-size: 12px; color: var(--muted); border-top-style: dashed; }
  tfoot td { font-weight: 700; background: var(--chrome); }
  tr.grand td { color: var(--accent); font-size: 14px; }
  .badge { display: inline-block; padding: 1px 8px; border-radius: 999px; font-size: 10px; font-weight: 700; background: var(--accent-soft); color: var(--accent); }
</style>
