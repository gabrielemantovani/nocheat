#!/usr/bin/env node
// Runs the nocheat binary with the hook's stdin. If it is missing or older than this plugin, it
// builds one from the plugin's own source with `cargo install` in the background. Nothing is
// downloaded except crates. Every failure fails open: exit 0 with a note on stderr.
'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const cp = require('child_process');

const isWin = process.platform === 'win32';
const pluginRoot = path.resolve(__dirname, '..');
const home = process.env.NOCHEAT_HOME || path.join(os.homedir(), '.nocheat');
const binDir = path.join(home, 'bin');
const exe = process.env.NOCHEAT_BIN || path.join(binDir, isWin ? 'nocheat.exe' : 'nocheat');
const versionFile = path.join(binDir, 'VERSION');
const lock = path.join(home, 'build.lock');
// Run cargo from nocheat's own directory: on Windows a bare command name is also looked up in the
// working directory, which here would be the (possibly untrusted) repository.
const opts = { cwd: home, windowsHide: true };

function failOpen(msg) {
  process.stderr.write(`[nocheat] ${msg}; failing open.\n`);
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

// Detached child: build, record the version, release the lock.
function build(version) {
  const r = cp.spawnSync('cargo', ['install', '--locked', '--force', '--path', pluginRoot, '--root', home], {
    ...opts,
    stdio: 'ignore',
  });
  if (r.status === 0) fs.writeFileSync(versionFile, version);
  fs.rmSync(lock, { force: true });
}

function buildInBackground(version) {
  if (!fs.existsSync(path.join(pluginRoot, 'Cargo.toml'))) return 'plugin source not found';
  fs.mkdirSync(home, { recursive: true });
  if (cp.spawnSync('cargo', ['--version'], { ...opts, stdio: 'ignore' }).status !== 0) {
    return 'Rust is not installed (https://rustup.rs)';
  }
  try {
    if (Date.now() - fs.statSync(lock).mtimeMs < 15 * 60 * 1000) return null; // Already building.
  } catch {}
  fs.writeFileSync(lock, String(Date.now()));
  const child = cp.spawn(process.execPath, [__filename, '--build', version], { ...opts, detached: true, stdio: 'ignore' });
  child.on('error', () => {});
  child.unref();
  return null;
}

function main() {
  if (process.argv[2] === '--build') return build(process.argv[3]);
  let input;
  try {
    input = fs.readFileSync(0);
  } catch {
    input = Buffer.alloc(0);
  }
  const version = pluginVersion();
  const present = fs.existsSync(exe);
  if (!process.env.NOCHEAT_BIN && version && (!present || readText(versionFile) !== version)) {
    const err = buildInBackground(version);
    if (!present) failOpen(err ? `cannot build nocheat: ${err}` : 'building nocheat from source in the background');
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

try {
  main();
} catch (e) {
  failOpen(String((e && e.message) || e));
}