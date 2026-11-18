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

## Compared with ARTIKA 1.3.14's engine (same PC, same pages, minutes apart)
`scripts/electron-compare/main.cjs` runs Electron 43.6.0, the version 1.3.14 ships, the way 1.3.14 does: one window, and one `WebContentsView` with its own `persist:` partition per profile. Its shell is a blank page, so its numbers are slightly *below* the real 1.3.14. Electron run 2 is shown; in run 1 Discord hit a network error.

| State (working set, MB) | Super ARTIKA M0 (Tauri, WebView2) | Electron 43 (1.3.14 engine) |
|---|---|---|
| Shell only | 341 | 312 |
| 1 X page | 695 | 862 |
| 3 X pages | **2015** | **1604** |
| 2 X + 1 Discord | **2244** | **1443** |
| 3 X + 1 Discord (1.3.14 keeps all loaded) | n/a (budget 3) | 1725 |
| Everything closed | 361 | 646 |

X load time was 4–27 s in M0 and 4–8 s in Electron. Discord took 24 s in both.

**Conclusion so far: Tauri on Windows doesn't save memory per page.** With one profile it's lighter, and it gives memory back better when pages close. With several profiles open it uses about 400–800 MB *more*, because each profile starts its own WebView2 browser. The page itself (X, Discord) is most of the cost in both engines. **The big saving is the live-page budget:** limiting how many pages stay loaded, plus checking unread counts without loading pages. That works in either engine.

## Shared WebView2 browser for all profiles (the Tauri fix)
`M0_SHARED=1`: X and Discord pages are wry child webviews in **one** WebView2 user-data folder, shared with the shell. They're isolated by WebView2 *profile names* (wry 0.57 `with_profile_name`), so all profiles share one browser, GPU and network process. The isolation check still passes: a cookie set in X 2 isn't visible in X 3.

Same PC, back-to-back runs. All runs passed 10/10 checks.

| State (working set, MB) | M0 shared | M0 separate | Electron 43 (1.3.14 engine) |
|---|---|---|---|
| Shell only | 350 | 350 | 312 |
| 1 X page | **475** | 1132 | 862 |
| 3 X pages | **1488** | 2471 | 1604 (run 1: 1969) |
| 2 X + 1 Discord | **1380** | 2545 | 1443 |
| Everything closed | 525 | 368 | 646 |
| Processes with 3 X pages | 14 | 31 | 12 |

X login page load: about 3 s in shared mode. Discord: 7.6 s.

**Result: with a shared browser, Tauri on Windows is now level with or slightly lighter than 1.3.14's engine.** It's about 5–10 % less with 3 pages, and about 45 % less with one page. Separate browsers per profile cost about 1 GB more for 3 pages, so the real app must use shared mode on Windows. The live-page budget is still the biggest saving: 1.3.14 keeps every profile loaded.

Note: in shared mode the pages are created through wry directly, not Tauri's webview API. M1 keeps this split: Tauri for the shell, a small page-engine layer (`pages.rs`) for site pages. This also gives direct access to WebView2's request filter, which the account guard needs.

## Zorin's engine on a home connection (Ubuntu 22.04 in WSL2 on the home PC)
Ubuntu 22.04.5 is the base of Zorin OS 17. It ran in WSL2 with WSLg on the home PC, so it used the home internet connection. The M0 `.deb` was installed with `apt`, which pulled `libwebkit2gtk-4.1-0 2.50.4-0ubuntu0.22.04.1` from Ubuntu's repository. That is the same package Zorin 17 gets.

**10 / 10 checks passed in both runs.** The two runs used the same user agent: WebKitGTK's own default, `... AppleWebKit/605.1.15 ... Version/60.5 Safari/605.1.15`. A Safari user agent wasn't needed.

| Check | Result |
|---|---|
| X login page, 3 profiles | ✅ about 3 s each, 1.6 s when reopened after suspending |
| Discord login page | ✅ 12.6 s |
| Profile isolation, in-page guard, navigation guard, live-page budget, storage folders | ✅ |

**X works on WebKitGTK.** The earlier GitHub failure was Cloudflare blocking data-centre addresses.

Memory (RSS, MB). Linux RSS counts shared libraries in every process, so these are upper bounds and can't be compared directly with Windows working set:

| State | Total | WebKit web processes | WebKit network processes | App |
|---|---|---|---|---|
| Shell only | 432 | 198 (1) | 48 (1) | 185 |
| 1 X page | 1008 | 677 (3) | 149 (2) | 190 |
| 3 X pages | 2132 | 1574 (7) | 368 (4) | 192 |
| 2 X + 1 Discord | 2441 | 1706 (6) | 498 (5) | 194 |
| All pages suspended | 884 | 204 (1) | **498 (5)** | 194 |

Found and still to fix on Linux:
- **Network processes aren't released on suspend.** Each profile has its own WebKit context, which means its own network process of about 100 MB RSS, and the context stays alive after its page closes. M1 must drop a profile's context when its page is suspended (or pool them), so that suspending really frees memory.
- WebKitGTK 4.1 can't share one network process between isolated profiles (that needs WebKitGTK 6 / GTK 4), so expect roughly one network process per *live* profile.
- Next measurement: Electron 43 in the same Ubuntu with PSS (`scripts/measure-tree.sh`), for a like-for-like Linux comparison.

## Still open
1. **Signed-in use and smoothness on a real old PC.** This needs a person with test X/Discord accounts.
