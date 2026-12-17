// Machine side of the encrypted session (protocol 2), as the firmware's
// web-telemetry/src/secure.rs does it. The client side is src/ossm/secure.js.

import { createHmac, hkdfSync, randomBytes, timingSafeEqual } from 'node:crypto';
import { open, seal } from '../../src/ossm/secure.js';

class Direction {
  constructor(key) {
    this.key = key;
    this.counter = 0n;
  }

  nonce() {
    const nonce = Buffer.alloc(12);
    nonce.writeBigUInt64LE(this.counter, 4);
    this.counter += 1n;
    return nonce;
  }
}

/** The machine's first message. Keep `salt` for verify(). */
export function serverHello() {
  const salt = randomBytes(16);
  return {
    salt,
    message: JSON.stringify({ type: 'handshake', protocol: 2, cipher: 'chacha20-poly1305', salt: salt.toString('base64') }),
  };
}

/** Check the client's answer. Returns the session, or null for a wrong key. */
export function verify(key, serverSalt, answer) {
  let m;
  try {
    m = JSON.parse(answer);
  } catch {
    return null;
  }
  if (m?.type !== 'handshake' || typeof m.salt !== 'string' || typeof m.proof !== 'string') return null;
  const clientSalt = Buffer.from(m.salt, 'base64');
  const proof = Buffer.from(m.proof, 'base64');
  if (clientSalt.length !== 16) return null;
  const expected = createHmac('sha256', key)
    .update(Buffer.concat([Buffer.from('ossm-ws-v2 client'), serverSalt, clientSalt]))
    .digest();
  if (proof.length !== expected.length || !timingSafeEqual(proof, expected)) return null;

  const keys = Buffer.from(
    hkdfSync('sha256', key, Buffer.concat([serverSalt, clientSalt]), Buffer.from('ossm-ws-v2 keys'), 64),
  );
  const send = new Direction(keys.subarray(0, 32)); // machine -> client
  const receive = new Direction(keys.subarray(32, 64));
  return {
    encrypt: (text) => seal(send.key, send.nonce(), Buffer.from(text, 'utf8')),
    decrypt: (bytes) => {
      const plain = open(receive.key, receive.nonce(), Buffer.from(bytes));
      return plain && plain.toString('utf8');
    },
  };
}
