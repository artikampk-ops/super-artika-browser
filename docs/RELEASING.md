# Releasing Super ARTIKA

## How a version reaches PCs

1. **Build.** Raise the version in `app/src-tauri/tauri.conf.json`, `app/src-tauri/Cargo.toml`
   and `app/ui/package.json`, then push to `master`. The App build workflow builds Windows
   (NSIS) and Linux (AppImage, deb), signs them with the update key, and stages the
   installers and their `.sig` files on the private prerelease `build-<version>`.
2. **Test** the staged files (`tests/app-smoke/README.md`).
3. **Publish:**
   ```
   node scripts/promote-release.mjs <version> --notes "What changed"
   ```
   This needs the GitHub CLI signed in with write access to `artikampk-ops/artika-releases`.
   It creates the public release `super-v<version>` there (never marked "Latest", so
   ARTIKA 1.3.x's releases are untouched) and replaces `latest.json` on the `super-latest`
   release. A published version is never replaced; publish a new version instead.
4. **Updates.** Every Super ARTIKA PC checks
   `https://github.com/artikampk-ops/artika-releases/releases/download/super-latest/latest.json`
   20 s after start and every 6 hours. It downloads the new version quietly and shows
   "Restart to update". Windows installs per user (no admin rights). Linux updates the
   AppImage in place; .deb installs need an admin password, so PCs run the AppImage.

`--dry-run` (with `--out <dir>` and `--base-url <url>`) only prepares `latest.json`. With
a local web server and `ARTIKA_UPDATE_URL=http://127.0.0.1:<port>/latest.json`, that tests
an update end to end; plain http is accepted only for such a loopback address.

## The update key

- **What signs updates.** Updates are signed with a minisign key. Its public half is in
  `tauri.conf.json` (`plugins.updater.pubkey`). A PC installs only files signed with it.
- **Where CI keeps it.** The private key and its password are the repository secrets
  `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. GitHub cannot show
  secrets again, so a backup is kept outside GitHub, in the owner's password manager.
- **If it is lost or leaked.** A new key must replace the public key in the app. PCs only
  trust the key they were built with, so they would need a new install (or one last
  update signed with the old key).
- **Setting it again.** Set the secrets from the key files with Git Bash, e.g.
  `gh secret set TAURI_SIGNING_PRIVATE_KEY < super-artika-updates.key`. Windows PowerShell
  adds a byte-order mark when piping, which breaks the key.

## Tested (19 Nov 2026)

- 0.10.0 installed, fed 0.10.1 from a local test feed made with the dry run.
- It downloaded, showed "Restart to update (0.10.1)", installed with no prompt, restarted
  on 0.10.1 and was still signed in.
- A feed offering "0.10.2" with a mismatched signature was downloaded and refused. No
  update was offered.

## Moving PCs from ARTIKA 1.3.x (the 1.3.15 switch)

ARTIKA 1.3.15 (artika-control-plane `desktop/src/main/super-artika-switch.js`) reads
`handover.json` next to `latest.json` at every start:

```
node scripts/promote-release.mjs --handover pilot --pilot artika-1234abcd,artika-5678ef90
node scripts/promote-release.mjs --handover all
node scripts/promote-release.mjs --handover off
```

- **pilot** moves only the listed device IDs (shown on the sign-in screen and in the admin
  panel); **all** moves every PC.
- **What moving does.** 1.3.15 downloads Super ARTIKA from `latest.json` and checks its
  signature with the same update key. It writes the hand-over file (device, sign-ins, X and
  Discord cookies, tabs), installs Super ARTIKA, starts it, and closes. From then on the
  ARTIKA icon opens Super ARTIKA.
- **off** stops moving PCs and sends PCs that already moved back to 1.3.x. Their 1.3.x data
  was never removed.
- **If anything fails** (offline, a bad download), the PC simply stays on 1.3.x.

### Switch tested on this PC (19 Nov 2026)

The test used ARTIKA 1.3.15 (branch `super-artika-handover`), a local test server, and a
local feed with 0.10.2 and `pilot` for this PC's 1.3.15 device.
- **Feed missing** (the real feed doesn't exist yet): 1.3.15 opened as normal.
- **Pilot:**
  - It downloaded Super ARTIKA, verified its signature and wrote the hand-over.
  - It installed 0.10.2 silently, started it and closed itself.
  - Super ARTIKA used 1.3.15's approved device (no new device to approve). X Alpha had
    the cookie set in 1.3.15.
- **Started again:** 1.3.15 closed at once and Super ARTIKA stayed a single instance.
- **`off`:** 1.3.15 opened as normal again.
- **Found and fixed:** packaged Electron has no BLAKE2b, so 1.3.15 carries its own
  (`blake2b.js`). Failures are logged to `super-artika-switch.log` in 1.3.x's data folder.
- **Sign-in:** 1.3.x forgets its sign-in on a normal close, so most staff sign in once in
  Super ARTIKA. Their PC is already approved, and their X/Discord profiles are already
  signed in.
