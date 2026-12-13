// Chaturbate Events API (official). The broadcaster creates a token under
// Settings -> Events API and copies the URL, which looks like
//   https://eventsapi.chaturbate.com/events/<username>/<token>/
// The API is long polling: every response has `events` and a `nextUrl` to continue from.
//
// NOTE: written from the public API description, not yet tested against a live account.

import { EventEmitter } from 'node:events';

const TIMEOUT_SECONDS = 30;
const RETRY_MS = 5000;

export class ChaturbateSource extends EventEmitter {
  constructor({ url }) {
    super();
    this.startUrl = url;
    this.running = false;
    this.connected = false;
  }

  start() {
    if (!this.startUrl) {
      this.emit('log', 'warn', 'chaturbate: geen Events API URL ingesteld');
      return;
    }
    this.running = true;
    this.loop(withTimeout(this.startUrl));
  }

  stop() {
    this.running = false;
    this.abort?.abort();
  }

  async loop(url) {
    while (this.running) {
      try {
        this.abort = new AbortController();
        const timer = setTimeout(() => this.abort.abort(), (TIMEOUT_SECONDS + 15) * 1000);
        const response = await fetch(url, { signal: this.abort.signal });
        clearTimeout(timer);
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const body = await response.json();
        if (!this.connected) {
          this.connected = true;
          this.emit('log', 'info', 'chaturbate: verbonden');
        }
        for (const event of body.events ?? []) this.handle(event);
        if (body.nextUrl) url = withTimeout(body.nextUrl);
      } catch (error) {
        if (!this.running) return;
        this.connected = false;
        this.emit('log', 'warn', `chaturbate: ${error.message}, opnieuw over ${RETRY_MS / 1000}s`);
        await new Promise((resolve) => setTimeout(resolve, RETRY_MS));
      }
    }
  }

  handle(event) {
    if (event.method !== 'tip') return;
    const tip = event.object?.tip ?? {};
    this.emit('tip', {
      site: 'chaturbate',
      id: event.id,
      user: event.object?.user?.username,
      anonymous: Boolean(tip.isAnon),
      tokens: tip.tokens,
      message: tip.message ?? '',
    });
  }
}

function withTimeout(url) {
  const u = new URL(url);
  if (!u.searchParams.has('timeout')) u.searchParams.set('timeout', String(TIMEOUT_SECONDS));
  return u.toString();
}
