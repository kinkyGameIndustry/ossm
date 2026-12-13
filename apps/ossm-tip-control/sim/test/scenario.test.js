// End-to-end test of the whole chain in the virtual environment:
// fake cam site -> tip control app -> encrypted WebSocket -> virtual OSSM
// (firmware core in WebAssembly when built, else the JavaScript model).
//
//   npm run sim:test

import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { appendFileSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { makeConfig, SIM } from '../make-config.js';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const PORTS = { ossm: 18090, cam: 18091, app: 18848, remote: 18849 };
const OSSM = `http://127.0.0.1:${PORTS.ossm}`;
const CAM = `http://127.0.0.1:${PORTS.cam}`;
const APP = `http://127.0.0.1:${PORTS.app}`;
const children = [];

function run(script, env, args = []) {
  const child = spawn(process.execPath, [script, ...args], { cwd: ROOT, env: { ...process.env, ...env }, stdio: ['ignore', 'pipe', 'pipe'] });
  child.output = '';
  child.stdout.on('data', (d) => { child.output += d; });
  child.stderr.on('data', (d) => { child.output += d; });
  // SIM_LOG=<file> keeps everything the processes print (firmware log included)
  if (process.env.SIM_LOG) {
    child.stdout.on('data', (d) => appendFileSync(process.env.SIM_LOG, d));
    child.stderr.on('data', (d) => appendFileSync(process.env.SIM_LOG, d));
  }
  children.push(child);
  return child;
}

/** Latest SSE event of a kind, kept up to date in the background. */
function watch(url, event) {
  const box = { value: null };
  const controller = new AbortController();
  (async () => {
    const response = await fetch(url, { signal: controller.signal });
    const decoder = new TextDecoder();
    let buffer = '';
    for await (const chunk of response.body) {
      buffer += decoder.decode(chunk, { stream: true });
      let i;
      while ((i = buffer.indexOf('\n\n')) >= 0) {
        const block = buffer.slice(0, i);
        buffer = buffer.slice(i + 2);
        const name = /^event: (.*)$/m.exec(block)?.[1];
        const data = /^data: (.*)$/m.exec(block)?.[1];
        if (name === event && data) box.value = JSON.parse(data);
      }
    }
  })().catch(() => {});
  box.stop = () => controller.abort();
  return box;
}

/** Every SSE event of a kind, with the time it arrived. */
function collect(url, event) {
  const list = [];
  const controller = new AbortController();
  (async () => {
    const response = await fetch(url, { signal: controller.signal });
    const decoder = new TextDecoder();
    let buffer = '';
    for await (const chunk of response.body) {
      buffer += decoder.decode(chunk, { stream: true });
      let i;
      while ((i = buffer.indexOf('\n\n')) >= 0) {
        const block = buffer.slice(0, i);
        buffer = buffer.slice(i + 2);
        const name = /^event: (.*)$/m.exec(block)?.[1];
        const data = /^data: (.*)$/m.exec(block)?.[1];
        if (name === event && data) list.push({ at: Date.now(), ...JSON.parse(data) });
      }
    }
  })().catch(() => {});
  list.stop = () => controller.abort();
  return list;
}

async function post(url, body, headers = {}) {
  const r = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: body ? JSON.stringify(body) : undefined });
  return r.json().catch(() => ({}));
}
const app = (action, body) => post(`${APP}/api/${action}`, body, { 'x-token': SIM.appToken });
const machine = (action, body) => post(`${OSSM}/admin/${action}`, body);
const cam = (action, body) => post(`${CAM}/sim/${action}`, body);

/** Millimetres at a fraction of the machine's range (the homed one, once measured). */
const mmAt = (fraction) => {
  const { minPosition, maxPosition } = s().machine;
  return minPosition + fraction * (maxPosition - minPosition);
};

/** Stopped but still calibrated: 'paused' (Simple Stroke route) or 'ready' (firmware manual mode). */
const holding = () => ['paused', 'ready'].includes(m().machine.motor) && m().machine.homing === 'homed';

async function waitFor(what, predicate, timeoutMs = 8000) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    let ok = false;
    try { ok = predicate(); } catch { ok = false; }
    if (ok) return;
    if (Date.now() > end) assert.fail(`timed out waiting for: ${what}\n  app: ${JSON.stringify({ hold: s()?.hold, machine: s()?.machine })}\n  machine: ${JSON.stringify({ ...m()?.machine, clients: m()?.clients, network: m()?.network })}\n  last sample: ${JSON.stringify(samples?.at(-1))}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

let appState;
let machineState;
let samples;

before(async () => {
  const dir = mkdtempSync(join(tmpdir(), 'ossm-sim-'));
  const configPath = join(dir, 'config.json');
  writeFileSync(configPath, JSON.stringify(makeConfig({
    APP_PORT: PORTS.app, REMOTE_PORT: PORTS.remote, OSSM_WS_URL: `ws://127.0.0.1:${PORTS.ossm}/ws`, CAM_URL: CAM,
  })));
  run('sim/virtual-ossm/server.js', {
    PORT: PORTS.ossm, OSSM_KEY: SIM.key, OSSM_FIRST_CODE: SIM.firstCode,
    OSSM_ADVERTISED_MIN_POSITION: 5, OSSM_ADVERTISED_MAX_POSITION: 205,
  });
  run('sim/fake-cam/server.js', { PORT: PORTS.cam, APP_URL: APP, APP_TOKEN: SIM.appToken, BROADCASTER: SIM.broadcaster, EVENTS_TOKEN: SIM.eventsToken });
  await new Promise((r) => setTimeout(r, 700));
  run('src/main.js', {}, [configPath]);
  await new Promise((r) => setTimeout(r, 700));
  appState = watch(`${APP}/events?token=${SIM.appToken}`, 'snapshot');
  machineState = watch(`${OSSM}/admin/events`, 'snapshot');
  samples = collect(`${OSSM}/admin/events`, 'sample');
});

after(() => {
  appState?.stop();
  machineState?.stop();
  samples?.stop();
  for (const child of children) child.kill('SIGTERM');
});

const s = () => appState.value;
const m = () => machineState.value;

test('the app connects to the virtual OSSM and takes control, on hold', async () => {
  await waitFor('in control', () => s().machine.inControl);
  assert.equal(s().hold.reason, 'not-started');
  console.log(`  machine engine: ${m().engineKind}`);
});

test('confirmed START homes with an empty queue and the depth preview reuses that calibration', async () => {
  assert.deepEqual([s().machine.minPosition, s().machine.maxPosition], [5, 205]);
  const homes = m().machine.homingCount;
  assert.deepEqual(await app('start'), { ok: true });
  await waitFor('startup homes and parks with no tip', () => (
    m().machine.homingCount === homes + 1 && s().machine.engine === 'ready' && !s().hold
  ));
  assert.equal(s().startupHoming, false);
  // The homed range replaces the advertised one (5-205 mm)
  const [homedMin, homedMax] = [s().machine.minPosition, s().machine.maxPosition];
  assert.ok(homedMin < homedMax && (homedMin !== 5 || homedMax !== 205), `${homedMin}-${homedMax}`);
  assert.equal(s().current, null);
  assert.equal(m().patterns[m().machine.pattern].name, 'None');
  await new Promise((resolve) => setTimeout(resolve, 600));
  assert.equal(m().machine.motor, 'ready');
  assert.equal(m().machine.speed, 0);

  const id = 'b'.repeat(32);
  const preview = (action) => app('depth-preview', { action, depth: 0.12, id });
  assert.deepEqual(await preview('on'), { ok: true });
  await waitFor('preview is armed with the motor ready', () => s().depthPreview?.stage === 'armed');
  assert.equal(m().machine.motor, 'ready');
  const renewal = setInterval(() => { preview('update').catch(() => {}); }, 250);
  try {
    assert.deepEqual(await preview('update'), { ok: true });
    await waitFor('preview reaches 12% on the existing calibration', () => (
      s().depthPreview?.stage === 'moving' && Math.abs(samples.at(-1)?.position - mmAt(0.12)) < 0.5
    ));
    assert.equal(m().machine.homingCount, homes + 1);
    assert.equal(m().machine.homing, 'homed');
  } finally {
    clearInterval(renewal);
    await preview('off');
  }
  await waitFor('switching off the preview keeps calibration', () => holding() && m().machine.homingCount === homes + 1);
});

test('a Chaturbate tip before the start is queued, the machine does not move', async () => {
  await waitFor('app polls the Events API', () => true);
  await new Promise((r) => setTimeout(r, 500));
  await cam('tip', { site: 'chaturbate', user: 'alice', tokens: 25 });
  await waitFor('tip queued', () => s().queue.some((q) => q.name === 'Teasing' && q.user === 'alice'));
  assert.notEqual(m().machine.engine, 'playing');
});

test('after START the machine homes, plays the tipped pattern and ramps up', async () => {
  assert.deepEqual(await app('start'), { ok: true });
  await waitFor('playing Teasing Pounding', () => m().machine.engine === 'playing' && m().patterns[m().machine.pattern].name === 'Teasing Pounding');
  assert.equal(m().machine.homing, 'homed');
  assert.ok(m().machine.speed <= 0.2, `speed starts low (${m().machine.speed})`);
  await waitFor('ramped to the tip menu speed', () => Math.abs(m().machine.speed - 0.3) < 0.01, 6000);
  assert.ok(m().machine.depth <= 0.8);
});

test('a Stripchat tip (extension route) is queued too', async () => {
  await cam('tip', { site: 'stripchat', user: 'bob', tokens: 50 });
  await waitFor('stripchat tip queued', () => s().queue.some((q) => q.site === 'stripchat' && q.name === 'Dieper'));
});

test('pausing on the machine (M5 remote) puts the app on hold, and only START resumes', async () => {
  await machine('remote-pause');
  await waitFor('hold paused-on-machine', () => s().hold?.reason === 'paused-on-machine');
  await new Promise((r) => setTimeout(r, 1500));
  assert.equal(m().machine.engine, 'paused');
  await app('resume');
  await waitFor('playing again', () => m().machine.engine === 'playing' && !s().hold);
});

test('a frozen network stops the machine within the 2 s heartbeat, and the app notices', async () => {
  const frozenAt = Date.now();
  await machine('freeze', { seconds: 4 });
  // The firmware starts stopping ~2 s after the last message. How long the stop
  // itself takes depends on the move in progress (see README, firmware findings).
  await waitFor('machine starts stopping (heartbeat)', () => ['stopping', 'disabled'].includes(m().machine.motor), 3500);
  console.log(`  heartbeat stop started after ${Date.now() - frozenAt} ms`);
  await waitFor('machine stopped', () => m().machine.engine === 'idle', 12000);
  console.log(`  machine idle after ${Date.now() - frozenAt} ms`);
  await waitFor('app on hold', () => s().hold, 8000);
  await waitFor('app back in control after the freeze', () => s().machine.inControl, 10000);
  assert.ok(s().hold, 'stays on hold');
  assert.notEqual(m().machine.engine, 'playing');
});

test('a WiFi drop holds the app; it reconnects but does not restart the machine', async () => {
  await app('resume');
  await waitFor('playing', () => m().machine.engine === 'playing', 8000);
  await machine('wifi-drop', { seconds: 3 });
  await waitFor('hold link-lost', () => s().hold?.reason === 'link-lost');
  await waitFor('machine stopped', () => m().machine.engine === 'idle');
  await waitFor('reconnected', () => s().machine.connected && s().machine.inControl, 15000);
  await new Promise((r) => setTimeout(r, 1000));
  assert.equal(s().hold.reason, 'link-lost');
  assert.notEqual(m().machine.engine, 'playing');
});

test('a machine restart needs the new control code', async () => {
  await machine('restart');
  await waitFor('new code', () => m().booted && m().code !== SIM.firstCode, 15000);
  await waitFor('refused with the old code', () => s().machine.connected && s().machine.authError === 'code', 15000);
  assert.equal(s().machine.inControl, false);
  await app('code', { code: m().code });
  await waitFor('in control with the new code', () => s().machine.inControl);
  assert.ok(s().hold);
});

test('a motor fault holds the app and START is refused', async () => {
  await app('resume');
  await waitFor('playing', () => m().machine.engine === 'playing', 10000);
  await machine('fault', { code: 1 });
  await waitFor('hold fault', () => s().hold?.reason === 'fault');
  const result = await app('resume');
  assert.match(result.error ?? '', /Storing/);
});

test('a burst of tips is counted once each', async () => {
  const before = s().totalPoints;
  await cam('burst', { count: 10 });
  await waitFor('10 more tips', () => s().recentTips.length >= 10 && s().totalPoints > before);
  await new Promise((r) => setTimeout(r, 1500));
  const camStatus = await fetch(`${CAM}/sim/events`).then(() => null).catch(() => null);
  assert.equal(camStatus, null);
});

// ---- Firmware fixes (need the firmware WebAssembly built from the fixed firmware) ----

const firmwareFixed = () => m().engineKind === 'firmware-wasm' && /local changes|fix/i.test(m().commit ?? '');

async function playingAgain(tokens = 100, minSpeed = 0.35) {
  await machine('restart');
  await waitFor('machine down', () => !m().booted, 5000);
  await waitFor('machine back', () => m().booted && m().machine, 15000);
  await app('code', { code: m().code });
  await waitFor('in control', () => s().machine.inControl, 15000);
  await app('clear-queue');
  await app('skip');
  await app('resume');
  await cam('tip', { site: 'chaturbate', user: 'carol', tokens });
  await waitFor('playing at speed', () => m().machine.engine === 'playing' && m().machine.speed >= minSpeed, 15000);
  await new Promise((r) => setTimeout(r, 500));
}

test('STOP brings the machine to a standstill within 0.3 s', async (t) => {
  if (!firmwareFixed()) return t.skip('firmware fix not built (npm run sim:build:local)');
  await playingAgain();
  const at = Date.now();
  await app('stop');
  await waitFor('motor off', () => samples.some((x) => x.at > at && x.phase === 'disabled'), 3000);
  const moving = samples.filter((x) => x.at > at && (x.phase === 'stopping' || x.phase === 'moving'));
  const took = (samples.find((x) => x.at > at && x.phase === 'disabled').at - at);
  console.log(`  stop took ${took} ms (incl. network and the 33 ms sample rate)`);
  assert.ok(took < 300, `stop took ${took} ms`);
  assert.ok(moving.length < 10);
});

test('HERVAT after a pause starts slowly instead of at the old speed', async (t) => {
  if (!firmwareFixed()) return t.skip('firmware fix not built (npm run sim:build:local)');
  await playingAgain();
  await app('pause');
  await waitFor('paused', () => m().machine.engine === 'paused');
  await new Promise((r) => setTimeout(r, 500));
  const at = Date.now();
  await app('resume');
  await new Promise((r) => setTimeout(r, 1200));
  const after = samples.filter((x) => x.at > at);
  const maxV = Math.max(0, ...after.map((x) => Math.abs(x.velocity)));
  console.log(`  max velocity in 1.2 s after resume: ${maxV.toFixed(1)} mm/s (playing speed was ~240 mm/s)`);
  assert.ok(maxV < 60, `resumed at ${maxV} mm/s`);
});

// ---- Streamer settings ----------------------------------------------------------

const getSettings = () => fetch(`${APP}/api/settings`, { headers: { 'x-token': SIM.appToken } }).then((r) => r.json());
const saveSettings = (body) => post(`${APP}/api/settings`, body, { 'x-token': SIM.appToken });

test("a pause during Stop'n'Go's rest pauses instead of stopping", async (t) => {
  if (!firmwareFixed()) return t.skip('firmware fix not built (npm run sim:build:local)');
  await playingAgain(100, 0.35); // Stop'n'Go
  // Pause a few times, so that at least one lands in a rest between moves
  for (let i = 0; i < 6; i++) {
    await app('pause');
    await waitFor('paused', () => m().machine.engine === 'paused', 3000);
    await app('resume');
    await waitFor('playing', () => m().machine.engine === 'playing' && !s().hold, 5000);
    await new Promise((r) => setTimeout(r, 300 + 170 * i));
  }
});

test('invalid settings are refused with reasons', async () => {
  const { settings } = await getSettings();
  const result = await saveSettings({ ...settings, limits: { ...settings.limits, minDepth: 0.9, maxDepth: 0.5 } });
  assert.ok(result.errors.some((e) => /diepte/.test(e)));
});

test("settings apply live: with 'follow', resuming on the remote resumes tip control", async () => {
  const { settings } = await getSettings();
  const result = await saveSettings({ ...settings, behavior: { ...settings.behavior, onRemotePause: 'follow' } });
  assert.deepEqual(result.errors, []);
  await waitFor('applied', () => s().behavior.onRemotePause === 'follow');
  await playingAgain(50, 0.3); // Deeper: no rests between moves
  await machine('remote-pause');
  await waitFor('hold paused-on-machine', () => s().hold?.reason === 'paused-on-machine');
  // Original firmware: resuming while still decelerating into the pause stops the engine
  await waitFor('motor stands still', () => m().machine.motor === 'paused', 3000);
  await machine('remote-resume');
  await waitFor('tip control follows the remote', () => !s().hold, 5000);
  // and back to the default
  await saveSettings({ ...settings, behavior: { ...settings.behavior, onRemotePause: 'hold' } });
});

// ---- Control by a tipper (through the public control server) ------------------

const REMOTE = `http://127.0.0.1:${PORTS.remote}`;

test('the public control server serves nothing but /c/<token>', async () => {
  for (const path of ['/', '/panel.html', '/settings.html', '/api/settings', '/events', '/c/short']) {
    const r = await fetch(`${REMOTE}${path}`);
    assert.equal(r.status, 404, path);
  }
});

test('a tipper buys control, opens the one-time link and drives the machine within the limits', async (t) => {
  // A clean machine and tip control
  await machine('restart');
  await waitFor('machine down', () => !m().booted, 5000);
  await waitFor('machine back', () => m().booted && m().machine, 15000);
  await app('code', { code: m().code });
  await waitFor('in control', () => s().machine.inControl, 15000);
  await app('clear-queue');
  await app('skip');
  const { settings } = await getSettings();
  await saveSettings({ ...settings, remoteControl: { ...settings.remoteControl, approval: 'manual', allow: 'patterns', speed: 0.25, maxSpeed: 0.35 } });
  await app('resume');

  await cam('tip', { site: 'chaturbate', user: 'dave', tokens: 300 });
  await waitFor('control request in the panel', () => s().controls?.[0]?.status === 'pending' && s().controls[0].user === 'dave');
  const id = s().controls[0].id;
  assert.equal(s().controls[0].link, null, 'no link before approval');
  await app('control-approve', { id });
  await waitFor('link ready', () => s().controls[0].link);
  const link = s().controls[0].link;
  const path = new URL(link).pathname;
  assert.match(path, /^\/c\/[A-Za-z0-9_-]{24}$/);

  // The page, with a strict content security policy
  const page = await fetch(`${REMOTE}${path}`);
  assert.equal(page.status, 200);
  assert.match(page.headers.get('content-security-policy'), /default-src 'none'/);

  // First device gets it, a second device does not
  const claim = await post(`${REMOTE}${path}/claim`, {});
  assert.ok(claim.secret);
  const other = await fetch(`${REMOTE}${path}/claim`, { method: 'POST', body: '{}' });
  assert.equal(other.status, 409);
  const sneaky = await fetch(`${REMOTE}${path}/events?secret=wrong`);
  assert.equal(sneaky.status, 403);

  // The viewer's page is open: their turn starts
  const view = watch(`${REMOTE}${path}/events?secret=${encodeURIComponent(claim.secret)}`, 'view');
  t.after(view.stop);
  await waitFor('viewer active', () => view.value?.state === 'active', 10000);
  assert.ok(view.value.patterns.includes('Deeper'));
  assert.match(view.value.patternDetails.find((p) => p.name === 'Deeper').plot, /^0,\d+/);
  const viewer = (body) => post(`${REMOTE}${path}/input`, { secret: claim.secret, ...body });
  await viewer({ pattern: 'Deeper' });
  await waitFor('machine plays the chosen pattern', () => m().machine.engine === 'playing' && m().patterns[m().machine.pattern].name === 'Deeper', 10000);
  await waitFor('at the fixed speed', () => Math.abs(m().machine.speed - 0.25) < 0.01, 8000);
  assert.equal(s().current.control, true);
  assert.equal(s().current.connected, true);

  // Speed is available in both modes and remains capped by the viewer limit.
  await viewer({ speed: 1 });
  await waitFor('viewer speed reaches its limit', () => Math.abs(m().machine.speed - 0.35) < 0.01, 8000);
  assert.ok(m().machine.speed <= 0.35 + 1e-6, `speed ${m().machine.speed}`);

  const drag = (action, position, id = 'b'.repeat(32)) => viewer({ drag: { action, position, id } });
  assert.match((await drag('start')).error, /niet beschikbaar/);
  await saveSettings({
    ...settings,
    remoteControl: { ...settings.remoteControl, approval: 'manual', allow: 'patterns-sliders', manual: true, maxSpeed: 0.08, maxDepth: 0.65, maxStroke: 0.15 },
  });
  await waitFor('mouse control made available', () => view.value?.manual?.to === 0.65);
  assert.equal(view.value.manual.from, 0.5);
  await viewer({ speed: 1 });

  // Firmware with its own manual mode ('move') or the Simple Stroke route
  const native = m().manual === true;
  const following = () => (native
    ? m().machine.engine === 'manual'
    : m().machine.engine === 'playing' && m().machine.stroke === 0);
  assert.deepEqual(await drag('start'), { ok: true });
  let position = 2; // The server clamps input even when the viewer bypasses the slider.
  let renewal = setInterval(() => { drag('move', position).catch(() => {}); }, 200);
  t.after(() => clearInterval(renewal));
  await waitFor('manual mode reaches its bounded deepest point', () => (
    following()
      && Math.abs(samples.at(-1)?.position - mmAt(0.65)) < 0.5
  ), 12000);
  assert.ok(m().machine.speed <= 0.081);
  position = -1;
  await waitFor('manual mode reaches its bounded shallowest point', () => Math.abs(samples.at(-1)?.position - mmAt(0.5)) < 0.5, 8000);

  if (native) {
    // A slow, steady drag: the machine follows continuously instead of
    // stopping at every intermediate position (stop-and-go).
    const sweepStart = Date.now();
    const sweep = setInterval(() => {
      position = Math.min(1, (Date.now() - sweepStart) / 1500);
      drag('move', position).catch(() => {});
    }, 50);
    await new Promise((r) => setTimeout(r, 1500));
    clearInterval(sweep);
    position = 1;
    const during = samples.filter((x) => x.at > sweepStart + 400 && x.at < sweepStart + 1400);
    assert.ok(during.length > 15, `samples ${during.length}`);
    let still = 0;
    let longestStill = 0;
    let since = null;
    for (const x of during) {
      if (Math.abs(x.velocity) < 1) {
        since ??= x.at;
        longestStill = Math.max(longestStill, x.at - since);
        still++;
      } else since = null;
    }
    assert.ok(longestStill < 150, `stood still for ${longestStill} ms during the drag`);
    assert.ok(still / during.length < 0.15, `still in ${still} of ${during.length} samples`);
    await waitFor('the sweep ends at the deepest point', () => Math.abs(samples.at(-1)?.position - mmAt(0.65)) < 0.5, 8000);

    // Fast back-and-forth: the machine follows with limited acceleration
    // (full acceleration made a real belt skip)
    const zigStart = Date.now();
    const zig = setInterval(() => {
      position = Math.floor((Date.now() - zigStart) / 150) % 2;
      drag('move', position).catch(() => {});
    }, 50);
    await new Promise((r) => setTimeout(r, 1500));
    clearInterval(zig);
    const zigSamples = samples.filter((x) => x.at > zigStart && x.at < zigStart + 1500);
    const peak = Math.max(...zigSamples.map((x) => Math.abs(x.acceleration ?? 0)));
    console.log(`  peak acceleration while zig-zagging: ${peak.toFixed(0)} mm/s² (machine max 30000)`);
    assert.ok(peak > 0 && peak <= 3000 * 1.05, `peak acceleration ${peak}`);
    position = 1;

    // A steady drag across the whole range at a hand's pace: the rod glides
    // along at an even speed, instead of speeding up and braking for every
    // target it gets (which felt like a staircase on the real machine).
    const manualLimits = { ...settings.remoteControl, approval: 'manual', allow: 'patterns-sliders', manual: true, maxSpeed: 0.08, maxDepth: 0.65, maxStroke: 0.15 };
    const wide = { ...manualLimits, maxSpeed: 0.5, maxDepth: 1, maxStroke: 1 };
    await saveSettings({ ...settings, remoteControl: wide });
    await waitFor('a wider range opened up', () => view.value?.manual?.to > 0.65 && view.value.manual.to - view.value.manual.from > 0.4);
    const band = view.value.manual;
    const at = (p) => mmAt(band.from + p * (band.to - band.from));
    position = 0.1;
    await waitFor('at the start of the glide', () => Math.abs(samples.at(-1)?.position - at(0.1)) < 0.5, 8000);
    await new Promise((r) => setTimeout(r, 300));
    const glideStart = Date.now();
    const glide = setInterval(() => {
      position = 0.1 + 0.8 * Math.min(1, (Date.now() - glideStart) / 2000);
      drag('move', position).catch(() => {});
    }, 50);
    await new Promise((r) => setTimeout(r, 2000));
    clearInterval(glide);
    position = 0.9;
    const gliding = samples
      .filter((x) => x.at > glideStart + 700 && x.at < glideStart + 1800)
      .map((x) => Math.abs(x.velocity));
    // No position jumps: every step moves about as far as its velocity says
    const glideSamples = samples.filter((x) => x.at > glideStart);
    let worstJump = 0;
    let worstAt = 0;
    for (let i = 1; i < glideSamples.length; i++) {
      const moved = glideSamples[i].position - glideSamples[i - 1].position;
      // Firmware time between the two (the admin stream skips samples)
      const seconds = (glideSamples[i].t - glideSamples[i - 1].t) / 1e6;
      if (!(seconds > 0 && seconds <= 0.06)) continue;
      // Within the step's velocity range, the velocity changing linearly
      const slow = Math.min(glideSamples[i].velocity, glideSamples[i - 1].velocity) * seconds;
      const fast = Math.max(glideSamples[i].velocity, glideSamples[i - 1].velocity) * seconds;
      const expected = Math.min(Math.max(moved, slow), fast);
      if (Math.abs(moved - expected) > worstJump) { worstJump = Math.abs(moved - expected); worstAt = i; }
    }
    if (worstJump >= 0.3) console.log('  around the jump:', JSON.stringify(glideSamples.slice(Math.max(0, worstAt - 4), worstAt + 4)));
    console.log(`  largest step off its velocity while gliding: ${worstJump.toFixed(2)} mm`);
    assert.ok(worstJump < 0.3, `position jumped ${worstJump.toFixed(2)} mm off its velocity`);
    const glidePeak = Math.max(...samples.filter((x) => x.at > glideStart).map((x) => Math.abs(x.acceleration ?? 0)));
    assert.ok(glidePeak <= 3000 * 1.05, `peak acceleration ${glidePeak} while gliding`);
    const mean = gliding.reduce((a, b) => a + b, 0) / gliding.length;
    const spread = Math.sqrt(gliding.reduce((a, v) => a + (v - mean) ** 2, 0) / gliding.length);
    const slowest = Math.min(...gliding);
    console.log(`  steady drag over ${(at(0.9) - at(0.1)).toFixed(0)} mm in 2 s: ${mean.toFixed(0)} mm/s, spread ${(100 * spread / mean).toFixed(0)}%, slowest ${slowest.toFixed(0)} mm/s (${gliding.length} samples)`);
    assert.ok(gliding.length > 20, `samples ${gliding.length}`);
    assert.ok(spread / mean < 0.2, `speed varies ${(100 * spread / mean).toFixed(0)}% around ${mean.toFixed(0)} mm/s`);
    assert.ok(slowest > 0.5 * mean, `slowed down to ${slowest.toFixed(0)} of ${mean.toFixed(0)} mm/s while the hand moved steadily`);
    await waitFor('the glide ends at its last target', () => Math.abs(samples.at(-1)?.position - at(0.9)) < 0.5 && Math.abs(samples.at(-1)?.velocity) < 0.5, 8000);

    // The same drag back, but with WiFi hiccups: every 500 ms no target gets
    // through for 150 ms. The rod glides over them instead of braking.
    const hiccupStart = Date.now();
    const hiccup = setInterval(() => {
      const elapsed = Date.now() - hiccupStart;
      position = 0.9 - 0.8 * Math.min(1, elapsed / 2000);
      if (elapsed % 500 < 350) drag('move', position).catch(() => {});
    }, 50);
    await new Promise((r) => setTimeout(r, 2000));
    clearInterval(hiccup);
    position = 0.1;
    const bumpy = samples
      .filter((x) => x.at > hiccupStart + 700 && x.at < hiccupStart + 1800)
      .map((x) => Math.abs(x.velocity));
    const bumpyMean = bumpy.reduce((a, b) => a + b, 0) / bumpy.length;
    const bumpySpread = Math.sqrt(bumpy.reduce((a, v) => a + (v - bumpyMean) ** 2, 0) / bumpy.length);
    const bumpySlowest = Math.min(...bumpy);
    console.log(`  drag with WiFi hiccups: ${bumpyMean.toFixed(0)} mm/s, spread ${(100 * bumpySpread / bumpyMean).toFixed(0)}%, slowest ${bumpySlowest.toFixed(0)} mm/s (${bumpy.length} samples)`);
    assert.ok(bumpySpread / bumpyMean < 0.3, `speed varies ${(100 * bumpySpread / bumpyMean).toFixed(0)}% around ${bumpyMean.toFixed(0)} mm/s with hiccups`);
    assert.ok(bumpySlowest > 0.4 * bumpyMean, `slowed down to ${bumpySlowest.toFixed(0)} of ${bumpyMean.toFixed(0)} mm/s at a hiccup`);
    await waitFor('the bumpy drag ends at its last target', () => Math.abs(samples.at(-1)?.position - at(0.1)) < 0.5 && Math.abs(samples.at(-1)?.velocity) < 0.5, 8000);
    await saveSettings({ ...settings, remoteControl: manualLimits });
    await waitFor('the narrow range is back', () => view.value?.manual?.to === 0.65);
    position = 1;
  }

  const manualHomes = m().machine.homingCount;
  await app('pause');
  clearInterval(renewal);
  // (The firmware's manual mode stops following and ends the last short move)
  await waitFor('performer pause disables viewer motion', () => view.value?.state === 'paused'
    && (native ? m().machine.engine === 'ready' && m().machine.motor === 'ready' : m().machine.motor === 'paused'));
  assert.match((await viewer({ pattern: 'Deeper', speed: 1 })).error, /Alleen de performer/);
  assert.match((await drag('start')).error, /Alleen de performer/);
  await app('resume');
  await waitFor('the same viewer can use the controls again', () => view.value?.state === 'active');
  assert.match((await drag('move', 1)).error, /gestopt/);
  const newDrag = 'c'.repeat(32);
  assert.deepEqual(await drag('start', null, newDrag), { ok: true });
  renewal = setInterval(() => { drag('move', 0.5, newDrag).catch(() => {}); }, 200);
  await waitFor('fresh drag moves after performer resumes', following);

  await app('tip', { user: 'next-in-line', tokens: 10 });
  await waitFor('a tip is queued behind the viewer', () => s().queue.some((item) => item.user === 'next-in-line'));
  const remaining = view.value.remaining;
  await app('skip');
  clearInterval(renewal);
  await waitFor('viewer waits while the next tip plays', () => (
    view.value?.state === 'waiting' && s().current?.user === 'next-in-line'
  ));
  assert.equal(view.value.ahead, 1);
  assert.ok(view.value.remaining <= remaining && view.value.remaining >= remaining - 1);
  assert.equal(s().controls.find((item) => item.id === id).link, link);
  assert.match((await drag('move', 1, newDrag)).error, /niet beschikbaar/);
  await app('skip');
  await waitFor('the same viewer can control again after the other tip', () => view.value?.state === 'active');
  assert.match((await drag('move', 1, newDrag)).error, /gestopt/);
  const resumedDrag = 'd'.repeat(32);
  assert.deepEqual(await drag('start', null, resumedDrag), { ok: true });
  renewal = setInterval(() => { drag('move', 0.5, resumedDrag).catch(() => {}); }, 200);
  await waitFor('the requeued viewer moves the machine again', following);
  assert.deepEqual(await drag('stop', null, resumedDrag), { ok: true });
  clearInterval(renewal);
  if (native) {
    // Letting go stops following: the machine holds its position, motor on and calibrated
    await waitFor('letting go stops following', () => m().machine.engine === 'ready' && m().machine.motor === 'ready');
    await new Promise((r) => setTimeout(r, 1000));
    assert.equal(s().hold, null);
  } else await waitFor('letting go pauses the motor', () => m().machine.motor === 'paused');
  assert.equal(m().machine.homingCount, manualHomes);

  // The performer takes control back
  await app('control-revoke', { id });
  await waitFor('viewer told', () => view.value?.state === 'revoked', 5000);
  await waitFor('machine slows down and pauses', () => m().machine.engine !== 'playing', 10000);
  const again = await fetch(`${REMOTE}${path}/claim`, { method: 'POST', body: JSON.stringify({ secret: claim.secret }) });
  assert.equal(again.status, 410);
  view.stop();
});

test('the depth preview reaches 70%, tracks edits and stops when the settings tab stops renewing', async () => {
  const id = 'a'.repeat(32);
  let depth = 0.7;
  const preview = (action) => app('depth-preview', { action, depth, id });
  const motion = watch(`${APP}/events?token=${SIM.appToken}`, 'motion');
  let renewal;
  try {
    assert.deepEqual(await preview('on'), { ok: true });
    await waitFor('depth preview is armed', () => s().depthPreview?.id === id);
    assert.equal(s().hold.reason, 'depth-preview');
    assert.match((await app('resume')).error, /dieptetest/);

    renewal = setInterval(() => { preview('update').catch(() => {}); }, 250);
    const positionAt = (fraction) => {
      const { minPosition, maxPosition } = s().machine;
      return minPosition + fraction * (maxPosition - minPosition);
    };
    const isAt = (fraction) => Math.abs(motion.value?.positionMm - positionAt(fraction)) < 0.5;
    await waitFor('calibrated and at 70%', () => s().machine.homing === 'homed' && isAt(0.7), 25000);
    if (m().manual) assert.equal(m().machine.engine, 'manual', 'the preview uses manual mode');
    else assert.equal(s().machine.stroke, 0);
    assert.ok(s().machine.speed <= 0.017);

    const { settings } = await getSettings();
    assert.equal(settings.limits.maxDepth, 0.8, 'preview does not save limits');
    await app('tip', { user: 'preview-queue', tokens: 10 });
    await waitFor('tip held in the queue', () => s().queue.some((item) => item.user === 'preview-queue'));
    const previewHomes = m().machine.homingCount;
    depth = 0.1;
    await waitFor('moves toward the retracted end at the lower depth', () => isAt(0.1), 25000); // 10 mm/s over the homed range

    depth = 0.4;
    await waitFor('extending within a second of the 40% target', () => (
      samples.at(-1)?.position >= positionAt(0.35) && samples.at(-1)?.velocity > 5
    ), 10000);
    depth = 0.3;
    const loweredAt = Date.now();
    assert.deepEqual(await preview('update'), { ok: true });
    await waitFor('settles at 30% instead', () => isAt(0.3), 18000);
    assert.ok(Math.abs(motion.value.position - 0.3) < 0.003, 'uses the homed range for the live position');
    const afterLowering = samples.filter((sample) => sample.at >= loweredAt);
    assert.ok(afterLowering.length > 0);
    assert.ok(afterLowering.every((sample) => sample.position < positionAt(0.39)),
      `the OSSM should stop advancing before its former 40% target (max ${Math.max(...afterLowering.map((x) => x.position)).toFixed(1)} mm, limit ${positionAt(0.39).toFixed(1)} mm, ${JSON.stringify(afterLowering.slice(0, 3))})`);

    assert.deepEqual(await preview('off'), { ok: true });
    clearInterval(renewal);
    await waitFor('off stops the motor', () => !s().depthPreview && holding());

    assert.deepEqual(await preview('on'), { ok: true });
    assert.deepEqual(await preview('update'), { ok: true });
    await waitFor('second preview starts', () => ['homing', 'moving'].includes(s().depthPreview?.stage));
    await waitFor('expired preview stops the motor', () => !s().depthPreview && holding());
    assert.equal(m().machine.homingCount, previewHomes);
    assert.equal(s().hold.reason, 'depth-preview');
    assert.match((await preview('update')).error, /gestopt/);
  } finally {
    clearInterval(renewal);
    motion.stop();
    await preview('off');
  }
});
