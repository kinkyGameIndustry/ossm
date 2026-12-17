// The tip control configuration for the test environment: the example tip
// menu and goals, pointed at the virtual OSSM and the fake cam site.
//
//   node sim/make-config.js <output path>     (settings from the environment)

import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

export const SIM = {
  key: 'c2ltdWxhdGVkLW9zc20tYWNjZXNzLWtleS0zMmJ5dGU', // fixed test key (32 bytes)
  firstCode: '123456',
  appToken: 'sim',
  broadcaster: 'sim_performer',
  eventsToken: 'simtoken',
};

export function makeConfig(env = process.env) {
  const example = JSON.parse(readFileSync(new URL('../config.example.json', import.meta.url), 'utf8'));
  const camUrl = env.CAM_URL ?? 'http://127.0.0.1:8091';
  return {
    ...example,
    ossm: {
      url: env.OSSM_WS_URL ?? 'ws://127.0.0.1:8090/ws',
      key: SIM.key,
      code: SIM.firstCode,
    },
    sources: {
      chaturbate: { enabled: true, url: `${camUrl}/events/${SIM.broadcaster}/${SIM.eventsToken}/` },
    },
    server: {
      host: env.APP_HOST ?? '127.0.0.1',
      port: Number(env.APP_PORT ?? 4848),
      remoteHost: env.APP_HOST ?? '127.0.0.1',
      remotePort: Number(env.REMOTE_PORT ?? 4849),
      token: SIM.appToken,
    },
    remoteControl: {
      ...example.remoteControl,
      // As the viewer's browser sees it (the hosted relay later)
      publicUrl: env.REMOTE_PUBLIC_URL ?? `http://127.0.0.1:${env.REMOTE_PORT ?? 4849}`,
    },
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const out = process.argv[2];
  if (!out) throw new Error('usage: node sim/make-config.js <output path>');
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, `${JSON.stringify(makeConfig(), null, 2)}\n`);
}
