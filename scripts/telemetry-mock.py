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
# Unlocks control, like the code the machine makes at every start (`--code`)
CONTROL_CODE = "123456"
HEARTBEAT_TIMEOUT = 2.0
CONTROLLER = None  # the connection in control
PHASE = 0.0  # stroke progress, advances while playing
CLIENTS = 0  # open streams, which share advancing PHASE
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
    """A smooth stroke between depth - stroke and depth, like Simple Stroke (see pattern.rs).
    Moves only while playing; faster with more speed."""
    span = MAX_POS - MIN_POS
    stroke = min(STATE["stroke"], STATE["depth"])
    hi = MIN_POS + span * STATE["depth"]
    lo = MIN_POS + span * (STATE["depth"] - stroke)
    playing = STATE["engine"] == "playing"
    w = 2 * math.pi * (0.2 + 1.2 * STATE["speed"]) if playing else 0.0
    position = lo + (hi - lo) * (1 - math.cos(PHASE)) / 2
    velocity = (hi - lo) / 2 * w * math.sin(PHASE)
    acceleration = (hi - lo) / 2 * w * w * math.cos(PHASE)
    return {"type": "motion", "t": int(t * 1_000_000), "phase": "moving" if playing else "ready",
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


def handle_message(text: str, session: dict) -> list:
    """Same rules as ossm/crates/web-telemetry/src/control.rs. Returns replies."""
    global CONTROLLER
    session["last"] = time.monotonic()
    try:
        m = json.loads(text)
    except ValueError:
        return [{"type": "error", "message": "unknown message"}]
    kind = m.get("type")
    if kind == "ping":
        return []
    if kind == "auth":
        if str(m.get("code")) != CONTROL_CODE:
            return [{"type": "auth", "ok": False, "reason": "code"}]
        if CONTROLLER not in (None, session["id"]):
            return [{"type": "auth", "ok": False, "reason": "busy"}]
        CONTROLLER = session["id"]
        print("client in control")
        return [{"type": "auth", "ok": True}]
    if CONTROLLER != session["id"]:
        return [{"type": "error", "message": "not in control"}]
    if kind == "play" and isinstance(m.get("pattern"), int) and 0 <= m["pattern"] < len(patterns()):
        STATE.update(engine="playing", pattern=m["pattern"])
    elif kind == "pause":
        STATE["engine"] = "paused"
    elif kind == "resume":
        STATE["engine"] = "playing"
    elif kind == "stop":
        STATE["engine"] = "idle"
    elif kind == "set":
        for key, low in (("speed", 0), ("depth", 0), ("stroke", 0), ("sensation", -1)):
            if isinstance(m.get(key), (int, float)):
                STATE[key] = min(1.0, max(low, float(m[key])))
    else:
        return [{"type": "error", "message": "unknown message"}]
    return []


def stop_control(session: dict, reason: str) -> None:
    global CONTROLLER
    if CONTROLLER == session["id"]:
        CONTROLLER = None
        STATE["engine"] = "idle"
        print(f"controlling client {reason}, stopping")


async def stream(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    global PHASE
    session = {"id": id(writer), "last": time.monotonic()}
    hello = {"type": "hello", "protocol": 1, "rateHz": RATE_HZ, "minPosition": MIN_POS,
             "maxPosition": MAX_POS, "maxVelocity": MAX_VEL, "maxAcceleration": MAX_ACC,
             "control": True, "patterns": patterns()}
    writer.write(frame(json.dumps(hello).encode()))

    async def read_messages():
        while True:
            head = await reader.readexactly(2)
            length = head[1] & 0x7F
            if length == 126:
                length = int.from_bytes(await reader.readexactly(2), "big")
            elif length == 127:
                length = int.from_bytes(await reader.readexactly(8), "big")
            mask = await reader.readexactly(4)
            payload = bytes(b ^ mask[i % 4] for i, b in enumerate(await reader.readexactly(length)))
            opcode = head[0] & 0x0F
            if opcode == 0x8:
                return
            if opcode == 0x1:
                for reply in handle_message(payload.decode(errors="replace"), session):
                    writer.write(frame(json.dumps(reply).encode()))

    closer = asyncio.ensure_future(read_messages())
    tick = 0
    try:
        while not closer.done():
            if CONTROLLER == session["id"] and time.monotonic() - session["last"] > HEARTBEAT_TIMEOUT:
                stop_control(session, "went quiet")
                writer.write(frame(json.dumps({"type": "control", "state": "lost"}).encode()))
            if tick % (RATE_HZ // 4) == 0:
                # Like the firmware: no pattern while the engine is idle
                active = STATE["engine"] in ("playing", "paused")
                state = {**STATE, "pattern": STATE["pattern"] if active else None}
                writer.write(frame(json.dumps({"type": "state", **state}).encode()))
            if STATE["engine"] == "playing":
                PHASE += 2 * math.pi * (0.2 + 1.2 * STATE["speed"]) / RATE_HZ / max(1, CLIENTS)
            writer.write(frame(json.dumps(motion(time.monotonic() - START)).encode()))
            await writer.drain()
            tick += 1
            await asyncio.sleep(1 / RATE_HZ)
        writer.write(frame((1000).to_bytes(2, "big"), opcode=0x8))
        await writer.drain()
    finally:
        closer.cancel()
        stop_control(session, "disconnected")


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
            global CLIENTS
            CLIENTS += 1
            try:
                await stream(reader, writer)
            finally:
                CLIENTS -= 1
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
    global CONTROL_CODE
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--code", default="123456", help="control code (default %(default)s)")
    args = parser.parse_args()
    CONTROL_CODE = args.code
    print(f"{len(patterns())} patterns. Viewer: http://localhost:{args.port}/   Stream: ws://localhost:{args.port}/ws")
    print(f"Control: http://localhost:{args.port}/#code={CONTROL_CODE}")
    server = await asyncio.start_server(handle, args.host, args.port)
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
