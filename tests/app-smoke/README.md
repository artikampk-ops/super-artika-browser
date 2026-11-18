# App smoke test (local)

Runs the installed Super ARTIKA app against a private copy of the ARTIKA server, so nothing
touches the real server. Used on 18 Nov 2026 for the first 0.1.0 check.

1. Create `test-server.json` here, with random passwords. It is git-ignored:
   ```bash
   node -e 'const r=()=>require("crypto").randomBytes(12).toString("base64url");require("fs").writeFileSync("test-server.json",JSON.stringify({ARTIKA_ADMIN_USER:"local-admin",ARTIKA_ADMIN_PASSWORD:"Adm-"+r(),ARTIKA_FIRST_USER:"local-owner",ARTIKA_FIRST_PASSWORD:"Own-"+r(),EMPLOYEE_USER:"local-employee",EMPLOYEE_PASSWORD:"Emp-"+r()},null,2))'
   ```
2. Start the server (in WSL/Linux): `bash run-server.sh`
3. Create the test data: `node seed.cjs seed` (a team lead with 4 X profiles and a Discord account).
4. Start the app against it, with the WebView2 DevTools port open (PowerShell):
   ```powershell
   $env:ARTIKA_SERVER_URL='http://127.0.0.1:8787'; $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--remote-debugging-port=9222'
   & "$env:LOCALAPPDATA\Super ARTIKA\super-artika.exe"
   ```
5. Approve the device: `node seed.cjs approve`. Then drive and inspect the app:
   - `node cdp.cjs login EMPLOYEE_USER EMPLOYEE_PASSWORD`
   - `node cdp.cjs list`
   - `node cdp.cjs shot tauri.localhost home.png`
   - `node cdp.cjs eval x.com "location.href"`
   - `node cdp.cjs click "<button text>"` clicks the first shell button with that text

What the 0.1.0 run checked:
- An unapproved device is refused, with the device ID in the message.
- After approval, sign-in reaches Home with the right profiles.
- X and Discord open in the content area.
- The in-page and navigation guards block account changes.
- Only 3 pages stay loaded.
- Memory with 2 X pages + Discord: 1424 MB.
- The remembered sign-in survives a restart and is encrypted on disk.
- Sign-out removes the remembered sign-in.

What the 0.2.0 run checked (People and X profiles screens), signed in as the owner (super admin):
- People shows the whole tree, online status, and a person's details and workspace.
- "Add" creates an employee under the team lead; only valid roles and managers are offered.
- An admin can create an X profile for a person, lock and unlock them, and assign a profile
  to several people from X profiles. Assigning one to yourself shows it in your sidebar at once.
- Opening a team member's profile loads it with their own sign-in, labelled with their name in
  the toolbar and listed under "Team pages".

Signed in as the team lead:
- They see only themselves and their own team. There is no X profiles screen, and they have
  no admin buttons.
- They can unlock their employee.
- The account guard still applies on the employee's X page: the password page is redirected
  and account-settings requests are blocked.

## 0.3–0.6 runs (18–19 Nov 2026)

Linux (WSL Ubuntu 22.04, WebKitGTK 2.50.4) with `linux-suspend.sh`, driven by xdotool:
- Pages sit in the content area beside the sidebar (Tauri stacks child webviews on Linux;
  the app places them itself).
- Opening a 4th X profile suspends the oldest. Its WebKit network process (~100 MB) is
  ended and comes back when the profile opens again. Its cookies stay on disk.
- The Ctrl+1–4 shortcuts work while an X page has the keyboard.
- WSLg gives a window the keyboard only when it opens, so `login` restarts the app.

Windows (CDP driver):
- Tabs: Ctrl+T, Ctrl+W, Ctrl+Tab and Ctrl+L pressed inside the X page work, and a page's
  `window.open` becomes a tab. The budget suspends the least recently used tab. Tabs
  come back, asleep, after a restart.
- Notifications: a page `Notification` reaches the Inbox within 4 s. "(3) Home / X" in
  the title shows as 3 beside the profile.

Session transfer, using test cookies (`auth_token`, `artika_marker`):
- The owner (admin) on Windows sends the team lead's X Alpha.
- It is received both by the team lead on Linux (WSL) and by the team lead on Windows.
- In both cases it replaced a different local copy, kept the `.x.com` domain, and stayed
  HttpOnly.
- X deletes a fake `auth_token` as soon as an X page loads, so the check uses the marker
  cookie.

Not covered (needs real accounts): sending a Discord sign-in, and X's unread count for
suspended profiles.

## 0.7–0.9 runs (19 Nov 2026)

Hand-over (`handover-e2e.cjs` plays ARTIKA 1.3.15 with its own exporter module):
- **Windows (real DPAPI):** Super ARTIKA started already signed in as the team lead, on
  the handed-over device. No new device appeared for approval. It brought X Alpha's
  cookie (`.x.com`), the saved tab and the transfer key across, and deleted the
  hand-over files.
- **Linux (WSL):** the same with a Linux-style key file. Both profiles were installed,
  including the Discord token, which needed a hidden discord.com page.

Booster:
- **Windows:** another site's cookie was removed from X Alpha's store; all 10 X cookies
  stayed.
- **Linux (`linux-boost.sh`):** the same, and the WebKit cache folder was removed.

Idle logout (`ARTIKA_IDLE_LOGOUT_MINUTES=2`): signed out after 2 minutes with the
message. Scripted clicks don't count as input.

Saved logins and autofill:
- The owner saved X Alpha's login (shown correctly for 15 s) and sent X Alpha with it.
- The team lead's PC received it. When X Alpha showed X's sign-in, the form filled the
  username and pressed "Continue", then filled the password.
- X's sign-in has changed since 1.3.14, which would no longer have filled it: it now
  lives on `x.com/` and `/i/jf/onboarding/web`, uses `autocomplete="username webauthn"`,
  has an invisible password field, and draws "Continue" as a div.

ID Manager: opens with the user's profiles and toggles. Creating it from the main thread
hung on Windows (fixed in 0.9.1).

Mass unfollow: the queue and panel are in X pages. A real run needs a real X account.

WSLg tips:
- A Linux window gets the keyboard only when it opens.
- Start the app with `GDK_BACKEND=x11` so xdotool can see it.
