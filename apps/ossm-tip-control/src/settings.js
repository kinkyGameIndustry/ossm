// The settings the streamer can change in the panel (settings.html), with
// validation. Everything is clamped to safe ranges here, whatever the page sends.
//
// Not configurable, on purpose (see README "Veiligheid"): starting on hold,
// holding after a lost connection or a fault, and never resuming by itself
// after the performer's own pause or stop.

import { DEFAULT_REMOTE } from './engine/remote-control.js';

export { DEFAULT_REMOTE };

export const DEFAULT_BEHAVIOR = {
  /** Queue empty: 'pause' (slow down, pause), 'idle-pattern' (play `idle`), 'stop' (motor off) */
  whenIdle: 'pause',
  /** Speed after (re)starting: 'zero' (build up from standstill) or 'half' (half the target speed) */
  resumeFrom: 'zero',
  /** Pause/stop on the machine or the M5 remote: 'hold' (START in the panel needed) or
   *  'follow' (resuming on the machine/remote also resumes tip control) */
  onRemotePause: 'hold',
  /** Tips while on hold: 'queue' (run them after resuming) or 'count-only' (goals only) */
  tipsDuringHold: 'queue',
};

export const DEFAULT_OVERLAY = {
  side: 'left', // 'left' | 'right'
  showMenu: false, // tip menu with amounts (off when multistreaming: every site sees the same overlay)
  showTips: true,
  showNames: true, // tipper names in the overlay (else "iemand")
  showStroke: true,
  scale: 1,
};

const MODES = ['queue', 'replace', 'stack'];

const clamp = (value, min, max, fallback) => {
  const n = Number(value);
  return Number.isFinite(n) ? Math.min(max, Math.max(min, n)) : fallback;
};
const text = (value, max, fallback = '') => (typeof value === 'string' ? value.trim().slice(0, max) : fallback);
const oneOf = (value, options, fallback) => (options.includes(value) ? value : fallback);
const round3 = (n) => Math.round(n * 1000) / 1000;

/** The part of the configuration shown in the settings page. */
export function editableSettings(config) {
  return {
    limits: config.limits ?? {},
    behavior: { ...DEFAULT_BEHAVIOR, ...(config.behavior ?? {}) },
    idle: config.idle ?? null,
    tipMenu: config.tipMenu ?? [],
    goals: config.goals ?? [],
    sites: config.sites ?? {},
    maxQueue: config.maxQueue ?? 25,
    overlay: { ...DEFAULT_OVERLAY, ...(config.overlay ?? {}) },
    remoteControl: { ...DEFAULT_REMOTE, ...(config.remoteControl ?? {}) },
  };
}

function controlItem(input, errors, where) {
  const out = {
    type: 'control',
    name: text(input?.name, 40),
    min: Math.round(clamp(input?.min, 1, 1_000_000, 0)),
    max: Math.round(clamp(input?.max ?? input?.min, 1, 1_000_000, 0)),
    seconds: Math.round(clamp(input?.seconds, 10, 3600, 180)),
    mode: oneOf(input?.mode, ['queue', 'replace'], 'queue'),
  };
  if (!out.name) errors.push(`${where}: naam ontbreekt`);
  if (!out.min) errors.push(`${where}: minimum ontbreekt`);
  if (out.max < out.min) errors.push(`${where}: maximum is kleiner dan minimum`);
  return out;
}

function action(input, errors, where, { needsAmounts }) {
  const out = {
    name: text(input?.name, 40),
    pattern: text(input?.pattern, 40),
    speed: round3(clamp(input?.speed, 0, 1, 0.2)),
    depth: round3(clamp(input?.depth, 0, 1, 0.5)),
    stroke: round3(clamp(input?.stroke, 0, 1, 0.4)),
    sensation: round3(clamp(input?.sensation, -1, 1, 0)),
    seconds: Math.round(clamp(input?.seconds, 1, 3600, 30)),
  };
  if (!out.name) errors.push(`${where}: naam ontbreekt`);
  if (!out.pattern) errors.push(`${where}: patroon ontbreekt`);
  if (needsAmounts) {
    out.min = Math.round(clamp(input?.min, 1, 1_000_000, 0));
    out.max = Math.round(clamp(input?.max ?? input?.min, 1, 1_000_000, out.min));
    out.mode = oneOf(input?.mode, MODES, 'queue');
    if (!out.min) errors.push(`${where}: minimum ontbreekt`);
    if (out.max < out.min) errors.push(`${where}: maximum is kleiner dan minimum`);
  }
  return out;
}

/** Validate settings from the page. Returns { settings, errors }. */
export function validateSettings(input) {
  const errors = [];
  const l = input?.limits ?? {};
  const limits = {
    maxSpeed: round3(clamp(l.maxSpeed, 0.05, 1, 0.5)),
    maxDepth: round3(clamp(l.maxDepth, 0.1, 1, 0.8)),
    minDepth: round3(clamp(l.minDepth, 0, 0.9, 0.1)),
    maxStroke: round3(clamp(l.maxStroke, 0.05, 1, 0.8)),
    speedRampPerSecond: round3(clamp(l.speedRampPerSecond, 0.02, 1, 0.15)),
    depthRampPerSecond: round3(clamp(l.depthRampPerSecond, 0.02, 1, 0.1)),
    strokeRampPerSecond: round3(clamp(l.strokeRampPerSecond, 0.02, 1, 0.1)),
    manualAcceleration: round3(clamp(l.manualAcceleration, 0.01, 1, 0.1)),
  };
  if (limits.minDepth >= limits.maxDepth) errors.push('Comfort: minimale diepte moet kleiner zijn dan maximale diepte');

  const b = input?.behavior ?? {};
  const behavior = {
    whenIdle: oneOf(b.whenIdle, ['pause', 'idle-pattern'], DEFAULT_BEHAVIOR.whenIdle),
    resumeFrom: oneOf(b.resumeFrom, ['zero', 'half'], DEFAULT_BEHAVIOR.resumeFrom),
    onRemotePause: oneOf(b.onRemotePause, ['hold', 'follow'], DEFAULT_BEHAVIOR.onRemotePause),
    tipsDuringHold: oneOf(b.tipsDuringHold, ['queue', 'count-only'], DEFAULT_BEHAVIOR.tipsDuringHold),
  };

  const idle = input?.idle ? action({ name: 'Rustpatroon', ...input.idle }, errors, 'Rustpatroon', { needsAmounts: false }) : null;
  if (behavior.whenIdle === 'idle-pattern' && !idle) errors.push('Rustpatroon gekozen, maar niet ingesteld');

  const tipMenu = (Array.isArray(input?.tipMenu) ? input.tipMenu : []).slice(0, 50)
    .map((item, i) => (item?.type === 'control'
      ? controlItem(item, errors, `Tipmenu regel ${i + 1}`)
      : { type: 'action', ...action(item, errors, `Tipmenu regel ${i + 1}`, { needsAmounts: true }) }));
  const sorted = [...tipMenu].sort((a, b) => a.min - b.min);
  for (let i = 1; i < sorted.length; i++) {
    if (sorted[i].min <= sorted[i - 1].max) errors.push(`Tipmenu: "${sorted[i - 1].name}" en "${sorted[i].name}" overlappen`);
  }

  const goals = (Array.isArray(input?.goals) ? input.goals : []).slice(0, 20).map((goal, i) => {
    const out = { name: text(goal?.name, 60), tokens: Math.round(clamp(goal?.tokens, 1, 10_000_000, 0)) };
    if (!out.name) errors.push(`Goal ${i + 1}: naam ontbreekt`);
    if (!out.tokens) errors.push(`Goal ${i + 1}: tokens ontbreken`);
    if (goal?.action?.pattern) out.action = action({ name: goal.action.name || `Goal: ${out.name}`, ...goal.action }, errors, `Goal ${i + 1} beloning`, { needsAmounts: false });
    return out;
  });

  const sites = {};
  for (const [site, value] of Object.entries(input?.sites ?? {})) {
    if (/^[a-z0-9_-]{1,30}$/.test(site)) sites[site] = { tokenValue: round3(clamp(value?.tokenValue, 0.01, 100, 1)) };
  }

  const o = input?.overlay ?? {};
  const overlay = {
    side: oneOf(o.side, ['left', 'right'], DEFAULT_OVERLAY.side),
    showMenu: Boolean(o.showMenu),
    showTips: o.showTips !== false,
    showNames: o.showNames !== false,
    showStroke: o.showStroke !== false,
    scale: round3(clamp(o.scale, 0.5, 2.5, 1)),
  };

  const r = input?.remoteControl ?? {};
  const remoteControl = {
    approval: oneOf(r.approval, ['manual', 'auto'], DEFAULT_REMOTE.approval),
    allow: oneOf(r.allow, ['patterns', 'patterns-sliders'], DEFAULT_REMOTE.allow),
    manual: r.manual === true,
    patterns: (Array.isArray(r.patterns) ? r.patterns : []).map((p) => text(p, 40)).filter(Boolean).slice(0, 30),
    maxSpeed: round3(clamp(r.maxSpeed, 0.05, 1, DEFAULT_REMOTE.maxSpeed)),
    maxDepth: round3(clamp(r.maxDepth, 0.1, 1, DEFAULT_REMOTE.maxDepth)),
    maxStroke: round3(clamp(r.maxStroke, 0.05, 1, DEFAULT_REMOTE.maxStroke)),
    speed: round3(clamp(r.speed, 0, 1, DEFAULT_REMOTE.speed)),
    depth: round3(clamp(r.depth, 0, 1, DEFAULT_REMOTE.depth)),
    stroke: round3(clamp(r.stroke, 0, 1, DEFAULT_REMOTE.stroke)),
    linkValidMinutes: Math.round(clamp(r.linkValidMinutes, 1, 240, DEFAULT_REMOTE.linkValidMinutes)),
    waitSeconds: Math.round(clamp(r.waitSeconds, 10, 600, DEFAULT_REMOTE.waitSeconds)),
    publicUrl: /^https?:\/\/[^\s"'<>]+$/.test(text(r.publicUrl, 200)) ? text(r.publicUrl, 200) : DEFAULT_REMOTE.publicUrl,
  };
  // The fixed values for 'patterns only' stay within the viewer's maximum
  remoteControl.speed = Math.min(remoteControl.speed, remoteControl.maxSpeed);
  remoteControl.depth = Math.min(remoteControl.depth, remoteControl.maxDepth);
  remoteControl.stroke = Math.min(remoteControl.stroke, remoteControl.maxStroke);
  if (tipMenu.some((i) => i.type === 'control') && remoteControl.maxSpeed > limits.maxSpeed) {
    // Not an error: the comfort limits always win, but say so
    remoteControl.maxSpeed = limits.maxSpeed;
  }

  return {
    errors,
    settings: { limits, behavior, idle, tipMenu, goals, sites, maxQueue: Math.round(clamp(input?.maxQueue, 1, 200, 25)), overlay, remoteControl },
  };
}
