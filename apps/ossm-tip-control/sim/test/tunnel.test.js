import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter, once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { RemoteControl } from '../../src/engine/remote-control.js';
import { startRemoteServer } from '../../src/remote/server.js';

test('polling requires a claimed link and drops presence after updates stop', async t => {
  const engine = Object.assign(new EventEmitter(), {
    now: Date.now, queue: [], enqueueControl() {}, removeControl() {},
  });
  const remote = engine.remote = new RemoteControl(engine);
  const grant = remote.create({}, {});
  remote.approve(grant.id);
  const { secret } = remote.claim(grant);
  remote.view = g => ({ state: g.status, patterns: ['Deeper'], patternDetails: [{ name: 'Deeper' }] });
  const server = startRemoteServer({ host: '127.0.0.1', port: 0, engine, link: new EventEmitter() });
  t.after(() => server.close());
  await once(server, 'listening');
  const base = 'http://127.0.0.1:' + server.address().port;
  const poll = body => fetch(base + '/c/' + grant.token + '/poll', { method: 'POST', body: JSON.stringify(body) });
  assert.equal((await fetch(base + '/api/tunnel')).status, 404);
  assert.equal((await poll({ secret: 'wrong' })).status, 403);
  assert.equal(grant.connections, 0);
  const { view } = await (await poll({ secret })).json();
  assert.equal(view.patternDetails[0].name, 'Deeper');
  const next = await (await poll({ secret, patterns: JSON.stringify(view.patterns) })).json();
  assert.equal(next.view.patternDetails, undefined);
  assert.equal(grant.connections, 1);
  await delay(1350);
  assert.equal(grant.connections, 0);
  remote.revoke(grant.id);
  assert.equal((await (await poll({ secret })).json()).view.state, 'revoked');
  assert.equal(grant.connections, 0);
});
