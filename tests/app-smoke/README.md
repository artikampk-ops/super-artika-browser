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
