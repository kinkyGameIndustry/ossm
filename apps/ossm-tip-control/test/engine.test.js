import { test } from 'node:test';
import assert from 'node:assert/strict';
import { TipEngine } from '../src/engine/engine.js';
import { normalizeName } from '../src/ossm/link.js';
import { validateSettings } from '../src/settings.js';

const PATTERNS = ['Simple Stroke', 'Teasing Pounding', 'Deeper'];

/** A machine that records commands and plays instantly (no homing). */
function fakeMachine() {
  const sent = [];
  const machine = {
    sent,
    info: {
      connected: true,
      inControl: true,
      hello: { patterns: PATTERNS.map((name, idx) => ({ idx, name })) },
      state: { engine: 'idle', pattern: null, speed: 0, depth: 0.5, stroke: 0.5, sensation: 0 },
      status: { fault: null, homing: 'not_homed' },
    },
    patternIndex: (name) => {
      const i = PATTERNS.findIndex((p) => normalizeName(p) === normalizeName(name));
      return i < 0 ? null : i;
    },
    patternName: (i) => PATTERNS[i] ?? null,
    play: (idx) => { sent.push(['play', idx]); machine.info.state = { ...machine.info.state, engine: 'playing', pattern: idx }; return true; },
    pause: () => { sent.push(['pause']); if (machine.info.state.engine === 'playing') machine.info.state = { ...machine.info.state, engine: 'paused' }; return true; },
    resume: () => { sent.push(['resume']); machine.info.state = { ...machine.info.state, engine: 'playing' }; return true; },
    stopMachine: () => { sent.push(['stop']); machine.info.state = { ...machine.info.state, engine: 'idle', speed: 0 }; return true; },
    set: (v) => { sent.push(['set', v]); machine.info.state = { ...machine.info.state, ...v }; return true; },
  };
  return machine;
}

const CONFIG = {
  limits: { maxSpeed: 0.5, maxDepth: 0.8, speedRampPerSecond: 0.1 },
  tipMenu: [
    { name: 'Soft', min: 10, max: 24, pattern: 'Simple Stroke', speed: 0.3, depth: 0.5, stroke: 0.4, seconds: 10, mode: 'stack' },
    { name: 'Hard', min: 25, max: 1000, pattern: 'Deeper', speed: 0.9, depth: 1.0, stroke: 1.0, seconds: 5 },
  ],
  goals: [{ name: 'G1', tokens: 30, action: { pattern: 'Teasing Pounding', speed: 0.2, seconds: 5 } }],
};

function setup(config = CONFIG) {
  let now = 0;
  const machine = fakeMachine();
  const engine = new TipEngine(config, machine, { now: () => now, resumeDelayMs: 0 });
  const run = (ms) => { for (let t = 0; t < ms; t += 100) { now += 100; engine.tick(100); } };
  return { machine, engine, run, advance: (ms) => { now += ms; } };
}

test('starts on hold: tips queue but the machine does not move', () => {
  const { machine, engine, run } = setup();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(2000);
  assert.equal(machine.sent.length, 0);
  assert.equal(engine.snapshot().queue.length, 1);
  assert.equal(engine.hold.reason, 'not-started');
});

test('confirmed start keeps a valid calibration and waits for an explicit stop to finish', () => {
  const { machine, engine } = setup();
  machine.info.state.engine = 'paused';
  Object.assign(machine.info.status, { motor: 'paused', homing: 'homed' });
  assert.equal(engine.start(), null);
  assert.ok(!machine.sent.some(([command]) => command === 'stop'));
  engine.stop();
  // Status can still describe the calibrated motor until the firmware acknowledges STOP.
  machine.info.state.engine = 'paused';
  assert.match(engine.start(), /uitgeschakeld/);
  assert.match(engine.resume(), /uitgeschakeld/);
  machine.info.state.engine = 'idle';
  Object.assign(machine.info.status, { motor: 'disabled', homing: 'not_homed' });
  machine.patternIndex = () => 3;
  assert.equal(engine.start(), null);
  engine.tick(100);
  assert.deepEqual(machine.sent.at(-1), ['play', 3]);
});

test('after start, plays the pattern and ramps speed from 0', () => {
  const { machine, engine, run } = setup();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  assert.equal(engine.resume(), null);
  run(1000);
  assert.deepEqual(machine.sent.find((c) => c[0] === 'play'), ['play', 0]);
  const speeds = machine.sent.filter((c) => c[0] === 'set' && 'speed' in c[1]).map((c) => c[1].speed);
  assert.equal(speeds[0], 0);
  assert.ok(Math.max(...speeds) <= 0.1 + 1e-9, `speed ramps slowly, got ${Math.max(...speeds)}`);
  run(5000);
  assert.equal(machine.info.state.speed, 0.3);
});

test('settings are clamped to the comfort limits', () => {
  const { machine, engine, run } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 25, user: 'a' });
  run(5000);
  assert.ok(machine.info.state.speed <= 0.5);
  assert.ok(machine.info.state.depth <= 0.8);
  assert.ok(machine.info.state.stroke <= machine.info.state.depth);
});

test('reversed depth keeps the deepest end of a stroke inside the comfort limit', () => {
  const { machine, engine, run } = setup({
    ...CONFIG,
    ossm: { reverseDepth: true },
    limits: { ...CONFIG.limits, maxDepth: 0.6 },
    tipMenu: [{ ...CONFIG.tipMenu[0], depth: 0.7, stroke: 0.25 }],
  });
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'alice' });
  run(600);
  const geometry = machine.sent.find(([command, values]) => command === 'set' && 'depth' in values)[1];
  assert.equal(geometry.depth, 0.65);
  assert.equal(geometry.stroke, 0.25);
  assert.equal(engine.snapshot().machine.depth, 0.6);
  assert.equal(engine.snapshot().machine.reverseDepth, true);

  const before = machine.sent.length;
  engine.enqueue({ ...CONFIG.tipMenu[0], mode: 'replace', depth: 0.7, stroke: 0.1 }, { user: 'alice', site: 'test' });
  run(1800);
  const updates = machine.sent.slice(before).filter(([command, values]) => command === 'set' && 'stroke' in values);
  assert.ok(updates.length > 1);
  for (const [, values] of updates) {
    assert.ok(Math.abs(values.depth - values.stroke - 0.4) < 1e-9);
  }
  assert.equal(updates.at(-1)[1].stroke, 0.1);
});

test('a reversed live depth test puts minimum and maximum at opposite ends of the firmware axis', () => {
  const { machine, engine, run } = setup({ ...CONFIG, ossm: { reverseDepth: true } });
  Object.assign(machine.info.hello, { minPosition: 15, maxPosition: 235.4, maxVelocity: 600 });
  machine.info.status.motor = 'disabled';
  const id = 'a'.repeat(32);
  assert.equal(engine.previewDepth({ action: 'on', id, depth: 0.2 }), null);
  assert.equal(engine.previewDepth({ action: 'update', id, depth: 0.2 }), null);
  run(200);
  assert.equal(machine.info.state.depth, 0.8);
  assert.equal(engine.previewDepth({ action: 'update', id, depth: 0.7 }), null);
  run(100);
  assert.ok(Math.abs(machine.info.state.depth - 0.3) < 1e-9);

  machine.info.motion = { phase: 'moving', target: 81.12, position: 100 };
  assert.equal(engine.previewDepth({ action: 'update', id, depth: 0.5 }), null);
  run(100);
  assert.deepEqual(machine.sent.at(-1), ['pause']);
});

test('pause freezes the timer; nothing resumes by itself', () => {
  const { machine, engine, run } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(3000);
  const remaining = engine.current.remainingMs;
  engine.pause();
  run(10000);
  assert.equal(engine.current.remainingMs, remaining);
  assert.equal(machine.info.state.engine, 'paused');
  assert.equal(machine.sent.filter((c) => c[0] === 'resume').length, 0);
});

test('a scheduled pattern resume cannot interrupt the pause before mouse control', () => {
  const machine = fakeMachine();
  machine.info.state.engine = 'paused';
  machine.info.status.motor = 'paused';
  const scheduled = [];
  const engine = new TipEngine(CONFIG, machine, { schedule: (callback) => scheduled.push(callback) });
  assert.equal(engine.resume(), null);
  assert.equal(scheduled.length, 1);
  engine.pauseViewerMotion();
  // The firmware may still report paused while it processes the new pause.
  machine.info.state.engine = 'paused';
  scheduled[0]();
  assert.ok(machine.sent.some(([command]) => command === 'pause'));
  assert.ok(!machine.sent.some(([command]) => command === 'resume'));
});

test('performer can resume while the pause acknowledgement is still in flight', () => {
  const { machine, engine, run } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(500);
  engine.pause();
  machine.info.state.engine = 'playing';
  assert.equal(engine.resume(), null);
  run(300);
  assert.equal(machine.sent.filter(([command]) => command === 'resume').length, 0);
  machine.info.state.engine = 'paused';
  run(100);
  assert.equal(machine.sent.filter(([command]) => command === 'resume').length, 1);
});

test('a pause on the machine itself (remote) puts the engine on hold', () => {
  const { machine, engine, run, advance } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(4000);
  advance(5000);
  engine.onMachineState(machine.info.state); // playing
  machine.info.state = { ...machine.info.state, engine: 'paused' };
  engine.onMachineState(machine.info.state);
  assert.equal(engine.hold?.reason, 'paused-on-machine');
  const before = machine.sent.length;
  run(3000);
  assert.equal(machine.sent.length, before, 'no commands while on hold');
});

test('a machine that was already idle is not mistaken for a remote stop', () => {
  const { engine, advance } = setup();
  engine.resume();
  advance(5000);
  engine.onMachineState({ engine: 'idle' });
  engine.onMachineState({ engine: 'idle' });
  assert.equal(engine.hold, null);
});

test('losing the connection holds until the performer resumes', () => {
  const { machine, engine, run } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(2000);
  machine.info.connected = false;
  machine.info.inControl = false;
  engine.onDisconnected();
  machine.info.connected = true;
  machine.info.inControl = true;
  run(3000);
  assert.equal(engine.hold?.reason, 'link-lost');
});

test('stack mode adds time to the running action; duplicate tip ids count once', () => {
  const { engine, run } = setup();
  engine.resume();
  engine.addTip({ site: 'test', id: '1', tokens: 10, user: 'a' });
  run(200);
  engine.addTip({ site: 'test', id: '2', tokens: 10, user: 'b' });
  engine.addTip({ site: 'test', id: '2', tokens: 10, user: 'b' });
  assert.equal(engine.current.totalMs, 20000);
  assert.equal(engine.queue.length, 0);
  assert.equal(engine.totalPoints, 20);
});

test('reaching a goal queues its action', () => {
  const { engine } = setup();
  engine.addTip({ site: 'test', tokens: 30, user: 'a' });
  assert.deepEqual(engine.queue.map((a) => a.item.name), ['Hard', 'G1']);
  assert.equal(engine.currentGoal().done, true);
});

test('when the queue runs out the machine slows down and pauses (not a hold)', () => {
  const { machine, engine, run } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(20000);
  assert.equal(engine.current, null);
  assert.equal(machine.info.state.engine, 'paused');
  assert.equal(engine.hold, null);
  // A new tip continues without the performer
  engine.addTip({ site: 'test', tokens: 10, user: 'b' });
  run(1000);
  assert.equal(machine.info.state.engine, 'playing');
});

// ---- Streamer settings ----------------------------------------------------

const withBehavior = (behavior, extra = {}) => ({ ...CONFIG, behavior, ...extra });

test("'follow': resuming on the remote also resumes tip control", () => {
  const { machine, engine, run, advance } = setup(withBehavior({ onRemotePause: 'follow' }));
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(3000);
  advance(5000);
  engine.onMachineState(machine.info.state);
  machine.info.state = { ...machine.info.state, engine: 'paused' };
  engine.onMachineState(machine.info.state);
  assert.equal(engine.hold?.reason, 'paused-on-machine');
  machine.info.state = { ...machine.info.state, engine: 'playing' };
  engine.onMachineState(machine.info.state);
  assert.equal(engine.hold, null);
});

test("'hold' (default): resuming on the remote does not resume tip control", () => {
  const { machine, engine, run, advance } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(3000);
  advance(5000);
  engine.onMachineState(machine.info.state);
  machine.info.state = { ...machine.info.state, engine: 'paused' };
  engine.onMachineState(machine.info.state);
  machine.info.state = { ...machine.info.state, engine: 'playing' };
  engine.onMachineState(machine.info.state);
  assert.equal(engine.hold?.reason, 'paused-on-machine');
});

test("'count-only': tips on hold count for the goals but do not queue", () => {
  const { engine } = setup(withBehavior({ tipsDuringHold: 'count-only' }));
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  assert.equal(engine.queue.length, 0);
  assert.equal(engine.totalPoints, 10);
  assert.match(engine.recentTips[0].item, /niet uitgevoerd/);
});

test("legacy 'stop' when idle pauses without disabling the motor", () => {
  const { machine, engine, run } = setup(withBehavior({ whenIdle: 'stop' }));
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(20000);
  assert.equal(machine.info.state.engine, 'paused');
  assert.ok(!machine.sent.some(([command]) => command === 'stop'));
  assert.equal(engine.hold, null);
  engine.addTip({ site: 'test', tokens: 10, user: 'b' });
  run(500);
  assert.equal(machine.info.state.engine, 'playing');
});

test("'idle-pattern': the rest pattern plays when the queue is empty", () => {
  const idle = { name: 'Rust', pattern: 'Simple Stroke', speed: 0.1, depth: 0.4, stroke: 0.3, seconds: 30 };
  const { machine, engine, run } = setup(withBehavior({ whenIdle: 'idle-pattern' }, { idle }));
  engine.resume();
  run(3000);
  assert.equal(machine.info.state.engine, 'playing');
  assert.ok(Math.abs(machine.info.state.speed - 0.1) < 1e-9);
});

test("'half': restarting begins at half the target speed", () => {
  const { machine, engine } = setup(withBehavior({ resumeFrom: 'half' }));
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  engine.current = engine.queue.shift();
  engine.resume();
  assert.deepEqual(machine.sent.find((c) => c[0] === 'set'), ['set', { speed: 0.15 }]);
});

test('resuming a paused machine sets the low speed before the resume', () => {
  const { machine, engine, run } = setup();
  engine.resume();
  engine.addTip({ site: 'test', tokens: 10, user: 'a' });
  run(5000);
  engine.pause();
  machine.sent.length = 0;
  engine.resume();
  const setAt = machine.sent.findIndex((c) => c[0] === 'set' && c[1].speed === 0);
  const resumeAt = machine.sent.findIndex((c) => c[0] === 'resume');
  assert.ok(setAt >= 0 && resumeAt > setAt, JSON.stringify(machine.sent));
});

test('settings are validated and clamped', () => {
  const { settings, errors } = validateSettings({
    limits: { maxSpeed: 5, maxDepth: 0.5, minDepth: 0.7, speedRampPerSecond: -1 },
    behavior: { whenIdle: 'explode', onRemotePause: 'follow' },
    tipMenu: [
      { name: 'A', min: 10, max: 30, pattern: 'Simple Stroke', speed: 2 },
      { name: 'B', min: 20, max: 40, pattern: 'Deeper' },
    ],
  });
  assert.equal(settings.limits.maxSpeed, 1);
  assert.equal(settings.limits.speedRampPerSecond, 0.02);
  assert.equal(settings.behavior.whenIdle, 'pause');
  assert.equal(settings.behavior.onRemotePause, 'follow');
  assert.equal(settings.tipMenu[0].speed, 1);
  assert.ok(errors.some((e) => /overlappen/.test(e)));
  assert.ok(errors.some((e) => /diepte/.test(e)));
});

// ---- Control by a tipper ----------------------------------------------------

const CONTROL_ITEM = { type: 'control', name: 'Controle', min: 300, max: 1000, seconds: 60, mode: 'queue' };
const withControl = (remoteControl = {}) => ({ ...CONTROL, goals: [], tipMenu: [...CONFIG.tipMenu.filter((i) => i.max < 300), CONTROL_ITEM], remoteControl });
const CONTROL = { ...CONFIG, tipMenu: CONFIG.tipMenu.map((i) => (i.name === 'Hard' ? { ...i, max: 299 } : i)) };

function controlSetup(remoteControl) {
  const t = setup(withControl(remoteControl));
  t.engine.resume();
  t.engine.addTip({ site: 'test', tokens: 300, user: 'alice' });
  return { ...t, grant: [...t.engine.remote.grants.values()][0] };
}

test('manual approval: a control tip waits for the performer, then joins the queue', () => {
  const { engine, grant } = controlSetup({ approval: 'manual' });
  assert.equal(grant.status, 'pending');
  assert.equal(engine.queue.length, 0);
  assert.equal(engine.remote.claim(grant).status, 404, 'no link before approval');
  engine.remote.approve(grant.id);
  assert.equal(grant.status, 'ready');
  assert.equal(engine.queue.length, 1);
});

test('auto approval: the link is ready right away', () => {
  const { engine, grant } = controlSetup({ approval: 'auto' });
  assert.equal(grant.status, 'ready');
  assert.match(engine.remote.list()[0].link, /\/c\/[A-Za-z0-9_-]{24}$/);
});

test('the link works on one device only', () => {
  const { engine, grant } = controlSetup({ approval: 'auto' });
  const first = engine.remote.claim(grant);
  assert.ok(first.secret);
  assert.deepEqual(engine.remote.claim(grant, first.secret), { secret: first.secret }, 'same device again');
  assert.equal(engine.remote.claim(grant).status, 409, 'another device');
  assert.equal(engine.remote.claim(grant, 'guess').status, 409);
});

test('patterns only: viewer speed is capped and depth remains fixed', () => {
  const { machine, engine, grant, run } = controlSetup({ approval: 'auto', allow: 'patterns', speed: 0.2, maxSpeed: 0.3 });
  engine.remote.claim(grant);
  engine.remote.presence(grant, true);
  assert.equal(engine.remote.input(grant, { pattern: 'Deeper', speed: 1, depth: 0.01 }), null);
  run(8000);
  assert.equal(machine.info.state.pattern, 2);
  assert.ok(Math.abs(machine.info.state.speed - 0.3) < 1e-9, `speed ${machine.info.state.speed}`);
  assert.notEqual(engine.remote.target(grant).depth, 0.01);
  assert.equal(grant.status, 'active');
});

test('sliders: the viewer sets the speed, capped by the remote maximum and the comfort limits', () => {
  const { machine, engine, grant, run } = controlSetup({ approval: 'auto', allow: 'patterns-sliders', maxSpeed: 0.3 });
  engine.remote.claim(grant);
  engine.remote.presence(grant, true);
  engine.remote.input(grant, { pattern: 'Simple Stroke', speed: 1, depth: 1 });
  run(8000);
  assert.ok(Math.abs(machine.info.state.speed - 0.3) < 1e-9, `speed ${machine.info.state.speed}`);
  assert.ok(machine.info.state.depth <= 0.7 + 1e-9);
});

test('a pattern that is not allowed is refused', () => {
  const { engine, grant } = controlSetup({ approval: 'auto', patterns: ['Simple Stroke'] });
  assert.match(engine.remote.input(grant, { pattern: 'Deeper' }), /niet toegestaan/);
});

test("the viewer's time only runs while they are connected, and a no-show ends the turn", () => {
  const { machine, engine, grant, run } = controlSetup({ approval: 'auto', waitSeconds: 10 });
  engine.remote.claim(grant);
  run(3000); // their turn, but the page is not open: waiting, machine not driven
  assert.equal(engine.current.remainingMs, 60000);
  engine.remote.presence(grant, true);
  run(5000);
  assert.ok(engine.current.remainingMs < 60000);
  engine.remote.presence(grant, false);
  const left = engine.current.remainingMs;
  run(5000);
  assert.equal(engine.current.remainingMs, left, 'time stands still while gone');
  run(7000);
  assert.equal(grant.status, 'done');
  assert.equal(engine.current, null);
  assert.notEqual(machine.info.state.engine, 'playing');
});

test('the performer can take control back at any time', () => {
  const { engine, grant, run } = controlSetup({ approval: 'auto' });
  engine.remote.claim(grant);
  engine.remote.presence(grant, true);
  run(2000);
  engine.remote.revoke(grant.id);
  assert.equal(grant.status, 'revoked');
  assert.equal(engine.current, null);
  assert.equal(engine.remote.claim(grant).status, 410);
});

test('skipping a viewer keeps their link and remaining time behind all queued tips', () => {
  const { machine, engine, run } = setup({ ...withControl({ approval: 'auto' }), maxQueue: 2 });
  engine.resume();
  engine.addTip({ site: 'test', tokens: 300, user: 'alice' });
  const [grant] = engine.remote.grants.values();
  const { secret } = engine.remote.claim(grant);
  const link = engine.remote.link(grant);
  engine.remote.presence(grant, true);
  run(6000);
  const action = engine.current;
  const remaining = engine.remote.view(grant).remaining;
  engine.addTip({ site: 'test', tokens: 10, user: 'bob' });
  engine.addTip({ site: 'test', tokens: 11, user: 'carol' });

  engine.skipCurrent();
  assert.deepEqual(engine.queue.map((item) => item.user), ['bob', 'carol', 'alice']);
  assert.equal(engine.queue.at(-1), action);
  assert.equal(engine.snapshot().queue.at(-1).seconds, remaining);
  assert.equal(engine.remote.view(grant).state, 'waiting');
  assert.equal(engine.remote.view(grant).ahead, 2);
  assert.equal(engine.remote.view(grant).remaining, remaining);
  assert.equal(engine.remote.list()[0].link, link);
  assert.deepEqual(engine.remote.claim(grant, secret), { secret });
  assert.equal(engine.remote.claim(grant).status, 409);
  assert.notDeepEqual(machine.sent.at(-1), ['stop']);
  run(100);
  assert.equal(engine.current.user, 'bob');
  run(10000);
  assert.equal(engine.current.user, 'carol');
  run(10000);
  assert.equal(engine.current, action);
  assert.equal(engine.remote.view(grant).remaining, remaining);
  run(2000);
  assert.equal(engine.remote.view(grant).state, 'active');
  assert.ok(engine.remote.view(grant).remaining < remaining);
});

test('a link nobody opens expires', () => {
  const t = setup(withControl({ approval: 'auto', linkValidMinutes: 1 }));
  t.engine.addTip({ site: 'test', tokens: 300, user: 'alice' }); // on hold: stays in the queue
  const grant = [...t.engine.remote.grants.values()][0];
  t.run(61000);
  assert.equal(grant.status, 'expired');
  assert.equal(t.engine.queue.length, 0);
});

test('control settings are validated', () => {
  const { settings } = validateSettings({
    limits: { maxSpeed: 0.4 },
    tipMenu: [{ type: 'control', name: 'C', min: 300, max: 400, seconds: 5, mode: 'stack' }],
    remoteControl: { approval: 'x', allow: 'patterns-sliders', maxSpeed: 0.9, speed: 0.8, publicUrl: 'javascript:alert(1)' },
  });
  assert.equal(settings.tipMenu[0].seconds, 10);
  assert.equal(settings.tipMenu[0].mode, 'queue');
  assert.equal(settings.remoteControl.approval, 'manual');
  assert.equal(settings.remoteControl.maxSpeed, 0.4, 'never above the comfort limit');
  assert.ok(settings.remoteControl.speed <= 0.9);
  assert.equal(settings.remoteControl.publicUrl, 'http://127.0.0.1:4849');
});

test('mouse control follows the live position directly, newest move wins', () => {
  const { machine, engine, grant, run } = controlSetup({ approval: 'auto', manual: true, maxSpeed: 0.3 });
  engine.remote.claim(grant);
  engine.remote.presence(grant, true);
  run(500);
  const id = 'c'.repeat(32);
  assert.equal(engine.remote.input(grant, { drag: { action: 'start', id } }), null);
  machine.info.status.motor = 'paused'; // the firmware confirms the pause
  for (let seq = 1; seq <= 6; seq++) {
    assert.equal(engine.remote.input(grant, { drag: { action: 'move', id, position: 0, seq } }), null);
    run(300);
  }
  assert.equal(machine.info.state.engine, 'playing');
  const { from, to } = engine.remote.manualRange();
  assert.ok(Math.abs(machine.info.state.depth - from) < 1e-9, `depth ${machine.info.state.depth}`);

  // A full sweep is sent on the next tick, not ramped over seconds
  assert.equal(engine.remote.input(grant, { drag: { action: 'move', id, position: 1, seq: 8 } }), null);
  run(100);
  assert.ok(Math.abs(machine.info.state.depth - to) < 1e-9, `depth ${machine.info.state.depth}`);
  assert.ok(machine.info.state.speed <= 0.3 + 1e-9, 'speed stays capped');

  // A late, older move does not pull the position back
  assert.equal(engine.remote.input(grant, { drag: { action: 'move', id, position: 0, seq: 7 } }), null);
  assert.equal(grant.drag.position, 1);

  // Many moves per second are accepted (20/s from the page)
  for (let seq = 9; seq < 29; seq++) {
    assert.equal(engine.remote.input(grant, { drag: { action: 'move', id, position: seq / 100, seq } }), null);
  }
  assert.equal(grant.drag.position, 0.28);
});

test('with the firmware manual mode, mouse control sends move commands and holds on release', () => {
  const { machine, engine, grant, run } = controlSetup({ approval: 'auto', manual: true, maxSpeed: 0.3 });
  machine.info.hello.manual = true;
  machine.info.status.homing = 'homed';
  machine.canMove = () => machine.info.hello.manual === true;
  machine.move = (position) => {
    machine.sent.push(['move', position]);
    machine.info.state = { ...machine.info.state, engine: 'manual', pattern: null };
    return true;
  };
  engine.remote.claim(grant);
  engine.remote.presence(grant, true);
  run(500);
  const id = 'd'.repeat(32);
  machine.sent.length = 0;
  assert.equal(engine.remote.input(grant, { drag: { action: 'start', id } }), null);
  assert.ok(!machine.sent.some(([c]) => c === 'pause'), 'no pause before moving: move stops the pattern itself');
  assert.equal(engine.remote.input(grant, { drag: { action: 'move', id, position: 1, seq: 1 } }), null);
  const { to } = engine.remote.manualRange();
  const moves = () => machine.sent.filter(([c]) => c === 'move');
  assert.equal(moves().length, 1, 'sent right away, not at the next tick');
  assert.ok(Math.abs(moves()[0][1] - to) < 1e-3);
  const speed = machine.sent.find(([c, v]) => c === 'set' && v.speed !== undefined);
  assert.ok(speed && speed[1].speed <= 0.3 + 1e-9, 'speed set first, within the viewer maximum');

  // Ticks without a new position send nothing more
  for (let i = 0; i < 3; i++) {
    run(200);
    engine.remote.input(grant, { drag: { action: 'move', id, position: 1, seq: 2 + i } });
  }
  assert.equal(moves().length, 1);
  assert.equal(engine.hold, null, 'the manual engine state is not mistaken for the performer stopping');

  // Release: stop following ('pause' in manual mode ends as 'ready'), never stop
  const pause = machine.pause;
  machine.pause = () => {
    if (machine.info.state.engine !== 'manual') return pause();
    machine.sent.push(['pause']);
    machine.info.state = { ...machine.info.state, engine: 'ready' };
    return true;
  };
  machine.sent.length = 0;
  assert.equal(engine.remote.input(grant, { drag: { action: 'stop', id } }), null);
  run(1000);
  assert.ok(!machine.sent.some(([c]) => c === 'stop'), JSON.stringify(machine.sent));
  assert.equal(machine.sent.filter(([c]) => c === 'pause').length, 1, 'stops following once');
  run(7000);
  assert.equal(engine.hold, null, 'ready after manual is not mistaken for the performer stopping');
});

test('with the firmware manual mode, an uncalibrated machine is never sent a move', () => {
  const { machine, engine, grant, run } = controlSetup({ approval: 'auto', manual: true });
  machine.info.hello.manual = true;
  machine.info.status.homing = 'not_homed';
  machine.canMove = () => true;
  machine.move = (position) => { machine.sent.push(['move', position]); return true; };
  engine.remote.claim(grant);
  engine.remote.presence(grant, true);
  run(300);
  const id = 'e'.repeat(32);
  engine.remote.input(grant, { drag: { action: 'start', id } });
  engine.remote.input(grant, { drag: { action: 'move', id, position: 0.5, seq: 1 } });
  run(300);
  assert.ok(!machine.sent.some(([c]) => c === 'move'));
});

test('passes the mouse-control acceleration limit to firmware that supports it, once per connection and on change', () => {
  const { machine, engine, run } = setup({ ...CONFIG, limits: { ...CONFIG.limits, manualAcceleration: 0.05 } });
  run(300);
  assert.equal(machine.sent.filter(([type]) => type === 'set').length, 0, 'older firmware gets no acceleration');
  machine.info.hello = { ...machine.info.hello, acceleration: true };
  run(500);
  assert.deepEqual(machine.sent.filter(([, v]) => v?.acceleration !== undefined), [['set', { acceleration: 0.05 }]]);
  engine.limits.manualAcceleration = 0.2;
  run(200);
  machine.info.hello = { ...machine.info.hello }; // reconnected
  run(200);
  assert.deepEqual(machine.sent.filter(([, v]) => v?.acceleration !== undefined).map(([, v]) => v.acceleration), [0.05, 0.2, 0.2]);
});
