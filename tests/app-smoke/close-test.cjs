// Issue 3 + no account limit. Post page in X Alpha, 8 accounts opened from it in new
// tabs, each looked at, then closed: the post page must come back without reloading.
const { execFileSync } = require('child_process');
const run = (...a) => execFileSync('node', ['cdp.cjs', ...a], { cwd: __dirname, encoding: 'utf8' }).trim();
const shell = js => JSON.parse(run('eval', 'tauri.localhost', js));
const inv = (cmd, args) => shell(`window.__TAURI_INTERNALS__.invoke('${cmd}',${JSON.stringify(args)}).then(()=>'ok',e=>'ERR '+e)`);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const view = () => JSON.parse(shell(`JSON.stringify(window.__lastPages)`));
(async () => {
  shell(`(async()=>{ if(!window.__hooked){ window.__hooked=1; await window.__TAURI_INTERNALS__.invoke('plugin:event|listen',{event:'pages',target:{kind:'Any'},handler:window.__TAURI_INTERNALS__.transformCallback(e=>{window.__lastPages=e.payload})}); } return 'ok' })()`);
  inv('open_profile', { kind: 'x', id: 1, owner: null }); await sleep(5000);
  let v = view();
  const post = v.active;
  // Mark the post page.
  console.log('marked:', run('evalall', 'x.com', `(window.__postMark = 'kept', location.pathname)`));
  // Open 8 accounts from it in new tabs (what right-click > Open in new tab does).
  for (let i = 0; i < 8; i++) {
    run('evalall', 'x.com', `window.__postMark === 'kept' ? (window.open('https://x.com/tos?u=${i}', '_blank'), 'opened') : 'skip'`);
    await sleep(1200);
  }
  await sleep(3000);
  v = view();
  const kids = v.tabs.filter(t => t.key === 'x-u2-p1' && t.id !== post).map(t => t.id);
  console.log('tabs in X Alpha:', v.tabs.filter(t => t.key === 'x-u2-p1').length, '| all loaded:', v.tabs.filter(t => t.key === 'x-u2-p1').every(t => t.live), '| shown is still the post:', v.active === post);
  for (const id of kids) { inv('show_tab', { id }); await sleep(700); }
  for (const id of kids.reverse()) {
    inv('show_tab', { id }); await sleep(500);
    inv('close_tab', { id }); await sleep(700);
    v = view();
    if (v.active !== post) console.log('after closing', id, 'shown is', v.active, '(expected the post)');
  }
  const marks = run('evalall', 'x.com', `location.search.includes('u=') ? '' : location.pathname + ' ' + (window.__postMark || 'none')`);
  console.log('back on the post:', view().active === post, '| post page:', marks.split('\n').filter(l => /kept|none/.test(l)).join(' '));
  // No account limit: open all 6 accounts.
  inv('open_profile', { kind: 'x', id: 2, owner: null }); await sleep(4000);
  inv('open_profile', { kind: 'x', id: 3, owner: null }); await sleep(4000);
  inv('open_profile', { kind: 'x', id: 4, owner: null }); await sleep(4000);
  inv('open_profile', { kind: 'discord', id: 1, owner: null }); await sleep(4000);
  shell(`window.__TAURI_INTERNALS__.invoke('user_workspace',{userId:4}).then(()=>'ok')`);
  inv('open_profile', { kind: 'x', id: 5, owner: 4 }); await sleep(5000);
  v = view();
  const keys = [...new Set(v.tabs.map(t => t.key))];
  console.log('accounts open:', keys.length, '| loaded:', [...new Set(v.tabs.filter(t => t.live).map(t => t.key))].length, '| post still loaded:', v.tabs.find(t => t.id === post)?.live);
  console.log('post mark after 6 accounts:', run('evalall', 'x.com', `location.search.includes('u=') ? '' : (window.__postMark || 'RELOADED')`).split('\n').filter(l => /kept|RELOADED/.test(l)).join(' '));
})().catch(e => { console.error(e.message); process.exit(1); });
