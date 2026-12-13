// OSSM Tip Control: cam site tips -> tip engine -> OSSM (encrypted WebSocket),
// plus an OBS overlay and a performer panel on a local web server.
//
//   node src/main.js [config.json]

import { readFile, writeFile, copyFile, access, rename } from 'node:fs/promises';
import { createWriteStream } from 'node:fs';
import { randomBytes } from 'node:crypto';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { OssmLink } from './ossm/link.js';
import { TipEngine } from './engine/engine.js';
import { describePatterns } from './engine/pattern-previews.js';
import { ChaturbateSource } from './sources/chaturbate.js';
import { startHttpServer } from './server/http.js';
import { createTunnel } from './remote/tunnel.js';
import { startRemoteServer } from './remote/server.js';
import { editableSettings, validateSettings } from './settings.js';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const TICK_MS = 100;

async function loadConfig(path) {
  const exists = await access(path).then(() => true, () => false);
  if (!exists) {
    await copyFile(join(ROOT, 'config.example.json'), path);
    console.log(`Nieuwe configuratie aangemaakt: ${path}`);
  }
  const config = JSON.parse(await readFile(path, 'utf8'));
  config.server ??= {};
  if (!config.server.token) {
    config.server.token = randomBytes(18).toString('base64url');
    await writeFile(path, `${JSON.stringify(config, null, 2)}\n`);
  }
  return config;
}

function log(level, message) {
  const time = new Date().toLocaleTimeString();
  (level === 'error' ? console.error : console.log)(`${time} [${level}] ${message}`);
}

async function main() {
  const configPath = resolve(process.argv[2] ?? join(ROOT, 'config.json'));
  const config = await loadConfig(configPath);

  const link = new OssmLink(config.ossm ?? {});
  const engine = new TipEngine(config, link);

  // Diagnostics: OSSM_MOTION_LOG=<file> writes every motion sample (100/s) as
  // a JSON line, to examine how the machine moves without another connection
  // (the machine allows only a few).
  if (process.env.OSSM_MOTION_LOG) {
    const out = createWriteStream(process.env.OSSM_MOTION_LOG, { flags: 'a' });
    link.on('motion', (m) => out.write(`${JSON.stringify({ at: Date.now(), ...m })}\n`));
    log('warn', `recording motion samples to ${process.env.OSSM_MOTION_LOG}`);
  }

  link.on('log', log);
  engine.on('log', log);
  link.on('state', (state) => engine.onMachineState(state));
  link.on('status', (status) => engine.onMachineStatus(status));
  link.on('control', (inControl) => engine.onControl(inControl));
  link.on('disconnected', () => engine.onDisconnected());

  const sources = [];
  if (config.sources?.chaturbate?.enabled) sources.push(new ChaturbateSource(config.sources.chaturbate));
  for (const source of sources) {
    source.on('log', log);
    source.on('tip', (tip) => {
      const result = engine.addTip(tip);
      if (result.accepted) log('info', `tip ${tip.site} ${tip.user ?? 'anoniem'} ${tip.tokens} -> ${result.item?.name ?? '(geen actie)'}`);
    });
  }

  let last = Date.now();
  setInterval(() => {
    const now = Date.now();
    engine.tick(Math.min(now - last, 500));
    last = now;
  }, TICK_MS);

  const { host = '127.0.0.1', port = 4747, token } = config.server;
  // The public control page for tippers: its own server, only /c/<token>
  const { remoteHost = '127.0.0.1', remotePort = 4849 } = config.server;
  const viewerServer = startRemoteServer({
    host: remoteHost,
    port: remotePort,
    pagePath: join(ROOT, 'public-remote', 'control.html'),
    engine,
    link,
    log,
  });

  const tunnel = createTunnel(viewerServer, engine);
  startHttpServer({
    tunnel,
    host,
    port,
    token,
    publicDir: join(ROOT, 'public'),
    engine,
    link,
    onTip: (body) => {
      // Test tips from the panel, and later the browser extension for other sites
      const tokens = Number(body?.tokens);
      if (!Number.isFinite(tokens) || tokens <= 0) return 'tokens ontbreekt';
      engine.addTip({
        site: body.site ?? 'test',
        id: body.id,
        user: body.user === undefined ? 'test' : body.user,
        anonymous: Boolean(body.anonymous),
        tokens,
        message: body.message,
      });
      return null;
    },
    getSettings: () => ({
      settings: editableSettings(config),
      patterns: link.info.hello?.patterns?.map((p) => p.name) ?? [],
      patternDetails: describePatterns(link.info.hello?.patterns),
      sites: ['chaturbate', 'stripchat', 'cam4', 'bongacams', 'test'],
    }),
    saveSettings: async (body) => {
      const { settings, errors } = validateSettings(body);
      if (errors.length) return { errors };
      Object.assign(config, settings);
      // Write atomically, so a crash never leaves a half-written configuration
      const tmp = `${configPath}.tmp`;
      await writeFile(tmp, `${JSON.stringify(config, null, 2)}\n`);
      await rename(tmp, configPath);
      engine.configure(config);
      engine.emit('change');
      log('info', 'instellingen opgeslagen');
      return { errors: [], settings: editableSettings(config) };
    },
    onCode: (code) => {
      if (!/^\d{6}$/.test(String(code ?? ''))) return 'controlecode is 6 cijfers';
      link.setCode(code);
      return null;
    },
  });

  link.start();
  for (const source of sources) source.start();

  const base = `http://${host === '0.0.0.0' ? 'localhost' : host}:${port}`;
  console.log('');
  console.log(`Panel:   ${base}/panel.html#token=${token}`);
  console.log(`Overlay: ${base}/overlay.html#token=${token}   (OBS Browser Source, 1920x1080)`);
  console.log('');

  const shutdown = () => {
    // Stop the machine on the way out; the firmware would also stop within 2 s
    log('info', 'afsluiten: machine stoppen');
    link.stopMachine();
    tunnel.stop();
    setTimeout(() => process.exit(0), 200);
  };
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
