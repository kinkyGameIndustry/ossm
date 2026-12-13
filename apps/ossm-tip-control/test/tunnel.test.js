import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { RemoteControl } from '../src/engine/remote-control.js';
import { createTunnel } from '../src/remote/tunnel.js';

function setup() {
  const engine = Object.assign(new EventEmitter(), {
    now: Date.now, queue: [], enqueueControl() {}, removeControl() {},
  });
  const remote = engine.remote = new RemoteControl(engine);
  const server = Object.assign(new EventEmitter(), {
    address: () => ({ address: '127.0.0.1', port: 18549 }),
  });
  const children = [];
  const tunnel = createTunnel(server, engine, (name, args) => {
    assert.equal(name, 'cloudflared');
    assert.equal(args.at(-1), 'http://127.0.0.1:18549');
    const child = Object.assign(new EventEmitter(), {
      stdout: new EventEmitter(), stderr: new EventEmitter(),
      kill() { this.killed = true; },
    });
    children.push(child);
    return child;
  });
  return { tunnel, remote, children, server };
}

test('sharing uses only the viewer port and revokes approved links on stop', () => {
  const { tunnel, remote, children } = setup();
  const waiting = remote.create({}, {});
  const ready = remote.create({}, {});
  remote.approve(ready.id);
  const original = remote.link(ready);
  tunnel.start();
  tunnel.start();
  assert.equal(children.length, 1);
  const child = children[0];
  child.stderr.emit('data', 'https://fake.trycloudflare.com.example/ https://sample-');
  assert.equal(remote.link(ready), original);
  child.stderr.emit('data', 'test.trycloudflare.com  |');
  assert.equal(remote.link(ready), 'https://sample-test.trycloudflare.com/c/' + ready.token);
  tunnel.stop();
  assert.equal(child.killed, true);
  assert.equal(remote.link(ready), original);
  assert.equal(remote.claim(ready).status, 410);
  assert.equal(waiting.status, 'pending');
});

test('missing binary, retry and unexpected tunnel exit', () => {
  const { tunnel, remote, children } = setup();
  tunnel.start();
  children[0].emit('error', { code: 'ENOENT' });
  assert.match(tunnel.status().message, /Installeer/);
  tunnel.start();
  children[0].emit('exit');
  children[1].stdout.emit('data', 'https://example.trycloudflare.com\n');
  const grant = remote.create({}, {});
  remote.approve(grant.id);
  remote.claim(grant);
  children[1].emit('exit');
  assert.equal(grant.status, 'revoked');
  assert.equal(tunnel.status().running, false);
  assert.match(tunnel.status().message, /verbroken/);
});

test('an open viewer session prevents switching origins even outside the last 12 tips', () => {
  const { remote, tunnel, children } = setup();
  const grant = remote.create({}, {});
  remote.approve(grant.id);
  remote.claim(grant);
  for (let i = 0; i < 13; i++) remote.create({}, {});
  assert.match(tunnel.start(), /geopende/);
  assert.equal(children.length, 0);
});
