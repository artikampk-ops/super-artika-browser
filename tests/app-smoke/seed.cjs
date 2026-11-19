// Test data for the local ARTIKA test server (loopback only).
//   node seed.cjs seed      -> team-lead user, 4 X profiles, 1 Discord account
//   node seed.cjs approve   -> enable the newest app device and bind both test users to it
const fs = require('fs');
const path = require('path');
const BASE = 'http://127.0.0.1:8787';
const env = JSON.parse(fs.readFileSync(path.join(__dirname, 'test-server.json'), 'utf8'));
const statePath = path.join(__dirname, 'seed-state.json');
const state = fs.existsSync(statePath) ? JSON.parse(fs.readFileSync(statePath, 'utf8')) : {};
const save = () => fs.writeFileSync(statePath, JSON.stringify(state, null, 2));

async function call(method, url, body, headers = {}) {
  const res = await fetch(BASE + url, { method, headers: { 'content-type': 'application/json', ...headers }, body: body ? JSON.stringify(body) : undefined });
  const text = await res.text();
  let json; try { json = JSON.parse(text); } catch { json = text; }
  if (!res.ok) throw new Error(`${method} ${url} -> ${res.status} ${text.slice(0, 200)}`);
  return { json, res };
}

async function admin() {
  const { res } = await call('POST', '/api/admin/login', { username: env.ARTIKA_ADMIN_USER, password: env.ARTIKA_ADMIN_PASSWORD });
  const cookie = res.headers.getSetCookie().find(c => c.startsWith('artika_admin_session=')).split(';')[0];
  return (action, body) => call('POST', '/api/admin/action', { action, ...body }, { cookie });
}

async function seed() {
  const act = await admin();
  if (!state.scriptDevice) {
    const { json } = await call('POST', '/api/register', { token: '', name: 'seed-script', hostname: 'seed-script', platform: 'seed script', version: '0' });
    state.scriptDevice = json; save();
  }
  await act('device-enable', { device_id: state.scriptDevice.id });
  await act('bind-device', { device_id: state.scriptDevice.id, username: env.ARTIKA_FIRST_USER });
  const { json: login } = await call('POST', '/api/auth/login', { username: env.ARTIKA_FIRST_USER, password: env.ARTIKA_FIRST_PASSWORD }, { authorization: `Device ${state.scriptDevice.token}` });
  const app = { authorization: `Bearer ${login.token}`, 'x-artika-device': state.scriptDevice.token };
  const owner = login.user;
  let users = (await call('GET', '/api/app/users', null, app)).json.users;
  let lead = users.find(u => u.username === env.EMPLOYEE_USER);
  if (!lead) {
    await call('POST', '/api/app/user-action', { action: 'create-user', username: env.EMPLOYEE_USER, employee_name: 'Test Lead', password: env.EMPLOYEE_PASSWORD, role: 'team_lead', parent_id: owner.id }, app);
    users = (await call('GET', '/api/app/users', null, app)).json.users;
    lead = users.find(u => u.username === env.EMPLOYEE_USER);
  }
  // A small team under the lead, so the Team Dashboard has a tree to show.
  for (const [username, role, parent] of [['local-atl', 'assistant_team_lead', () => lead.id], ['local-member', 'employee', () => users.find(u => u.username === 'local-atl').id]]) {
    if (users.some(u => u.username === username)) continue;
    await call('POST', '/api/app/user-action', { action: 'create-user', username, employee_name: username === 'local-atl' ? 'Test Assistant' : 'Test Member', password: 'Tmp-' + require('crypto').randomBytes(12).toString('base64url'), role, parent_id: parent() }, app);
    users = (await call('GET', '/api/app/users', null, app)).json.users;
  }
  if (!state.profiles) {
    state.profiles = [];
    for (const name of ['X Alpha', 'X Beta', 'X Gamma', 'X Delta']) {
      const { json } = await call('POST', '/api/app/admin/action', { action: 'profile', name, user_ids: [lead.id] }, app);
      state.profiles.push({ id: json.id, name });
    }
    await call('POST', '/api/app/admin/action', { action: 'discord-account', user_id: lead.id, name: 'Discord Ops' }, app);
    save();
  }
  // The team's own IDs, for the team lead's search and team sign-ins.
  if (!state.teamProfiles) {
    state.teamProfiles = [];
    for (const [name, username] of [['X Member', 'local-member'], ['X Assist', 'local-atl']]) {
      const u = users.find(x => x.username === username);
      const { json } = await call('POST', '/api/app/admin/action', { action: 'profile', name, user_ids: [u.id] }, app);
      state.teamProfiles.push({ id: json.id, name, user: u.id });
    }
    const member = users.find(x => x.username === 'local-member');
    await call('POST', '/api/app/admin/action', { action: 'discord-account', user_id: member.id, name: 'Member Discord' }, app);
    save();
  }
  console.log(`seeded: owner ${owner.id}, team lead ${lead.id}, profiles ${state.profiles.map(p => p.id).join(',')}`);
}

async function approve() {
  const act = await admin();
  const { json } = await call('GET', '/api/devices', null, { cookie: (await (async () => {
    const { res } = await call('POST', '/api/admin/login', { username: env.ARTIKA_ADMIN_USER, password: env.ARTIKA_ADMIN_PASSWORD });
    return res.headers.getSetCookie().find(c => c.startsWith('artika_admin_session=')).split(';')[0];
  })()) });
  // "approve legacy" approves the newest ARTIKA 1.3.x device instead of a Super ARTIKA one.
  const legacy = process.argv[3] === 'legacy';
  const device = json.devices.filter(d => d.id !== state.scriptDevice?.id && (legacy ? !/Super ARTIKA/.test(d.platform || '') : /Super ARTIKA/.test(d.platform || ''))).sort((a, b) => b.first_seen - a.first_seen)[0];
  if (!device) throw new Error('No Super ARTIKA device has registered yet');
  await act('device-enable', { device_id: device.id });
  for (const username of [env.ARTIKA_FIRST_USER, env.EMPLOYEE_USER]) await act('bind-device', { device_id: device.id, username });
  console.log(`approved ${device.id} (${device.platform}, ${device.version})`);
}

({ seed, approve })[process.argv[2]]().catch(e => { console.error(e.message); process.exit(1); });
