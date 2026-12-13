// Connection to the OSSM over its encrypted WebSocket (firmware feature `websocket`).
//
// Keeps the connection up, takes control with the control code and sends a
// ping every 500 ms while in control. The firmware stops the machine when the
// controlling client is quiet for 2 s or disconnects, so a hung or crashed app
// can never leave the machine running.

import { EventEmitter } from 'node:events';
import { decodeKey, startSession } from './secure.js';

const PING_INTERVAL_MS = 500;
// Without an answer to a control request after this long, ask again
const AUTH_RETRY_MS = 3000;
const RECONNECT_MIN_MS = 1000;
const RECONNECT_MAX_MS = 10000;

export class OssmLink extends EventEmitter {
  constructor({ url, key, code }) {
    super();
    this.url = url;
    this.key = decodeKey(key);
    this.code = code ? String(code) : null;
    this.ws = null;
    this.session = null;
    this.pingTimer = null;
    this.reconnectTimer = null;
    this.reconnectDelay = RECONNECT_MIN_MS;
    this.closed = false;

    /** Public snapshot of what the machine told us. */
    this.info = {
      connected: false,
      inControl: false,
      authError: null,
      hello: null,
      state: null,
      status: null,
      motion: null,
    };
    this.patternsByName = new Map();
  }

  start() {
    if (!this.key) {
      this.emit('log', 'error', 'OSSM access key missing or not 43 base64url characters');
      return;
    }
    this.closed = false;
    this.connect();
  }

  stop() {
    this.closed = true;
    clearTimeout(this.reconnectTimer);
    this.teardown();
  }

  /** Change the control code (it is new at every machine start) and re-authenticate. */
  setCode(code) {
    this.code = code ? String(code) : null;
    this.info.authError = null;
    if (this.session && !this.info.inControl && this.code) this.requestControl();
  }

  /**
   * Asks for control. The machine's answer can get lost (its reply queue was
   * full), so without an answer within AUTH_RETRY_MS it asks again; an
   * explicit refusal (another device controls the machine) is respected.
   */
  requestControl() {
    clearTimeout(this.authTimer);
    if (!this.session || this.info.inControl || !this.code) return;
    this.send({ type: 'auth', code: this.code });
    this.authTimer = setTimeout(() => {
      this.emit('log', 'warn', 'no answer to the control request, asking again');
      this.requestControl();
    }, AUTH_RETRY_MS);
  }

  connect() {
    this.emit('log', 'info', `connecting to ${this.url}`);
    let ws;
    try {
      ws = new WebSocket(this.url);
    } catch (error) {
      this.emit('log', 'error', `cannot connect: ${error.message}`);
      this.scheduleReconnect();
      return;
    }
    ws.binaryType = 'arraybuffer';
    this.ws = ws;

    ws.addEventListener('message', (event) => this.onMessage(event.data));
    ws.addEventListener('close', (event) => {
      if (this.ws !== ws) return;
      if (event.code === 4001) this.emit('log', 'error', 'machine rejected the access key');
      this.teardown();
      this.scheduleReconnect();
    });
    ws.addEventListener('error', () => {
      // 'close' follows and handles reconnecting
    });
  }

  teardown() {
    clearTimeout(this.authTimer);
    clearInterval(this.pingTimer);
    this.pingTimer = null;
    const wasConnected = this.info.connected;
    const wasInControl = this.info.inControl;
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // already closed
      }
    }
    this.ws = null;
    this.session = null;
    this.info.connected = false;
    this.info.inControl = false;
    // What the machine reported is unknown from now on
    this.info.state = null;
    this.info.status = null;
    this.info.motion = null;
    if (wasConnected) this.emit('disconnected');
    if (wasInControl) this.emit('control', false);
    this.emit('change');
  }

  scheduleReconnect() {
    if (this.closed) return;
    clearTimeout(this.reconnectTimer);
    this.reconnectTimer = setTimeout(() => this.connect(), this.reconnectDelay);
    this.reconnectDelay = Math.min(this.reconnectDelay * 2, RECONNECT_MAX_MS);
  }

  onMessage(data) {
    if (typeof data === 'string') {
      let message;
      try {
        message = JSON.parse(data);
      } catch {
        return;
      }
      if (message.type !== 'handshake') return;
      if (message.ok === false) {
        this.emit('log', 'error', 'handshake rejected (wrong access key?)');
        return;
      }
      try {
        this.session = startSession(this.key, message);
      } catch (error) {
        this.emit('log', 'error', `handshake failed: ${error.message}`);
        this.ws?.close();
        return;
      }
      this.ws.send(this.session.reply);
      return;
    }

    if (!this.session) return;
    const text = this.session.decrypt(new Uint8Array(data));
    if (text === null) {
      this.emit('log', 'error', 'message did not decrypt (wrong access key?), disconnecting');
      this.ws?.close();
      return;
    }
    let message;
    try {
      message = JSON.parse(text);
    } catch {
      return;
    }
    this.handle(message);
  }

  handle(message) {
    switch (message.type) {
      case 'hello':
        this.reconnectDelay = RECONNECT_MIN_MS;
        this.info.connected = true;
        this.info.hello = message;
        this.patternsByName = new Map(
          (message.patterns ?? []).map((p) => [normalizeName(p.name), p.idx]),
        );
        this.emit('log', 'info', `connected, ${message.patterns?.length ?? 0} patterns`);
        this.emit('connected', message);
        if (this.code) this.requestControl();
        else this.emit('log', 'warn', 'no control code set: watching only');
        break;
      case 'auth':
        clearTimeout(this.authTimer);
        if (message.ok) {
          this.info.inControl = true;
          this.info.authError = null;
          clearInterval(this.pingTimer);
          this.pingTimer = setInterval(() => this.send({ type: 'ping' }), PING_INTERVAL_MS);
          this.emit('log', 'info', 'in control');
          this.emit('control', true);
        } else {
          this.info.authError = message.reason ?? 'unknown';
          this.emit('log', 'error', `control refused: ${this.info.authError}`);
        }
        break;
      case 'control':
        if (message.state === 'lost') this.controlLost('control lost, machine stopped');
        break;
      case 'state':
        this.info.state = message;
        this.emit('state', message);
        break;
      case 'status':
        this.info.status = message;
        // The 'lost' message itself can get lost (e.g. the network froze for
        // longer than the heartbeat but the connection stayed up)
        if (this.info.inControl && message.control !== 'you') {
          this.controlLost('machine no longer lists us in control, machine stopped');
        }
        this.emit('status', message);
        break;
      case 'motion':
        this.info.motion = message;
        this.emit('motion', message);
        return; // 100 Hz: no 'change'
      case 'error':
        this.emit('log', 'warn', `machine: ${message.message}`);
        break;
      default:
        return;
    }
    this.emit('change');
  }

  /**
   * The machine stopped and released control. Take it back (the engine stays on
   * hold until the performer resumes, so this never restarts the machine).
   */
  controlLost(reason) {
    this.info.inControl = false;
    clearInterval(this.pingTimer);
    this.pingTimer = null;
    this.emit('log', 'warn', reason);
    this.emit('control', false);
    clearTimeout(this.reauthTimer);
    this.reauthTimer = setTimeout(() => {
      if (this.session && !this.info.inControl && this.code) this.requestControl();
    }, 1000);
  }

  /** Pattern index by name (case and punctuation insensitive), or null. */
  patternIndex(name) {
    if (name === null || name === undefined) return null;
    if (typeof name === 'number') return name;
    return this.patternsByName.get(normalizeName(name)) ?? null;
  }

  patternName(idx) {
    return this.info.hello?.patterns?.find((p) => p.idx === idx)?.name ?? null;
  }

  send(message) {
    if (!this.session || !this.ws || this.ws.readyState !== WebSocket.OPEN) return false;
    this.ws.send(this.session.encrypt(JSON.stringify(message)));
    return true;
  }

  // Commands. They only reach the machine while in control.
  play(idx) { return this.info.inControl && this.send({ type: 'play', pattern: idx }); }
  pause() { return this.info.inControl && this.send({ type: 'pause' }); }
  resume() { return this.info.inControl && this.send({ type: 'resume' }); }
  stopMachine() { return this.info.inControl && this.send({ type: 'stop' }); }
  set(values) { return this.info.inControl && this.send({ type: 'set', ...values }); }
  /** Manual control: move to a position (0..1 of the range) and hold it. */
  move(position) { return this.canMove() && this.info.inControl && this.send({ type: 'move', position }); }
  /** Whether the firmware has manual control (the 'move' command). */
  canMove() { return this.info.hello?.manual === true; }
}

export function normalizeName(name) {
  return String(name).toLowerCase().replace(/[^a-z0-9]/g, '');
}

/** Some firmware measures the rail during homing and reports it in status. */
export function motionRange({ status, hello }) {
  return [status, hello].find((range) => (
    Number.isFinite(range?.minPosition) && Number.isFinite(range?.maxPosition)
    && range.maxPosition > range.minPosition
  )) ?? null;
}

/** Reflect a normalized value between the rail axis and the configured depth direction. */
export function orientDepth(value, reversed) {
  return reversed ? 1 - value : value;
}
