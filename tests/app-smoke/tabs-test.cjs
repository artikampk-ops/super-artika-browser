// Issue 5 + Chat: a link opened in a new tab opens behind, right after the source tab;
// tabs reorder; the Chat button changes the page without reloading it.
const { execFileSync } = require('child_process');
const run = (...a) => execFileSync('node', ['cdp.cjs', ...a], { cwd: __dirname, encoding: 'utf8' }).trim();
const shell = js => JSON.parse(run('eval', 'tauri.localhost', js));
const sleep = ms => new Promise(r => setTimeout(r, ms));
const view = () => JSON.parse(shell(`JSON.stringify(window.__lastPages)`));
const strip = v => { const a = v.tabs.find(t => t.id === v.active); return v.tabs.filter(t => t.key === a.key).map(t => t.id + (t.id === v.active ? '*' : '') + ':' + new URL(t.url).pathname); };
(async () => {
  shell(`window.__TAURI_INTERNALS__.invoke('open_profile',{kind:'x',id:1,owner:null}).then(()=>'ok')`);
  await sleep(3000);
  let v = view();
  console.log('X Alpha tabs before:', strip(v).join(' '));
  // What "Open link in new tab" / Ctrl+click / target=_blank does: a new-window request.
  const activeLabelUrl = v.tabs.find(t => t.id === v.active).url;
  run('evalall', 'x.com', `(window.__artikaMark && document.visibilityState && location.href === ${JSON.stringify(activeLabelUrl)}) ? (window.__opened = window.open('https://x.com/tos', '_blank'), 'opened') : 'skip'`);
  await sleep(4000);
  v = view();
  console.log('after open-in-new-tab:', strip(v).join(' '));
  const ids = strip(v).map(s => parseInt(s));
  if (ids.length >= 2) {
    shell(`window.__TAURI_INTERNALS__.invoke('move_tab',{id:${ids[ids.length - 1]},target:${ids[0]},after:false}).then(()=>'ok')`);
    await sleep(800);
    console.log('after dragging the last tab first:', strip(view()).join(' '));
  }
  // Chat button.
  const before = run('evalall', 'x.com', `(window.__artikaMark||'none') + ' ' + location.pathname`);
  shell(`window.__TAURI_INTERNALS__.invoke('page_action',{action:'chat'}).then(()=>'ok',e=>'ERR '+e)`);
  await sleep(4000);
  const after = run('evalall', 'x.com', `(window.__artikaMark||'RELOADED') + ' ' + location.pathname`);
  console.log('before Chat:', before.replace(/\n/g, ' | '));
  console.log('after Chat: ', after.replace(/\n/g, ' | '));
})().catch(e => { console.error(e.message); process.exit(1); });
