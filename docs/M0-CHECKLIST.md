# M0 — feasibility gate

**Question M0 answers:** can Rust + Tauri run X and Discord well on our old PCs (early Core i3, 4 GB RAM, Zorin OS and Windows 10), with isolated profiles, the account guard and a live-page budget, using clearly less memory than ARTIKA Browser 1.3.14?

The M0 app (`spike/m0`) is throwaway test code. It has no sign-in to the ARTIKA server; you sign in to X and Discord directly inside each test profile.

## Get the test app
1. Open this repo's **Releases** on GitHub, open the private prerelease **M0 test build (latest)** (tag `m0-latest`; every push to master replaces its files), and download:
   - Windows: the NSIS installer `Super ARTIKA M0_0.0.1_x64-setup.exe`
   - Zorin: the `.AppImage` or the `.deb`

   Or use the GitHub CLI: `gh release download m0-latest -R artikampk-ops/super-artika-browser`
2. Windows: run the installer. It installs WebView2 if missing (Windows 10 normally already has it).
3. Zorin: `chmod +x *.AppImage` then run it, or `sudo apt install ./super-artika-m0_*.deb`. The .deb pulls in `libwebkit2gtk-4.1-0`.
   - Write down the WebKitGTK version: `apt policy libwebkit2gtk-4.1-0`.

## What the app shows
- Top row: 10 test profiles (X 1–8, Discord 1–2). Each has its own storage folder. A green dot means its page is loaded ("live"); ⓒ means its X cookies are kept for the background unread check.
- **Live pages**: how many pages stay loaded at once (default 3). Opening one more suspends the least recently used page. Suspended profiles keep their sign-in.
- **User agent**: engine default / Safari / Chrome. Use this if X refuses to open on Zorin.
- **Cookie probe**: lists the active profile's cookie *names* and checks that a cookie can be written and read back.
- **Unread probe**: reads X's unread counts for the active X profile using only its cookies.
- **Log**: shows every event and the path of `m0-measurements.csv`. The app appends memory figures to that file every 10 s.

## Tests (do each on the Zorin PC and on the Windows 10 PC)
Record ✅ / ❌ and notes in the results table below.

| # | Test | How |
|---|------|-----|
| 1 | X opens | Open **X 1**. The login page or home timeline loads. If not, switch User agent to Safari, then Chrome, and retry. Note which works. |
| 2 | X sign-in | Sign in to a test X account in X 1. |
| 3 | X daily use | Scroll home, open a post, play a video, open DMs, send a DM, post or reply. |
| 4 | Profiles isolated | Open **X 2**: it must be signed out. Sign in to a second account. Switch back to X 1: still the first account. |
| 5 | Sign-in survives restart | Quit the app and start it again, then open X 1 and X 2: both still signed in. |
| 6 | Discord | In **Discord 1**: sign in (QR or password), read a channel, send a message, join voice for 1 minute. |
| 7 | Guard: navigation | In X, go to `x.com/settings/password` in the address box. It must be blocked and redirected to privacy settings ("blocked-navigation" in the Log). In Discord, open User Settings: note what happens. |
| 8 | Guard: requests | In X, open Settings → Your account → change username (if the page opens): saving must fail ("blocked-request" in the Log). |
| 9 | Cookies | Click **Cookie probe** in X 1: `auth_token` and `ct0` appear in the names, `probe_read_back` is true. |
| 10 | Unread without a page | Open X 1, then suspend it (Suspend active). Click it again only after 2 minutes. Meanwhile the Log should show "background-badge" for X 1 every 60 s with `ok: true` and the counts. |
| 11 | Live-page budget | With Live pages = 3, open X 1 → X 2 → X 3 → X 4. X 1 is suspended automatically. Go back to X 1: it reloads, still signed in. |
| 12 | Notifications | Have someone DM or mention the X account; "page:notification" or "page:badge" shows in the Log while its page is live. |
| 13 | Smoothness | Subjective: is scrolling and typing smooth? Compare with 1.3.14 on the same PC. Note stutters. |

## Memory measurement (same PC, same accounts, both apps)
Close everything else. Use the same 10-profile setup in both apps.

1. **ARTIKA 1.3.14** with 10 profiles assigned: sign in, wait until all profiles are warmed, use X 1 for 2 minutes, then leave it idle.
   - Windows: `powershell -ExecutionPolicy Bypass -File scripts\measure-tree.ps1 -Name "ARTIKA Browser" -Minutes 15 -Out artika-1.3.14.csv`
   - Zorin: `bash scripts/measure-tree.sh artika-browser 15 artika-1.3.14.csv`. If nothing is found, check the name with `ps -eo comm | sort -u | grep -i artika`.
2. **M0** with Live pages = 3: open X 1, X 2, X 3 and Discord 1 (this suspends X 1), use X 2 for 2 minutes, then leave it idle.
   - Windows: `... -Name "super-artika-m0" -Out m0.csv`
   - Zorin: `bash scripts/measure-tree.sh super-artika-m0 15 m0.csv`
3. Repeat M0 with Live pages = 1 and = 5.
4. Attach the CSV files and the app's own `m0-measurements.csv` to the results.

## Results

| Item | Zorin | Windows 10 |
|------|-------|------------|
| PC (CPU / RAM / OS version) | | |
| WebKitGTK / WebView2 version | | |
| Tests 1–13 | | |
| User agent that works for X | | |
| 1.3.14 memory, idle after 15 min (MB) | | |
| M0 memory, budget 3 (MB) | | |
| M0 memory, budget 1 / 5 (MB) | | |
| Smoothness vs 1.3.14 | | |

## Decision
- **Go with Tauri on both OSes** if tests 1–11 pass on both and M0 uses clearly less memory.
- **Windows Tauri + Linux CEF** if WebKitGTK fails X or Discord on Zorin (test 1, 3 or 6). The fallback is a Rust shell with an embedded Chromium engine (tauri-apps/cef-rs), tested in a short M0b.
- Either way, the live-page budget and the cookie-based unread check (tests 10–11) go into the real app.

## Known limits of the M0 app (by design)
- Pop-up windows (for example "Sign in with Google") use the engine's default behaviour. The real app opens them as tabs.
- The Windows build uses one WebView2 browser process per live profile (separate data folders). Sharing one browser process between profiles (WebView2 profile names, wry 0.55 `with_profile_name`) is not exposed by Tauri 2.12 yet; it can save more memory and will be tested in M1.
- The Discord unread check without a page is not in M0. It needs the Discord token, which comes with session transfer (M3).
- The Linux request guard here is the in-page fetch/XHR guard only. The WebKit web-process extension is a later step.
