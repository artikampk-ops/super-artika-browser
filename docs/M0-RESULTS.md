# M0 results (18 Nov 2026)

These come from the M0 self-test (`M0_AUTOTEST=1`). It opens X and Discord without signing in, checks the account guard, profile isolation and the live-page budget, and measures memory.

## Runs

| Where | Engine | Checks passed | X | Discord |
|---|---|---|---|---|
| Home PC, Windows 11, home internet | WebView2 157 | **10 / 10** | ✅ login page in 4–27 s | ✅ 24 s |
| GitHub, Windows Server | WebView2 131 | 6 / 10 | ❌ Cloudflare "verify you are not a bot" | ✅ 10 s |
| GitHub, Ubuntu 22.04 (Zorin 17 base), engine-default UA | WebKitGTK 2.50.4 | 6 / 10 | ❌ Cloudflare check | ✅ |
| GitHub, Ubuntu 22.04, Safari UA | WebKitGTK 2.50.4 | 6 / 10 | ❌ Cloudflare check | ✅ |

**X failing on GitHub isn't an engine problem.** X puts GitHub's data-centre addresses behind a Cloudflare bot check, and it did that to WebView2 (Chromium) as well. On Linux, after the guard's redirect, X still served its sign-in flow (`/i/jf/onboarding/web?mode=login`) to WebKitGTK. Whether X works on WebKitGTK from a normal connection is still **unproven**: it needs a run on a real Zorin PC or a Linux VM on a home connection.

These passed everywhere:
- Discord loads.
- Profiles are isolated: a cookie set in X 2 doesn't appear in X 3.
- The in-page guard blocks an account-settings POST but lets normal requests through.
- The navigation guard blocks `x.com/settings/password`.
- The live-page budget works: opening a 4th page suspends the least recently used one.
- Every profile gets its own storage folder.

## Memory (home PC, Windows, whole app process tree, working set)

| State | MB | Processes |
|---|---|---|
| Shell only | 341 | 7 |
| 1 X page | 695 | 13 |
| 3 X pages | 2015 | 30 |
| 2 X + 1 Discord (budget 3) | 2244 | 30 |
| All pages suspended | 361 | 7 |

What this shows:
- **Suspending works.** Memory falls back to the shell level (361 MB) once pages are suspended, so the live-page budget really caps memory.
- **Each profile currently starts its own WebView2 browser.** That means a separate browser, GPU and network process set per profile, adding roughly 6–9 processes and about 300–600 MB per live profile. ARTIKA 1.3.14 (Electron) runs all partitions inside one browser process.
- WebView2 can isolate profiles while sharing one browser process. That uses "profile names" (wry 0.55 `with_profile_name`), which Tauri 2.12 doesn't expose yet. This is now the main memory item to solve in M1.
- Working set double-counts shared memory, so treat these as upper bounds.
- The GitHub Linux memory numbers in the first run were wrong: Linux threads were counted as processes. That's fixed in `memory.rs`.

## Still open
1. **Electron comparison on the same PC:** run 1.3.14's engine with the same 3 X pages + Discord and measure it the same way.
2. **X on WebKitGTK from a home connection:** run the AppImage on a Zorin PC, or in a Linux VM or WSL on this PC: `M0_AUTOTEST=1 M0_AUTOTEST_EXIT=1 ./Super.ARTIKA.M0_0.0.1_amd64.AppImage`. The report is written to `~/.local/share/com.artika.super.m0/m0-report.md`.
3. **Shared WebView2 browser process for all profiles** (profile names), then measure again.
4. **Signed-in use and smoothness on a real old PC.** This needs a person with test X/Discord accounts.
