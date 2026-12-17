/* Super ARTIKA: injected into every X and Discord page before the site's own scripts.
 * No IPC: it only records events in window.__artikaSite for the app to read.
 *  - account guard for fetch + XHR (same rules as crates/policy and 1.3.14 account-policy.js);
 *    super_admin is exempt. Navigation is guarded natively as well.
 *  - Notification hook and unread-count scan (inbox comes in M3)
 *  - following counter: each follow X confirms (friendships/create) is noted as a "follow" event
 *  - "page is always visible" override, as in 1.3.14 site-guard.js
 *  - ARTIKA keyboard shortcuts while the page has focus (Ctrl+T/W/Tab/L/H/1-9, F5), and
 *    zoom: Ctrl+plus/minus/0 and Ctrl+mouse wheel
 * "__ARTIKA_ROLE__" below is replaced with the signed-in role (a JSON string) by the app.
 */
(() => {
  if (window.__artikaSite) return;
  const ROLE = "__ARTIKA_ROLE__";
  const host = location.hostname.toLowerCase().replace(/\.$/, '');
  const isX = /(^|\.)(x|twitter)\.com$/.test(host);
  const isDiscord = /(^|\.)(discord|discordapp)\.com$/.test(host);
  if (!isX && !isDiscord) return;
  if (window.top !== window) return;

  const events = [];
  // Discord removes its token from localStorage while it runs; the token its own API
  // requests carry is kept here so an admin can send this sign-in (as 1.3.14 did).
  let discordToken = null;
  // A received login for this profile, handed over by the app while its login page shows.
  let provided = null;
  const provideLogin = (service, username, password, code) => {
    if (typeof username !== 'string' || typeof password !== 'string') return 'no';
    provided = { service, username, password, code: typeof code === 'string' && /^\d{6}$/.test(code) ? code : '' };
    return 'ok';
  };
  // Last keyboard/mouse input, for idle logout (ARTIKA_IDLE_LOGOUT_MINUTES).
  let lastInput = Date.now();
  for (const type of ['keydown', 'pointerdown', 'mousedown', 'wheel', 'touchstart', 'mousemove']) {
    window.addEventListener(type, () => { lastInput = Date.now(); }, { capture: true, passive: true });
  }
  const noteAuth = (url, value) => {
    try {
      if (isDiscord && value && new URL(url, location.href).pathname.startsWith('/api/')) discordToken = String(value);
    } catch { /* ignore */ }
  };
  const push = (type, data) => {
    events.push({ type, at: Date.now(), href: location.href, ...data });
    if (events.length > 200) events.shift();
  };
  Object.defineProperty(window, '__artikaSite', {
    value: Object.freeze({ drain: () => events.splice(0, events.length), engine: navigator.userAgent, discordToken: () => discordToken, lastInput: () => lastInput, provideLogin }),
    configurable: false, enumerable: false, writable: false,
  });
  push('injected', { ua: navigator.userAgent });

  try {
    Object.defineProperty(Document.prototype, 'hidden', { configurable: true, get: () => false });
    Object.defineProperty(Document.prototype, 'visibilityState', { configurable: true, get: () => 'visible' });
    for (const type of ['visibilitychange', 'webkitvisibilitychange']) {
      document.addEventListener(type, e => e.stopImmediatePropagation(), true);
    }
  } catch { /* left as reported */ }

  // ---- request guard (same rules as account-policy.js isRestrictedAccountRequest) ----
  const X_FIELDS = /(?:^|[?&{,\s"])"?(?:screen_name|username|email|email_address|phone|phone_number|password|current_password|new_password|password_confirmation)"?\s*[=:]/i;
  const normPath = value => {
    const url = new URL(value, location.href);
    let path = url.pathname;
    for (let i = 0; i < 3; i++) { try { const d = decodeURIComponent(path); if (d === path) break; path = d; } catch { break; } }
    return path.replace(/\\/g, '/').replace(/\/{2,}/g, '/').toLowerCase();
  };
  const restricted = (value, method, body) => {
    if (ROLE === 'super_admin') return false;
    if (['GET', 'HEAD', 'OPTIONS'].includes(String(method || 'GET').toUpperCase())) return false;
    let path;
    try { path = normPath(value); } catch { return false; }
    if (isX) {
      if (/\/(?:account|account_settings)\/(?:update|change|deactivate|delete|remove)(?:\.|\/|$)/.test(path)
        || /\/account\/(?:sessions|login_verification|password|change_password|email|phone|screen_name|username|deactivate)/.test(path)
        || /\/(?:change_password|password_reset|change_email|change_phone|change_screen_name)(?:\.|\/|$)/.test(path)
        || /\/graphql\/[^/]+\/[^/]*(?:updateaccount|changepassword|deactivateaccount|revokesession|logout|changeemail|changephone|changescreenname|changeusername)/.test(path)
        || /\/account\/logout(?:\.|\/|$)/.test(path)) return true;
      if (/\/(?:account|account_settings)\/settings(?:\.|\/|$)/.test(path)) {
        if (typeof body !== 'string') return true;
        let text = body;
        try { text = decodeURIComponent(body.replace(/\+/g, ' ')); } catch { /* raw */ }
        return X_FIELDS.test(text);
      }
      return false;
    }
    return /^\/api\/v\d+\/auth\/logout\/?$/.test(path)
      || /^\/api\/v\d+\/users\/@me(?:$|\/(?:settings|settings-proto|profile|connections|mfa|delete|disable|password|billing|phone|email|consent)(?:\/|$))/.test(path);
  };
  const bodyText = body => {
    if (body == null) return undefined;
    if (typeof body === 'string') return body;
    if (body instanceof URLSearchParams) return body.toString();
    return undefined; // FormData / Blob / stream: unreadable, treated like 1.3.14 does
  };

  // ---- following counter: a follow X confirmed (its own friendships/create call) ----
  // The followed account's id comes from the request (user_id=…) or X's answer (id_str).
  const isFollowRequest = (value, method) => {
    if (!isX || String(method || 'GET').toUpperCase() !== 'POST') return false;
    try { return /\/1\.1\/friendships\/create\.json$/.test(normPath(value)); } catch { return false; }
  };
  const followTarget = body => {
    try { return typeof body === 'string' ? new URLSearchParams(body).get('user_id') : null; } catch { return null; }
  };
  const noteFollow = (target, answer) => {
    let id = target;
    if (!id && answer && typeof answer === 'object') id = answer.id_str;
    if (typeof id === 'string' && /^\d{1,20}$/.test(id)) push('follow', { target: id });
  };

  const nativeFetch = window.fetch;
  window.fetch = function (input, init) {
    let follow = null;
    try {
      const url = typeof input === 'string' ? input : (input && input.url) || String(input);
      const method = (init && init.method) || (input && input.method) || 'GET';
      const body = init ? bodyText(init.body) : undefined;
      if (restricted(url, method, body)) {
        push('blocked-request', { via: 'fetch', method, url: String(url).slice(0, 200) });
        return Promise.reject(new TypeError('Blocked by ARTIKA'));
      }
      const headers = (init && init.headers) || (input && input.headers);
      if (headers) {
        const auth = typeof headers.get === 'function' ? headers.get('authorization')
          : Array.isArray(headers) ? (headers.find(h => String(h[0]).toLowerCase() === 'authorization') || [])[1]
          : headers.Authorization || headers.authorization;
        noteAuth(url, auth);
      }
      if (isFollowRequest(url, method)) follow = { target: followTarget(body) };
    } catch { /* fall through */ }
    const answer = nativeFetch.apply(this, arguments);
    if (follow) {
      answer.then(response => {
        if (!response.ok) return;
        if (follow.target) return noteFollow(follow.target);
        response.clone().json().then(json => noteFollow(null, json), () => {});
      }, () => {});
    }
    return answer;
  };
  const open = XMLHttpRequest.prototype.open;
  const send = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {
    this.__artika = { method, url: String(url) };
    return open.apply(this, arguments);
  };
  const setHeader = XMLHttpRequest.prototype.setRequestHeader;
  XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    if (String(name).toLowerCase() === 'authorization' && this.__artika) noteAuth(this.__artika.url, value);
    return setHeader.apply(this, arguments);
  };
  XMLHttpRequest.prototype.send = function (body) {
    const info = this.__artika;
    if (info && restricted(info.url, info.method, bodyText(body))) {
      push('blocked-request', { via: 'xhr', method: info.method, url: info.url.slice(0, 200) });
      setTimeout(() => { try { this.dispatchEvent(new ProgressEvent('error')); } catch { /* ignore */ } }, 0);
      return;
    }
    try {
      if (info && isFollowRequest(info.url, info.method)) {
        const target = followTarget(bodyText(body));
        this.addEventListener('load', () => {
          if (this.status < 200 || this.status >= 300) return;
          if (target) return noteFollow(target);
          let json = null;
          try { json = this.responseType === 'json' ? this.response : JSON.parse(this.responseText); } catch { /* no id */ }
          noteFollow(null, json);
        });
      }
    } catch { /* never stop the request */ }
    return send.apply(this, arguments);
  };

  // ---- notifications ----
  const NativeNotification = window.Notification;
  function ArtikaNotification(title, options) {
    push('notification', { title: String(title).slice(0, 120), body: String((options && options.body) || '').slice(0, 200) });
    return { close() {}, addEventListener() {}, removeEventListener() {} };
  }
  ArtikaNotification.permission = 'granted';
  ArtikaNotification.requestPermission = () => Promise.resolve('granted');
  try { window.Notification = ArtikaNotification; } catch { /* read-only */ }
  void NativeNotification;

  // ---- unread counts from the title (every 4 s, as 1.3.14) ----
  let lastCount = null;
  setInterval(() => {
    const match = /^\((\d+)\+?\)/.exec(document.title || '');
    const count = match ? Number(match[1]) : 0;
    if (count !== lastCount) { lastCount = count; push('badge', { count, title: document.title.slice(0, 80) }); }
  }, 4000);

  // ---- login autofill (as 1.3.14 workspace-input-preload.js) ----
  // Only the named service's top-level login form, each step once, only with a login the
  // app provided for this profile.
  // X's sign-in form also appears on its start page and /i/jf/onboarding/web now.
  const loginService = () => {
    if (location.origin === 'https://discord.com' && location.pathname === '/login') return 'discord';
    if (location.origin === 'https://x.com' && ['/', '/login', '/i/flow/login', '/i/jf/onboarding/web'].includes(location.pathname)) return 'x';
    return null;
  };
  // Shown to the user: X keeps an invisible (opacity 0) password field over its sign-in
  // form for password managers, which must not count as the password step.
  const visible = el => {
    if (!el || !el.isConnected || el.getClientRects().length === 0) return false;
    for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (style.visibility === 'hidden' || style.display === 'none' || Number(style.opacity) === 0) return false;
    }
    return true;
  };
  const completed = new Set();
  let lastService = null;
  setInterval(() => {
    try {
      const service = loginService();
      if (service !== lastService) { lastService = service; completed.clear(); }
      if (!service || !provided || provided.service !== service) return;
      // X's 2FA step, after the password: one numeric code field. The code changes every
      // 30 s; the app hands over the current one every few seconds.
      if (service === 'x' && completed.has('password') && !completed.has('code') && provided.code) {
        const codeField = [...document.querySelectorAll('input[data-testid="ocfEnterTextTextInput"],input[inputmode="numeric"],input[autocomplete="one-time-code"]')].find(visible);
        const asksCode = codeField && /code|authenticat/i.test(document.body.innerText.slice(0, 4000));
        if (codeField && asksCode && !codeField.value) {
          Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(codeField, provided.code);
          codeField.dispatchEvent(new Event('input', { bubbles: true }));
          codeField.dispatchEvent(new Event('change', { bubbles: true }));
          completed.add('code');
          const next = [...document.querySelectorAll('button,[role="button"]')].find(el => visible(el) && ['next', 'log in', 'verify', 'confirm'].includes(el.textContent.trim().toLowerCase()));
          if (next) next.click(); else if (codeField.form) codeField.form.requestSubmit();
          return;
        }
      }
      const identifier = [...document.querySelectorAll(service === 'discord' ? 'input[name="email"]' : 'input[autocomplete~="username"]')].find(visible) || null;
      const password = [...document.querySelectorAll('input[type="password"]')].find(visible) || null;
      const step = password ? 'password' : 'username';
      if (completed.has(step) || (!identifier && !password) || (service === 'discord' && (!identifier || !password))) return;
      if (service === 'x' && password && !completed.has('username')) return;
      const field = password || identifier;
      if (!field.isConnected || (identifier && identifier.value && identifier.value !== provided.username) || (password && password.value)) return;
      const fill = (input, value) => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, value);
        input.dispatchEvent(new Event('input', { bubbles: true }));
        input.dispatchEvent(new Event('change', { bubbles: true }));
      };
      if (identifier) fill(identifier, provided.username);
      if (password) fill(password, provided.password);
      completed.add(step);
      if (service === 'discord') { if (field.form) field.form.requestSubmit(); }
      else {
        // A real button with the step's caption; else the element showing it (X draws
        // "Continue" as a plain div); else submit the form.
        const captions = password ? ['log in'] : ['next', 'continue'];
        const labelled = el => visible(el) && captions.includes(el.textContent.trim().toLowerCase());
        const button = [...document.querySelectorAll('button,[role="button"]')].find(labelled)
          || [...document.querySelectorAll('div,span,p')].filter(e => e.children.length === 0).filter(labelled).map(e => e.closest('[tabindex],div') || e)[0];
        if (button) button.click();
        else if (field.form) field.form.requestSubmit();
      }
    } catch { /* the page changed under us */ }
  }, 1000);

  // ---- ARTIKA shortcuts while a page has the keyboard ----
  // The page can't call the app, so a shortcut is sent as a pop-up request to
  // https://artika.invalid/key/<name>; the app intercepts it and never opens it.
  const nativeOpen = window.open;
  const shortcut = name => { try { nativeOpen.call(window, 'https://artika.invalid/key/' + name, '_blank'); } catch { /* ignore */ } };

  // ---- X's back arrow: back to the page before, never straight to Home ----
  // X's arrow goes to Home when X has no history of its own, as after the page reloaded
  // (a tab opened for another ID, a page brought back after memory saving). It then goes
  // back like the browser does, or, with no history in the page, by the tab's own trail.
  if (isX) {
    document.addEventListener('click', e => {
      const arrow = e.target && e.target.closest && e.target.closest('[data-testid="app-bar-back"]');
      if (!arrow || e.button !== 0) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (window.navigation && navigation.canGoBack === false) shortcut('page-back');
      else history.back();
    }, true);
  }
  window.addEventListener('keydown', e => {
    const k = e.key && e.key.length === 1 ? e.key.toLowerCase() : e.key;
    let name = null;
    if (k === 'F5' && !e.ctrlKey && !e.altKey) { e.preventDefault(); location.reload(); return; }
    if (e.ctrlKey && !e.altKey && !e.metaKey) {
      if (k === 't' && e.shiftKey) name = 'reopen-tab';
      else if (k === 't') name = 'new-tab';
      else if (k === 'w') name = 'close-tab';
      else if (k === 'Tab') name = e.shiftKey ? 'prev-tab' : 'next-tab';
      else if (k === 'l') name = 'address';
      else if (k === 'h') name = 'home';
      else if (/^[1-9]$/.test(k)) name = 'profile-' + k;
      // Zoom, as in Chrome (also the number pad's + and -).
      else if (k === '=' || k === '+') name = 'zoom-in';
      else if (k === '-' || k === '_') name = 'zoom-out';
      else if (k === '0') name = 'zoom-reset';
    }
    if (name) { e.preventDefault(); e.stopImmediatePropagation(); shortcut(name); }
  }, true);

  // Ctrl + mouse wheel zooms (a touchpad pinch arrives the same way): one step per wheel
  // notch, small touchpad movements add up to a step.
  let zoomWheel = 0;
  let zoomWheelAt = 0;
  window.addEventListener('wheel', e => {
    if (!e.ctrlKey || e.altKey || e.metaKey) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    const now = Date.now();
    if (now - zoomWheelAt > 400) zoomWheel = 0;
    zoomWheelAt = now;
    zoomWheel += e.deltaY * (e.deltaMode === 1 ? 33 : e.deltaMode === 2 ? 100 : 1);
    if (Math.abs(zoomWheel) >= 50) {
      shortcut(zoomWheel < 0 ? 'zoom-in' : 'zoom-out');
      zoomWheel = 0;
    }
  }, { capture: true, passive: false });

  window.addEventListener('error', e => push('page-error', { message: String(e.message).slice(0, 200) }));
})();
