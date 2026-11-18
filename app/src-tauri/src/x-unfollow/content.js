(() => {
  if (!['x.com', 'twitter.com'].includes(location.hostname) || window.__artikaUnfollow || window.top !== window) return;
  window.__artikaUnfollow = true;
  const account = () => {
    const route = /^\/([A-Za-z0-9_]{1,15})\/following\/?$/.exec(location.pathname);
    const profile = document.querySelector('a[data-testid="AppTabBar_Profile_Link"]');
    return route && profile && new URL(profile.href).pathname.toLowerCase() === `/${route[1]}`.toLowerCase() ? route[1].toLowerCase() : null;
  };
  const UNFOLLOW = '[data-testid$="-unfollow"]';
  const CONFIRM = '[data-testid="confirmationSheetConfirm"]';
  const CANCEL = '[data-testid="confirmationSheetCancel"]';
  const cells = () => [...document.querySelectorAll('[data-testid="UserCell"]')];
  const handleOf = cell => {
    for (const link of cell.querySelectorAll('a[href]')) {
      const url = new URL(link.href);
      const match = /^\/([A-Za-z0-9_]{1,15})$/.exec(url.pathname);
      if (url.origin === location.origin && match) return match[1];
    }
    return null;
  };
  const find = handle => cells().find(cell => handleOf(cell)?.toLowerCase() === handle.toLowerCase());
  const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
  const blocked = () => /rate limit|too many requests|try again later|unusual activity|temporarily limited|unable to unfollow/i.test(
    [...document.querySelectorAll('[role="alert"],[data-testid="toast"],[data-testid="error-detail"]')].map(el => el.textContent).join(' '));
  let mode = 'all';
  const KEEP_KEY = 'artika-unfollow-keep', MINUTE_KEY = 'artika-unfollow-minute';
  const stored = key => { try { return localStorage.getItem(key) || ''; } catch { return ''; } };
  const store = (key, value) => { try { localStorage.setItem(key, value); } catch {} };

  const host = document.createElement('div');
  host.id = 'artika-unfollow';
  host.style.cssText = 'position:fixed;right:16px;bottom:16px;z-index:2147483646';
  const shadow = host.attachShadow({ mode: 'closed' });
  shadow.innerHTML = `<style>:host{font:13px system-ui;color:#e7e9ea}details{background:#16181c;border:1px solid #c03978;border-radius:14px;padding:12px;box-shadow:0 8px 30px #000a;width:290px}summary{cursor:pointer;font-weight:700;font-size:14px}.row{display:flex;gap:6px;margin:10px 0 6px}button{flex:1;padding:9px 6px;border-radius:999px;border:1px solid #c03978;background:#c03978;color:#fff;font:600 12px system-ui;cursor:pointer}button#stop{background:transparent;color:#f4a9c9}button:disabled{opacity:.45;cursor:default}label{display:block;margin-top:8px;color:#a9aeb3;font-size:12px}textarea{display:block;width:100%;box-sizing:border-box;margin-top:4px;background:#000;color:#e7e9ea;border:1px solid #2f3336;border-radius:8px;padding:6px;font:12px system-ui;resize:vertical}input[type=checkbox]{accent-color:#c03978;vertical-align:middle}#identity{margin:8px 0 0;color:#a9aeb3;font-size:12px}#status{margin:10px 0 0;white-space:pre-wrap;line-height:1.4;min-height:1.4em}</style>
    <details open><summary>ARTIKA · Mass unfollow</summary><p id="identity"></p>
    <div class="row"><button id="all">Unfollow all</button><button id="nonmutual">Not following back</button></div>
    <div class="row"><button id="stop" disabled>Stop</button></div>
    <label>Never unfollow these accounts<textarea id="exclude" placeholder="@handle1, @handle2" rows="2"></textarea></label>
    <label><input type="checkbox" id="autoStop"> Stop after one minute</label>
    <p id="status" role="status"></p></details>`;
  const get = id => shadow.getElementById(id);
  get('exclude').value = stored(KEEP_KEY);
  get('autoStop').checked = stored(MINUTE_KEY) === '1';
  get('exclude').oninput = () => store(KEEP_KEY, get('exclude').value);
  get('autoStop').onchange = () => store(MINUTE_KEY, get('autoStop').checked ? '1' : '0');
  const exclusions = () => new Set(get('exclude').value.split(/[\s,]+/).map(h => h.replace(/^@/, '').toLowerCase()).filter(Boolean));
  const status = text => { get('status').textContent = text; };

  // A row counts as unfollowed once its button is no longer "Following", or X removed the row.
  const flipped = handle => {
    const row = find(handle);
    return row ? !row.querySelector(UNFOLLOW) : !document.querySelector(CONFIRM);
  };
  const queue = window.ArtikaUnfollowQueue.createQueue({
    account, blocked,
    delay: () => wait(1200 + Math.random() * 1000),
    next(handled) {
      const keep = exclusions();
      for (const cell of cells()) {
        const handle = handleOf(cell);
        if (!handle || handled.has(handle.toLowerCase()) || keep.has(handle.toLowerCase())) continue;
        if (!cell.querySelector(UNFOLLOW)) continue;
        if (mode === 'nonmutual' && cell.querySelector('[data-testid="userFollowIndicator"]')) continue;
        return handle;
      }
      return null;
    },
    async unfollow(handle, cancelled) {
      // A sheet left open by an earlier row would swallow this click.
      document.querySelector(CANCEL)?.click();
      const row = find(handle);
      const button = row?.querySelector(UNFOLLOW);
      if (!button || button.disabled) return false;
      row.scrollIntoView({ block: 'center' });
      await wait(250);
      if (cancelled()) return false;
      button.click();
      let confirmed = false;
      for (let i = 0; i < 40; i++) {
        if (blocked()) return false;
        const confirm = document.querySelector(CONFIRM);
        if (confirm && !confirmed) {
          if (cancelled()) { document.querySelector(CANCEL)?.click(); return false; }
          confirm.click();
          confirmed = true;
        } else if (flipped(handle)) return true;
        await wait(150);
      }
      document.querySelector(CANCEL)?.click();
      return false;
    },
    async loadMore() {
      const top = window.scrollY, height = document.documentElement.scrollHeight;
      window.scrollBy(0, Math.max(400, window.innerHeight * 0.8));
      await wait(1200);
      return window.scrollY > top + 2 || document.documentElement.scrollHeight > height;
    }
  });

  const setRunning = value => {
    for (const id of ['all', 'nonmutual']) get(id).disabled = value;
    get('stop').disabled = !value;
  };
  const endings = {
    finished: 'Finished. No more accounts to unfollow.',
    stopped: 'Stopped.',
    page: 'Stopped because the page or account changed.',
    limited: 'X is limiting this account right now. Stopped — try again later.',
    errors: 'Stopped: X did not respond to several unfollows in a row. Reload the page and try again.',
  };
  const start = async selectedMode => {
    const owner = account();
    if (!owner) return status('Open your own Following list first.');
    if (queue.isRunning()) return;
    mode = selectedMode;
    setRunning(true);
    status('Starting…');
    let timedOut = false;
    const stopTimer = get('autoStop').checked ? setTimeout(() => { timedOut = true; queue.stop(); }, 60000) : null;
    try {
      const result = await queue.run(owner, p => status(`Unfollowed ${p.completed}${p.failed ? ` · ${p.failed} skipped` : ''}\nLast: @${p.handle}`));
      status(`${timedOut && result.reason === 'stopped' ? 'One minute reached. Stopped.' : endings[result.reason]}\nUnfollowed ${result.completed}${result.failed ? ` · ${result.failed} skipped` : ''}.`);
    } catch (error) { status(error.message); }
    finally { clearTimeout(stopTimer); setRunning(false); }
  };
  get('all').onclick = () => { void start('all'); };
  get('nonmutual').onclick = () => { void start('nonmutual'); };
  get('stop').onclick = () => { queue.stop(); status('Stopping…'); };

  const timer = setInterval(() => {
    const owner = account();
    host.hidden = !owner && !queue.isRunning();
    get('identity').textContent = owner ? `Signed in as @${owner}` : '';
    if (!host.isConnected && document.body) document.body.append(host);
  }, 1000);
  window.addEventListener('pagehide', () => { queue.stop(); clearInterval(timer); host.remove(); }, { once: true });
})();
