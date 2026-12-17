// The virtual machine, in a worker thread so "restarting the machine" is
// simply a new worker (the firmware core boots once per WebAssembly instance).
//
// Uses the real firmware core compiled to WebAssembly (sim/virtual-ossm/pkg,
// built by `npm run sim:build`). Without it, falls back to a simple
// JavaScript model that follows the same rules but not the real patterns.

import { parentPort, workerData } from 'node:worker_threads';
import { readFileSync, existsSync } from 'node:fs';

const ENGINE_PHASES = ['idle', 'homing', 'playing', 'paused', 'ready', 'manual'];
const MOTION_PHASES = ['disabled', 'enabled', 'ready', 'moving', 'stopping', 'paused'];
const HOMING = ['not_homed', 'homing', 'homed', 'failed'];
const READ_INTERVAL_MS = 20;

const { limits, intervalMs, engine: wanted } = workerData;

async function loadFirmware() {
  const pkg = new URL('./pkg/', import.meta.url);
  if (!existsSync(new URL('virtual_ossm_bg.wasm', pkg))) return null;
  // The embassy time driver for wasm wants a browser `window` (for
  // performance.now() and setTimeout); Node's global object has both.
  globalThis.window ??= globalThis;
  globalThis.Window ??= class Window {
    static [Symbol.hasInstance](value) { return value === globalThis; }
  };
  const mod = await import(new URL('virtual_ossm.js', pkg).href);
  await mod.default({ module_or_path: readFileSync(new URL('virtual_ossm_bg.wasm', pkg)) });
  const vm = new mod.VirtualOssm(
    intervalMs, limits.minPosition, limits.maxPosition, limits.maxVelocity, limits.maxAcceleration, limits.maxJerk,
  );
  let commit = null;
  try {
    commit = readFileSync(new URL('FIRMWARE_COMMIT', pkg), 'utf8').trim();
  } catch {
    // optional
  }
  const patterns = Array.from({ length: vm.pattern_count() }, (_, idx) => ({
    idx, name: vm.pattern_name(idx), description: vm.pattern_description(idx),
  }));
  return {
    kind: 'firmware-wasm',
    commit,
    patterns,
    commands: {
      play: (i) => vm.play(i), pause: () => vm.pause(), resume: () => vm.resume(), stop: () => vm.stop(),
      home: () => vm.home(), speed: (v) => vm.set_speed(v), depth: (v) => vm.set_depth(v),
      stroke: (v) => vm.set_stroke(v), sensation: (v) => vm.set_sensation(v), fault: (c) => vm.inject_fault(c),
      // Manual control ('move'), in firmware builds that have it
      ...(typeof vm.move_to === 'function' ? { move: (p) => vm.move_to(p) } : {}),
    },
    manual: typeof vm.move_to === 'function',
    read() {
      const flat = vm.drain_samples();
      const samples = [];
      for (let i = 0; i + 5 < flat.length; i += 6) {
        samples.push({
          t: flat[i], phase: MOTION_PHASES[flat[i + 1]], position: flat[i + 2],
          velocity: flat[i + 3], acceleration: flat[i + 4], target: flat[i + 5],
        });
      }
      const [depth, stroke, speed, sensation] = vm.pattern_state();
      const pattern = vm.engine_pattern();
      return {
        samples,
        engine: ENGINE_PHASES[vm.engine_phase()] ?? 'idle',
        pattern: pattern < 0 ? null : pattern,
        depth, stroke, speed, sensation,
        motor: MOTION_PHASES[vm.motion_phase()],
        torque: vm.torque(),
        homing: HOMING[vm.homing_status()],
        homingCount: vm.homing_count(),
        homingMs: vm.homing_ms(),
        fault: vm.fault() || null,
        range: typeof vm.measured_range === 'function' && vm.measured_range().length === 2
          ? Array.from(vm.measured_range()) : null,
      };
    },
  };
}

// ---- JavaScript fallback: same rules, simplified motion ------------------

const FALLBACK_PATTERNS = [
  'Simple Stroke', 'Deeper', "Half'n'Half", 'Hammerjack', 'Humanize', 'Insist', 'Jackhammer', 'Knot',
  'Pull', 'Push', 'Robo Stroke', "Stop'n'Go", 'Stutter', 'Teasing Pounding', 'Torque', 'None',
].map((name, idx) => ({ idx, name, description: 'JavaScript fallback: simple stroke for every pattern' }));

function fallbackMachine() {
  const span = limits.maxPosition - limits.minPosition;
  const s = {
    engine: 'idle', pattern: null, depth: 0.5, stroke: 0.5, speed: 0, sensation: 0,
    motor: 'disabled', homing: 'not_homed', homingCount: 0, homingMs: 0, fault: null,
    position: limits.minPosition, velocity: 0, target: limits.minPosition, dir: 1, homingUntil: 0, t: 0, pendingPattern: null,
  };
  let last = performance.now();
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, Number(v)));
  const isParked = () => FALLBACK_PATTERNS[s.pattern]?.name === 'None';
  const play = (pattern) => {
    s.engine = 'playing';
    s.pattern = pattern;
    s.motor = isParked() ? 'ready' : 'moving';
  };
  const stopAll = () => {
    s.engine = 'idle'; s.pattern = null; s.motor = 'disabled'; s.speed = 0; s.velocity = 0;
    if (s.homing === 'homed' || s.homing === 'homing') s.homing = 'not_homed';
  };
  return {
    kind: 'js-fallback',
    commit: null,
    patterns: FALLBACK_PATTERNS,
    commands: {
      play: (i) => {
        if (s.fault || i >= FALLBACK_PATTERNS.length) return;
        if (s.engine === 'homing') return;
        if (s.engine === 'idle') {
          s.engine = 'homing'; s.motor = 'enabled'; s.homing = 'homing'; s.pendingPattern = i;
          s.homingUntil = performance.now() + 1500;
        } else play(i);
      },
      pause: () => { if (s.engine === 'playing') { s.engine = 'paused'; s.motor = 'paused'; s.velocity = 0; } else if (s.engine === 'homing') stopAll(); },
      resume: () => { if (s.engine === 'paused') play(s.pattern); },
      stop: () => stopAll(),
      home: () => { if (s.engine === 'idle') { s.engine = 'homing'; s.homing = 'homing'; s.motor = 'enabled'; s.pendingPattern = null; s.homingUntil = performance.now() + 1500; } },
      speed: (v) => { s.speed = clamp(v, 0, 1); },
      depth: (v) => { s.depth = clamp(v, 0, 1); },
      stroke: (v) => { s.stroke = clamp(v, 0, 1); },
      sensation: (v) => { s.sensation = clamp(v, -1, 1); },
      fault: (c) => { s.fault = ['motor_unresponsive', 'motor_unresponsive', 'motor_power_cycle', 'board_setup'][c] ?? 'motor_unresponsive'; stopAll(); },
    },
    read() {
      const now = performance.now();
      const samples = [];
      while (last + intervalMs <= now) {
        last += intervalMs;
        s.t += intervalMs * 1000;
        if (s.engine === 'homing' && now >= s.homingUntil) {
          s.homing = 'homed'; s.homingCount += 1; s.homingMs = 1500; s.position = limits.minPosition;
          if (s.pendingPattern === null) { s.engine = 'ready'; s.motor = 'ready'; } else play(s.pendingPattern);
        }
        if (s.engine === 'playing' && !isParked() && s.speed > 0) {
          const stroke = Math.min(s.stroke, s.depth);
          const hi = limits.minPosition + span * s.depth;
          const lo = limits.minPosition + span * (s.depth - stroke);
          const v = s.speed * limits.maxVelocity * 0.5;
          s.target = s.dir > 0 ? hi : lo;
          s.position += s.dir * v * intervalMs / 1000;
          if ((s.dir > 0 && s.position >= hi) || (s.dir < 0 && s.position <= lo)) { s.position = clamp(s.position, lo, hi); s.dir = -s.dir; }
          s.velocity = s.dir * v;
        } else {
          s.velocity = 0;
          if (isParked()) s.target = s.position;
        }
        samples.push({ t: s.t, phase: s.motor, position: s.position, velocity: s.velocity, acceleration: 0, target: s.target });
      }
      return {
        samples, engine: s.engine, pattern: s.pattern, depth: s.depth, stroke: s.stroke, speed: s.speed, sensation: s.sensation,
        motor: s.motor, torque: 1, homing: s.homing, homingCount: s.homingCount, homingMs: s.homingMs, fault: s.fault,
      };
    },
  };
}

let machine = null;
if (wanted !== 'js') {
  try {
    machine = await loadFirmware();
  } catch (error) {
    parentPort.postMessage({ type: 'log', level: 'error', message: `firmware WebAssembly failed to load: ${error.message}` });
  }
}
if (!machine) machine = fallbackMachine();

parentPort.postMessage({ type: 'boot', engine: machine.kind, commit: machine.commit, patterns: machine.patterns, manual: machine.manual === true });
parentPort.on('message', ({ cmd, value }) => machine.commands[cmd]?.(value));
setInterval(() => parentPort.postMessage({ type: 'tick', ...machine.read() }), READ_INTERVAL_MS);
