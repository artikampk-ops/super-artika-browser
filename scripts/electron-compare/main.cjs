// The M0 self-test, done the way ARTIKA 1.3.14 does it: one Electron window plus a
// WebContentsView per profile, each with its own persist: partition (all inside one
// Electron browser process). Measures the same states as spike/m0 autotest.rs.
//   electron.exe scripts/electron-compare/main.cjs <report.json>
// The shell here is a blank page, lighter than 1.3.14's React shell, so these numbers
// are a lower bound for 1.3.14.
const { app, BrowserWindow, WebContentsView } = require('electron');
const fs = require('fs');
const path = require('path');

const out = process.argv[process.argv.length - 1].endsWith('.json') ? process.argv[process.argv.length - 1] : path.join(app.getPath('temp'), 'electron-compare.json');
app.setPath('userData', path.join(app.getPath('temp'), 'artika-electron-compare'));

const PROBE = `(() => { const t = document.body ? document.body.innerText : ''; const q = s => !!document.querySelector(s);
  return { url: location.href, title: document.title,
    xLogin: q('input[autocomplete="username"],input[name="text"],a[href="/login"],a[href="/i/flow/login"],[data-testid="loginButton"],[data-testid="login"]'),
    discordLogin: q('input[name="email"],input[name="password"],[class*="qrCode"]'),
    textSample: t.replace(/\\s+/g, ' ').slice(0, 160) }; })()`;
const sleep = ms => new Promise(r => setTimeout(r, ms));
const views = new Map();
const report = { engine: `Electron ${process.versions.electron} (Chromium ${process.versions.chrome})`, steps: [], memory: [] };

function memory(label) {
  const metrics = app.getAppMetrics();
  const kb = metrics.reduce((sum, m) => sum + (m.memory.workingSetSize || 0), 0);
  const priv = metrics.reduce((sum, m) => sum + (m.memory.privateBytes || 0), 0);
  const sample = { when: label, live: [...views.keys()], working_set_mb: Math.round(kb / 1024), private_mb: Math.round(priv / 1024), processes: metrics.length,
    by_type: metrics.reduce((acc, m) => { acc[m.type] = (acc[m.type] || 0) + Math.round(m.memory.workingSetSize / 1024); return acc; }, {}) };
  console.log('[electron-compare] memory', label, sample.working_set_mb, 'MB', sample.processes, 'processes');
  report.memory.push(sample);
}

async function open(win, key, url, discord) {
  const view = new WebContentsView({ webPreferences: { partition: `persist:compare-${key}`, sandbox: true, contextIsolation: true } });
  win.contentView.addChildView(view);
  const [w, h] = win.getContentSize();
  for (const v of views.values()) v.setVisible(false);
  view.setBounds({ x: 0, y: 112, width: w, height: h - 112 });
  views.set(key, view);
  const started = Date.now();
  view.webContents.loadURL(url).catch(() => {});
  let probe = null;
  while (Date.now() - started < 75000) {
    await sleep(1500);
    try { probe = await view.webContents.executeJavaScript(PROBE); } catch { continue; }
    if (discord ? probe.discordLogin : probe.xLogin) break;
  }
  const ok = !!(probe && (discord ? probe.discordLogin : probe.xLogin));
  report.steps.push({ name: `${key} loads`, ok, seconds: (Date.now() - started) / 1000, probe });
  console.log('[electron-compare]', ok ? 'PASS' : 'FAIL', key, (Date.now() - started) / 1000, 's');
}

function close(key) {
  const view = views.get(key);
  if (!view) return;
  view.webContents.close();
  views.delete(key);
}

app.whenReady().then(async () => {
  const win = new BrowserWindow({ width: 1366, height: 768, show: true, webPreferences: { sandbox: true } });
  await win.loadURL('data:text/html,<title>ARTIKA Electron compare</title><body style="background:#16151c"></body>');
  await sleep(5000); memory('shell only');
  await open(win, 'x-1', 'https://x.com/home'); await sleep(10000); memory('1 X page');
  await open(win, 'x-2', 'https://x.com/home');
  await open(win, 'x-3', 'https://x.com/home'); await sleep(15000); memory('3 X pages');
  await open(win, 'discord-1', 'https://discord.com/channels/@me', true); await sleep(15000);
  memory('3 X + 1 Discord (1.3.14 keeps every page loaded)');
  close('x-1'); await sleep(12000); memory('2 X + 1 Discord (same as M0 budget 3)');
  for (const key of [...views.keys()]) close(key);
  await sleep(12000); memory('all pages closed');
  report.passed = report.steps.filter(s => s.ok).length; report.total = report.steps.length;
  fs.writeFileSync(out, JSON.stringify(report, null, 2));
  console.log('[electron-compare] wrote', out);
  app.quit();
});
