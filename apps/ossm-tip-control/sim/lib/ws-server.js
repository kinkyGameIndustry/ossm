// Minimal WebSocket server side (RFC 6455) on top of node:http, no dependencies.
// Enough for the virtual OSSM: text and binary frames, ping/pong, close.

import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';

const GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';
const MAX_FRAME = 64 * 1024;

export function acceptUpgrade(req, socket) {
  const key = req.headers['sec-websocket-key'];
  if (!key || String(req.headers.upgrade).toLowerCase() !== 'websocket') {
    socket.end('HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n');
    return null;
  }
  const accept = createHash('sha1').update(key + GUID).digest('base64');
  socket.write(
    'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n' +
      `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
  );
  socket.setNoDelay(true);
  return new WsConnection(socket);
}

export class WsConnection extends EventEmitter {
  constructor(socket) {
    super();
    this.socket = socket;
    this.buffer = Buffer.alloc(0);
    this.open = true;
    socket.on('data', (chunk) => this.onData(chunk));
    socket.on('close', () => this.onClose());
    socket.on('error', () => this.onClose());
  }

  onData(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    for (;;) {
      const frame = parseFrame(this.buffer);
      if (!frame) return;
      if (frame.error) {
        this.close(1009);
        return;
      }
      this.buffer = this.buffer.subarray(frame.length);
      switch (frame.opcode) {
        case 0x1: this.emit('text', frame.payload.toString('utf8')); break;
        case 0x2: this.emit('binary', frame.payload); break;
        case 0x8: this.close(1000); return;
        case 0x9: this.sendFrame(0xa, frame.payload); break;
        default: break;
      }
    }
  }

  onClose() {
    if (!this.open) return;
    this.open = false;
    this.emit('close');
  }

  sendFrame(opcode, payload) {
    if (!this.open) return;
    const n = payload.length;
    let header;
    if (n < 126) header = Buffer.from([0x80 | opcode, n]);
    else if (n < 65536) {
      header = Buffer.alloc(4);
      header[0] = 0x80 | opcode;
      header[1] = 126;
      header.writeUInt16BE(n, 2);
    } else {
      header = Buffer.alloc(10);
      header[0] = 0x80 | opcode;
      header[1] = 127;
      header.writeBigUInt64BE(BigInt(n), 2);
    }
    this.socket.write(Buffer.concat([header, payload]));
  }

  sendText(text) { this.sendFrame(0x1, Buffer.from(text, 'utf8')); }
  sendBinary(bytes) { this.sendFrame(0x2, Buffer.from(bytes)); }

  close(code = 1000) {
    if (!this.open) return;
    const payload = Buffer.alloc(2);
    payload.writeUInt16BE(code);
    this.sendFrame(0x8, payload);
    this.open = false;
    this.socket.end();
    this.emit('close');
  }

  /** Drop the TCP connection without a close frame, like a lost WiFi link. */
  kill() {
    this.socket.destroy();
    this.onClose();
  }
}

function parseFrame(buf) {
  if (buf.length < 2) return null;
  const opcode = buf[0] & 0x0f;
  const masked = (buf[1] & 0x80) !== 0;
  let len = buf[1] & 0x7f;
  let offset = 2;
  if (len === 126) {
    if (buf.length < 4) return null;
    len = buf.readUInt16BE(2);
    offset = 4;
  } else if (len === 127) {
    if (buf.length < 10) return null;
    len = Number(buf.readBigUInt64BE(2));
    offset = 10;
  }
  if (len > MAX_FRAME) return { error: true };
  const maskOffset = offset;
  if (masked) offset += 4;
  if (buf.length < offset + len) return null;
  const payload = Buffer.from(buf.subarray(offset, offset + len));
  if (masked) {
    for (let i = 0; i < payload.length; i++) payload[i] ^= buf[maskOffset + (i % 4)];
  }
  return { opcode, payload, length: offset + len };
}
