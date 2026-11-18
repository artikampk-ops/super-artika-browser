// Plays ARTIKA 1.3.15 for the hand-over test, against the local test server:
// registers and approves a "1.3.15" device, signs the team lead in on it, and writes the
// hand-over file into Super ARTIKA's data folder with 1.3.15's own exporter module.
//   node handover-e2e.cjs <path to artika-control-plane handover-export.js> [<folder> linux]
// (by default into this Windows user's Super ARTIKA folder with DPAPI; give a folder and
// "linux" to write a Linux-style hand-over, e.g. into WSL's ~/.local/share/com.artika.super/handover)
// Close Super ARTIKA first; start it afterwards with ARTIKA_SERVER_URL=http://127.0.0.1:8787.
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { buildPayload, writeHandover } = require(path.resolve(process.argv[2]));
const BASE = 'http://127.0.0.1:8787';
const env = JSON.parse(fs.readFileSync(path.join(__dirname, 'test-server.json'), 'utf8'));

async function call(method, url, body, headers = {}) {
  const res = await fetch(BASE + url, { method, headers: { 'content-type': 'application/json', ...headers }, body: body ? JSON.stringify(body) : undefined });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${url} -> ${res.status} ${text.slice(0, 200)}`);
  return { json: JSON.parse(text), res };
}

(async () => {
  const { json: device } = await call('POST', '/api/register', { token: '', name: 'handover-pc', hostname: 'handover-pc', platform: `${process.argv[4] === 'linux' ? 'Linux' : 'Windows_NT'} x64 ARTIKA Browser 1.3.15`, version: '1.3.15' });
  const { res } = await call('POST', '/api/admin/login', { username: env.ARTIKA_ADMIN_USER, password: env.ARTIKA_ADMIN_PASSWORD });
  const cookie = res.headers.getSetCookie().find(c => c.startsWith('artika_admin_session=')).split(';')[0];
  await call('POST', '/api/admin/action', { action: 'device-enable', device_id: device.id }, { cookie });
  await call('POST', '/api/admin/action', { action: 'bind-device', device_id: device.id, username: env.EMPLOYEE_USER }, { cookie });
  const { json: login } = await call('POST', '/api/auth/login', { username: env.EMPLOYEE_USER, password: env.EMPLOYEE_PASSWORD }, { authorization: `Device ${device.token}` });
  const lead = login.user;
  const { json: ws } = await call('GET', '/api/client/workspace', null, { authorization: `Bearer ${login.token}`, 'x-artika-device': device.token });
  const alpha = ws.profiles.find(p => p.name === 'X Alpha');
  const keys = crypto.generateKeyPairSync('rsa', { modulusLength: 3072, publicKeyEncoding: { type: 'spki', format: 'pem' }, privateKeyEncoding: { type: 'pkcs8', format: 'pem' } });
  const expires = Math.floor(Date.now() / 1000) + 86400;
  const payload = buildPayload({
    server: BASE,
    device: { id: device.id, token: device.token },
    transferKey: keys,
    login: { token: login.token, user: { id: lead.id, username: lead.username, employee_name: lead.employee_name || null, role: lead.role, parent_id: lead.parent_id ?? null } },
    profiles: [
      { kind: 'x', user_id: lead.id, profile_id: alpha.id, cookies: [
        { name: 'artika_marker', value: 'handed-over', domain: '.x.com', path: '/', secure: true, httpOnly: true, expirationDate: expires, sameSite: 'lax', hostOnly: false },
      ] },
      { kind: 'discord', user_id: lead.id, profile_id: 0, cookies: [], token: '"handed-over-discord-token-0123456789"' },
    ],
    tabs: [{ kind: 'x', user_id: lead.id, profile_id: alpha.id, url: 'https://x.com/explore', title: 'Explore' }],
  });
  const [dir, platform] = process.argv.slice(3);
  console.log('hand-over written to', writeHandover(payload, dir ? { dir, platform: platform || process.platform } : {}), 'for device', device.id);
})().catch(e => { console.error(e.message); process.exit(1); });
