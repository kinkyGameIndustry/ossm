"""Encrypted sessions with the OSSM WebSocket (docs/websocket-telemetry.md, "Security").

Standard library only, so it is easy to copy into an app. Same scheme as
ossm/crates/web-telemetry/src/secure.rs: HMAC-SHA256 proof, HKDF-SHA256 session
keys, ChaCha20-Poly1305 (RFC 8439) with a per-direction message counter as nonce.

    python3 scripts/ossm_secure.py   # runs the self test
"""

import base64
import hashlib
import hmac
import struct

PROOF_LABEL = b"ossm-ws-v2 client"
KEYS_LABEL = b"ossm-ws-v2 keys"


def encode_key(key: bytes) -> str:
    return base64.urlsafe_b64encode(key).rstrip(b"=").decode()


def decode_key(text: str) -> bytes:
    text = text.strip()
    key = base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))
    if len(key) != 32:
        raise ValueError("an access key is 32 bytes")
    return key


def hkdf_sha256(ikm: bytes, salt: bytes, info: bytes, length: int) -> bytes:
    prk = hmac.new(salt, ikm, hashlib.sha256).digest()
    out, block = b"", b""
    for i in range((length + 31) // 32):
        block = hmac.new(prk, block + info + bytes([i + 1]), hashlib.sha256).digest()
        out += block
    return out[:length]


def _rotl(v: int, n: int) -> int:
    return ((v << n) | (v >> (32 - n))) & 0xFFFFFFFF


def _chacha_block(key: bytes, counter: int, nonce: bytes) -> bytes:
    state = [0x61707865, 0x3320646E, 0x79622D32, 0x6B206574,
             *struct.unpack("<8I", key), counter, *struct.unpack("<3I", nonce)]
    x = list(state)

    def qr(a, b, c, d):
        x[a] = (x[a] + x[b]) & 0xFFFFFFFF; x[d] = _rotl(x[d] ^ x[a], 16)
        x[c] = (x[c] + x[d]) & 0xFFFFFFFF; x[b] = _rotl(x[b] ^ x[c], 12)
        x[a] = (x[a] + x[b]) & 0xFFFFFFFF; x[d] = _rotl(x[d] ^ x[a], 8)
        x[c] = (x[c] + x[d]) & 0xFFFFFFFF; x[b] = _rotl(x[b] ^ x[c], 7)

    for _ in range(10):
        qr(0, 4, 8, 12); qr(1, 5, 9, 13); qr(2, 6, 10, 14); qr(3, 7, 11, 15)
        qr(0, 5, 10, 15); qr(1, 6, 11, 12); qr(2, 7, 8, 13); qr(3, 4, 9, 14)
    return struct.pack("<16I", *((a + b) & 0xFFFFFFFF for a, b in zip(x, state)))


def _chacha20(key: bytes, counter: int, nonce: bytes, data: bytes) -> bytes:
    out = bytearray()
    for off in range(0, len(data), 64):
        block = _chacha_block(key, counter + off // 64, nonce)
        out += bytes(a ^ b for a, b in zip(data[off:off + 64], block))
    return bytes(out)


def _poly1305(key: bytes, msg: bytes) -> bytes:
    r = int.from_bytes(key[:16], "little") & 0x0FFFFFFC0FFFFFFC0FFFFFFC0FFFFFFF
    s = int.from_bytes(key[16:32], "little")
    p, acc = (1 << 130) - 5, 0
    for off in range(0, len(msg), 16):
        chunk = msg[off:off + 16]
        acc = (acc + int.from_bytes(chunk + b"\x01", "little")) * r % p
    return ((acc + s) & ((1 << 128) - 1)).to_bytes(16, "little")


def _mac_data(ciphertext: bytes) -> bytes:
    return ciphertext + bytes(-len(ciphertext) % 16) + struct.pack("<QQ", 0, len(ciphertext))


def seal(key: bytes, nonce: bytes, plaintext: bytes) -> bytes:
    ciphertext = _chacha20(key, 1, nonce, plaintext)
    return ciphertext + _poly1305(_chacha_block(key, 0, nonce)[:32], _mac_data(ciphertext))


def open_sealed(key: bytes, nonce: bytes, sealed: bytes):
    """The plaintext, or None if the tag does not match."""
    if len(sealed) < 16:
        return None
    ciphertext, tag = sealed[:-16], sealed[-16:]
    expected = _poly1305(_chacha_block(key, 0, nonce)[:32], _mac_data(ciphertext))
    if not hmac.compare_digest(tag, expected):
        return None
    return _chacha20(key, 1, nonce, ciphertext)


class Direction:
    """One direction of a session: a key and the message counter."""

    def __init__(self, key: bytes):
        self.key, self.counter = key, 0

    def nonce(self) -> bytes:
        nonce = bytes(4) + struct.pack("<Q", self.counter)
        self.counter += 1
        return nonce

    def seal(self, plaintext: bytes) -> bytes:
        return seal(self.key, self.nonce(), plaintext)

    def open(self, sealed: bytes):
        return open_sealed(self.key, self.nonce(), sealed)


def proof(key: bytes, server_salt: bytes, client_salt: bytes) -> bytes:
    return hmac.new(key, PROOF_LABEL + server_salt + client_salt, hashlib.sha256).digest()


def directions(key: bytes, server_salt: bytes, client_salt: bytes):
    """(server -> client, client -> server)"""
    keys = hkdf_sha256(key, server_salt + client_salt, KEYS_LABEL, 64)
    return Direction(keys[:32]), Direction(keys[32:])


def _self_test() -> None:
    # RFC 8439 2.4.2 (ChaCha20) and 2.5.2 (Poly1305)
    key = bytes(range(32))
    nonce = bytes.fromhex("000000000000004a00000000")
    text = (b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip "
            b"for the future, sunscreen would be it.")
    assert _chacha20(key, 1, nonce, text).hex().startswith("6e2e359a2568f98041ba0728dd0d6981")
    tag = _poly1305(bytes.fromhex("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b"),
                    b"Cryptographic Forum Research Group")
    assert tag.hex() == "a8061dc1305136c6c22b8baf0c0127a9"
    # Same values as secure.rs known_values
    key = decode_key("BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc")
    server_salt, client_salt = bytes([1]) * 16, bytes([2]) * 16
    assert proof(key, server_salt, client_salt).hex() == \
        "e36475d621aa1521c9cd1a904018c877ae21ab62926709b63c6afb879818508e"
    to_client, to_server = directions(key, server_salt, client_salt)
    assert to_client.seal(b"hello").hex() == "214b920a6e5964067296c7954a5ea6c883fde55425"
    assert to_server.seal(b"hello").hex() == "d58544335b6f376c53c92bceddb095e4ddf4754e97"
    print("ossm_secure.py: all checks passed")


if __name__ == "__main__":
    _self_test()
