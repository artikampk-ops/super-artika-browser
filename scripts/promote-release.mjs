#!/usr/bin/env node
// Publishes a staged Super ARTIKA build to the public artika-releases repo and points the
// update feed at it. Needs the GitHub CLI signed in with write access to artika-releases.
//
//   node scripts/promote-release.mjs <version> [--notes "text"] [--dry-run] [--out <dir>] [--base-url <url>]
//
// - Takes the files CI staged on the private prerelease build-<version> (installers and
//   their .sig signatures).
// - Writes latest.json (tauri-plugin-updater format) with every platform's signature.
// - Creates release super-v<version> on artika-releases with the installers and
//   latest.json (never marked "Latest", so ARTIKA 1.3.x's releases are untouched), then
//   replaces latest.json on the super-latest release, which the app checks.
// --dry-run only downloads and writes latest.json into --out (default: a temp folder);
// --base-url replaces the download address (e.g. a local test server).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const SOURCE = 'artikampk-ops/super-artika-browser';
const TARGET = 'artikampk-ops/artika-releases';
const FEED_TAG = 'super-latest';

const args = process.argv.slice(2);
const version = args.find(a => /^\d+\.\d+\.\d+$/.test(a));
const flag = name => args.includes(name);
const option = name => (args.indexOf(name) >= 0 ? args[args.indexOf(name) + 1] : undefined);
if (!version) {
  console.error('usage: node scripts/promote-release.mjs <version> [--notes "text"] [--dry-run] [--out <dir>] [--base-url <url>]');
  process.exit(2);
}
const dryRun = flag('--dry-run');
const notes = option('--notes') || `Super ARTIKA ${version}`;
const dir = path.resolve(option('--out') || fs.mkdtempSync(path.join(os.tmpdir(), `super-artika-${version}-`)));
const tag = `super-v${version}`;
const base = (option('--base-url') || `https://github.com/${TARGET}/releases/download/${tag}`).replace(/\/+$/, '');
const gh = (...a) => execFileSync('gh', a, { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' });

fs.mkdirSync(dir, { recursive: true });
gh('release', 'download', `build-${version}`, '-R', SOURCE, '-D', dir, '--clobber');
const files = fs.readdirSync(dir);
const find = re => files.find(f => re.test(f) && f.includes(`_${version}_`));
const installers = {
  nsis: find(/_x64-setup\.exe$/),
  appimage: find(/\.AppImage$/),
  deb: find(/\.deb$/),
};
const entry = name => {
  if (!name) return null;
  const sig = path.join(dir, `${name}.sig`);
  if (!fs.existsSync(sig)) throw new Error(`${name} has no signature (${name}.sig): was the build signed?`);
  return { signature: fs.readFileSync(sig, 'utf8').trim(), url: `${base}/${encodeURIComponent(name)}` };
};
const nsis = entry(installers.nsis), appimage = entry(installers.appimage), deb = entry(installers.deb);
if (!nsis || !appimage) throw new Error(`build-${version} is missing the Windows installer or the AppImage`);
const latest = {
  version,
  notes,
  pub_date: new Date().toISOString(),
  platforms: {
    'windows-x86_64': nsis,
    'windows-x86_64-nsis': nsis,
    'linux-x86_64': appimage,
    'linux-x86_64-appimage': appimage,
    ...(deb ? { 'linux-x86_64-deb': deb } : {}),
  },
};
const latestFile = path.join(dir, 'latest.json');
fs.writeFileSync(latestFile, JSON.stringify(latest, null, 2) + '\n');
console.log(`latest.json for ${version} written to ${latestFile}`);
if (dryRun) process.exit(0);

let exists = true;
try { gh('release', 'view', tag, '-R', TARGET); } catch { exists = false; }
if (exists) throw new Error(`${TARGET} already has ${tag}; a published version is never replaced`);
const assets = [installers.nsis, installers.appimage, installers.deb].filter(Boolean)
  .flatMap(name => [path.join(dir, name), path.join(dir, `${name}.sig`)]);
gh('release', 'create', tag, '-R', TARGET, '--title', `Super ARTIKA ${version}`, '--notes', notes, '--latest=false', ...assets, latestFile);
try { gh('release', 'view', FEED_TAG, '-R', TARGET); }
catch { gh('release', 'create', FEED_TAG, '-R', TARGET, '--title', 'Super ARTIKA update feed', '--notes', 'latest.json for Super ARTIKA auto-updates. Do not delete.', '--latest=false'); }
gh('release', 'upload', FEED_TAG, '-R', TARGET, latestFile, '--clobber');
console.log(`Published ${tag} and pointed ${FEED_TAG} at it.`);
