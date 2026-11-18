# Super ARTIKA Browser — rebuild plan

## Context
ARTIKA Browser 1.3.14 (Electron 43 + React, repo `artika-control-plane`) is too heavy for the users' PCs: early Core i3 era, 64-bit, **4 GB RAM**, running **Zorin OS** or **Windows 10**, with users switching between **many X/Discord profiles** all day. The user wants a new app, **Super ARTIKA Browser**, in a **new repo**, written in **Rust + Tauri 2**. Must stay compatible: the **Render server + SQLite DB** (no breaking API changes) and **users' local data** (X/Discord sign-ins carry over). Users move over through **one last 1.3.x update that hands over** to the new app. Platforms: Zorin/Ubuntu, Windows 10, Android (later milestone). An earlier attempt with a non-Chromium engine failed because X would not open, so engine feasibility is proven first (M0) before anything else is built.

### Where the weight really comes from (shapes the design)
- Each X or Discord page costs ~250–500 MB whatever the engine; Electron itself adds ~150–250 MB (bundled Chromium, Node, a React shell renderer).
- 1.3.14's `warmWorkspace` opens **every assigned X profile in the background** so notifications arrive. With many profiles that is several GB, which is the main reason 4 GB PCs struggle. Hidden tabs are only throttled; nothing is ever unloaded, and there's no tab cap.
- So the biggest wins are architectural: **a live-page budget** (only a few pages truly loaded, the rest suspended), **background notifications without loading pages**, and a tiny native shell. Tauri gives the small shell; the budget gives most of the savings.
- Engine per OS under Tauri: **Windows → WebView2** (Edge's Chromium, already installed on Windows 10, so nothing is bundled). wry 0.55 has `with_profile_name`, which keeps profiles isolated while sharing **one** browser process. **Linux → WebKitGTK** (system package), which is the risky one for X and Discord.

## Target architecture
New private repo `artikampk-ops/super-artika-browser`:
```
src-tauri/            Rust core (Tauri 2, wry 0.55+)
  crates/api          Typed client for the existing Render API (reqwest + rustls)
  crates/policy       Site-guard + account-policy rules, pure functions (ported from site-guard.js / account-policy.js)
  crates/transfer     Session-transfer envelope (RSA-OAEP-SHA256 + AES-256-GCM, AAD artika-session-v1:…), byte-compatible with today
  crates/store        Local state: SQLite (rusqlite) + OS-protected secrets (DPAPI / libsecret via keyring, file-key fallback)
  crates/engine       Webview abstraction: ProfileStore (cookies, storage dir/profile name), Tab, request filter, init scripts
                      impl: webview2.rs (Windows), webkitgtk.rs (Linux); fallback impl cef.rs (tauri-apps/cef-rs) only if M0 fails on Linux
  app/                Tauri commands (replaces preload IPC), workspace manager, live-page budget, notifier, updater, idle, booster, storage budget
ui/                   Shell UI: Svelte 5 + TypeScript + Vite (small runtime); design tokens ported from styles/artika-ui.css (light/dark)
inject/               Scripts injected into X/Discord pages (TS → one bundle): in-page guard, notification hooks, X toolbar, unfollow queue, login autofill
tests/                contract tests vs server, e2e (tauri-driver/WebDriver)
```
Key design points:
- **One window.** The shell UI is a single small webview (sidebar, tabs, address bar, Home, admin screens). Site pages are child webviews positioned under it (Tauri multiwebview), mirroring today's WebContentsView + `setBrowserViewBounds`.
- **Profiles.** One isolated store per X profile and per Discord account, keyed as today (`x-user-<uid>-profile-<pid>`, `discord-user-<uid>-account-<id>`). Windows uses WebView2 profile names in one shared environment. Linux uses one data directory per profile.
- **Live-page budget.** Default 3 live pages (configurable, and lowered automatically when free RAM is under 15%). The least-recently-used tab is suspended: its webview is destroyed, its URL/title/favicon kept, and it reloads on click. Its cookies and storage stay on disk, so it stays signed in. This replaces "warm all profiles".
- **Background notifications.** A Rust notifier polls each profile's unread counts over plain HTTPS using that profile's cookies (X badge-count endpoint; Discord via REST read-states), every 60 s, with no page loaded. Live pages also report through the in-page hooks, as today. Inbox is capped at 200 items, de-duplicated within 15 s, as today.
- **Request filtering.** Windows: WebView2 `WebResourceRequested` blocks non-GET X/Discord account endpoints and can read POST bodies (parity with `onBeforeRequest`). Linux: navigation blocking + a WebKit web-process extension `send-request` hook (URL-level), plus the in-page fetch/XHR guard. Body-level checks on Linux depend on the in-page guard; this gap is accepted unless M0 finds better.
- **Shell UI.** Admin/team screens are rebuilt in Svelte, taking behaviour from the React components (UserManagement, ProfileManager, SavedLogins, Directory, SearchBar, TeamDashboard). Dead code is dropped (`src/renderer/`, FullscreenView, SessionManager, unused IPC names).

## Server and data
- **Server and DB stay unchanged.** The new app is just another client of the same endpoints: `/api/register`, `/api/auth/*`, `/api/client/*`, `/api/app/*`, session-key and bundle endpoints. It sends platform `windows`/`linux` so device sections keep working. The Android app is untouched.
- Optional, additive only: nothing is required. The updater uses a static `latest.json` (below), so `/api/update` and `client-release.json` keep serving 1.3.x.
- **Local data hand-over (M5).** A final ARTIKA **1.3.15**, shipped via the existing feed, writes a hand-over file encrypted with the OS (DPAPI / file key) for the new app. It contains:
  - device id + device token, so there's **no re-approval**
  - the session-transfer RSA key, so admin-published bundles stay valid
  - the remembered app login
  - per-profile cookies from every `persist:artika-*` partition
  - Discord tokens (already in the `profile-sessions` snapshot)
  - `workspace-tabs.json`

  1.3.15 then installs Super ARTIKA (Windows: NSIS silent install; Linux: AppImage to `~/Applications` + desktop entry). Super ARTIKA imports the file on first start: it sets cookies into each profile's store and installs Discord tokens through an init script, then deletes the file. **Not portable:** X IndexedDB (DM encryption keys), so users may need to re-enter their X chat PIN. The old app's data is left in place for rollback.
- Fallback for anyone the hand-over misses: register as a new device (admin approves), then admins re-push sessions with the existing transfer (needs no new code).

## Milestones (each one ships something)
- **M0 — Feasibility gate (1–2 weeks, throwaway code).**
  - Build a Tauri app with 3 isolated profiles. Test on a real old Zorin PC and a real old Windows 10 PC: X sign-in, home timeline, DMs, video; Discord sign-in, voice/text.
  - Check that cookie read/write works per profile, that blocked URLs and POSTs can be stopped, and that the badge-count poll works with the profile's cookies.
  - Measure RAM/CPU against 1.3.14 with 10 profiles assigned.
  - **Exit:** a numbers sheet. If WebKitGTK can't run X or Discord on Zorin, Linux switches to the `cef.rs` engine implementation (Rust shell, Chromium engine) while Windows stays on WebView2. This is decided here with the user.
  - Also survey GitHub references: tauri-apps/wry and cef-rs, tauri-plugin-updater, tauri-action, and Ferdium (multi-account app features).
- **M1 — Skeleton + release pipeline.**
  - Repo, CI, signed builds, updater, `latest.json` promotion.
  - Device registration (new device), login, restore login, workspace fetch, Home with profile cards, light/dark theme.
  - **Ships:** an internal alpha that installs and updates itself on both OSes.
- **M2 — Browsing core.**
  - Profiles, Chrome-style tabs, live-page budget, popups as tabs, shortcuts (Ctrl+1–9/T/W/Tab/L, F5), context menu, permissions, forced dark mode, tab restore, offline retry.
  - Policy crate + in-page guard (all blocked X/Discord paths and endpoints, with super_admin exempt), idle logout (env/config minutes; off by default as today), 15-s maintenance/role re-check with forced logout.
  - **Ships:** a pilot for a few employees, side-by-side with 1.3.x (separate data dir; admin re-pushes their sessions).
- **M3 — Sessions, notifications, upkeep.**
  - Receive X/Discord bundles (15-s poll, rollback on failure, Discord token check + backoff 30 s→10 min). Admin send: single, bulk, with progress.
  - Notification centre + background notifier. Booster (clear caches and non-ID cookies, keep sign-ins). Storage budget (2 GiB, trim to 90%), clear cache on exit, low-memory page release.
  - **Ships:** a pilot that covers employees' full daily use.
- **M4 — Management features.**
  - User management (create/update/delete, reset password, maintenance, hierarchy rules per role), profiles + assignments, Discord accounts, Directory/SearchBar/TeamDashboard, opening a subordinate's workspace.
  - Saved-login vault + autofill (super_admin), ID Manager window (Alt+Space), X mass unfollow.
  - **Ships:** feature parity for admins and team leads.
- **M5 — Hand-over.**
  - 1.3.15 exporter + Super ARTIKA importer, tested on copies of real profiles.
  - Pilot 3–5 PCs per OS, then publish 1.3.15 on the old feed. Keep 1.3.x releases available for rollback for 30 days.
- **M6 — Android (separate decision).** Keep the current GeckoView app (it works against the same server). Later, evaluate Tauri 2 Android with AndroidX WebView multi-profile; the shared `api`/`transfer`/`policy` crates make that port cheaper.

## Testing
- **Rust unit tests:**
  - Policy rules: port the cases from `desktop/src/main/*.test.js` (site-guard, account-policy) as shared test vectors.
  - Transfer envelope round-trips **and** decrypts envelopes produced by the current JS/Python code (fixtures generated from `session-transfer.js` and `server/test_session_transfer.py`).
  - Storage budget and live-page budget logic.
- **Contract tests in CI:** start the real `server/artika_admin.py` (stdlib only; loopback is allowed without HTTPS) with a temp DB, then drive register → approve → login → workspace → session keys → bundles from the Rust `api` crate.
- **UI:** Vitest + Testing Library for shell screens.
- **E2E:** tauri-driver/WebDriver smoke on Windows and Linux CI (sign-in against a local server, open a profile, open/close tabs, blocked URL redirects). Real X/Discord pages are not loaded in CI.
- **Performance budget (manual, each milestone):** a script records RAM, CPU and start time on the two reference old PCs. A release fails if it's worse than the M0 baseline.
- **Release checklist:** a manual pass on real X/Discord accounts (sign-in kept, settings blocked, notifications, transfer).

## Releases
- **CI** (`tauri-apps/tauri-action`): Windows on windows-2022 (NSIS installer that bootstraps the WebView2 runtime if missing); Linux on ubuntu-22.04 (AppImage for auto-update + .deb, glibc compatible with Zorin 17). Rust + UI tests and the contract tests run first.
- **Push to `master`** → private prerelease `build-X.Y.Z` in `super-artika-browser` (same model as today).
- **Promotion** is a manual-dispatch workflow (replacing today's hand-copying). It copies the assets to public `artikampk-ops/artika-releases` under tag `super-vX.Y.Z` and writes a signed `latest.json`; tauri-plugin-updater checks that file.
- **Signing:** the updater signing key and an optional Authenticode cert live in GitHub secrets. The Ed25519 feed signature that is unused today becomes mandatory.
- **Linux update path:** AppImage installs self-update; .deb installs are told to update via the AppImage or a reinstall. Windows portable build: dropped unless the user needs it.

## Housekeeping found during the study (to do in the old repo, separately)
- `desktop/LINUX_BUILD.md` contains a plaintext admin username/password. Remove it and rotate that password.
- `desktop/src/main/update-public-key.pem` and `scripts/sign-release.cjs` are referenced but the current client doesn't have them, so update signatures aren't checked today.

## Verification that this plan is done
The user approves this plan. Implementation starts with M0, whose numbers sheet is reviewed with the user before M1.

---
## Appendix — feature inventory of ARTIKA 1.3.14 (parity checklist)
- **Login & roles:**
  - Server login via `POST /api/auth/login` with a Device token, giving a Bearer session (12 h sliding, 30 d max). The encrypted `app-login` is restored at start.
  - Roles, server rank 0–5: employee, assistant_team_lead, team_lead, sales_head (single user), admin, super_admin. `role` and `application_role` are separate. Admins see everyone; others see their `parent_id` subtree.
  - Maintenance lock and role change are re-checked every 15 s and force a logout. On logout, views are parked and restored for the same user.
  - Role routing: admins → AdminDashboard; sales_head/team_lead/ATL → TeamDashboard; employee → ProfileSelector.
- **Device registration:**
  - `POST /api/register`; the token is kept with safeStorage. The server requires admin enable + user binding. A Repair flow re-enrols with `recovery:true`.
  - The legacy launcher identity is also accepted. Login screen shows the device ID and "ask admin".
- **Profiles & tabs:**
  - Partitions `persist:artika-x-user-<uid>-profile-<pid>`, `persist:artika-discord-user-<uid>-account-<id>`, plus the legacy Discord partition map.
  - Each tab is a sandboxed WebContentsView; hidden tabs are throttled; no tab cap.
  - Defaults: x.com/home, discord.com/channels/@me.
  - Shortcuts: Ctrl+1–9 (on release), Ctrl+T/W/Tab/L, F5, Win+Esc logout. Zoom 0.25–5.
  - Popups open as tabs. Permissions: notifications go to the in-app centre, clipboard-write is allowed, camera/mic/clipboard-read ask once, fullscreen is denied.
  - Forced dark mode. Tab restore (debounced 750 ms, on user request). Custom context menu. Retry on reconnect.
- **Restricted X/Discord settings:**
  - super_admin exempt only.
  - Blocked X settings paths: account, password, email, phone, sessions, apps, delegate, deactivate, and others. Also `/i/flow/(settings|password_reset|deactivate)` and `/logout`. All Discord settings are blocked.
  - Non-GET account/GraphQL mutations are blocked; `account/settings` bodies with identity fields are blocked. Discord logout and `/users/@me/*` writes are blocked. Requests from a foreign session are cancelled.
  - Redirects go to privacy settings or home. In-page: Discord settings UI hidden, Ctrl+, blocked, X toolbar added, passkey discovery off, page reports itself always visible.
- **Notifications:** `Notification`/`showNotification` hooked, badge scan every 4 s, per-user in-memory inbox (200 cap, 15 s de-dup), bell UI (open/dismiss/read-all/clear), no OS popups.
- **Booster:** after a confirmation, logs out and closes tabs. Clears all non-X/Discord cookies, HTTP cache, cache storage, shader/code caches, service workers and DNS cache. Strips snapshots and resets permissions. Keeps localStorage and IndexedDB, so sign-ins survive.
- **Session transfer:**
  - RSA-3072 key per device. Envelope is AES-256-GCM + RSA-OAEP-SHA256 with AAD `artika-session-v1:<user>:<profile>:<device>`.
  - Recipients: the user, their management chain and all admins. Only admins send. X needs `auth_token`.
  - Discord: token + cookies, token checked against `/api/v10/users/@me`, installed via a hidden window, backoff 30 s→10 min. Bulk send in batches of 100 with progress.
  - Limits: 500 cookies; name/value up to 4096/16384 chars; 3 retries; 12 s timeout; 15 s polling.
- **Auto-updater:**
  - Custom: `/api/update?platform=` with semver + HTTPS + SHA-256 checks; Ed25519 signature is optional and currently off.
  - Windows extracts a zip into `userData/startup-updates` and relaunches it. Linux extracts the AppImage and relaunches; deb installs switch to the AppImage. Progress window; falls back to the installed version on failure.
- **Idle logout:** `ARTIKA_IDLE_LOGOUT_MINUTES` (off when unset), 1 s check, resume-from-sleep check, input in shell or active tab counts. No warning UI. (Android: 5 min.)
- **Memory & storage:** 2 GiB storage limit (trim to 90% at start; cache folders only), 256 MiB disk cache per partition, release memory of hidden pages when free RAM is under 15% (checked every 60 s), cache cleared on exit, snapshots every 30 s. No JS heap caps.
- **Other:**
  - Saved-login vault + autofill (super_admin). ID Manager window (Alt+Space, always on top). X mass unfollow (1.2–2.2 s pacing, stops after 5 failures).
  - Admin: users, profiles, assignments, Discord accounts, hierarchy. Online status (seen within 75 s).
  - Windows data in `%LOCALAPPDATA%\ARTIKA Browser\User Data`; `Local State` hidden.
  - Missing today: single-instance lock, crash handlers, tray (the new app adds a single-instance lock and crash logging).
- **Server (unchanged):** single-file stdlib Python `server/artika_admin.py` on Render (Frankfurt, 1 GB disk), SQLite WAL, admin web panel for device approval/binding/sections, rate limits, audit log, 86 unittest tests.
- **Android (unchanged for now):** Java + GeckoView 158, React UI from `desktop/build` in a WebView, per-profile contexts, Keystore storage, 5-min idle, no Discord transfer.
