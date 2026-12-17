#!/usr/bin/env python3
"""Emulates the OSSM WebSocket telemetry (docs/websocket-telemetry.md) for app development.

Serves the built-in viewer on http://localhost:8080/ and the stream on ws://localhost:8080/ws,
with a simulated stroke instead of a real machine. Like the machine, the stream is encrypted
with an access key (`--key`, random by default) and control needs the code (`--code`).
Only uses the Python standard library.

    python3 scripts/telemetry-mock.py [--port 8080] [--host 127.0.0.1] [--key KEY] [--code 123456]
"""

import argparse
import asyncio
import base64
import hashlib
import json
import math
import os
import re
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ossm_secure  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "ossm" / "crates" / "web-telemetry" / "assets"
PATTERN_ENGINE = ROOT / "ossm" / "crates" / "pattern-engine" / "src"
WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

FILES = {
    "/ossm-setup.html": ("ossm-setup.html", "text/html; charset=utf-8"),
    "/viewer.js": ("viewer.js", "text/javascript; charset=utf-8"),
    "/updates.js": ("updates.js", "text/javascript; charset=utf-8"),
    "/": ("index.html", "text/html; charset=utf-8"),
    "/index.html": ("index.html", "text/html; charset=utf-8"),
    "/trajectory_recorder.js": ("trajectory_recorder.js", "text/javascript; charset=utf-8"),
    "/ossm-secure.js": ("ossm-secure.js", "text/javascript; charset=utf-8"),
    "/trajectory_recorder_bg.wasm": ("trajectory_recorder_bg.wasm", "application/wasm"),
}

MIN_POS, MAX_POS, MAX_VEL, MAX_ACC, RATE_HZ = 10.0, 190.0, 600.0, 30000.0, 100
# Torque settings (ossm::tracking::Settings), the "Balanced" profile by default
TRACKING = {"output": 100, "accel": 100, "error": 6, "give": 12, "hold": 1000, "attempts": 3,
            "gspeed": 60, "rspeed": 25, "rforce": "same", "after": "shorter", "creep": 0, "detect": 300}
TRACKING_BOUNDS = {"output": (5, 100), "accel": (50, 300), "error": (2, 10), "give": (0, 40),
                   "hold": (0, 5000), "attempts": (1, 6), "gspeed": (10, 120), "rspeed": (5, 60),
                   "creep": (0, 10), "detect": (100, 1000)}
TRACKING_CHOICES = {"rforce": ("softer", "same", "build"), "after": ("shorter", "reverse", "pause")}
# Names older clients use
TRACKING_ALIASES = {"speed": "rspeed", "stall": "detect"}
# When Torque started playing, for the simulated resistance (see `resistance`)
TORQUE = {"since": None}
STATE = {"engine": "playing", "pattern": 0, "depth": 0.8, "stroke": 0.6, "speed": 0.4, "sensation": 0.0}
# Unlocks control, like the code the machine makes at first start (`--code`)
CONTROL_CODE = "123456"
FIXED_CODE = False
# Every client needs it, like the key the machine makes once (`--key`)
ACCESS_KEY = os.urandom(32)
PROTOCOL = 2
HOMING_SECONDS = 2.0
# Calibration, like ossm::homing: homed while the motor is on
HOMING = {"status": "not_homed", "count": 0, "ms": 0, "until": 0.0}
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
    global CONTROLLER, CONTROL_CODE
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
    if kind == "tracking":
        update = tracking_update(m)
        if update:
            TRACKING.update(update)
        return [{"type": "tracking", "ok": bool(update)}]
    if kind == "code":
        if FIXED_CODE:
            return [{"type": "code", "ok": False, "reason": "fixed"}]
        pin = m.get("code")
        if STATE["engine"] in ("playing", "homing", "manual"):
            return [{"type": "code", "ok": False, "reason": "moving"}]
        if not isinstance(pin, str) or not re.fullmatch(r"[0-9]{6}", pin):
            return [{"type": "code", "ok": False, "reason": "invalid"}]
        CONTROL_CODE = pin
        return [{"type": "code", "ok": True}]
    if kind == "play" and isinstance(m.get("pattern"), int) and 0 <= m["pattern"] < len(patterns()):
        if HOMING["status"] != "homed":
            HOMING.update(status="homing", until=time.monotonic() + HOMING_SECONDS)
            STATE.update(engine="homing", pattern=m["pattern"])
        else:
            STATE.update(engine="playing", pattern=m["pattern"])
    elif kind == "pause":
        STATE["engine"] = "paused"
    elif kind == "resume":
        STATE["engine"] = "playing"
    elif kind == "stop":
        stop_machine()
    elif kind == "set":
        for key, low in (("speed", 0), ("depth", 0), ("stroke", 0), ("sensation", -1)):
            if isinstance(m.get(key), (int, float)):
                STATE[key] = min(1.0, max(low, float(m[key])))
    else:
        return [{"type": "error", "message": "unknown message"}]
    return []


def tracking_update(m: dict):
    """Like control.rs: any of the settings, each valid, at least one. Applies live."""
    update = {}
    for old, new in TRACKING_ALIASES.items():
        if old in m and new not in m:
            m = {**m, new: m[old]}
    for key, (low, high) in TRACKING_BOUNDS.items():
        if key in m:
            value = m[key]
            if isinstance(value, bool) or not isinstance(value, int) or not low <= value <= high:
                return None
            if key == "hold" and value % 100:
                return None
            update[key] = value
    for key, choices in TRACKING_CHOICES.items():
        if key in m:
            if m[key] not in choices:
                return None
            update[key] = m[key]
    return update or None


def torque_playing() -> bool:
    names = [p["name"] for p in patterns()]
    return STATE["engine"] == "playing" and names[STATE["pattern"]] == "Torque"


def resistance() -> dict:
    """A scripted resistance event while Torque plays: push, then give way, hold and retry
    for each attempt, then what `after` says. Only the reported phase is simulated."""
    if not torque_playing():
        TORQUE["since"] = None
        return {"phase": "push", "attempt": 0, "limit": None}
    now = time.monotonic()
    if TORQUE["since"] is None:
        TORQUE["since"] = now
    t = now - TORQUE["since"]
    attempts = min(TRACKING["attempts"], 3)
    steps = [("push", 0, 2.0)]
    for attempt in range(1, attempts + 1):
        steps += [("give", attempt - 1, 0.8), ("hold", attempt - 1, TRACKING["hold"] / 1000),
                  ("retry", attempt, 1.2)]
    for phase, attempt, duration in steps:
        if t < duration:
            return {"phase": phase, "attempt": attempt, "limit": None}
        t -= duration
    shorter = TRACKING["after"] == "shorter"
    return {"phase": "push", "attempt": 0, "limit": MIN_POS + 0.55 * (MAX_POS - MIN_POS) if shorter else None}


def stop_machine() -> None:
    """Like the firmware: stopping disables the motor, which loses the calibration."""
    STATE["engine"] = "idle"
    if HOMING["status"] in ("homed", "homing"):
        HOMING["status"] = "not_homed"


def update_homing() -> None:
    if HOMING["status"] == "homing" and time.monotonic() >= HOMING["until"]:
        HOMING.update(status="homed", count=HOMING["count"] + 1, ms=int(HOMING_SECONDS * 1000))
        if STATE["engine"] == "homing":
            STATE["engine"] = "playing"


def status(session: dict) -> dict:
    engine = STATE["engine"]
    motor = {"playing": "moving", "paused": "paused", "homing": "enabled"}.get(engine, "disabled")
    if engine == "idle" and HOMING["status"] == "homed":
        motor = "ready"
    return {"type": "status", "motor": motor, "homing": HOMING["status"],
            "homingCount": HOMING["count"], "homingMs": HOMING["ms"], "fault": None,
            "torque": 1.0, "uptime": int(time.monotonic() - START), "clients": CLIENTS,
            "control": "free" if CONTROLLER is None else "you" if CONTROLLER == session["id"] else "other"}


def stop_control(session: dict, reason: str) -> None:
    global CONTROLLER
    if CONTROLLER == session["id"]:
        CONTROLLER = None
        stop_machine()
        print(f"controlling client {reason}, stopping")


async def read_frame(reader: asyncio.StreamReader):
    """(opcode, unmasked payload) of the next client frame"""
    head = await reader.readexactly(2)
    length = head[1] & 0x7F
    if length == 126:
        length = int.from_bytes(await reader.readexactly(2), "big")
    elif length == 127:
        length = int.from_bytes(await reader.readexactly(8), "big")
    mask = await reader.readexactly(4)
    payload = bytes(b ^ mask[i % 4] for i, b in enumerate(await reader.readexactly(length)))
    return head[0] & 0x0F, payload


async def handshake(reader, writer):
    """The session's (send, receive) directions, or None if the client lacks the key"""
    server_salt = os.urandom(16)
    writer.write(frame(json.dumps({"type": "handshake", "protocol": PROTOCOL, "cipher": "chacha20-poly1305",
                                   "salt": base64.b64encode(server_salt).decode()}).encode()))
    opcode, payload = await asyncio.wait_for(read_frame(reader), 10)
    try:
        m = json.loads(payload)
        client_salt = base64.b64decode(m["salt"])
        proof = base64.b64decode(m["proof"])
    except (ValueError, KeyError, TypeError):
        return None
    if opcode != 0x1 or m.get("type") != "handshake" or len(client_salt) != 16:
        return None
    if not ossm_secure.hmac.compare_digest(proof, ossm_secure.proof(ACCESS_KEY, server_salt, client_salt)):
        return None
    return ossm_secure.directions(ACCESS_KEY, server_salt, client_salt)


async def stream(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    global PHASE, CLIENTS
    session = {"id": id(writer), "last": time.monotonic()}
    directions = await handshake(reader, writer)
    if directions is None:
        print("client without the access key, closing")
        await asyncio.sleep(1)  # slows down guessing
        writer.write(frame(b'{"type":"handshake","ok":false}'))
        writer.write(frame((4001).to_bytes(2, "big"), opcode=0x8))
        await writer.drain()
        return
    to_client, to_server = directions

    def send(message: dict) -> None:
        # Sealing and writing without an await in between keeps the counter in order
        writer.write(frame(to_client.seal(json.dumps(message).encode()), opcode=0x2))

    hello = {"type": "hello", "protocol": PROTOCOL, "rateHz": RATE_HZ, "minPosition": MIN_POS,
             "maxPosition": MAX_POS, "maxVelocity": MAX_VEL, "maxAcceleration": MAX_ACC,
             "control": True, "patterns": patterns()}
    if not FIXED_CODE:
        hello["codeChange"] = True
    send(hello)
    CLIENTS += 1

    async def read_messages():
        while True:
            opcode, payload = await read_frame(reader)
            if opcode == 0x8:
                return
            if opcode == 0x2:
                text = to_server.open(payload)
                if text is None:
                    raise PermissionError("message did not decrypt")
                for reply in handle_message(text.decode(errors="replace"), session):
                    send(reply)
            elif opcode == 0x1:
                raise PermissionError("plain text after the handshake")

    closer = asyncio.ensure_future(read_messages())
    tick = 0
    last_status = None
    try:
        while not closer.done():
            update_homing()
            if CONTROLLER == session["id"] and time.monotonic() - session["last"] > HEARTBEAT_TIMEOUT:
                stop_control(session, "went quiet")
                send({"type": "control", "state": "lost"})
            if tick % (RATE_HZ // 10) == 0:
                current = status(session)
                key = {k: v for k, v in current.items() if k != "uptime"}
                if key != last_status or tick % RATE_HZ == 0:
                    send(current)
                    last_status = key
            if tick % (RATE_HZ // 4) == 0:
                # Like the firmware: no pattern while the engine is idle
                active = STATE["engine"] in ("playing", "paused", "homing")
                state = {**STATE, "pattern": STATE["pattern"] if active else None}
                tracking = {**TRACKING, "speed": TRACKING["rspeed"], "stall": TRACKING["detect"], **resistance()}
                send({"type": "state", "tracking": tracking, **state})
            if STATE["engine"] == "playing":
                PHASE += 2 * math.pi * (0.2 + 1.2 * STATE["speed"]) / RATE_HZ / max(1, CLIENTS)
            send({**motion(time.monotonic() - START), "torque": 1.0})
            await writer.drain()
            tick += 1
            await asyncio.sleep(1 / RATE_HZ)
        if isinstance(closer.exception(), PermissionError):
            print(f"closing: {closer.exception()}")
            writer.write(frame((4001).to_bytes(2, "big"), opcode=0x8))
        else:
            writer.write(frame((1000).to_bytes(2, "big"), opcode=0x8))
        await writer.drain()
    finally:
        CLIENTS -= 1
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
    global CONTROL_CODE, ACCESS_KEY, FIXED_CODE
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8080)
    parser.add_argument("--code", default="123456", help="control code (default %(default)s)")
    parser.add_argument("--key", help="access key, 43 characters base64url (default: a random one)")
    parser.add_argument("--fixed-code", action="store_true", help="emulate a build with a fixed PIN")
    args = parser.parse_args()
    FIXED_CODE = args.fixed_code
    CONTROL_CODE = args.code
    if args.key:
        ACCESS_KEY = ossm_secure.decode_key(args.key)
    server = await asyncio.start_server(handle, args.host, args.port)
    key = ossm_secure.encode_key(ACCESS_KEY)
    print(f"{len(patterns())} patterns. Stream: ws://localhost:{args.port}/ws")
    print(f"Access key: {key}")
    print(f"Viewer:      http://localhost:{args.port}/#key={key}")
    print(f"With control: http://localhost:{args.port}/#key={key}&code={CONTROL_CODE}")
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
