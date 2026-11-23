<script lang="ts">
  import { api, errorText, type SessionView } from './api';
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';
  import ThemeSwitch from './ThemeSwitch.svelte';

  let { deviceId, version, notice = null, onSignedIn }: { deviceId: string | null; version: string; notice?: string | null; onSignedIn: (s: SessionView) => void } = $props();

  // The last username that signed in on this PC is filled in again (never the password).
  const REMEMBERED = 'artika.lastUsername';
  function remembered(): string {
    try {
      return localStorage.getItem(REMEMBERED) ?? '';
    } catch {
      return '';
    }
  }
  let username = $state(remembered());
  let passwordInput = $state<HTMLInputElement | null>(null);
  let usernameInput = $state<HTMLInputElement | null>(null);
  $effect(() => {
    // Straight to the password when the username is already there.
    (username ? passwordInput : usernameInput)?.focus();
  });
  let password = $state('');
  let showPassword = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!username.trim() || !password) {
      error = 'Enter your username and password.';
      return;
    }
    busy = true;
    error = null;
    try {
      const session = await api.login(username, password);
      password = '';
      try {
        localStorage.setItem(REMEMBERED, username.trim());
      } catch {
        /* not remembered this time */
      }
      onSignedIn(session);
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="split">
  <aside class="art" aria-hidden="true">
    <svg class="lines" viewBox="0 0 400 400" preserveAspectRatio="none">
      {#each Array.from({ length: 14 }) as _, i}
        <path d="M{-40 + i * 34} 420 C {80 + i * 20} {260 - i * 6}, {200 + i * 8} {180 + i * 4}, {440} {40 + i * 22}" />
      {/each}
    </svg>
    <div class="tag">
      <h2>One workspace for every X and Discord profile.</h2>
      <p>Fast on every PC in the office.</p>
    </div>
  </aside>

  <main class="panel">
    <div class="top"><ThemeSwitch /></div>
    <form onsubmit={submit} class="form" autocomplete="off">
      <Logo height={34} />
      <div>
        <h1>Sign in</h1>
        <p class="muted">Use your ARTIKA username and password.</p>
      </div>
      {#if notice}<div class="error" role="status">{notice}</div>{/if}
      <div class="field">
        <label for="username">Username</label>
        <input id="username" bind:this={usernameInput} bind:value={username} autocomplete="username" autocapitalize="off" spellcheck="false" disabled={busy} />
      </div>
      <div class="field">
        <label for="password">Password</label>
        <div class="pw">
          <input id="password" bind:this={passwordInput} type={showPassword ? 'text' : 'password'} bind:value={password} disabled={busy} />
          <button type="button" class="icon-btn" onclick={() => (showPassword = !showPassword)} aria-label={showPassword ? 'Hide password' : 'Show password'}>
            <Icon name={showPassword ? 'eyeOff' : 'eye'} />
          </button>
        </div>
      </div>
      {#if error}<div class="error" role="alert">{error}</div>{/if}
      <button class="btn primary" type="submit" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</button>
    </form>
    <footer class="muted">
      <span>Device {deviceId ?? 'not registered'}</span>
      <span>Super ARTIKA {version}</span>
    </footer>
  </main>
</div>

<style>
  .split { display: grid; grid-template-columns: minmax(320px, 46%) 1fr; height: 100%; }
  .art { position: relative; overflow: hidden; background: linear-gradient(150deg, #2a0f1f 0%, #6d1946 55%, #e54491 130%); color: #fff; display: flex; align-items: flex-end; padding: 48px; }
  .lines { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0.35; }
  .lines path { fill: none; stroke: #ffd3e8; stroke-width: 1; }
  .tag { position: relative; max-width: 420px; }
  .tag h2 { font-size: 30px; line-height: 1.15; }
  .tag p { opacity: 0.8; margin: 10px 0 0; }
  .panel { display: grid; grid-template-rows: auto 1fr auto; padding: 20px 28px; background: var(--bg); }
  .top { display: flex; justify-content: flex-end; }
  .form { align-self: center; justify-self: center; width: min(380px, 100%); display: grid; gap: 18px; }
  .form h1 { font-size: 26px; }
  .form p { margin: 4px 0 0; }
  .pw { position: relative; }
  .pw input { width: 100%; padding-right: 44px; }
  .pw .icon-btn { position: absolute; right: 5px; top: 5px; }
  footer { display: flex; justify-content: space-between; font-size: 12px; }
  @media (max-width: 860px) { .split { grid-template-columns: 1fr; } .art { display: none; } }
</style>
