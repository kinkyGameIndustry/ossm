// The public side of "control by a tipper": a separate web server that only
// knows /c/<token>. The panel, settings and API are not reachable from here.
//
//   POST /c/<token>/poll    {secret, patterns?}  temporary tunnel updates
//   GET  /c/<token>                       the control page
//   POST /c/<token>/claim   {secret?}     open the link (first device wins) -> {secret}
//   GET  /c/<token>/events?secret=…       live view + machine motion (Server-Sent Events)
//   POST /c/<token>/input   {secret, pattern?, speed?, depth?, stroke?, drag?}

import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { randomBytes } from 'node:crypto';
import { motionRange, orientDepth } from '../ossm/link.js';

const MAX_BODY = 2048;
const VIEW_INTERVAL_MS = 250;
const MOTION_INTERVAL_MS = 50;

export function startRemoteServer({ host, port, pagePath, engine, link, log }) {
  const remote = engine.remote;
  const watchers = new Set(); // { grant, res }

  // Live updates for every open control page
  let viewPending = false;
  const sendViews = () => {
    if (viewPending) return;
    viewPending = true;
    setTimeout(() => {
      viewPending = false;
      for (const w of watchers) write(w.res, 'view', remote.view(w.grant));
    }, VIEW_INTERVAL_MS);
  };
  engine.on('change', sendViews);
  setInterval(sendViews, 1000).unref();

  const polls = new Map();
  let motion = null;
  let lastMotion = 0;
  link.on('motion', (m) => {
    const now = Date.now();
    if (now - lastMotion < MOTION_INTERVAL_MS || (!watchers.size && !polls.size)) return;
    lastMotion = now;
    const range = motionRange(link.info);
    if (!range) return;
    const railPosition = (m.position - range.minPosition) / (range.maxPosition - range.minPosition);
    const position = orientDepth(railPosition, engine.reverseDepth);
    motion = {
      position: Math.round(position * 1000) / 1000,
      sample: now,
      velocity: Math.round(Math.abs(m.velocity)),
    };
    for (const w of watchers) write(w.res, 'motion', motion);
  });

  const server = createServer(async (req, res) => {
    const url = new URL(req.url, 'http://localhost');
    const match = /^\/c\/([A-Za-z0-9_-]{16,64})(\/(claim|events|input|poll))?\/?$/.exec(url.pathname);
    try {
      if (!match) return send(res, 404, { error: 'Niet gevonden' });
      const [, tokenValue, , route] = match;
      const grant = remote.byToken(tokenValue);

      if (!route) {
        if (req.method !== 'GET') return send(res, 405, { error: 'GET' });
        const nonce = randomBytes(16).toString('base64');
        const [page, help] = await Promise.all([
          readFile(pagePath, 'utf8'), readFile(new URL('../../public/pattern-help.js', import.meta.url), 'utf8'),
        ]);
        const html = page.replace('/*__PATTERN_HELP__*/', () => help).replaceAll('__NONCE__', nonce);
        res.writeHead(200, {
          'content-type': 'text/html; charset=utf-8',
          'cache-control': 'no-store',
          'referrer-policy': 'no-referrer',
          'x-content-type-options': 'nosniff',
          'x-robots-tag': 'noindex, nofollow',
          'content-security-policy': `default-src 'none'; script-src 'nonce-${nonce}'; style-src 'unsafe-inline'; frame-ancestors 'none'; connect-src 'self'; img-src data:; base-uri 'none'; form-action 'none'`,
        });
        return res.end(html);
      }

      if (route === 'claim') {
        if (req.method !== 'POST') return send(res, 405, { error: 'POST' });
        const body = await readBody(req);
        const result = remote.claim(grant, body?.secret);
        return send(res, result.error ? result.status : 200, result.error ? { error: result.error } : { secret: result.secret });
      }

      // events and input need the device's secret
      const secret = route === 'events' ? url.searchParams.get('secret') : (await readBody(req))?.secret;
      if (!grant || !remote.owns(grant, secret)) return send(res, 403, { error: 'Geen toegang' });

      // Quick Tunnels do not stream SSE. A short lease bounds presence after disconnect.
      if (route === 'poll') {
        if (req.method !== 'POST') return send(res, 405, { error: 'POST' });
        if (['ready', 'active'].includes(grant.status)) {
          if (!polls.has(grant)) remote.presence(grant, true);
          clearTimeout(polls.get(grant));
          polls.set(grant, setTimeout(() => {
            polls.delete(grant);
            remote.presence(grant, false);
          }, 1200).unref());
        }
        const view = remote.view(grant);
        if (req.body.patterns === JSON.stringify(view.patterns)) delete view.patternDetails;
        return send(res, 200, { view, motion: Date.now() - lastMotion < 500 ? motion : null });
      }

      if (route === 'events') {
        res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-store', connection: 'keep-alive' });
        const watcher = { grant, res };
        watchers.add(watcher);
        remote.presence(grant, true);
        write(res, 'view', remote.view(grant));
        const keepAlive = setInterval(() => res.write(': ping\n\n'), 15000);
        req.on('close', () => {
          clearInterval(keepAlive);
          watchers.delete(watcher);
          remote.presence(grant, false);
        });
        return;
      }

      if (route === 'input') {
        if (req.method !== 'POST') return send(res, 405, { error: 'POST' });
        // body was read above for the secret
        const error = remote.input(grant, req.body);
        return send(res, error ? 409 : 200, error ? { error } : { ok: true });
      }
    } catch (error) {
      log?.('error', `bedieningsserver: ${error.message}`);
      send(res, 500, { error: 'Fout' });
    }
  });

  server.listen(port, host);
  return server;

  async function readBody(req) {
    if (req.body !== undefined) return req.body;
    let size = 0;
    const chunks = [];
    for await (const chunk of req) {
      size += chunk.length;
      if (size > MAX_BODY) throw new Error('body too large');
      chunks.push(chunk);
    }
    try {
      req.body = chunks.length ? JSON.parse(Buffer.concat(chunks).toString('utf8')) : null;
    } catch {
      req.body = null;
    }
    return req.body;
  }
}

function write(res, event, data) {
  res.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
}

function send(res, status, body) {
  if (res.headersSent) return;
  res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' });
  res.end(JSON.stringify(body));
}
