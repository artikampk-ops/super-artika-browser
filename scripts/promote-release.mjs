#!/usr/bin/env node
// Publishes a staged Super ARTIKA build to the public artika-releases repo and points the
// update feed at it, and/or sets the switch ARTIKA 1.3.15 reads. Needs the GitHub CLI
// signed in with write access to artika-releases.
//
//   node scripts/promote-release.mjs <version> [--notes "text"] [--dry-run] [--out <dir>] [--base-url <url>]
//   node scripts/promote-release.mjs --handover off|pilot|all [--pilot artika-1,artika-2] [--dry-run]
//
// Publishing a version:
// - takes the files CI staged on the private prerelease build-<version> (installers and
//   their .sig signatures);
// - writes latest.json (tauri-plugin-updater format) with every platform's signature;
// - creates release super-v<version> on artika-releases with the installers and
//   latest.json (never marked "Latest", so ARTIKA 1.3.x's releases are untouched), then
//   replaces latest.json on the super-latest release, which the app checks.
// The switch (handover.json on super-latest, read by ARTIKA 1.3.15): "pilot" moves the
// listed devices to Super ARTIKA, "all" every PC, "off" none and sends PCs that already
// moved back to 1.3.x. It can be given alone or together with a version.
// --dry-run only writes the files into --out (default: a temp folder); --base-url replaces
// the download address (e.g. a local test server).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const SOURCE = 'artikampk-ops/super-artika-browser';
const TARGET = 'artikampk-ops/artika-releases';
const FEED_TAG = 'super-latest';
const USAGE = 'usage: node scripts/promote-release.mjs <version> [--notes "text"] [--dry-run] [--out <dir>] [--base-url <url>] [--handover off|pilot|all [--pilot ids]]';

const args = process.argv.slice(2);
const version = args.find(a => /^\d+\.\d+\.\d+$/.test(a));
const flag = name => args.includes(name);
const option = name => (args.indexOf(name) >= 0 ? args[args.indexOf(name) + 1] : undefined);
const handover = option('--handover');
if ((!version && !handover) || (handover && !['off', 'pilot', 'all'].includes(handover))) {
  console.error(USAGE);
  process.exit(2);
}
const dryRun = flag('--dry-run');
const dir = path.resolve(option('--out') || fs.mkdtempSync(path.join(os.tmpdir(), `super-artika-${version || 'switch'}-`)));
fs.mkdirSync(dir, { recursive: true });
const gh = (...a) => execFileSync('gh', a, { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' });

function ensureFeedRelease() {
  try { gh('release', 'view', FEED_TAG, '-R', TARGET); }
  catch {
    gh('release', 'create', FEED_TAG, '-R', TARGET, '--title', 'Super ARTIKA update feed',
      '--notes', 'latest.json (Super ARTIKA auto-updates) and handover.json (the ARTIKA 1.3.15 switch). Do not delete.', '--latest=false');
  }
}

function writeSwitch() {
  const devices = (option('--pilot') || '').split(',').map(d => d.trim()).filter(Boolean);
  if (handover === 'pilot' && !devices.length) throw new Error('--handover pilot needs --pilot <device ids>');
  const file = path.join(dir, 'handover.json');
  fs.writeFileSync(file, JSON.stringify({ mode: handover, devices: handover === 'pilot' ? devices : [], updated_at: new Date().toISOString() }, null, 2) + '\n');
  console.log(`handover.json: ${handover}${handover === 'pilot' ? ` (${devices.join(', ')})` : ''} written to ${file}`);
  return file;
}

function writeLatest() {
  const notes = option('--notes') || `Super ARTIKA ${version}`;
  const tag = `super-v${version}`;
  const base = (option('--base-url') || `https://github.com/${TARGET}/releases/download/${tag}`).replace(/\/+$/, '');
  gh('release', 'download', `build-${version}`, '-R', SOURCE, '-D', dir, '--clobber');
  const files = fs.readdirSync(dir);
  const find = re => files.find(f => re.test(f) && f.includes(`_${version}_`));
  const installers = { nsis: find(/_x64-setup\.exe$/), appimage: find(/\.AppImage$/), deb: find(/\.deb$/) };
  const entry = name => {
    if (!name) return null;
    const sig = path.join(dir, `${name}.sig`);
    if (!fs.existsSync(sig)) throw new Error(`${name} has no signature (${name}.sig): was the build signed?`);
    return { signature: fs.readFileSync(sig, 'utf8').trim(), url: `${base}/${encodeURIComponent(name)}` };
  };
  const nsis = entry(installers.nsis), appimage = entry(installers.appimage), deb = entry(installers.deb);
  if (!nsis || !appimage) throw new Error(`build-${version} is missing the Windows installer or the AppImage`);
  const latest = {
    version, notes, pub_date: new Date().toISOString(),
    platforms: {
      'windows-x86_64': nsis, 'windows-x86_64-nsis': nsis,
      'linux-x86_64': appimage, 'linux-x86_64-appimage': appimage,
      ...(deb ? { 'linux-x86_64-deb': deb } : {}),
    },
  };
  const file = path.join(dir, 'latest.json');
  fs.writeFileSync(file, JSON.stringify(latest, null, 2) + '\n');
  console.log(`latest.json for ${version} written to ${file}`);
  const assets = [installers.nsis, installers.appimage, installers.deb].filter(Boolean)
    .flatMap(name => [path.join(dir, name), path.join(dir, `${name}.sig`)]);
  return { file, tag, notes, assets };
}

const latest = version ? writeLatest() : null;
const switchFile = handover ? writeSwitch() : null;
if (dryRun) process.exit(0);

if (latest) {
  let exists = true;
  try { gh('release', 'view', latest.tag, '-R', TARGET); } catch { exists = false; }
  if (exists) throw new Error(`${TARGET} already has ${latest.tag}; a published version is never replaced`);
  gh('release', 'create', latest.tag, '-R', TARGET, '--title', `Super ARTIKA ${version}`, '--notes', latest.notes, '--latest=false', ...latest.assets, latest.file);
}
ensureFeedRelease();
gh('release', 'upload', FEED_TAG, '-R', TARGET, ...(latest ? [latest.file] : []), ...(switchFile ? [switchFile] : []), '--clobber');
console.log(`Done: ${latest ? `published ${latest.tag}` : ''}${latest && switchFile ? ' and ' : ''}${switchFile ? `switch set to ${handover}` : ''}.`);
