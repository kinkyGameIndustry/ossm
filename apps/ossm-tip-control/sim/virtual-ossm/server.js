// Virtual OSSM: the firmware core (WebAssembly) behind the firmware's
// encrypted WebSocket protocol, plus a page that shows the machine and lets
// you act as the M5 remote or break things (WiFi drop, frozen network,
// motor fault, restart).
//
// Follows ossm/crates/web-telemetry (protocol 2): handshake + ChaCha20-Poly1305,
// hello/motion/state/status, control with a 6 digit code that is new at every
// start, one controller, 2 s heartbeat that stops the machine, max 3 clients.
//
//   node sim/virtual-ossm/server.js
//   env: PORT=8090 HOST=127.0.0.1 OSSM_KEY=<43 chars> OSSM_CODE=<6 digits, else random per start>
//        OSSM_ENGINE=auto|js

import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { randomBytes, randomInt } from 'node:crypto';
import { Worker } from 'node:worker_threads';
import { decodeKey } from '../../src/ossm/secure.js';
import { acceptUpgrade } from '../lib/ws-server.js';
import { serverHello, verify } from '../lib/secure-server.js';

const PORT = Number(process.env.PORT ?? 8090);
const HOST = process.env.HOST ?? '127.0.0.1';
const KEY_TEXT = process.env.OSSM_KEY ?? randomBytes(32).toString('base64url');
const KEY = decodeKey(KEY_TEXT);
if (!KEY) throw new Error('OSSM_KEY must be 43 base64url characters (32 bytes)');
const FIXED_CODE = process.env.OSSM_CODE ?? null;
// Code for the first start only (so the app can connect right away); restarts make a new one
let firstCode = process.env.OSSM_FIRST_CODE ?? null;
const ENGINE = process.env.OSSM_ENGINE ?? 'auto';

const UPDATE_INTERVAL_MS = 10;
const LIMITS = { minPosition: 10, maxPosition: 190, maxVelocity: 600, maxAcceleration: 30000, maxJerk: 2800000 };
const MAX_CLIENTS = 3;
const HEARTBEAT_TIMEOUT_MS = 2000;
const MAX_CODE_FAILURES = 3;
const STATE_CHECK_MS = 100;
const STATE_RESEND_MS = 1000;
const BOOT_MS = 2500;

// ---- Machine (worker) ----------------------------------------------------

const machine = {
  worker: null,
  booted: false,
  engineKind: null,
  commit: null,
  patterns: [],
  latest: null,
  bootedAt: Date.now(),
  code: null,
};

function bootMachine() {
  machine.booted = false;
  machine.latest = null;
  machine.code = FIXED_CODE ?? firstCode ?? String(randomInt(0, 1_000_000)).padStart(6, '0');
  firstCode = null;
  machine.bootedAt = Date.now();
  const worker = new Worker(new URL('./machine-worker.js', import.meta.url), {
    workerData: { intervalMs: UPDATE_INTERVAL_MS, limits: LIMITS, engine: ENGINE },
  });
  machine.worker = worker;
  worker.on('message', (m) => {
    if (worker !== machine.worker) return;
    if (m.type === 'boot') {
      machine.booted = true;
      machine.engineKind = m.engine;
      machine.commit = m.commit;
      machine.patterns = m.patterns;
      machine.manual = m.manual === true;
      log('info', `machine started (${m.engine}${m.commit ? `, firmware ${m.commit.slice(0, 8)}` : ''}), control code ${machine.code}`);
    } else if (m.type === 'tick') {
      machine.latest = m;
      for (const s of m.samples) onSample(s);
    } else if (m.type === 'log') log(m.level, m.message);
  });
  worker.on('error', (e) => log('error', `machine crashed: ${e.message}`));
}

const command = (cmd, value) => machine.worker?.postMessage({ cmd, value });

async function restartMachine() {
  log('warn', 'machine restarts (new control code)');
  for (const s of [...sessions]) s.ws.kill();
  const old = machine.worker;
  machine.worker = null;
  machine.booted = false;
  await old?.terminate();
  setTimeout(bootMachine, BOOT_MS);
}

// ---- Network faults --------------------------------------------------------

const network = { downUntil: 0, frozenUntil: 0, latencyMs: 0 };
const networkDown = () => Date.now() < network.downUntil;
const networkFrozen = () => Date.now() < network.frozenUntil;

// A frozen network holds traffic (TCP keeps retrying) and delivers it afterwards
const held = [];
function later(fn) {
  if (networkFrozen()) held.push(fn);
  else if (network.latencyMs > 0) setTimeout(fn, network.latencyMs);
  else fn();
}
setInterval(() => {
  if (!networkFrozen() && held.length) for (const fn of held.splice(0)) fn();
}, 20);

// ---- WebSocket sessions -------------------------------------------------

const sessions = new Set();
let controller = null;
let nextId = 0;

function controlFor(session) {
  if (!controller) return 'free';
  return controller === session ? 'you' : 'other';
}

function send(session, message) {
  if (!session.crypto) return;
  const text = typeof message === 'string' ? message : JSON.stringify(message);
  // Encrypt now (counter order), deliver after the simulated latency
  const sealed = session.crypto.encrypt(text);
  later(() => session.ws.sendBinary(sealed));
}

function releaseControl(session, reason) {
  if (controller !== session) return;
  controller = null;
  session.controlling = false;
  command('stop');
  log('warn', `controlling client ${session.id} ${reason}, machine stopped`);
}

function onUpgrade(req, socket) {
  const path = new URL(req.url, 'http://x').pathname;
  if (path !== '/ws' || networkDown() || !machine.booted) {
    socket.destroy();
    return;
  }
  if (sessions.size >= MAX_CLIENTS) {
    socket.end('HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n');
    return;
  }
  const ws = acceptUpgrade(req, socket);
  if (!ws) return;

  const session = {
    id: nextId++, ws, crypto: null, failures: 0, controlling: false,
    lastMessage: Date.now(), lastState: null, lastStatus: null, stateAt: 0, statusAt: 0,
    address: req.socket.remoteAddress,
  };
  const hello = serverHello();
  ws.sendText(hello.message);
  const handshakeTimer = setTimeout(() => ws.close(1008), 10000);

  ws.on('text', async (text) => {
    if (session.crypto) return; // plain text is not accepted after the handshake
    clearTimeout(handshakeTimer);
    const crypto = verify(KEY, hello.salt, text);
    if (!crypto) {
      log('warn', `client ${session.id} does not know the access key`);
      await new Promise((r) => setTimeout(r, 1000));
      ws.sendText('{"type":"handshake","ok":false}');
      ws.close(4001);
      return;
    }
    session.crypto = crypto;
    sessions.add(session);
    send(session, helloMessage());
    log('info', `client ${session.id} connected (${session.address})`);
  });

  ws.on('binary', (bytes) => {
    if (!session.crypto) return;
    // Decrypt in order, handle after the simulated latency
    const text = session.crypto.decrypt(bytes);
    if (text === null) {
      ws.close(1008);
      return;
    }
    later(() => handleMessage(session, text));
  });

  ws.on('close', () => {
    clearTimeout(handshakeTimer);
    if (!sessions.delete(session)) return;
    releaseControl(session, 'disconnected');
    log('info', `client ${session.id} disconnected`);
  });
}

function helloMessage() {
  return {
    type: 'hello', protocol: 2, rateHz: Math.round(1000 / UPDATE_INTERVAL_MS),
    minPosition: Number(process.env.OSSM_ADVERTISED_MIN_POSITION ?? LIMITS.minPosition),
    maxPosition: Number(process.env.OSSM_ADVERTISED_MAX_POSITION ?? LIMITS.maxPosition),
    maxVelocity: LIMITS.maxVelocity, maxAcceleration: LIMITS.maxAcceleration,
    control: true, ...(machine.manual ? { manual: true } : {}), patterns: machine.patterns,
  };
}

async function handleMessage(session, text) {
  if (!sessions.has(session)) return;
  session.lastMessage = Date.now();
  let m;
  try {
    m = JSON.parse(text);
  } catch {
    return send(session, { type: 'error', message: 'unknown message' });
  }
  const num = (v) => (typeof v === 'number' && Number.isFinite(v) ? v : undefined);
  switch (m.type) {
    case 'ping':
      return;
    case 'auth': {
      if (String(m.code) === machine.code) {
        if (!controller || controller === session) {
          controller = session;
          session.controlling = true;
          log('info', `client ${session.id} controls the machine`);
          return send(session, { type: 'auth', ok: true });
        }
        return send(session, { type: 'auth', ok: false, reason: 'busy' });
      }
      session.failures += 1;
      log('warn', `wrong control code from client ${session.id}`);
      await new Promise((r) => setTimeout(r, 1000));
      send(session, { type: 'auth', ok: false, reason: 'code' });
      if (session.failures >= MAX_CODE_FAILURES) session.ws.close(1008);
      return;
    }
    default:
      break;
  }
  if (!session.controlling) return send(session, { type: 'error', message: 'not in control' });
  switch (m.type) {
    case 'play':
      if (Number.isInteger(m.pattern) && m.pattern >= 0 && m.pattern < machine.patterns.length) command('play', m.pattern);
      else send(session, { type: 'error', message: 'unknown pattern' });
      return;
    case 'pause': return command('pause');
    case 'resume': return command('resume');
    case 'stop': return command('stop');
    case 'move':
      if (!machine.manual || num(m.position) === undefined) return send(session, { type: 'error', message: 'unknown message' });
      return command('move', m.position);
    case 'set':
      for (const key of ['speed', 'depth', 'stroke', 'sensation']) {
        if (num(m[key]) !== undefined) command(key, m[key]);
      }
      return;
    default:
      return send(session, { type: 'error', message: 'unknown message' });
  }
}

function onSample(s) {
  const torque = machine.latest?.torque ?? 1;
  const message = JSON.stringify({
    type: 'motion', t: Math.round(s.t), phase: s.phase,
    position: round(s.position, 2), velocity: round(s.velocity, 1), acceleration: Math.round(s.acceleration),
    target: round(s.target, 2), torque: round(torque, 2),
  });
  for (const session of sessions) send(session, message);
  adminSample(s);
}

// Heartbeat, state and status, like the firmware's write loop
setInterval(() => {
  const l = machine.latest;
  for (const session of sessions) {
    // Also while the network is frozen: the machine keeps checking (the message waits)
    if (session.controlling && Date.now() - session.lastMessage > HEARTBEAT_TIMEOUT_MS) {
      releaseControl(session, 'went quiet');
      send(session, { type: 'control', state: 'lost' });
    }
    if (!l) continue;
    const state = {
      type: 'state', engine: l.engine, pattern: l.pattern,
      depth: round(l.depth, 3), stroke: round(l.stroke, 3), speed: round(l.speed, 3), sensation: round(l.sensation, 3),
    };
    const stateKey = JSON.stringify(state);
    if (stateKey !== session.lastState || Date.now() - session.stateAt >= STATE_RESEND_MS) {
      send(session, stateKey);
      session.lastState = stateKey;
      session.stateAt = Date.now();
    }
    const status = {
      type: 'status', motor: l.motor, homing: l.homing, homingCount: l.homingCount, homingMs: l.homingMs,
      fault: l.fault, torque: round(l.torque, 2), uptime: Math.floor((Date.now() - machine.bootedAt) / 1000),
      clients: sessions.size, control: controlFor(session),
    };
    if (l.homing === 'homed') {
      // The range homing measured, as the firmware reports it (older builds: the configured one)
      status.minPosition = l.range?.[0] ?? LIMITS.minPosition;
      status.maxPosition = l.range?.[1] ?? LIMITS.maxPosition;
    }
    const statusKey = JSON.stringify({ ...status, uptime: 0, torque: 0 });
    if (statusKey !== session.lastStatus || Date.now() - session.statusAt >= STATE_RESEND_MS) {
      send(session, status);
      session.lastStatus = statusKey;
      session.statusAt = Date.now();
    }
  }
}, STATE_CHECK_MS);

// ---- Machine page (admin) ---------------------------------------------------

const admins = new Set();
let lastAdminSample = 0;
const logLines = [];

function log(level, message) {
  const entry = { level, message, at: Date.now() };
  logLines.unshift(entry);
  logLines.length = Math.min(logLines.length, 100);
  console.log(`[virtual-ossm] ${level}: ${message}`);
  broadcastAdmin('log', entry);
}

function broadcastAdmin(event, data) {
  const line = `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
  for (const res of admins) res.write(line);
}

function adminSample(s) {
  const now = Date.now();
  if (now - lastAdminSample < 33) return;
  lastAdminSample = now;
  broadcastAdmin('sample', { t: s.t, position: s.position, velocity: s.velocity, acceleration: s.acceleration, target: s.target, phase: s.phase });
}

function adminSnapshot() {
  const l = machine.latest;
  return {
    booted: machine.booted, engineKind: machine.engineKind, commit: machine.commit, manual: machine.manual === true,
    key: KEY_TEXT, code: machine.code, url: `ws://${HOST === '0.0.0.0' ? 'localhost' : HOST}:${PORT}/ws`,
    limits: LIMITS, patterns: machine.patterns,
    machine: l && { engine: l.engine, pattern: l.pattern, depth: l.depth, stroke: l.stroke, speed: l.speed, sensation: l.sensation,
      motor: l.motor, homing: l.homing, homingCount: l.homingCount, fault: l.fault },
    clients: [...sessions].map((s) => ({ id: s.id, address: s.address, controlling: s.controlling })),
    network: { down: networkDown(), frozen: networkFrozen(), latencyMs: network.latencyMs,
      downLeft: Math.max(0, Math.ceil((network.downUntil - Date.now()) / 1000)),
      frozenLeft: Math.max(0, Math.ceil((network.frozenUntil - Date.now()) / 1000)) },
    uptime: Math.floor((Date.now() - machine.bootedAt) / 1000),
  };
}
setInterval(() => broadcastAdmin('snapshot', adminSnapshot()), 250);

const ADMIN_ACTIONS = {
  // The M5 remote talks to the pattern engine directly (ESP-NOW), not through the WebSocket
  'remote-play': (b) => command('play', Number(b?.pattern ?? 0)),
  'remote-pause': () => command('pause'),
  'remote-resume': () => command('resume'),
  'remote-stop': () => command('stop'),
  'remote-set': (b) => { for (const k of ['speed', 'depth', 'stroke', 'sensation']) if (typeof b?.[k] === 'number') command(k, b[k]); },
  'wifi-drop': (b) => {
    network.downUntil = Date.now() + 1000 * Number(b?.seconds ?? 10);
    for (const s of [...sessions]) s.ws.kill();
    log('warn', `WiFi down for ${b?.seconds ?? 10}s`);
  },
  freeze: (b) => {
    network.frozenUntil = Date.now() + 1000 * Number(b?.seconds ?? 5);
    log('warn', `network frozen for ${b?.seconds ?? 5}s (connections stay open, nothing gets through)`);
  },
  latency: (b) => { network.latencyMs = Math.max(0, Math.min(2000, Number(b?.ms ?? 0))); log('info', `latency ${network.latencyMs} ms`); },
  fault: (b) => { command('fault', Number(b?.code ?? 1)); log('error', 'motor fault injected'); },
  restart: () => { restartMachine(); },
};

const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://x');
  const cors = { 'access-control-allow-origin': '*' };
  try {
    if (url.pathname === '/' || url.pathname === '/machine.html') {
      const html = await readFile(new URL('./machine.html', import.meta.url));
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-cache' });
      return res.end(html);
    }
    if (url.pathname === '/admin/events') {
      res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', connection: 'keep-alive', ...cors });
      res.write(`event: snapshot\ndata: ${JSON.stringify(adminSnapshot())}\n\n`);
      for (const entry of [...logLines].reverse()) res.write(`event: log\ndata: ${JSON.stringify(entry)}\n\n`);
      admins.add(res);
      req.on('close', () => admins.delete(res));
      return;
    }
    if (url.pathname.startsWith('/admin/') && req.method === 'POST') {
      const action = ADMIN_ACTIONS[url.pathname.slice(7)];
      if (!action) { res.writeHead(404, cors); return res.end(); }
      let body = '';
      for await (const chunk of req) body += chunk;
      action(body ? JSON.parse(body) : null);
      res.writeHead(200, { 'content-type': 'application/json', ...cors });
      return res.end('{"ok":true}');
    }
    res.writeHead(404);
    res.end();
  } catch (error) {
    res.writeHead(500);
    res.end(String(error.message));
  }
});
server.on('upgrade', onUpgrade);
server.listen(PORT, HOST, () => {
  console.log(`[virtual-ossm] machine page http://${HOST === '0.0.0.0' ? 'localhost' : HOST}:${PORT}/  stream ws://…:${PORT}/ws`);
  console.log(`[virtual-ossm] access key ${KEY_TEXT}`);
});
bootMachine();

function round(v, digits) {
  const f = 10 ** digits;
  return Math.round(Number(v) * f) / f;
}
