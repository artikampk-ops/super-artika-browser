<script lang="ts">
  import { onMount } from 'svelte';
  import { api, errorText, events, type SessionView, type StartupView } from './lib/api';
  import Login from './lib/Login.svelte';
  import Logo from './lib/Logo.svelte';
  import Workspace from './lib/Workspace.svelte';

  let startup = $state<StartupView | null>(null);
  let session = $state<SessionView | null>(null);
  let startupError = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let online = $state(true);
  let retryTimer: ReturnType<typeof setTimeout> | undefined;

  async function boot() {
    clearTimeout(retryTimer);
    try {
      const result = await api.startup();
      startup = result;
      session = result.session;
      startupError = result.device_error;
      // Offline with a remembered sign-in, or not registered yet: retry every 10 s (as 1.3.14).
      if (result.offline || result.device_error) retryTimer = setTimeout(boot, 10_000);
    } catch (e) {
      startupError = errorText(e);
      retryTimer = setTimeout(boot, 10_000);
    }
  }

  async function signOut() {
    await api.logout();
    session = null;
    notice = null;
  }

  // Booster signs out first; the result is shown on the sign-in screen.
  async function boost() {
    const r = await api.runBooster();
    session = null;
    const cleaned = r.profiles - r.failed;
    notice = `Booster finished: cleaned ${cleaned} profile${cleaned === 1 ? '' : 's'} and removed ${r.cookies_removed} cookie${r.cookies_removed === 1 ? '' : 's'}${r.failed ? ` (${r.failed} could not be cleaned)` : ''}. Your X and Discord IDs are still signed in. Sign in again to continue.`;
  }

  // Keyboard/mouse input in the app counts as activity for idle logout (reported at most
  // every 10 s).
  let lastReport = 0;
  function activity() {
    const now = Date.now();
    if (session && now - lastReport > 10_000) {
      lastReport = now;
      void api.reportActivity();
    }
  }

  onMount(() => {
    void boot();
    for (const type of ['keydown', 'pointerdown', 'wheel', 'mousemove']) window.addEventListener(type, activity, { passive: true });
    const unlisten = [
      events.session(v => (session = v)),
      events.connection(v => (online = v)),
      events.forcedLogout(reason => {
        session = null;
        notice = reason;
      }),
    ];
    return () => {
      clearTimeout(retryTimer);
      unlisten.forEach(p => p.then(f => f()));
    };
  });
</script>

{#if !startup}
  <div class="splash">
    <Logo height={40} />
    <div class="sweep"></div>
    {#if startupError}<p class="muted">{startupError} Retrying…</p>{/if}
  </div>
{:else if session}
  <Workspace {session} version={startup.version} {online} onSignOut={signOut} onBoost={boost} />
{:else}
  <Login
    deviceId={startup.device_id}
    version={startup.version}
    notice={notice ?? (startup.offline ? 'Offline: can’t reach the ARTIKA server. Retrying…' : startupError)}
    onSignedIn={s => {
      notice = null;
      session = s;
    }}
  />
{/if}

<style>
  .splash { height: 100%; display: grid; place-content: center; justify-items: center; gap: 22px; }
  .sweep { width: 160px; height: 3px; border-radius: 3px; background: linear-gradient(90deg, transparent, var(--accent), transparent); background-size: 200% 100%; animation: sweep 1.2s linear infinite; }
  @keyframes sweep { from { background-position: 200% 0; } to { background-position: -200% 0; } }
  .splash p { max-width: 420px; text-align: center; }
</style>
