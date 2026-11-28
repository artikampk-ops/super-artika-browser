// Chrome-style page zoom: Ctrl+plus / Ctrl+minus / Ctrl+0 and Ctrl+mouse wheel inside an
// X page, and the toolbar's zoom control. Needs an X page open (see README.md).
//   node zoom-keys-test.cjs
// A zoomed page's devicePixelRatio is the Windows scale times the zoom, so that is checked.

async function connect(match) {
  const list = (await (await fetch('http://127.0.0.1:9222/json')).json()).filter(t => t.type === 'page' && match(t.url));
  if (!list.length) throw new Error('page not found');
  const ws = new WebSocket(list[0].webSocketDebuggerUrl);
  await new Promise((ok, fail) => { ws.onopen = ok; ws.onerror = fail; });
  let id = 0;
  const pending = new Map();
  ws.onmessage = m => { const msg = JSON.parse(m.data); if (pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); } };
  const send = (method, params = {}) => new Promise(ok => { const n = ++id; pending.set(n, ok); ws.send(JSON.stringify({ id: n, method, params })); });
  const evaluate = async expression => (await send('Runtime.evaluate', { expression, returnByValue: true })).result?.result?.value;
  return { send, evaluate, close: () => ws.close() };
}

const wait = ms => new Promise(r => setTimeout(r, ms));
const CTRL = 2;
const KEYS = {
  plus: { key: '=', code: 'Equal', windowsVirtualKeyCode: 187 },
  minus: { key: '-', code: 'Minus', windowsVirtualKeyCode: 189 },
  zero: { key: '0', code: 'Digit0', windowsVirtualKeyCode: 48 },
};

let failures = 0;
function check(name, ok, detail) {
  console.log(`${ok ? 'OK  ' : 'FAIL'} ${name}${detail ? ` (${detail})` : ''}`);
  if (!ok) failures++;
}

(async () => {
  const shell = await connect(u => u.includes('tauri.localhost') && !u.includes('#idmanager'));
  let page = await connect(u => u.includes('x.com'));
  const scale = await shell.evaluate('devicePixelRatio');
  const zoomOf = async () => Math.round((await page.evaluate('devicePixelRatio')) / scale * 100);
  const label = () => shell.evaluate("document.querySelector('.zoom-level')?.textContent ?? 'none'");
  const press = async name => {
    for (const type of ['rawKeyDown', 'keyUp']) await page.send('Input.dispatchKeyEvent', { type, modifiers: CTRL, ...KEYS[name] });
    await wait(900);
  };
  const wheel = async deltaY => {
    await page.send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 400, y: 300, deltaX: 0, deltaY, modifiers: CTRL });
    await wait(900);
  };

  await press('zero');
  check('starts at 100%', (await zoomOf()) === 100, `${await zoomOf()}%`);
  check('no zoom control at 100%', (await label()) === 'none');

  await press('plus');
  check('Ctrl+plus -> 110%', (await zoomOf()) === 110, `${await zoomOf()}%`);
  check('toolbar shows 110%', (await label()) === '110%', await label());
  await press('plus');
  check('Ctrl+plus again -> 125%', (await zoomOf()) === 125, `${await zoomOf()}%`);
  await press('minus');
  await press('minus');
  await press('minus');
  check('Ctrl+minus x3 -> 90%', (await zoomOf()) === 90, `${await zoomOf()}%`);

  await wheel(-100);
  check('Ctrl+wheel up -> 100%', (await zoomOf()) === 100, `${await zoomOf()}%`);
  await wheel(-100);
  check('Ctrl+wheel up -> 110%', (await zoomOf()) === 110, `${await zoomOf()}%`);
  const scrolled = await page.evaluate('scrollY');
  await wheel(100);
  check('Ctrl+wheel down -> 100% without scrolling', (await zoomOf()) === 100 && (await page.evaluate('scrollY')) === scrolled, `${await zoomOf()}%`);

  // The level stays with the site after a reload, and the toolbar buttons work.
  await press('plus');
  await press('plus');
  await page.evaluate('location.reload()');
  page.close();
  await wait(6000);
  page = await connect(u => u.includes('x.com'));
  check('125% kept after reload', (await zoomOf()) === 125, `${await zoomOf()}%`);
  await shell.evaluate("document.querySelector('.zoom-level').click()");
  await wait(900);
  check('clicking the level resets to 100%', (await zoomOf()) === 100 && (await label()) === 'none', `${await zoomOf()}%`);

  shell.close();
  page.close();
  console.log(failures ? `${failures} failed` : 'all passed');
  process.exit(failures ? 1 : 0);
})().catch(e => { console.error(e.message); process.exit(2); });
