// Sends a test X sign-in for a team member's profile the way an admin's ARTIKA does
// (1.3.x's own encryption, desktop/src/main/session-transfer.js), to every device the
// server lists for it: the member's, their managers' and the admins'.
//   node send-team.cjs <member username> <profile name>
// Needs the local test server, seed.cjs seed, and the managers' apps signed in once.
const fs = require('fs');
const path = require('path');
const BASE = 'http://127.0.0.1:8787';
const env = JSON.parse(fs.readFileSync(path.join(__dirname, 'test-server.json'), 'utf8'));
const state = JSON.parse(fs.readFileSync(path.join(__dirname, 'seed-state.json'), 'utf8'));
const { encryptForDevice } = require('../../../artika-control-plane/desktop/src/main/session-transfer.js');

async function call(method, url, body, headers = {}) {
  const res = await fetch(BASE + url, { method, headers: { 'content-type': 'application/json', ...headers }, body: body ? JSON.stringify(body) : undefined });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${url} -> ${res.status} ${text.slice(0, 200)}`);
  return JSON.parse(text);
}

(async () => {
  const [member, profileName] = process.argv.slice(2);
  const login = await call('POST', '/api/auth/login', { username: env.ARTIKA_FIRST_USER, password: env.ARTIKA_FIRST_PASSWORD }, { authorization: `Device ${state.scriptDevice.token}` });
  const app = { authorization: `Bearer ${login.token}`, 'x-artika-device': state.scriptDevice.token };
  const users = (await call('GET', '/api/app/users', null, app)).users;
  const user = users.find(u => u.username === member);
  const ws = await call('GET', `/api/client/workspace?user_id=${user.id}`, null, app);
  const profile = ws.profiles.find(p => p.name === profileName);
  const keys = await call('GET', `/api/app/session-keys?user_id=${user.id}&profile_id=${profile.id}`, null, app);
  const expires = Math.floor(Date.now() / 1000) + 30 * 86400;
  const payload = { cookies: [
    { name: 'auth_token', value: 'team-test-' + Date.now(), domain: '.x.com', path: '/', secure: true, httpOnly: true, sameSite: 'no_restriction', expirationDate: expires },
    { name: 'ct0', value: 'ct0-test', domain: '.x.com', path: '/', secure: true, httpOnly: false, sameSite: 'lax', expirationDate: expires },
  ], created_at: Date.now() };
  const bundles = keys.devices.map(d => ({ device_id: d.device_id, envelope: encryptForDevice(payload, d.public_key, { userId: user.id, profileId: profile.id, deviceId: d.device_id }) }));
  const r = await call('POST', '/api/app/session-bundles', { user_id: user.id, profile_id: profile.id, bundles }, app);
  console.log(`sent ${profileName} of ${member} (user ${user.id}, profile ${profile.id}) to ${r.devices} devices: ${keys.devices.map(d => d.device_id).join(', ')}`);
})().catch(e => { console.error(e.message); process.exit(1); });
