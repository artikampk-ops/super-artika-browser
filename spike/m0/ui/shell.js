const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = id => document.getElementById(id);
const log = [];
let active = null;

function addLog(line) {
  log.unshift(`${new Date().toLocaleTimeString()}  ${line}`);
  if (log.length > 500) log.pop();
  $('last').textContent = line;
  if (!$('logPanel').hidden) $('logText').textContent = log.join('\n');
}

async function call(cmd, args) {
  try { return await invoke(cmd, args); }
  catch (error) { addLog(`ERROR ${cmd}: ${error}`); return null; }
}

async function renderProfiles() {
  const list = await call('profiles');
  if (!list) return;
  const box = $('profiles');
  box.replaceChildren();
  for (const p of list) {
    const b = document.createElement('button');
    b.className = `profile ${p.state}${p.active ? ' active' : ''}${p.cached_cookies ? ' cached' : ''}`;
    b.textContent = p.label;
    b.title = `${p.key}: ${p.state}`;
    b.onclick = async () => { await call('open_profile', { key: p.key }); renderProfiles(); };
    box.append(b);
    if (p.active) active = p.key;
  }
  if (!list.some(p => p.active)) active = null;
}

$('budget').onchange = async e => { await call('set_budget', { budget: Number(e.target.value) }); renderProfiles(); };
$('ua').onchange = async e => { await call('set_ua_mode', { mode: e.target.value }); addLog(`user agent → ${e.target.value} (pages suspended)`); renderProfiles(); };
$('go').onsubmit = e => { e.preventDefault(); call('navigate_active', { url: $('address').value.trim() }); };
$('reload').onclick = () => call('reload_active');
$('cookies').onclick = async () => { const r = await call('cookie_probe'); if (r) addLog(`cookies ${JSON.stringify(r)}`); };
$('badge').onclick = async () => {
  if (!active) return addLog('open an X profile first');
  const r = await call('badge_probe', { key: active });
  if (r) addLog(`unread ${active} ${JSON.stringify(r)}`);
};
$('suspend').onclick = async () => { if (active) await call('suspend_profile', { key: active }); renderProfiles(); };
$('suspendAll').onclick = async () => { await call('suspend_all'); renderProfiles(); };
$('log').onclick = async () => {
  const open = $('logPanel').hidden;
  $('logPanel').hidden = !open;
  await call('set_shell_expanded', { expanded: open });
  if (open) { $('csv').textContent = await call('measurements_path'); $('logText').textContent = log.join('\n'); }
};

listen('m0-event', ({ payload }) => {
  const { kind, profile, detail } = payload;
  if (kind === 'memory') {
    $('memory').textContent = `app tree ${detail.total_rss_mb.toFixed(0)} MB in ${detail.processes} processes · system free ${detail.system_available_mb.toFixed(0)} / ${detail.system_total_mb.toFixed(0)} MB`;
    return;
  }
  addLog(`${kind}${profile ? ` [${profile}]` : ''} ${JSON.stringify(detail)}`);
  if (['created', 'suspended'].includes(kind)) renderProfiles();
});

(async () => {
  const info = await call('engine_info');
  if (info) $('engine').textContent = `${info.engine} · ${info.os}/${info.arch}`;
  const m = await call('memory_now');
  if (m) $('memory').textContent = `app tree ${m.total_rss_mb.toFixed(0)} MB in ${m.processes} processes`;
  renderProfiles();
})();
