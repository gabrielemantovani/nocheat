#!/usr/bin/env node
// Finds (or fetches) the nocheat binary matching this plugin's version and runs it with the
// hook's stdin. Every failure fails open: exit 0 with a note on stderr, so a session never breaks.
'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const https = require('https');
const crypto = require('crypto');
const cp = require('child_process');

const REPO = 'gabrielemantovani/nocheat';
const isWin = process.platform === 'win32';
const pluginRoot = path.resolve(__dirname, '..');
const home = process.env.NOCHEAT_HOME || path.join(os.homedir(), '.nocheat');
const binDir = path.join(home, 'bin');
const exe = process.env.NOCHEAT_BIN || path.join(binDir, isWin ? 'nocheat.exe' : 'nocheat');
const versionFile = path.join(binDir, 'VERSION');

function note(msg) {
  process.stderr.write(`[nocheat] ${msg}\n`);
}

function failOpen(msg) {
  note(`${msg}; failing open.`);
  process.exit(0);
}

function readText(file) {
  try {
    return fs.readFileSync(file, 'utf8').trim();
  } catch {
    return null;
  }
}

function pluginVersion() {
  try {
    return JSON.parse(readText(path.join(pluginRoot, '.claude-plugin', 'plugin.json'))).version;
  } catch {
    return null;
  }
}

function target() {
  const { platform: p, arch: a } = process;
  if (p === 'win32' && a === 'x64') return 'x86_64-pc-windows-msvc';
  return null; // Other platforms build from source (see buildInBackground).
}

function get(url, redirects = 5) {
  return new Promise((resolve, reject) => {
    const req = https.get(url, { headers: { 'User-Agent': 'nocheat-bootstrap' }, timeout: 20000 }, (res) => {
      const code = res.statusCode;
      if (code >= 300 && code < 400 && res.headers.location && redirects > 0) {
        res.resume();
        resolve(get(new URL(res.headers.location, url).toString(), redirects - 1));
        return;
      }
      if (code !== 200) {
        res.resume();
        reject(new Error(`HTTP ${code} for ${url}`));
        return;
      }
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => resolve(Buffer.concat(chunks)));
      res.on('error', reject);
    });
    req.on('timeout', () => req.destroy(new Error(`timed out fetching ${url}`)));
    req.on('error', reject);
  });
}

async function download(version) {
  const t = target();
  if (!t) throw new Error(`no prebuilt binary for ${process.platform}-${process.arch}`);
  const asset = `nocheat-${t}${isWin ? '.exe' : ''}`;
  const base = `https://github.com/${REPO}/releases/download/v${version}/`;
  const [bin, sums] = await Promise.all([get(base + asset), get(base + 'SHA256SUMS.txt')]);
  const entry = sums
    .toString('utf8')
    .split(/\r?\n/)
    .map((l) => l.match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/))
    .find((m) => m && m[2].trim() === asset);
  const actual = crypto.createHash('sha256').update(bin).digest('hex');
  if (!entry || entry[1].toLowerCase() !== actual) throw new Error(`checksum mismatch for ${asset}`);
  fs.mkdirSync(binDir, { recursive: true });
  const tmp = `${exe}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, bin, { mode: 0o755 });
  try {
    fs.renameSync(tmp, exe);
  } catch (e) {
    fs.rmSync(tmp, { force: true });
    if (!fs.existsSync(exe)) throw e; // Another hook replaced it first, or it is in use: keep that one.
  }
  fs.writeFileSync(versionFile, version);
}

function buildInBackground() {
  if (!fs.existsSync(path.join(pluginRoot, 'Cargo.toml'))) return false;
  // Run from nocheat's own directory: on Windows a bare command name is also looked up in the
  // working directory, which here would be the (possibly untrusted) repository.
  fs.mkdirSync(home, { recursive: true });
  const opts = { cwd: home, windowsHide: true };
  if (cp.spawnSync('cargo', ['--version'], { ...opts, stdio: 'ignore' }).status !== 0) return false;
  const lock = path.join(home, 'build.lock');
  try {
    if (Date.now() - fs.statSync(lock).mtimeMs < 15 * 60 * 1000) return true; // Already building.
  } catch {}
  fs.writeFileSync(lock, String(Date.now()));
  const child = cp.spawn('cargo', ['install', '--locked', '--force', '--path', pluginRoot, '--root', home], {
    ...opts,
    detached: true,
    stdio: 'ignore',
  });
  child.on('error', () => {});
  child.unref();
  return true;
}

async function main() {
  let input;
  try {
    input = fs.readFileSync(0);
  } catch {
    input = Buffer.alloc(0);
  }
  const version = pluginVersion();
  const installed = readText(versionFile);
  const stale = installed !== null && installed !== version;
  if (!process.env.NOCHEAT_BIN && version && (!fs.existsSync(exe) || stale)) {
    try {
      await download(version);
    } catch (e) {
      if (!fs.existsSync(exe)) {
        if (buildInBackground()) failOpen(`no binary yet (${e.message}); building from source in the background`);
        failOpen(`no binary available (${e.message})`);
      }
      note(`could not update the binary (${e.message}); using the existing one`);
    }
  }
  if (!fs.existsSync(exe)) failOpen(`binary not found at ${exe}`);
  const r = cp.spawnSync(exe, process.argv.slice(2), {
    input,
    stdio: ['pipe', 'inherit', 'inherit'],
    windowsHide: true,
    timeout: 85000,
  });
  if (r.error) failOpen(`could not run ${exe}: ${r.error.message}`);
  process.exit(r.status === null ? 0 : r.status);
}

main().catch((e) => failOpen(String((e && e.message) || e)));