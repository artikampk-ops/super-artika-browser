// Checks that the X page still fills the content area when the shell is zoomed, as Windows'
// "Make text bigger" setting does on some PCs (the X page came out at 80% size there).
//   node zoom-test.cjs [zoom=1.25] [holdSeconds=0]
// Emulates the zoom on the shell, then compares the X page's width with the content area's.
const [zoom = 1.25, hold = 0] = process.argv.slice(2).map(Number);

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

(async () => {
  const shell = await connect(u => u.includes('tauri.localhost') && !u.includes('#idmanager'));
  const page = await connect(u => u.includes('x.com'));
  const base = await shell.evaluate('({ w: innerWidth, h: innerHeight, dpr: devicePixelRatio })');
  // The same window, drawn zoomed: fewer CSS pixels, each one larger.
  await shell.send('Emulation.setDeviceMetricsOverride', {
    width: Math.round(base.w / zoom), height: Math.round(base.h / zoom), deviceScaleFactor: base.dpr * zoom, mobile: false,
  });
  await wait(2500);
  const content = await shell.evaluate("(() => { const r = document.querySelector('.content').getBoundingClientRect(); return { x: r.left, w: r.width, dpr: devicePixelRatio }; })()");
  const pageSize = await page.evaluate('({ w: innerWidth, dpr: devicePixelRatio })');
  // Both in screen pixels: they should match.
  const contentPx = Math.round(content.w * content.dpr);
  const pagePx = Math.round(pageSize.w * pageSize.dpr);
  const ok = Math.abs(contentPx - pagePx) <= 3;
  console.log(`zoom ${zoom}: content area ${contentPx}px wide, X page ${pagePx}px wide -> ${ok ? 'OK' : 'WRONG SIZE'}`);
  if (hold) await wait(hold * 1000);
  await shell.send('Emulation.clearDeviceMetricsOverride');
  await wait(1500);
  shell.close();
  page.close();
  process.exit(ok ? 0 : 1);
})().catch(e => { console.error(e.message); process.exit(2); });
