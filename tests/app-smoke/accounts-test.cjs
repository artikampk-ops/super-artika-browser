// Issue 4: 5 accounts stay live; switching back does not reload; a 6th takes the least
// recently used one offline (its tab kept). Team lead signed in (seed data).
const { execFileSync } = require('child_process');
const run = (...a) => execFileSync('node', ['cdp.cjs', ...a], { cwd: __dirname, encoding: 'utf8' }).trim();
const shell = js => run('eval', 'tauri.localhost', js);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const open = (kind, id, owner) => shell(`window.__TAURI_INTERNALS__.invoke('open_profile',{kind:'${kind}',id:${id},owner:${owner ?? 'null'}}).then(()=>'ok',e=>'ERR '+e)`);
const pagesView = () => JSON.parse(JSON.parse(shell(`new Promise(r=>{const u=window.__TAURI_INTERNALS__;r(JSON.stringify(window.__lastPages||null))})`)) || 'null');
(async () => {
  // Track the pages view the app emits.
  shell(`(async()=>{ if(!window.__hooked){ window.__hooked=1; await window.__TAURI_INTERNALS__.invoke('plugin:event|listen',{event:'pages',target:{kind:'Any'},handler:window.__TAURI_INTERNALS__.transformCallback(e=>{window.__lastPages=e.payload})}); } return 'ok' })()`);
  const lead = 2;
  for (const id of [1, 2, 3, 4]) { console.log('open X', id, open('x', id, null)); await sleep(6000); }
  console.log('open Discord Ops', open('discord', 1, null)); await sleep(6000);
  // Mark X Alpha's page, then go back to it: the mark must survive (no reload).
  console.log('back to X Alpha', open('x', 1, null)); await sleep(3000);
  // Mark every loaded X page with its own token; a reload would lose it.
  console.log("marked: " + run('evalall', 'x.com', `window.__artikaMark = window.__artikaMark || ('m' + Math.random().toString(36).slice(2, 8)); window.__artikaMark + ' ' + location.pathname`));
  let v = pagesView();
  console.log('live accounts:', [...new Set(v.tabs.filter(t => t.live).map(t => t.key))].join(' '));
  console.log('switch to X Beta', open('x', 2, null)); await sleep(2000);
  console.log('switch back to X Alpha', open('x', 1, null)); await sleep(2000);
  // Find X Alpha's page among the X pages: the one with the mark.
  const marks = run('evalall', 'x.com', `String(window.__artikaMark||'RELOADED') + ' ' + location.pathname`);
  console.log("after switching (same marks = not reloaded): " + marks);
  // A 6th account: the agent's X Member (team page).
  await sleep(1000);
  console.log('open 6th (X Member of agent)', open('x', 5, 4)); await sleep(6000);
  v = pagesView();
  const live = [...new Set(v.tabs.filter(t => t.live).map(t => t.key))];
  const offline = [...new Set(v.tabs.filter(t => !t.live).map(t => t.key))];
  console.log('live accounts now:', live.join(' '), '| offline (tabs kept):', offline.join(' '));
})().catch(e => { console.error(e.message); process.exit(1); });
