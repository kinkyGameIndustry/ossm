// Client side of the encrypted OSSM WebSocket session (protocol 2).
//
// Implemented from the protocol description in the OSSM firmware docs
// (docs/websocket-telemetry.md, "Handshake") with Node's built-in crypto:
//   proof = HMAC-SHA256(key, "ossm-ws-v2 client" || serverSalt || clientSalt)
//   keys  = HKDF-SHA256(key, serverSalt || clientSalt, "ossm-ws-v2 keys", 64)
//           bytes 0-31: machine -> client, bytes 32-63: client -> machine
//   frame = ChaCha20-Poly1305(ciphertext || 16 byte tag), no associated data,
//           nonce = 4 zero bytes || 64 bit little endian counter per direction

import { createCipheriv, createDecipheriv, createHmac, hkdfSync, randomBytes } from 'node:crypto';

const TAG_LENGTH = 16;

/** Decode the 43 character base64url access key. Returns null if it is not 32 bytes. */
export function decodeKey(text) {
  if (typeof text !== 'string') return null;
  const bytes = Buffer.from(text.trim(), 'base64url');
  return bytes.length === 32 ? bytes : null;
}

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

export function seal(key, nonce, plaintext) {
  const cipher = createCipheriv('chacha20-poly1305', key, nonce, { authTagLength: TAG_LENGTH });
  const body = Buffer.concat([cipher.update(plaintext), cipher.final()]);
  return Buffer.concat([body, cipher.getAuthTag()]);
}

/** Returns null when the message does not authenticate. */
export function open(key, nonce, sealed) {
  if (sealed.length < TAG_LENGTH) return null;
  const decipher = createDecipheriv('chacha20-poly1305', key, nonce, { authTagLength: TAG_LENGTH });
  decipher.setAuthTag(sealed.subarray(sealed.length - TAG_LENGTH));
  try {
    return Buffer.concat([decipher.update(sealed.subarray(0, sealed.length - TAG_LENGTH)), decipher.final()]);
  } catch {
    return null;
  }
}

/**
 * Start a session from the machine's handshake message
 * ({"type":"handshake","protocol":2,"cipher":"chacha20-poly1305","salt":"..."}).
 */
export function startSession(key, handshake, clientSalt = randomBytes(16)) {
  if (handshake?.cipher && handshake.cipher !== 'chacha20-poly1305') {
    throw new Error(`unsupported cipher ${handshake.cipher}`);
  }
  const serverSalt = Buffer.from(handshake.salt, 'base64');
  const proof = createHmac('sha256', key)
    .update(Buffer.concat([Buffer.from('ossm-ws-v2 client'), serverSalt, clientSalt]))
    .digest();
  const keys = Buffer.from(
    hkdfSync('sha256', key, Buffer.concat([serverSalt, clientSalt]), Buffer.from('ossm-ws-v2 keys'), 64),
  );
  const receive = new Direction(keys.subarray(0, 32));
  const send = new Direction(keys.subarray(32, 64));

  return {
    reply: JSON.stringify({
      type: 'handshake',
      salt: clientSalt.toString('base64'),
      proof: proof.toString('base64'),
    }),
    encrypt: (text) => seal(send.key, send.nonce(), Buffer.from(text, 'utf8')),
    decrypt: (bytes) => {
      const plain = open(receive.key, receive.nonce(), Buffer.from(bytes));
      return plain && plain.toString('utf8');
    },
  };
}
