# WebSocket Telemetry

With the optional `websocket` feature the OSSM joins your WiFi network and streams its motion in
real time, so apps (web, mobile, desktop, VR, ...) can show a visualisation that matches what the
machine is doing. It also serves a live viewer in the style of the
[web simulator](https://web-tools.ossm.rs/simulator).

Watching is open to anyone on your network. **Controlling** the machine from the viewer or an
app needs a code that is new at every start and only readable by a paired remote, see
[Control](#control).

Supported on the ESP32-S3 firmware (`ossm-alt`, `waveshare`, `seeed-xiao`).

## Building

Enable the feature in a `.env` file in the repository root (it is git-ignored and `just` loads it):

```sh
OSSM_WEBSOCKET=1
```

and flash as usual:

```sh
just flash ossm-alt
# ossm-flash: building with WiFi and WebSocket telemetry
```

## Choosing The WiFi

The machine is either in **direct** mode (no WiFi, the M5 remote talks to it on channel 1, like
without this feature) or in **home WiFi** mode. It starts in, in order:

1. the mode a remote sent over Bluetooth (stored in flash), see below
2. home WiFi, if `OSSM_WIFI_SSID` / `OSSM_WIFI_PASSWORD` were set at build time (setting
   `OSSM_WIFI_SSID` in `.env` also enables the feature)
3. direct

### From The M5 Remote

With the [M5 remote fork](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel#with-ossm-rs-all-patterns-home-wifi-live-viewer-optional)
the remote chooses: tick *WiFi* in its settings and press Save to send the network to the machine,
untick it for direct. The network is set up on the remote (from a phone, or in
`src/wifi_secrets.h`). The remote stays on the same network, so ESP-NOW keeps working on the
router's channel. It also reads the machine's pattern list (so it offers every pattern) and shows
the viewer address with the control code as a QR code.

| 1. Tick WiFi, Save | 2. Paired, sent | 3. Connected | 4. Viewer QR code |
|---|---|---|---|
| <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/03-direct.png" width="180"> | <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/07-joining.png" width="180"> | <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/08-connected.png" width="180"> | <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/11-viewer-qr.png" width="180"> |
| Within 2 minutes after the machine was switched on | Encrypted before the password is sent | The viewer address | Opens the viewer with control |

See the remote's README for every step.

Any BLE client can do the same with the OSSM BLE service (`522b443a-4f53-534d-0001-420badbabe69`):

| Characteristic                         | Access                      | Value |
|----------------------------------------|-----------------------------|-------|
| `522b443a-4f53-534d-4000-420badbabe69` | write (encrypted link only) | `[1][mode][ssid length][ssid][password length][password]`, mode 0 = direct (only `[1][0]`), 1 = home WiFi. UTF-8, SSID ≤ 32 and password ≤ 64 bytes |
| `522b443a-4f53-534d-4010-420badbabe69` | read                        | `direct`, `home:connecting`, `home:<ip address>` or `home:unavailable` |
| `522b443a-4f53-534d-4020-420badbabe69` | read (encrypted link only)  | The 6 digit control code, see [Control](#control) |

Writes are rejected with:

- *Insufficient Encryption* until the link is encrypted: pair first (LE Secure Connections,
  "just works"; nothing is bonded)
- *Write Not Permitted* more than 2 minutes after the machine started, or while it is moving:
  restart the machine to change the WiFi again
- *Value Not Allowed* for an invalid value

The machine switches immediately, without restarting, and stores the mode once it stands still.

If the machine can not join the home WiFi within 30 seconds (e.g. the router is off), it works
directly on channel 1 until its next start and reports `home:unavailable`; the stored mode stays
home WiFi. Trying longer would keep the radio hopping between channels, which interrupts ESP-NOW.
Once connected it keeps reconnecting, e.g. while the router restarts.
Storing pauses the motion controller for a few tens of milliseconds, which is why it never
happens while the machine moves.

A BLE session that only changes the WiFi does not stop the machine when it ends. Sessions that
sent commands still do.

### Finding The Machine

In home WiFi mode the viewer is at **http://ossm.local/** (the machine answers mDNS). The log and
the M5 remote also show the IP address, for devices that do not resolve `.local` names:

```
Telemetry viewer: http://192.168.1.42:80/
Telemetry stream: ws://192.168.1.42:80/ws
```

It also sends the DHCP hostname `ossm`, so depending on your router `ossm`, `ossm.lan` or
`ossm.fritz.box` may work as well.

### Notes

- **M5 remote (ESP-NOW):** in home WiFi mode the radio uses the channel of your access point.
  The M5 remote must be on the same channel, which the M5 remote fork takes care of. The BLE
  remote is not affected.
- Up to 3 clients at the same time (`MAX_CLIENTS` in `ossm/crates/web-telemetry`).
- Anyone on the same network can watch. Controlling needs the control code.

## Live Viewer

Open `http://<ip>/` (the address the remote or the log shows). The screenshots below are
taken from `just telemetry-mock`.

### 1. Live

Follows the machine: a drawing of the machine with the stroke range, a chart of the last 10
seconds, the pattern and settings chosen with the remote (editable while in control), and the *expected
trajectory* for those settings.

![Live mode](images/websocket-telemetry/1-live.png)

### 2. Units And Series

*Relative* shows fractions of the machine range like the web simulator, *Absolute* shows mm.
Tick *Velocity* or *Acceleration* to add them to the charts.

![Absolute units with velocity](images/websocket-telemetry/2-live-absolute-velocity.png)

### 3. Preview

Pick any pattern and settings to see the expected trajectory, and play it back on the drawing.
This does **not** change the machine.

![Preview of Knot](images/websocket-telemetry/3-preview-knot.png)

Patterns that change over time show it over the chosen duration, e.g. Deeper:

![Preview of Deeper over 30 s](images/websocket-telemetry/4-preview-deeper.png)

### 4. Dark Mode And Phones

The viewer follows the system theme (◐ switches it) and works on phones.

| Dark | Phone |
|---|---|
| ![Dark mode](images/websocket-telemetry/5-live-dark.png) | <img src="images/websocket-telemetry/6-phone.png" width="260"> |

### Expected Trajectory

The expected trajectory is calculated in the browser by the pattern engine compiled to WebAssembly
(`bindings/trajectory-recorder`, the same code as the web simulator's chart). It is embedded in the
firmware from `ossm/crates/web-telemetry/assets/`. After changing patterns, refresh it with:

```sh
just build-web-telemetry
```

## Developing Without The Machine

```sh
just telemetry-mock        # http://localhost:8080/ and ws://localhost:8080/ws
```

`scripts/telemetry-mock.py` serves the viewer and emulates the stream with a simulated stroke,
including control with the code `123456` (http://localhost:8080/#code=123456; `--code` to change
it), using only the Python standard library. Alternatively flash a build with the simulated motor:
`just flash ossm-alt sim`.

## Protocol

Connect to `ws://<ip>/ws` (or `ws://ossm.local/ws`). All messages are JSON text frames. The
device sends `hello`, `motion` and `state`; messages from the client are described under
[Control](#control).

### `hello`

Sent once, right after connecting.

```json
{
  "type": "hello",
  "protocol": 1,
  "rateHz": 100,
  "minPosition": 10.0,
  "maxPosition": 190.0,
  "maxVelocity": 600.0,
  "maxAcceleration": 30000.0,
  "control": true,
  "patterns": [{ "idx": 0, "name": "Simple Stroke", "description": "Simple in and out. Sensation does nothing." }]
}
```

| Field             | Description                                                   |
|-------------------|---------------------------------------------------------------|
| `protocol`        | Message format version, incremented on breaking changes       |
| `rateHz`          | How many `motion` messages are sent per second                |
| `minPosition`     | Lowest position in mm from home (fully retracted)             |
| `maxPosition`     | Highest position in mm from home (fully extended)             |
| `maxVelocity`     | mm/s                                                          |
| `maxAcceleration` | mm/s²                                                         |
| `control`         | Whether clients can take control with the control code        |
| `patterns`        | All patterns. `idx` matches `pattern` in the `state` message  |

### `motion`

Sent on every motion controller update (100 times per second): the position that was commanded to
the motor in that update. The motor follows it closely.

```json
{"type":"motion","t":12345678,"phase":"moving","position":95.12,"velocity":-312.4,"acceleration":1234,"target":150.00}
```

| Field          | Unit  | Description                                                                       |
|----------------|-------|-----------------------------------------------------------------------------------|
| `t`            | µs    | Controller time: monotonic, starts at 0 when the motion controller starts         |
| `phase`        |       | `disabled`, `enabled`, `ready`, `moving`, `stopping` or `paused`                  |
| `position`     | mm    | Commanded position, between `minPosition` and `maxPosition` once homed            |
| `velocity`     | mm/s  | Positive = extending. 0 when not moving                                           |
| `acceleration` | mm/s² | 0 when not moving                                                                 |
| `target`       | mm    | Where the current move is heading                                                 |

Relative position (0..1, like the web simulator): `(position - minPosition) / (maxPosition - minPosition)`.

### `state`

The pattern engine. Sent when it changes, and at least once per second.

```json
{"type":"state","engine":"playing","pattern":0,"depth":0.750,"stroke":0.500,"speed":0.750,"sensation":0.000}
```

| Field       | Description                                                             |
|-------------|-------------------------------------------------------------------------|
| `engine`    | `idle`, `homing`, `ready`, `playing` or `paused`                        |
| `pattern`   | Index into `patterns`, `null` when no pattern is selected               |
| `depth`     | 0..1 of the machine range                                               |
| `stroke`    | 0..1 of the machine range, limited to `depth`. Shallowest = depth − stroke |
| `speed`     | 0..1 of `maxVelocity`                                                   |
| `sensation` | -1..1, meaning depends on the pattern                                   |

## Control

A client that knows the control code can control the machine. The code is 6 digits, new at
every start, and only readable over an encrypted (paired) BLE link: the M5 remote shows it in its
viewer QR code, as a link like `http://192.168.1.42/#code=042137` that unlocks the viewer.

![Viewer in control](images/websocket-telemetry/7-control.png)

In the viewer, *🔒 Control* asks for the code. While in control, Play/Pause/Stop appear and the
pattern and settings change the machine.

### Rules

- **One client** controls at a time; others get `busy`.
- **Heartbeat**: the controlling client must send a message at least every 2 seconds (e.g.
  `ping` every 500 ms). If it goes quiet, or disconnects, **the machine stops** and the client
  loses control (`{"type":"control","state":"lost"}`).
- Every wrong code waits 1 second; after 3 wrong codes the connection is closed.
- Settings are limited to their ranges by the pattern engine, and the motion controller enforces
  the machine's motion limits, as for every remote.

### Messages From The Client

| Message | |
|---|---|
| `{"type":"auth","code":"042137"}` | Take control. Answer: `{"type":"auth","ok":true}`, or `ok:false` with `reason` `code`, `busy` or `disabled` |
| `{"type":"ping"}` | Keeps control (any message does) |
| `{"type":"play","pattern":7}` | Play a pattern (`idx` from `hello`), also to switch patterns |
| `{"type":"pause"}`, `{"type":"resume"}`, `{"type":"stop"}` | |
| `{"type":"set","speed":0.5,"depth":0.8,"stroke":0.4,"sensation":-0.2}` | Any of these: speed, depth, stroke 0..1, sensation -1..1 (same as in `state`) |

Without control, commands are answered with `{"type":"error","message":"not in control"}`.

```js
const ws = new WebSocket("ws://ossm.local/ws");
ws.onopen = () => ws.send(JSON.stringify({ type: "auth", code: "042137" }));
ws.onmessage = (ev) => {
  const m = JSON.parse(ev.data);
  if (m.type === "auth" && m.ok) {
    setInterval(() => ws.send(JSON.stringify({ type: "ping" })), 500);
    ws.send(JSON.stringify({ type: "set", speed: 0.3 }));
    ws.send(JSON.stringify({ type: "play", pattern: 0 }));
  }
};
```

## Smooth Rendering

WiFi delivers messages in bursts. For smooth animation buffer the samples and render slightly in
the past using the timestamps `t`, instead of drawing each message when it arrives:

```js
const DELAY_MS = 80;   // playback delay
let offset = null;     // local clock - device clock
const samples = [];

ws.onmessage = (ev) => {
  const m = JSON.parse(ev.data);
  if (m.type !== "motion") return;
  const now = performance.now(), dev = m.t / 1000;
  // the smallest observed difference is the least delayed message
  offset = offset === null ? now - dev : Math.min(offset + 0.001, now - dev);
  samples.push({ t: dev, position: m.position });
};

function frame() {
  const t = performance.now() - offset - DELAY_MS;  // device time to show
  // interpolate between the two samples around t and draw
  requestAnimationFrame(frame);
}
```

The viewer (`ossm/crates/web-telemetry/assets/index.html`) is a complete example, including the
expected trajectory with `trajectory_recorder.js`:

```js
import init, { TrajectoryRecorder } from "http://<ip>/trajectory_recorder.js";
await init();
const recorder = new TrajectoryRecorder();
// pattern, depth, stroke, speed, sensation (as in `state`), samples (10 ms each)
const r = recorder.record(0, 0.75, 0.5, 0.75, 0.0, 2000);
// r.position, r.velocity, r.acceleration: Float32Arrays in fractions of the machine range
```
