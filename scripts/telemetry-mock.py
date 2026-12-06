#!/usr/bin/env python3
"""Emulates the OSSM WebSocket telemetry (docs/websocket-telemetry.md) for app development.

Serves the built-in viewer on http://localhost:8080/ and the stream on ws://localhost:8080/ws,
with a simulated stroke instead of a real machine. Only uses the Python standard library.

    python3 scripts/telemetry-mock.py [--port 8080] [--host 127.0.0.1]
"""

import argparse
import asyncio
import base64
import hashlib
import json
import math
import re
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "ossm" / "crates" / "web-telemetry" / "assets"
PATTERN_ENGINE = ROOT / "ossm" / "crates" / "pattern-engine" / "src"
WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

FILES = {
    "/": ("index.html", "text/html; charset=utf-8"),
    "/index.html": ("index.html", "text/html; charset=utf-8"),
    "/trajectory_recorder.js": ("trajectory_recorder.js", "text/javascript; charset=utf-8"),
    "/trajectory_recorder_bg.wasm": ("trajectory_recorder_bg.wasm", "application/wasm"),
}

MIN_POS, MAX_POS, MAX_VEL, MAX_ACC, RATE_HZ = 10.0, 190.0, 600.0, 30000.0, 100
STATE = {"engine": "playing", "pattern": 0, "depth": 0.8, "stroke": 0.6, "speed": 0.4, "sensation": 0.0}
START = time.monotonic()


def patterns() -> list:
    """The pattern list in firmware order, read from the pattern-engine sources."""
    lib = (PATTERN_ENGINE / "lib.rs").read_text()
    block = lib[lib.index("define_patterns! {"):]
    types = re.findall(r"^\s*\w+\((\w+)\),", block[:block.index("}")], re.M)
    found = {}
    for file in (PATTERN_ENGINE / "patterns").glob("*.rs"):
        text = file.read_text()
        for struct in re.findall(r"impl Pattern for (\w+)", text):
            name = re.search(r'const NAME: &\'static str = "(.*?)";', text)
            desc = re.search(r'const DESCRIPTION: &\'static str = "(.*?)";', text, re.S)
            found[struct] = (name.group(1) if name else struct, desc.group(1) if desc else "")
    return [{"idx": i, "name": found.get(t, (t, ""))[0], "description": found.get(t, (t, ""))[1]}
            for i, t in enumerate(types)]


def motion(t: float) -> dict:
    """A smooth stroke between depth - stroke and depth, like Simple Stroke (see pattern.rs)."""
    span = MAX_POS - MIN_POS
    stroke = min(STATE["stroke"], STATE["depth"])
    hi = MIN_POS + span * STATE["depth"]
    lo = MIN_POS + span * (STATE["depth"] - stroke)
    w = 2 * math.pi * 0.6
    position = lo + (hi - lo) * (1 - math.cos(w * t)) / 2
    velocity = (hi - lo) / 2 * w * math.sin(w * t)
    acceleration = (hi - lo) / 2 * w * w * math.cos(w * t)
    return {"type": "motion", "t": int(t * 1_000_000), "phase": "moving",
            "position": round(position, 2), "velocity": round(velocity, 1),
            "acceleration": round(acceleration), "target": round(hi if velocity >= 0 else lo, 2)}


def frame(payload: bytes, opcode: int = 0x1) -> bytes:
    n = len(payload)
    if n < 126:
        header = bytes([0x80 | opcode, n])
    elif n < 65536:
        header = bytes([0x80 | opcode, 126]) + n.to_bytes(2, "big")
    else:
        header = bytes([0x80 | opcode, 127]) + n.to_bytes(8, "big")
    return header + payload


async def stream(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    hello = {"type": "hello", "protocol": 1, "rateHz": RATE_HZ, "minPosition": MIN_POS,
             "maxPosition": MAX_POS, "maxVelocity": MAX_VEL, "maxAcceleration": MAX_ACC,
             "patterns": patterns()}
    writer.write(frame(json.dumps(hello).encode()))

    async def read_until_close():
        while True:
            head = await reader.readexactly(2)
            length = head[1] & 0x7F
            if length == 126:
                length = int.from_bytes(await reader.readexactly(2), "big")
            elif length == 127:
                length = int.from_bytes(await reader.readexactly(8), "big")
            await reader.readexactly(4 + length)  # mask + payload
            if head[0] & 0x0F == 0x8:
                return

    closer = asyncio.ensure_future(read_until_close())
    tick = 0
    try:
        while not closer.done():
            if tick % (RATE_HZ // 4) == 0:
                writer.write(frame(json.dumps({"type": "state", **STATE}).encode()))
            writer.write(frame(json.dumps(motion(time.monotonic() - START)).encode()))
            await writer.drain()
            tick += 1
            await asyncio.sleep(1 / RATE_HZ)
        writer.write(frame((1000).to_bytes(2, "big"), opcode=0x8))
        await writer.drain()
    finally:
        closer.cancel()


async def handle(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    try:
        request = (await reader.readuntil(b"\r\n\r\n")).decode()
        lines = request.split("\r\n")
        parts = lines[0].split(" ")
        path = (parts[1] if len(parts) > 1 else "/").split("?")[0]
        headers = {k.strip().lower(): v.strip() for k, _, v in
                   (line.partition(":") for line in lines[1:] if ":" in line)}

        if headers.get("upgrade", "").lower() == "websocket":
            key = headers["sec-websocket-key"]
            accept = base64.b64encode(hashlib.sha1((key + WS_GUID).encode()).digest()).decode()
            writer.write(("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n"
                          f"Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").encode())
            await stream(reader, writer)
        elif path in FILES:
            name, content_type = FILES[path]
            body = (ASSETS / name).read_bytes()
            writer.write((f"HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\n"
                          f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n").encode() + body)
        else:
            writer.write(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        await writer.drain()
    except (asyncio.IncompleteReadError, ConnectionError):
        pass
    finally:
        writer.close()


async def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8080)
    args = parser.parse_args()
    print(f"{len(patterns())} patterns. Viewer: http://localhost:{args.port}/   Stream: ws://localhost:{args.port}/ws")
    server = await asyncio.start_server(handle, args.host, args.port)
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
