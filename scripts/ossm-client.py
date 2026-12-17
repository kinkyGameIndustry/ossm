#!/usr/bin/env python3
"""Example app: connects to the OSSM WebSocket and prints the live readings.

Shows the whole protocol (docs/websocket-telemetry.md) with only the Python
standard library: the encrypted handshake, the messages, and optionally control.

    python3 scripts/ossm-client.py ws://ossm.local/ws --key <access key>
    python3 scripts/ossm-client.py ws://ossm.local/ws --key <key> --code 123456 --play 0
    python3 scripts/ossm-client.py ws://ossm.local/ws --key <key> --code 123456 --update ossm-v2.1.0-waveshare-ota.bin
    python3 scripts/ossm-client.py ws://ossm.local/ws --key <key> --code 123456 --new-code 271828

Try it without a machine: `just telemetry-mock`, then use the key it prints.
"""

import argparse
import asyncio
import base64
import hashlib
import json
import os
import sys
from pathlib import Path
from urllib.parse import urlparse

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ossm_secure  # noqa: E402


def frame(payload: bytes, opcode: int) -> bytes:
    """A masked client frame (RFC 6455 5.3)"""
    mask = os.urandom(4)
    n = len(payload)
    if n < 126:
        header = bytes([0x80 | opcode, 0x80 | n])
    else:
        header = bytes([0x80 | opcode, 0x80 | 126]) + n.to_bytes(2, "big")
    return header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload))


async def read_frame(reader):
    head = await reader.readexactly(2)
    length = head[1] & 0x7F
    if length == 126:
        length = int.from_bytes(await reader.readexactly(2), "big")
    elif length == 127:
        length = int.from_bytes(await reader.readexactly(8), "big")
    return head[0] & 0x0F, await reader.readexactly(length)


async def post_image(url, token: str, image: bytes) -> str:
    """POST /update?token=... with the image (see docs/websocket-telemetry.md, Firmware updates)."""
    reader, writer = await asyncio.open_connection(url.hostname, url.port or 80)
    writer.write(f"POST /update?token={token} HTTP/1.1\r\nHost: {url.hostname}\r\n"
                 f"Content-Type: application/octet-stream\r\nContent-Length: {len(image)}\r\n\r\n".encode())
    # An answer before the whole image is sent is a refusal: stop sending
    first = asyncio.ensure_future(reader.read(1))
    try:
        for start in range(0, len(image), 16384):
            if first.done():
                break
            writer.write(image[start:start + 16384])
            await writer.drain()
            print(f"\r  {min(start + 16384, len(image)) * 100 // len(image)}%", end="", flush=True)
    except ConnectionError:
        pass  # the answer may still be there
    print()
    response = await first + await reader.read()
    writer.close()
    body = response.decode(errors="replace").split("\r\n\r\n", 1)[-1]
    return body[body.find("{"):body.rfind("}") + 1] or body


async def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("url", help="e.g. ws://ossm.local/ws")
    parser.add_argument("--key", required=True, help="the access key (43 characters)")
    parser.add_argument("--code", help="control code, to control the machine")
    parser.add_argument("--play", type=int, help="pattern to play (needs --code)")
    parser.add_argument("--new-code", help="change the control code to these 6 digits (needs --code); "
                        "the machine keeps it across restarts")
    parser.add_argument("--update", type=Path, help="install this firmware update image (...-ota.bin, needs --code); "
                        "stops the machine first")
    args = parser.parse_args()

    url = urlparse(args.url)
    reader, writer = await asyncio.open_connection(url.hostname, url.port or 80)
    ws_key = base64.b64encode(os.urandom(16)).decode()
    writer.write((f"GET {url.path or '/ws'} HTTP/1.1\r\nHost: {url.hostname}\r\nUpgrade: websocket\r\n"
                  f"Connection: Upgrade\r\nSec-WebSocket-Key: {ws_key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
    response = await reader.readuntil(b"\r\n\r\n")
    if b" 101 " not in response.split(b"\r\n")[0]:
        sys.exit(f"Not a WebSocket: {response.splitlines()[0].decode()}")

    # 1. The machine sends a salt; prove the key and derive the session keys
    _, payload = await read_frame(reader)
    handshake = json.loads(payload)
    key = ossm_secure.decode_key(args.key)
    server_salt = base64.b64decode(handshake["salt"])
    client_salt = os.urandom(16)
    proof = ossm_secure.proof(key, server_salt, client_salt)
    writer.write(frame(json.dumps({"type": "handshake", "salt": base64.b64encode(client_salt).decode(),
                                   "proof": base64.b64encode(proof).decode()}).encode(), 0x1))
    receive, send_direction = ossm_secure.directions(key, server_salt, client_salt)

    def send(message: dict) -> None:
        writer.write(frame(send_direction.seal(json.dumps(message).encode()), 0x2))

    async def heartbeat() -> None:
        # A controlling client must send something at least every 2 s
        while True:
            send({"type": "ping"})
            await asyncio.sleep(0.5)

    last_print = 0.0
    last_settings = None
    image = b""
    announced = False
    while True:
        opcode, payload = await read_frame(reader)
        if opcode == 0x8:
            code = int.from_bytes(payload[:2], "big") if len(payload) >= 2 else None
            sys.exit("Wrong access key" if code == 4001 else f"Closed ({code})")
        if opcode == 0x1:  # only the handshake answer is plain text
            print(payload.decode())
            continue
        text = receive.open(payload)
        if text is None:
            sys.exit("Message did not decrypt")
        m = json.loads(text)

        if m["type"] == "hello":
            print(f"Connected. Range {m['minPosition']}-{m['maxPosition']} mm, {m['rateHz']} samples/s, "
                  f"{len(m['patterns'])} patterns")
            if "firmware" in m:
                print(f"Firmware {m['firmware']}")
            if args.code:
                send({"type": "auth", "code": args.code})
        elif m["type"] == "auth":
            print("In control" if m["ok"] else f"No control: {m.get('reason')}")
            if m["ok"]:
                asyncio.ensure_future(heartbeat())
                if args.new_code:
                    send({"type": "code", "code": args.new_code})
                if args.play is not None:
                    send({"type": "play", "pattern": args.play})
                if args.update:
                    image = args.update.read_bytes()
                    # The motor must be off: stop, then announce once the status says so
                    send({"type": "stop"})
        elif m["type"] == "code":
            if not m["ok"]:
                sys.exit(f"Code not changed: {m['reason']}")
            print("Control code changed")
            return
        elif m["type"] == "update":
            if not m["ok"]:
                sys.exit(f"Update refused: {m['reason']}")
            print(f"Sending {len(image)} bytes...")
            result = await post_image(url, m["token"], image)
            if '"ok":true' in result:
                print(f"Machine answered: {result}. It restarts into the new firmware.")
            else:
                sys.exit(f"Update refused: {result}")
            return
        elif m["type"] == "status":
            if args.update and not announced and m["control"] == "you" and m["motor"] == "disabled":
                announced = True
                send({"type": "update", "size": len(image), "sha256": hashlib.sha256(image).hexdigest()})
            print(f"status: motor {m['motor']}, calibration {m['homing']} "
                  f"({m['homingCount']}x, last {m['homingMs']} ms), fault {m['fault']}, "
                  f"torque {m['torque']:.0%}, clients {m['clients']}, control {m['control']}")
        elif m["type"] == "state":
            if m == last_settings:  # re-sent every second
                continue
            last_settings = m
            print(f"settings: {m['engine']} pattern {m['pattern']}, speed {m['speed']:.2f}, "
                  f"depth {m['depth']:.2f}, stroke {m['stroke']:.2f}, sensation {m['sensation']:.2f}")
        elif m["type"] == "motion":
            # 100 per second: print a few
            if m["t"] / 1e6 - last_print >= 0.5:
                last_print = m["t"] / 1e6
                print(f"position {m['position']:6.1f} mm  velocity {m['velocity']:7.1f} mm/s  "
                      f"target {m['target']:6.1f} mm  ({m['phase']})")
        else:
            print(m)


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
