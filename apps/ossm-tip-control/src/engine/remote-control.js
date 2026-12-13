// Control by a tipper: a tip menu item of type 'control' buys time during
// which one viewer drives the machine from a one-time link.
//
// The viewer never talks to the machine. Their choices are the target of a
// normal queue action, so everything the tip engine enforces still applies:
// comfort limits (and the stricter remote limits here), ramping, the
// performer's pause/stop, the machine's heartbeat.
//
// Lifecycle of a grant:
//   pending  (waiting for the performer's approval, if approval is manual)
//   ready    (approved: in the queue, the link works)
//   active   (its turn and the viewer is connected)
//   done | refused | revoked | expired (link not opened in time) | missed (viewer not there when it was their turn)

import { randomBytes, timingSafeEqual } from 'node:crypto';
import { describePatterns } from './pattern-previews.js';

export const DEFAULT_REMOTE = {
  /** 'manual': the performer approves each control tip; 'auto': links are made right away */
  approval: 'manual',
  /** Speed is always adjustable. 'patterns-sliders' also enables depth and stroke. */
  allow: 'patterns',
  manual: false,
  /** Patterns the viewer can pick (names); empty = all */
  patterns: [],
  /** Stricter than (and always within) the comfort limits */
  maxSpeed: 0.35,
  maxDepth: 0.7,
  maxStroke: 0.6,
  /** Used with 'patterns' only, and as the starting values with sliders */
  speed: 0.25,
  depth: 0.5,
  stroke: 0.4,
  /** The link must be opened within this time after approval */
  linkValidMinutes: 15,
  /** When it is their turn: how long to wait for the viewer, and how long a viewer may be gone */
  waitSeconds: 60,
  /** Base address when no temporary tunnel is running */
  publicUrl: 'http://127.0.0.1:4849',
};

const FINISHED = ['done', 'refused', 'revoked', 'expired', 'missed'];
const KEEP_FINISHED_MS = 10 * 60 * 1000;
const MAX_INPUTS_PER_SECOND = 10;
const MAX_DRAG_MOVES_PER_SECOND = 30;
const DRAG_LEASE_MS = 850;

const token = (bytes) => randomBytes(bytes).toString('base64url');

export class RemoteControl {
  constructor(engine) {
    this.engine = engine;
    this.grants = new Map(); // id -> grant
    this.configure({});
  }

  configure(settings) {
    this.settings = { ...DEFAULT_REMOTE, ...(settings ?? {}) };
  }

  /** A control tip came in (the tip menu item has type 'control'). */
  create(item, from) {
    const now = this.engine.now();
    const grant = {
      id: token(6),
      token: token(18), // the link (144 bits)
      secret: null, // the device that opened the link first
      user: from.user,
      site: from.site,
      name: item.name,
      seconds: item.seconds ?? 180,
      mode: item.mode ?? 'queue',
      status: 'pending',
      createdAt: now,
      approvedAt: null,
      lastSeen: 0,
      connections: 0,
      waitedMs: 0,
      input: { pattern: null, speed: this.settings.speed, depth: this.settings.depth, stroke: this.settings.stroke },
      manualMode: false,
      drag: null,
      inputTimes: [],
    };
    this.grants.set(grant.id, grant);
    this.engine.emit('log', 'info', `${grant.user} kocht ${grant.seconds}s controle`);
    if (this.settings.approval === 'auto') this.approve(grant.id);
    this.engine.emit('change');
    return grant;
  }

  approve(id) {
    const grant = this.grants.get(id);
    if (!grant || grant.status !== 'pending') return 'Niet (meer) goed te keuren';
    grant.status = 'ready';
    grant.approvedAt = this.engine.now();
    this.engine.enqueueControl(grant);
    this.engine.emit('log', 'info', `controle voor ${grant.user} goedgekeurd`);
    this.engine.emit('change');
    return null;
  }

  refuse(id) {
    const grant = this.grants.get(id);
    if (!grant || grant.status !== 'pending') return 'Niet (meer) te weigeren';
    this.finish(grant, 'refused');
    return null;
  }

  /** The performer takes control back (or cancels a link that was not used yet). */
  revoke(id) {
    const grant = this.grants.get(id);
    if (!grant || FINISHED.includes(grant.status)) return 'Niet (meer) actief';
    this.finish(grant, 'revoked');
    return null;
  }

  finish(grant, status) {
    if (FINISHED.includes(grant.status)) return;
    this.endDrag(grant);
    grant.status = status;
    grant.endedAt = this.engine.now();
    this.engine.removeControl(grant);
    const text = { done: 'afgelopen', refused: 'geweigerd', revoked: 'afgepakt', expired: 'link verlopen', missed: 'bediener niet aanwezig' }[status];
    this.engine.emit('log', status === 'done' ? 'info' : 'warn', `controle ${grant.user}: ${text}`);
    this.engine.emit('change');
  }

  link(grant) {
    return `${(this.tunnelUrl || this.settings.publicUrl).replace(/\/+$/, '')}/c/${grant.token}`;
  }

  // ---- Called by the engine ------------------------------------------------

  /** Expire links nobody opened, forget old grants. */
  tick() {
    const now = this.engine.now();
    for (const grant of this.grants.values()) {
      if (grant.status === 'ready' && !grant.secret && now - grant.approvedAt > this.settings.linkValidMinutes * 60000) {
        this.finish(grant, 'expired');
      }
      if (grant.drag && (now >= grant.drag.expires || !this.manualAvailable())) this.endDrag(grant);
      if (FINISHED.includes(grant.status) && now - grant.endedAt > KEEP_FINISHED_MS) this.grants.delete(grant.id);
    }
  }

  connected(grant) {
    return grant.connections > 0;
  }

  /** The target for the machine while this grant's action runs, or null to wait. */
  target(grant) {
    if (!this.connected(grant)) return null;
    const s = this.settings;
    const max = this.maxValues();
    const minDepth = this.engine.limits.minDepth;
    if (max.depth < minDepth) return null;
    const sliders = s.allow === 'patterns-sliders';
    const speed = this.speedFor(grant, max.speed);
    if (grant.manualMode) {
      if (!this.manualAvailable() || !Number.isFinite(grant.drag?.position)) return null;
      const { from, to } = this.manualRange();
      // The mouse sets the pace: follow at the highest allowed speed (viewer
      // limit and comfort limit), not at the viewer's speed slider
      return {
        name: grant.name, pattern: 'Simple Stroke', manual: true, speed: max.speed,
        depth: from + grant.drag.position * (to - from), stroke: 0, sensation: 0,
        // The allowed range: firmware with its own manual mode keeps moves
        // within depth and stroke, so they are set to it
        range: { from, to },
      };
    }
    const allowed = this.allowedPatterns();
    const pattern = allowed.includes(grant.input.pattern) ? grant.input.pattern : allowed[0];
    if (!pattern) return null;
    return {
      name: grant.name,
      pattern,
      speed,
      depth: Math.max(minDepth, Math.min(sliders ? grant.input.depth : s.depth, max.depth)),
      stroke: Math.min(sliders ? grant.input.stroke : s.stroke, max.stroke),
      sensation: 0,
    };
  }

  maxValues() {
    const { limits } = this.engine;
    const s = this.settings;
    return {
      speed: Math.min(s.maxSpeed, limits.maxSpeed),
      depth: Math.min(s.maxDepth, limits.maxDepth),
      stroke: Math.min(s.maxStroke, limits.maxStroke),
    };
  }

  speedFor(grant, maximum) {
    const speed = grant.input.speed;
    return Math.min(speed, maximum);
  }

  manualRange() {
    const max = this.maxValues();
    return { from: Math.max(this.engine.limits.minDepth, max.depth - max.stroke), to: max.depth };
  }

  manualAvailable() {
    const { from, to } = this.manualRange();
    return this.settings.manual === true && to > from && this.engine.machine.patternIndex('Simple Stroke') !== null;
  }

  endDrag(grant) {
    if (!grant.drag) return;
    grant.drag = null;
    // The firmware's own manual mode holds the last position; the pattern
    // route has to pause, or Simple Stroke would carry on.
    if (this.engine.current?.grant === grant && !this.engine.nativeManual()) this.engine.pauseViewerMotion();
    this.engine.emit('change');
  }

  allowedPatterns() {
    const all = this.engine.machine.info.hello?.patterns?.map((p) => p.name).filter((n) => n !== 'None') ?? [];
    const chosen = this.settings.patterns ?? [];
    return chosen.length ? all.filter((n) => chosen.includes(n)) : all;
  }

  // ---- Called by the public control server -----------------------------------

  byToken(tokenValue) {
    const given = Buffer.from(String(tokenValue ?? ''));
    for (const grant of this.grants.values()) {
      const expected = Buffer.from(grant.token);
      if (given.length === expected.length && timingSafeEqual(given, expected)) return grant;
    }
    return null;
  }

  /** Whether `secret` is the device that holds this grant. */
  owns(grant, secret) {
    if (!grant.secret || typeof secret !== 'string') return false;
    const a = Buffer.from(secret);
    const b = Buffer.from(grant.secret);
    return a.length === b.length && timingSafeEqual(a, b);
  }

  /**
   * Open the link. The first device gets a secret; only it can use the link
   * afterwards (also after a reload). Returns { secret } or { error, status }.
   */
  claim(grant, secret) {
    if (!grant || grant.status === 'pending' || grant.status === 'refused') return { error: 'Deze link bestaat niet', status: 404 };
    if (FINISHED.includes(grant.status)) return { error: 'Deze link is niet meer geldig', status: 410 };
    if (grant.secret) {
      if (this.owns(grant, secret)) return { secret: grant.secret };
      return { error: 'Deze link is al op een ander apparaat geopend', status: 409 };
    }
    grant.secret = token(18);
    this.engine.emit('log', 'info', `${grant.user} heeft de controlelink geopend`);
    this.engine.emit('change');
    return { secret: grant.secret };
  }

  /** A viewer page connected (true) or went away (false). */
  presence(grant, here) {
    grant.connections = Math.max(0, grant.connections + (here ? 1 : -1));
    if (!this.connected(grant)) this.endDrag(grant);
    grant.lastSeen = this.engine.now();
    this.engine.emit('change');
  }

  /** The viewer's choices. Returns an error text or null. */
  input(grant, data) {
    if (!['ready', 'active'].includes(grant.status)) return 'Je hebt (nog) geen controle';
    const current = this.engine.current?.grant === grant;
    const drag = data?.drag;
    if (drag?.action === 'stop') {
      if (grant.drag?.id === drag.id) this.endDrag(grant);
      return null;
    }
    if (current && this.engine.hold) return 'Alleen de performer kan hervatten';
    const now = this.engine.now();
    if (drag?.action === 'move') {
      // Live positions have their own, higher budget so sliders stay usable
      grant.dragTimes = (grant.dragTimes ?? []).filter((t) => now - t < 1000);
      if (grant.dragTimes.length >= MAX_DRAG_MOVES_PER_SECOND) return null;
      grant.dragTimes.push(now);
      return this.dragInput(grant, drag);
    }
    grant.inputTimes = grant.inputTimes.filter((t) => now - t < 1000);
    if (grant.inputTimes.length >= MAX_INPUTS_PER_SECOND) return null; // silently drop floods
    grant.inputTimes.push(now);
    if (drag) return this.dragInput(grant, drag);
    // The 'Muisbediening' option: stop the pattern, wait for dragging
    if (data?.mode === 'manual') {
      if (!this.manualAvailable()) return 'Muisbediening is niet beschikbaar';
      this.endDrag(grant);
      grant.manualMode = true;
      this.engine.emit('change');
      return null;
    }
    if (typeof data?.pattern === 'string') {
      if (!this.allowedPatterns().includes(data.pattern)) return 'Dit patroon is niet toegestaan';
      this.endDrag(grant);
      grant.manualMode = false;
      grant.input.pattern = data.pattern;
    }
    {
      const keys = this.settings.allow === 'patterns-sliders' ? ['speed', 'depth', 'stroke'] : ['speed'];
      for (const key of keys) {
        const v = Number(data?.[key]);
        if (Number.isFinite(v)) grant.input[key] = Math.min(1, Math.max(0, v));
      }
    }
    this.engine.emit('change');
    return null;
  }

  dragInput(grant, { action, id, position, seq }) {
    const { engine } = this;
    const info = engine.machine.info;
    if (engine.current?.grant !== grant || !this.connected(grant) || engine.hold
        || !info.connected || !info.inControl || info.status?.fault || !this.manualAvailable()) {
      return 'Muisbediening is op dit moment niet beschikbaar';
    }
    if (typeof id !== 'string' || !/^[a-f0-9]{32}$/.test(id)) return 'Ongeldige muisbediening';
    if (action === 'start') {
      if (grant.drag) return 'Muisbediening is al actief';
      // 'move' stops a pattern by itself; the pattern route pauses first
      if (!engine.nativeManual()) engine.pauseViewerMotion();
      engine.sentMove = null;
      engine.sentRange = null;
      grant.manualMode = true;
      grant.drag = { id, position: null, expires: engine.now() + DRAG_LEASE_MS };
    } else {
      if (action !== 'move' || grant.drag?.id !== id || engine.now() >= grant.drag.expires) return 'Muisbediening is gestopt';
      if (!Number.isFinite(position)) return 'Ongeldige positie';
      // Several moves can be in flight; an older one arriving late must not win
      if (Number.isSafeInteger(seq)) {
        if (seq <= (grant.drag.seq ?? -1)) return null;
        grant.drag.seq = seq;
      }
      grant.drag.position = Math.min(1, Math.max(0, position));
      grant.drag.expires = engine.now() + DRAG_LEASE_MS;
      engine.manualMoved(grant);
    }
    engine.emit('change');
    return null;
  }

  /** What the viewer's page shows. */
  view(grant) {
    const engine = this.engine;
    const s = this.settings;
    const current = engine.current?.grant === grant ? engine.current : null;
    const position = engine.queue.findIndex((a) => a.grant === grant);
    const action = current ?? engine.queue[position];
    let state = grant.status;
    if (grant.status === 'ready' && !current) state = 'waiting';
    if (current && engine.hold) state = 'paused';
    const patterns = this.allowedPatterns();
    const max = this.maxValues();
    return {
      state, // waiting | active | paused | ready | done | revoked | expired | missed
      name: grant.name,
      user: grant.user,
      seconds: grant.seconds,
      remaining: action ? Math.max(0, Math.ceil(action.remainingMs / 1000)) : grant.seconds,
      ahead: position >= 0 ? position + (engine.current ? 1 : 0) : 0,
      waitLeft: current && !this.connected(grant) ? Math.max(0, Math.ceil((s.waitSeconds * 1000 - grant.waitedMs) / 1000)) : null,
      allow: s.allow,
      patterns,
      patternDetails: describePatterns(engine.machine.info.hello?.patterns)
        .filter((p) => patterns.includes(p.name)),
      input: grant.input,
      max,
      manual: this.manualAvailable() ? { ...this.manualRange(), selected: grant.manualMode } : null,
      // Mouse control always follows at the highest allowed speed
      speed: grant.manualMode && this.manualAvailable() ? max.speed : this.speedFor(grant, max.speed),
    };
  }

  /** For the performer's panel (local only: includes the links). */
  list() {
    const { current, queue } = this.engine;
    return [...this.grants.values()]
      .sort((a, b) => b.createdAt - a.createdAt)
      .slice(0, 12)
      .map((g) => {
        const action = current?.grant === g ? current : queue.find((a) => a.grant === g);
        return {
          id: g.id, user: g.user, site: g.site, name: g.name, seconds: g.seconds, status: g.status,
          link: ['ready', 'active'].includes(g.status) ? this.link(g) : null,
          opened: Boolean(g.secret), connected: this.connected(g),
          remaining: action ? Math.max(0, Math.ceil(action.remainingMs / 1000)) : null,
        };
      });
  }
}
