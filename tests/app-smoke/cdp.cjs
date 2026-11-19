// Drives Super ARTIKA's webviews through the WebView2 DevTools port (test use only).
//   node cdp.cjs list
//   node cdp.cjs eval <urlPart> "<js expression>"
//   node cdp.cjs evalall <urlPart> "<js expression>"   (every matching page: "<target id> <value>" lines)
//   node cdp.cjs shot <urlPart> <file.png>
//   node cdp.cjs login <username-env-key> <password-env-key>
//   node cdp.cjs click "<button text>"   (first shell button whose text contains it)
//   node cdp.cjs cookie-get <urlPart> <name>          (that page's profile cookie: domain and value)
//   node cdp.cjs cookie-set <urlPart> <name> <value>  (as a .x.com domain cookie, test values only)
//   node cdp.cjs raw <urlPart> <DevTools method> '<json params>'
//   node cdp.cjs key <urlPart> ctrl+t    (real key press in that page: ctrl/shift + letter, digit, Tab, F5)
const fs = require('fs');
const path = require('path');

async function targets() {
  return (await fetch(`http://127.0.0.1:${process.env.CDP_PORT || 9222}/json`)).json();
}

async function session(urlPart) {
  // 'tauri.localhost' means the main window, not the ID Manager window (#idmanager).
  const list = (await targets()).filter(t => t.type === 'page' && t.url.includes(urlPart) && !(urlPart === 'tauri.localhost' && t.url.includes('#idmanager')));
  if (!list.length) throw new Error(`no page matching ${urlPart}`);
  const ws = new WebSocket(list[0].webSocketDebuggerUrl);
  await new Promise((ok, fail) => { ws.onopen = ok; ws.onerror = fail; });
  let id = 0;
  const pending = new Map();
  ws.onmessage = m => { const msg = JSON.parse(m.data); if (pending.has(msg.id)) { pending.get(msg.id)(msg); pending.delete(msg.id); } };
  const send = (method, params = {}) => new Promise(ok => { const n = ++id; pending.set(n, ok); ws.send(JSON.stringify({ id: n, method, params })); });
  return { send, close: () => ws.close() };
}

async function evaluate(urlPart, expression) {
  const s = await session(urlPart);
  const r = await s.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  s.close();
  if (r.result?.exceptionDetails) throw new Error(JSON.stringify(r.result.exceptionDetails).slice(0, 400));
  return r.result?.result?.value;
}

async function shot(urlPart, file) {
  const s = await session(urlPart);
  const r = await s.send('Page.captureScreenshot', { format: 'png' });
  s.close();
  fs.writeFileSync(file, Buffer.from(r.result.data, 'base64'));
  return file;
}

const [cmd, a, b] = process.argv.slice(2);
(async () => {
  if (cmd === 'list') console.log((await targets()).map(t => `${t.type} ${t.url} ${t.title}`).join('\n'));
  else if (cmd === 'eval') console.log(JSON.stringify(await evaluate(a, b)));
  else if (cmd === 'evalall') {
    for (const t of (await targets()).filter(t => t.type === 'page' && t.url.includes(a))) {
      const ws = new WebSocket(t.webSocketDebuggerUrl);
      await new Promise((ok, fail) => { ws.onopen = ok; ws.onerror = fail; });
      const r = await new Promise(ok => { ws.onmessage = m => ok(JSON.parse(m.data)); ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: b, returnByValue: true } })); });
      ws.close();
      console.log(t.id.slice(0, 8), JSON.stringify(r.result?.result?.value));
    }
  }
  else if (cmd === 'shot') console.log(await shot(a, b));
  else if (cmd === 'key') {
    const parts = b.split('+');
    const name = parts.pop();
    const mods = (parts.includes('alt') ? 1 : 0) | (parts.includes('ctrl') ? 2 : 0) | (parts.includes('shift') ? 8 : 0);
    const special = { Tab: [9, 'Tab'], F5: [116, 'F5'] }[name];
    const vk = special ? special[0] : name.toUpperCase().charCodeAt(0);
    const code = special ? special[1] : /d/.test(name) ? 'Digit' + name : 'Key' + name.toUpperCase();
    const s = await session(a);
    for (const type of ['rawKeyDown', 'keyUp']) await s.send('Input.dispatchKeyEvent', { type, modifiers: mods, key: name, code, windowsVirtualKeyCode: vk });
    s.close();
    console.log('pressed', b, 'in', a);
  }
  else if (cmd === 'raw') {
    const s = await session(a);
    const r = await s.send(b, JSON.parse(process.argv[5] || '{}'));
    s.close();
    console.log(JSON.stringify(r.result ?? r.error));
  }
  else if (cmd === 'cookie-get' || cmd === 'cookie-set') {
    const s = await session(a);
    if (cmd === 'cookie-set') await s.send('Network.setCookie', { name: b, value: process.argv[5], domain: '.x.com', path: '/', secure: true, httpOnly: true, expires: Math.floor(Date.now() / 1000) + 86400 });
    const r = await s.send('Network.getCookies', { urls: ['https://x.com/'] });
    s.close();
    const found = (r.result.cookies || []).filter(k => k.name === b).map(k => `${k.domain} ${k.value}`);
    console.log(found.length ? found.join(' ; ') : 'none');
  }
  else if (cmd === 'click') {
    const js = `(() => { const b = [...document.querySelectorAll('button')].find(b => b.innerText.trim().includes(${JSON.stringify(a)})); if (!b) return 'not found'; b.click(); return 'clicked ' + b.innerText.trim(); })()`;
    console.log(await evaluate('tauri.localhost', js));
  }
  else if (cmd === 'login') {
    const env = JSON.parse(fs.readFileSync(path.join(__dirname, 'test-server.json'), 'utf8'));
    const set = (sel, value) => `(() => { const el = document.querySelector(${JSON.stringify(sel)}); const proto = Object.getPrototypeOf(el); Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${JSON.stringify(value)}); el.dispatchEvent(new Event('input', { bubbles: true })); return true; })()`;
    await evaluate('tauri.localhost', set('#username', env[a]));
    await evaluate('tauri.localhost', set('#password', env[b]));
    await evaluate('tauri.localhost', `document.querySelector('form').requestSubmit(), true`);
    console.log('submitted sign-in for', a);
  }
})().catch(e => { console.error(e.message); process.exit(1); });
