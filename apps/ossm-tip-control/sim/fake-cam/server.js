// Fake cam site for the test environment.
//
// - Serves a Chaturbate-style Events API (long polling, `events` + `nextUrl`)
//   so the app's real Chaturbate adapter is tested.
// - "Stripchat" tips are posted to the app's /api/tip, the way the planned
//   browser extension will deliver tips from sites without an API.
// - A viewer page to tip by hand, a tip bot, bursts, and "site down".
// - The test dashboard (dashboard.html) that puts everything on one screen.
//
//   env: PORT=8091 HOST=127.0.0.1 BROADCASTER=sim_performer EVENTS_TOKEN=simtoken
//        APP_URL (for posting tips, seen from this server), APP_TOKEN
//        PUBLIC_APP_URL / PUBLIC_OSSM_URL (as seen from the browser, for the dashboard)
//        REAL_OSSM=1 (show a link to the physical machine's viewer)

import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';

const PORT = Number(process.env.PORT ?? 8091);
const HOST = process.env.HOST ?? '127.0.0.1';
const BROADCASTER = process.env.BROADCASTER ?? 'sim_performer';
const EVENTS_TOKEN = process.env.EVENTS_TOKEN ?? 'simtoken';
const APP_URL = process.env.APP_URL ?? 'http://127.0.0.1:4747';
const APP_TOKEN = process.env.APP_TOKEN ?? 'sim';
const PUBLIC_APP_URL = process.env.PUBLIC_APP_URL ?? APP_URL;
const PUBLIC_OSSM_URL = process.env.PUBLIC_OSSM_URL ?? 'http://127.0.0.1:8090';
const REAL_OSSM = process.env.REAL_OSSM === '1';

const MAX_TIMEOUT_S = 90;
const KEEP_EVENTS = 1000;

const VIEWERS = ['lucas_88', 'nightowl', 'mila.xo', 'bigtipper', 'quietguy', 'sam_nl', 'jade', 'tokenking', 'robin_', 'eva_22'];

const state = {
  events: [], // { id, seq, method, object }
  seq: 0,
  siteDown: false,
  bot: { running: false, perMinute: 12, timer: null },
  log: [],
};
const waiting = new Set(); // pending long polls: { after, res, timer }
const watchers = new Set(); // SSE for the viewer page

function addLog(message) {
  const entry = { message, at: Date.now() };
  state.log.unshift(entry);
  state.log.length = Math.min(state.log.length, 100);
  broadcast('log', entry);
}

function broadcast(event, data) {
  const line = `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
  for (const res of watchers) res.write(line);
}

function status() {
  return { siteDown: state.siteDown, bot: { running: state.bot.running, perMinute: state.bot.perMinute }, events: state.seq, polling: waiting.size };
}

// ---- Tips ---------------------------------------------------------------

async function tip({ site = 'chaturbate', user, tokens, anonymous = false, message = '' }) {
  tokens = Math.round(Number(tokens));
  if (!Number.isFinite(tokens) || tokens <= 0) return 'tokens?';
  user = user || VIEWERS[Math.floor(Math.random() * VIEWERS.length)];

  if (site === 'chaturbate') {
    const event = {
      id: randomUUID(), seq: ++state.seq, method: 'tip',
      object: {
        broadcaster: BROADCASTER,
        tip: { tokens, isAnon: anonymous, message },
        user: { username: user, inFanclub: false, hasTokens: true, isMod: false, gender: 'm' },
      },
    };
    state.events.push(event);
    if (state.events.length > KEEP_EVENTS) state.events.shift();
    flushWaiting();
    addLog(`chaturbate: ${anonymous ? 'anoniem' : user} tipt ${tokens}`);
  } else {
    // Sites without an API: the browser extension posts to the app
    try {
      const response = await fetch(`${APP_URL}/api/tip`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'x-token': APP_TOKEN },
        body: JSON.stringify({ site, id: randomUUID(), user: anonymous ? null : user, tokens, message }),
      });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      addLog(`${site}: ${user} tipt ${tokens} (via extensie-route)`);
    } catch (error) {
      addLog(`${site}: tip niet afgeleverd bij de app (${error.message})`);
      return error.message;
    }
  }
  broadcast('status', status());
  return null;
}

function randomTip() {
  const amounts = [1, 5, 10, 10, 15, 25, 25, 30, 50, 50, 75, 100, 150, 200, 500];
  const site = Math.random() < 0.75 ? 'chaturbate' : 'stripchat';
  return tip({ site, tokens: amounts[Math.floor(Math.random() * amounts.length)], anonymous: Math.random() < 0.1 });
}

function setBot(running, perMinute) {
  if (perMinute) state.bot.perMinute = Math.max(1, Math.min(600, Number(perMinute)));
  state.bot.running = running;
  clearTimeout(state.bot.timer);
  const schedule = () => {
    if (!state.bot.running) return;
    // Poisson-like spacing around the chosen rate
    const mean = 60000 / state.bot.perMinute;
    state.bot.timer = setTimeout(() => { randomTip(); schedule(); }, -Math.log(1 - Math.random()) * mean);
  };
  schedule();
  addLog(running ? `tipbot aan (${state.bot.perMinute}/min)` : 'tipbot uit');
  broadcast('status', status());
}

// ---- Events API (long polling) --------------------------------------------

function nextUrl(req, seq) {
  const host = req.headers.host;
  return `http://${host}/events/${BROADCASTER}/${EVENTS_TOKEN}/?i=${seq}`;
}

function eventsAfter(seq) {
  return state.events.filter((e) => e.seq > seq);
}

function respondEvents(entry) {
  const events = eventsAfter(entry.after);
  const last = events.length ? events.at(-1).seq : entry.after;
  entry.res.writeHead(200, { 'content-type': 'application/json' });
  entry.res.end(JSON.stringify({
    events: events.map(({ id, method, object }) => ({ id, method, object })),
    nextUrl: nextUrl(entry.req, last),
  }));
}

function flushWaiting() {
  for (const entry of [...waiting]) {
    if (eventsAfter(entry.after).length) {
      clearTimeout(entry.timer);
      waiting.delete(entry);
      respondEvents(entry);
    }
  }
}

function handleEvents(req, res, url) {
  if (state.siteDown) {
    res.writeHead(503, { 'content-type': 'application/json' });
    return res.end('{"status":"site down (simulated)"}');
  }
  // First call (no ?i=) starts at "now", like the real API
  const after = url.searchParams.has('i') ? Number(url.searchParams.get('i')) : state.seq;
  const timeout = Math.min(MAX_TIMEOUT_S, Number(url.searchParams.get('timeout') ?? 0));
  const entry = { req, res, after };
  if (eventsAfter(after).length || timeout <= 0) return respondEvents(entry);
  entry.timer = setTimeout(() => {
    waiting.delete(entry);
    respondEvents(entry);
  }, timeout * 1000);
  waiting.add(entry);
  req.on('close', () => { clearTimeout(entry.timer); waiting.delete(entry); });
}

async function newestControlLink() {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 2000);
  try {
    const response = await fetch(`${APP_URL}/events?token=${encodeURIComponent(APP_TOKEN)}`, { signal: controller.signal });
    const decoder = new TextDecoder();
    let buffer = '';
    for await (const chunk of response.body) {
      buffer += decoder.decode(chunk, { stream: true });
      const end = buffer.indexOf('\n\n');
      if (end < 0) continue;
      const data = /^data: (.*)$/m.exec(buffer.slice(0, end))?.[1];
      const snapshot = JSON.parse(data);
      const c = (snapshot.controls ?? []).find((x) => x.link);
      return c ? { link: c.link, user: c.user, status: c.status } : null;
    }
    return null;
  } finally {
    clearTimeout(timer);
    controller.abort();
  }
}

// ---- HTTP ---------------------------------------------------------------

const ACTIONS = {
  tip: (b) => tip(b ?? {}),
  burst: async (b) => {
    const count = Math.min(50, Number(b?.count ?? 10));
    for (let i = 0; i < count; i++) {
      await randomTip();
      await new Promise((r) => setTimeout(r, 80));
    }
    return null;
  },
  bot: (b) => { setBot(Boolean(b?.running), b?.perMinute); return null; },
  'site-down': (b) => {
    state.siteDown = Boolean(b?.down);
    addLog(state.siteDown ? 'Events API uit (503)' : 'Events API weer aan');
    if (state.siteDown) for (const entry of [...waiting]) { clearTimeout(entry.timer); waiting.delete(entry); entry.res.writeHead(503); entry.res.end(); }
    broadcast('status', status());
    return null;
  },
};

const PAGES = { '/': 'dashboard.html', '/dashboard.html': 'dashboard.html', '/cam.html': 'cam.html', '/stream.html': 'stream.html' };

createServer(async (req, res) => {
  const url = new URL(req.url, 'http://x');
  try {
    const eventsPath = `/events/${BROADCASTER}/${EVENTS_TOKEN}/`;
    if (url.pathname === eventsPath || url.pathname === eventsPath.slice(0, -1)) return handleEvents(req, res, url);
    if (url.pathname.startsWith('/events/')) {
      res.writeHead(401, { 'content-type': 'application/json' });
      return res.end('{"status":"wrong broadcaster or token"}');
    }
    if (url.pathname === '/config.json') {
      res.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-cache' });
      return res.end(JSON.stringify({
        appUrl: PUBLIC_APP_URL, appToken: APP_TOKEN, ossmUrl: PUBLIC_OSSM_URL, realOssm: REAL_OSSM, viewers: VIEWERS,
      }));
    }
    if (url.pathname === '/sim/control-link') {
      // For the dashboard: the newest usable control link, read from the app
      const link = await newestControlLink().catch(() => null);
      res.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-cache' });
      return res.end(JSON.stringify(link));
    }
    if (url.pathname === '/sim/events') {
      res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache', connection: 'keep-alive' });
      res.write(`event: status\ndata: ${JSON.stringify(status())}\n\n`);
      for (const entry of [...state.log].reverse()) res.write(`event: log\ndata: ${JSON.stringify(entry)}\n\n`);
      watchers.add(res);
      req.on('close', () => watchers.delete(res));
      return;
    }
    if (url.pathname.startsWith('/sim/') && req.method === 'POST') {
      const action = ACTIONS[url.pathname.slice(5)];
      if (!action) { res.writeHead(404); return res.end(); }
      let body = '';
      for await (const chunk of req) body += chunk;
      const error = await action(body ? JSON.parse(body) : null);
      res.writeHead(error ? 502 : 200, { 'content-type': 'application/json' });
      return res.end(JSON.stringify(error ? { error } : { ok: true }));
    }
    const page = PAGES[url.pathname];
    if (page) {
      res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-cache' });
      return res.end(await readFile(new URL(`./${page}`, import.meta.url)));
    }
    res.writeHead(404);
    res.end();
  } catch (error) {
    res.writeHead(500);
    res.end(String(error.message));
  }
}).listen(PORT, HOST, () => {
  console.log(`[fake-cam] dashboard http://${HOST === '0.0.0.0' ? 'localhost' : HOST}:${PORT}/`);
  console.log(`[fake-cam] Events API http://${HOST === '0.0.0.0' ? 'localhost' : HOST}:${PORT}/events/${BROADCASTER}/${EVENTS_TOKEN}/`);
});
