// Starts the whole virtual test environment on this computer:
//   virtual OSSM (firmware core in WebAssembly)  http://127.0.0.1:8090
//   fake cam site + test dashboard               http://127.0.0.1:8091
//   tip control app (panel + overlay)            http://127.0.0.1:4848
//
//   npm run sim            (firmware WebAssembly if built, see `npm run sim:build`)
//   npm run sim -- --js    (force the simple JavaScript machine model)
//   npm run sim -- --real  (use the physical OSSM at ossm.local)

import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { makeConfig, SIM } from './make-config.js';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const RUNTIME = join(ROOT, 'sim', '.runtime');
const useJs = process.argv.includes('--js');
const useRealMachine = process.argv.includes('--real');

const ports = { ossm: 8090, cam: 8091, app: 4848, remote: 4849 };
const configPath = join(RUNTIME, useRealMachine ? 'real.json' : 'config.json');
if (useRealMachine) process.umask(0o077);
mkdirSync(RUNTIME, { recursive: true });
if (!useRealMachine || !existsSync(configPath)) {
  const env = useRealMachine ? {} : process.env;
  const config = makeConfig({ ...env, APP_PORT: ports.app, REMOTE_PORT: ports.remote });
  if (useRealMachine) config.ossm = { url: 'ws://ossm.local/ws', key: '', code: '' };
  writeFileSync(configPath, `${JSON.stringify(config, null, 2)}\n`);
}

const wasmBuilt = existsSync(join(ROOT, 'sim', 'virtual-ossm', 'pkg', 'virtual_ossm_bg.wasm'));
if (!useRealMachine && !wasmBuilt && !useJs) {
  console.log('Let op: firmware-WebAssembly niet gebouwd (npm run sim:build). Ik gebruik het JavaScript-model.\n');
}

const COLORS = { ossm: 36, cam: 33, app: 35 };
const children = [];

function start(name, script, args, env) {
  const child = spawn(process.execPath, [script, ...args], {
    cwd: ROOT,
    env: { ...process.env, ...env },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const prefix = `\x1b[${COLORS[name]}m[${name}]\x1b[0m `;
  for (const stream of [child.stdout, child.stderr]) {
    let rest = '';
    stream.on('data', (chunk) => {
      const lines = (rest + chunk).split('\n');
      rest = lines.pop();
      for (const line of lines) if (line.trim()) process.stdout.write(prefix + line + '\n');
    });
  }
  child.on('exit', (code) => {
    if (!shuttingDown) {
      console.log(`${prefix}gestopt (code ${code}), alles afsluiten`);
      shutdown();
    }
  });
  children.push(child);
}

if (!useRealMachine) {
  start('ossm', 'sim/virtual-ossm/server.js', [], {
    PORT: ports.ossm, OSSM_KEY: SIM.key, OSSM_FIRST_CODE: SIM.firstCode, OSSM_ENGINE: useJs ? 'js' : 'auto',
  });
}
start('cam', 'sim/fake-cam/server.js', [], {
  HOST: '127.0.0.1', PORT: ports.cam, BROADCASTER: SIM.broadcaster, EVENTS_TOKEN: SIM.eventsToken,
  APP_URL: `http://127.0.0.1:${ports.app}`, APP_TOKEN: SIM.appToken,
  PUBLIC_OSSM_URL: useRealMachine ? 'http://ossm.local' : `http://127.0.0.1:${ports.ossm}`,
  REAL_OSSM: useRealMachine ? '1' : '0',
});
// Give the machine a moment to boot, so the app connects on the first try
setTimeout(() => start('app', 'src/main.js', [configPath], {}), 800);

setTimeout(() => {
  console.log(`
  ┌──────────────────────────────────────────────────────────────┐
  │  Testomgeving draait:  http://127.0.0.1:${ports.cam}/                   │
  │  Ctrl+C stopt alles.                                         │
  └──────────────────────────────────────────────────────────────┘
`);
}, 1500);

let shuttingDown = false;
function shutdown() {
  if (shuttingDown) return;
  shuttingDown = true;
  for (const child of children) child.kill('SIGTERM');
  setTimeout(() => process.exit(0), 500);
}
process.on('SIGINT', shutdown);
process.on('SIGTERM', shutdown);
