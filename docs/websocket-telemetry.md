# WebSocket Telemetry

With the optional `websocket` feature the OSSM joins your WiFi network and streams its motion in
real time, so apps (web, mobile, desktop, VR, ...) can show a visualisation that matches what the
machine is doing. It also serves a live viewer in the style of the
[web simulator](https://web-tools.ossm.rs/simulator).

Besides the motion, apps get live readings of the settings and the machine status: motor,
calibration (homing), faults, torque limit and connections.

The connection is **encrypted and authenticated**: only apps that know the machine's access key
can connect, and nobody else on the network can read or change the messages, see
[Security](#security). **Controlling** the machine also needs a six-digit code,
see [Control](#control).

Supported on the ESP32-S3 firmware (`ossm-alt`, `waveshare`, `seeed-xiao`).

## Installing a release image

See the [web flashing and phone setup guide](web-flashing.md) for pre-built images,
USB flashing and Improv via BLE on Android or iPhone.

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

1. the mode saved via the M5 remote or Improv (stored in flash), see below
2. home WiFi, if `OSSM_WIFI_SSID` / `OSSM_WIFI_PASSWORD` were set at build time (setting
   `OSSM_WIFI_SSID` in `.env` also enables the feature)
3. direct

### Improv via BLE and Home Assistant

When no home network is configured, or the saved network cannot be reached for 30 seconds,
the ESP32-S3 enables Bluetooth. While the machine is stationary, select the OSSM in
**Improv via BLE** in Home Assistant or another Improv client and submit the network
credentials. The Improv service only configures Wi-Fi. It does not expose the WebSocket
key, control code or motion commands.

**Improv requires no pairing and transmits the Wi-Fi password without BLE encryption.**
Use a trusted location or the encrypted OSSM service below. A successful Wi-Fi setup
over Bluetooth triggers a restart after at least five seconds, once settings are saved
and the motor is disabled. A normal boot on working home Wi-Fi leaves Bluetooth off to
free memory and reduce radio contention. Reconnect at [ossm.local](http://ossm.local/)
after the restart.

### From The M5 Remote

With the [M5 remote fork](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel#with-ossm-rs-all-patterns-home-wifi-live-viewer-optional)
the remote chooses: tick *WiFi* in its settings and press Save to send the network to the machine,
untick it for direct. The network is set up on the remote (from a phone, or in
`src/wifi_secrets.h`). The remote stays on the same network, so ESP-NOW keeps working on the
router's channel. It also reads the machine's pattern list (so it offers every pattern) and shows
the viewer address with the access key and the control code as a QR code.

| 1. Tick WiFi, Save | 2. Paired, sent | 3. Connected | 4. Viewer QR code |
|---|---|---|---|
| <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/03-direct.png" width="180"> | <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/07-joining.png" width="180"> | <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/08-connected.png" width="180"> | <img src="https://raw.githubusercontent.com/kinkyGameIndustry/OSSM-M5-Remote/home-wifi-channel/image/wifi/11-viewer-qr.png" width="180"> |
| While Bluetooth setup is available | Encrypted before the password is sent | The viewer address | Opens the viewer with control |

See the remote's README for every step.

Both setup methods require Bluetooth to be active and the machine to be stationary.
The setup window lasts two minutes from startup and stays open while there is no working
home Wi-Fi. The encryption requirements below apply to the OSSM BLE service.

Any BLE client can do the same with the OSSM BLE service (`522b443a-4f53-534d-0001-420badbabe69`):

| Characteristic                         | Access                      | Value |
|----------------------------------------|-----------------------------|-------|
| `522b443a-4f53-534d-4000-420badbabe69` | write (encrypted link only) | `[1][mode][ssid length][ssid][password length][password]`, mode 0 = direct (only `[1][0]`), 1 = home WiFi. UTF-8, SSID ≤ 32 and password ≤ 64 bytes |
| `522b443a-4f53-534d-4010-420badbabe69` | read                        | `direct`, `home:connecting`, `home:<ip address>` or `home:unavailable` |
| `522b443a-4f53-534d-4020-420badbabe69` | read (encrypted link only)  | The 6 digit control code, see [Control](#control) |
| `522b443a-4f53-534d-4030-420badbabe69` | read (encrypted link only)  | The WebSocket access key (43 characters), see [Security](#security) |

Writes are rejected with:

- *Insufficient Encryption* until the link is encrypted: pair first (LE Secure Connections,
  "just works"; nothing is bonded)
- *Write Not Permitted* while moving or outside the setup window
- *Value Not Allowed* for an invalid value

The machine applies the new mode and saves it in flash. If home Wi-Fi is unreachable
for 30 seconds at startup or after a connection loss, it reports `home:unavailable`,
switches ESP-NOW to channel 1 and enables Bluetooth. The saved network remains in flash.
The firmware retries it every two minutes while stationary.

On the OSSM Alt Edition the RGB status LED shows these states as short cyan blips over the
machine's color (connecting, unavailable) and a white blip while remotes may change the WiFi;
see [Status LED colors](../README.md#status-led-colors).
Storing pauses the motion controller for a few tens of milliseconds, which is why it never
happens while the machine moves.

A BLE session used only for WiFi setup can disconnect without interrupting motion.
When a controlling BLE, M5 or Live connection is lost, the pattern mode requests a pause.
If the mode does not acknowledge the loss within 100 ms, the supervisor switches to
Idle and disables the motor. In Live, selecting a different pattern while paused
leaves the machine paused until you press **Start**.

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
  The M5 remote must be on the same channel, which the M5 remote fork takes care of. Bluetooth availability depends on the Wi-Fi state described above.
  - **Several remotes** can be paired at once: heartbeats and the Start/Stop acks go to every
    paired remote, so each one shows the machine and whether it runs. Any of them controls it.
  - **After the machine restarts**, a remote that was paired before is taken back as soon as
    its next packet arrives (it sends to the machine's address, not by broadcast), so it gets
    heartbeats and acks again without pressing *Connect*. The remote then sends its pattern and
    settings again.
  - **Firmware marker:** the machine's heartbeat carries command 30 (`PatternEngine`), which
    the original protocol (OSSM-Stroke) does not have. The remote (2.3.0 and later) uses it to
    switch to ossm-rs behaviour (the machine's pattern list by index, the fourth knob named per
    pattern) and keeps the OSSM-Stroke behaviour otherwise. Older remotes ignore it.
  - Only packets addressed to the machine (`target` 1) are acted on; the ESP-NOW protocol and
    its tests are in `ossm/crates/ossm-m5-remote` (`cargo test -p ossm-m5-remote`).
  - The M5 remote firmware for this fork has not been tested on hardware yet.
- Up to 3 WebSocket clients at the same time (`MAX_CLIENTS` in `ossm/crates/web-telemetry`).
  The server has 2 more connections, so the viewer still loads while they are connected.
- The board serves Live as one gzip-compressed HTML file with an `ETag`. Preview,
  the expanded chart and Debug load the trajectory simulator on first use.
- Only clients with the access key can connect. Controlling also needs the control code.

## Security

Everything on the WebSocket is protected:

| Threat | Protection |
|---|---|
| Someone else on the network connects | Needs the **access key** (32 random bytes). Without it the machine closes the connection (code `4001`) after a 1 s delay |
| Someone reads the traffic (e.g. a shared network) | Every message is **encrypted** (ChaCha20-Poly1305). The key itself is never sent |
| Someone changes or injects messages | Every message is **authenticated**; one that does not decrypt ends the connection |
| Recorded traffic is replayed | Fresh random salts per connection, and a message counter per direction |
| A viewer or app takes over the machine | Needs the **control code** as well, one controller at a time, pauses when it goes quiet, see [Control](#control) |

### The Access Key

The machine makes a random key at its first start and stores it in flash, so it stays the same
across restarts. To get it:

- **[Pairing helper](web-flashing.md#pair-after-flashing)** reads the credentials over
  USB or the paired OSSM Bluetooth service. It adds `&setup=1` to the viewer link
  to offer a PIN change after successful authentication.
- **M5 remote**: its viewer QR code is a link with the key and the control code,
  `http://192.168.1.42/#key=<key>&code=042137`. The HTTP request omits the part after `#`.
- **Serial log** at every start: `WebSocket access key: kq3V8xZ0pL2m…` (whoever can read it has
  the machine at hand anyway).
- **BLE**: characteristic `…4030`, readable over an encrypted (paired) link only.
- **Your own**: build with `OSSM_WS_KEY=<43 characters base64url>` (e.g. in `.env`), handy for
  developing apps. Make one with `python3 -c "import os,base64;print(base64.urlsafe_b64encode(os.urandom(32)).rstrip(b'=').decode())"`.

The viewer remembers the key after a successful encrypted handshake and removes the
fragment from the address bar. The pairing helper leaves PIN storage off by default.
Direct M5 links with a PIN retain automatic sign-in. **Settings → Forget pairing**
clears both credentials in this browser without changing the machine. To rotate the
key, erase the flash (`espflash
erase-flash`) and flash again, or build with another `OSSM_WS_KEY`.

### Handshake

After the WebSocket upgrade:

1. The machine sends, as text:
   `{"type":"handshake","protocol":2,"cipher":"chacha20-poly1305","salt":"<16 random bytes, base64>"}`
2. The client answers, as text, with its own 16 random bytes and a proof that it knows the key:
   `{"type":"handshake","salt":"<base64>","proof":"<base64>"}` where
   `proof = HMAC-SHA256(key, "ossm-ws-v2 client" || server salt || client salt)`.
   A wrong proof is answered with `{"type":"handshake","ok":false}` and close code `4001`.
3. Both derive the session keys:
   `HKDF-SHA256(ikm = key, salt = server salt || client salt, info = "ossm-ws-v2 keys", 64 bytes)`.
   Bytes 0–31 encrypt machine → client, bytes 32–63 client → machine.
4. From now on **every message is a binary frame**: the JSON message encrypted with
   ChaCha20-Poly1305 (RFC 8439, no associated data) as `ciphertext || 16 byte tag`. The 12 byte
   nonce is 4 zero bytes followed by a message counter (64 bit little endian), starting at 0 and
   separate for each direction. The first message from the machine is `hello`: if it decrypts,
   the client knows it talks to the machine. Plain text frames are no longer accepted.

Ready-made implementations, all checked against the same test values:

| Language | File | Notes |
|---|---|---|
| JavaScript | [`ossm-secure.js`](../ossm/crates/web-telemetry/assets/ossm-secure.js) (also served at `http://ossm.local/ossm-secure.js`) | No dependencies; works on `http://` pages, where browsers do not offer WebCrypto |
| Python | [`scripts/ossm_secure.py`](../scripts/ossm_secure.py) | Standard library only |
| Rust | [`web-telemetry/src/secure.rs`](../ossm/crates/web-telemetry/src/secure.rs) | `no_std`; RustCrypto |

Other platforms have the parts built in (e.g. CryptoKit on iOS, `javax.crypto` on Android,
`cryptography` in Python, `crypto` in Node.js).

[`scripts/ossm-client.py`](../scripts/ossm-client.py) is a complete example app:

```sh
python3 scripts/ossm-client.py ws://ossm.local/ws --key <access key>
python3 scripts/ossm-client.py ws://ossm.local/ws --key <access key> --code 042137 --play 0
```

```
Connected. Range 10.0-190.0 mm, 100 samples/s, 16 patterns
status: motor disabled, calibration not_homed (0x, last 0 ms), fault None, torque 100%, clients 1, control free
settings: idle pattern None, speed 0.40, depth 0.80, stroke 0.60, sensation 0.00
In control
status: motor enabled, calibration homing (0x, last 0 ms), fault None, torque 100%, clients 1, control you
status: motor moving, calibration homed (1x, last 2000 ms), fault None, torque 100%, clients 1, control you
position  109.5 mm  velocity   227.2 mm/s  target  154.0 mm  (moving)
```

### Limits

- The viewer page itself comes from the machine over plain `http://`: someone who can *change*
  your network traffic could change the page. Apps with their own copy of the client code are not
  affected. On your own home network this is not a practical concern.
- Whoever has the key (or a photo of the QR code) can watch; give the link only to people you
  trust, and make a new key if it leaked. Control additionally needs the code; change it if it
  leaked.
- The key is stored unencrypted in the machine's flash: someone with physical access can read it.

## Live Viewer

Open [ossm.local](http://ossm.local/) or use the IP address on the remote or serial log.
The screenshots show the simulator and an earlier Dutch version of the viewer.

### 1. Live

**Live** shows the machine, stroke range and the last ten seconds of motion. Unlock the
controls to change the pattern or settings. Open **Debug** to inspect the machine status,
peak velocity, acceleration and sample rate. The fourth slider is named after what
Sensation does in the selected pattern, for example **Force** (Torque), **Steps** (Deeper),
**Pause length** (Stop'n'Go). In Simple Stroke it has no effect and appears dimmed.

![Live mode](images/websocket-telemetry/1-live.png)

### 2. Units And Series

Open the settings icon and choose **Percent** or **Millimeters** for depth and stroke.
Expand the motion chart to compare the live and expected trajectories. Select **Position**,
**Velocity** or **Acceleration**.

![Absolute units with velocity](images/websocket-telemetry/2-live-absolute-velocity.png)

### 3. Preview

Pick any pattern and settings to see the expected trajectory, and play it back on the drawing.
Preview runs locally. Any pattern already running on the machine continues.

![Preview of Knot](images/websocket-telemetry/3-preview-knot.png)

Set **Duration** in **Debug** to see how a pattern such as Deeper changes over time.

![Preview of Deeper over 30 s](images/websocket-telemetry/4-preview-deeper.png)

### 4. Dark Mode And Phones

Use the sun or moon icon to switch themes. On phones the motor sits near the right edge to give you more room to drag.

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
including the encryption, a simulated calibration (2 s of homing before the first pattern) and
control with the code `123456`, using only the Python standard library. It prints links with a
random access key; `--key` and `--code` fix them:

```
16 patterns. Stream: ws://localhost:8080/ws
Access key: BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc
Viewer:      http://localhost:8080/#key=BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc
With control: http://localhost:8080/#key=BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc&code=123456
``` Alternatively flash a build with the simulated motor:
`just flash ossm-alt sim`.

## Protocol

Connect to `ws://<ip>/ws` (or `ws://ossm.local/ws`) and do the [handshake](#handshake). After
that every message is JSON, encrypted in a binary frame. The machine sends `hello`, `motion`,
`state` and `status`; messages from the client are described under [Control](#control).

### `hello`

Sent once, right after connecting.

```json
{
  "type": "hello",
  "protocol": 2,
  "rateHz": 100,
  "minPosition": 10.0,
  "maxPosition": 190.0,
  "maxVelocity": 600.0,
  "maxAcceleration": 30000.0,
  "control": true,
  "manual": true,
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
| `manual`          | `true` when the `move` command (manual control) is supported  |
| `acceleration`    | `true` when `set` accepts `acceleration` (manual control's acceleration limit) |
| `maxAcceleration` | mm/s²                                                         |
| `control`         | Whether clients can take control with the control code        |
| `codeChange`      | `true` when the controlling client can change the code (`code` message, 2.2.0 and later) |
| `patterns`        | All patterns. `idx` matches `pattern` in the `state` message  |
| `firmware`        | The running firmware (2.1.0 and later): `version`, `variant` (the board, e.g. `waveshare`), `update` (`true` when it can be updated over WiFi), `capacity` (largest update image in bytes) and `rolledBack` (`true` once, after an update that did not start properly sent the machine back to this firmware). See [Firmware Updates](#firmware-updates) |
| `lastPanic`       | Only after a crash: `message` (with the code location) and `backtrace` (return addresses; decode with `xtensa-esp32s3-elf-addr2line -e` and the firmware ELF) of the panic that restarted the machine |

### `bootlog`

Only when the previous run left a log, i.e. after a restart that was not a power-on (a crash, a hang
the watchdog ended, a flash): its last lines, in parts after `hello`, so the cause of a hang can be
read without a serial port. The first line names the last start-up step each core reached.

```json
{"type":"bootlog","part":0,"text":"[start-up steps reached: core 0 14, core 1 24]\n[00:00:00.494] ..."}
```

A start that crashes or hangs within 20 s makes the next start a safe mode: the motion core is not
started (the motor stays off, the status LED is red), but the network is, so `lastPanic`, `lastReset`
and `bootlog` can be read.

### `motion`

Sent on every motion controller update (100 times per second): the position that was commanded to
the motor in that update. The motor follows it closely.

```json
{"type":"motion","t":12345678,"phase":"moving","position":95.12,"velocity":-312.4,"acceleration":1234,"target":150.00,"torque":1.00}
```

| Field          | Unit  | Description                                                                       |
|----------------|-------|-----------------------------------------------------------------------------------|
| `t`            | µs    | Controller time: monotonic, starts at 0 when the motion controller starts         |
| `phase`        |       | `disabled`, `enabled`, `ready`, `moving`, `stopping` or `paused`                  |
| `position`     | mm    | Commanded position, between `minPosition` and `maxPosition` once homed            |
| `velocity`     | mm/s  | Positive = extending. 0 when not moving                                           |
| `acceleration` | mm/s² | 0 when not moving                                                                 |
| `target`       | mm    | Where the current move is heading                                                 |
| `torque`       | 0..1  | Last applied output limit, zero when disabled |
| `measured` | mm | Optional absolute drive position at the start of the tick, in the same coordinates as `position` |
| `errorMm` | mm | Previous position command minus the measured position |
| `currentA` | A | Drive supply current, only sampled in Torque while paused |
| `recovering` | boolean | The normal trajectory is suspended during catch-up |
| `w`            | µs    | Real time the sample was taken. Steps larger than 10 ms show the loop running late |
| `busy`         | µs    | How long the previous motion controller update took (board I/O and planning); above 10 000 the loop runs late |

Relative position (0..1, like the web simulator): `(position - minPosition) / (maxPosition - minPosition)`.

### `state`

The pattern engine. Sent when it changes, and at least once per second.

```json
{"type":"state","engine":"playing","pattern":0,"depth":0.750,"stroke":0.500,"speed":0.750,"sensation":0.000}
```

| Field       | Description                                                             |
|-------------|-------------------------------------------------------------------------|
| `engine`    | `idle`, `homing`, `ready`, `playing`, `manual` or `paused`                        |
| `pattern`   | Index into `patterns`, `null` when no pattern is selected               |
| `depth`     | 0..1 of the machine range                                               |
| `stroke`    | 0..1 of the machine range, limited to `depth`. Shallowest = depth − stroke |
| `speed`     | 0..1 of `maxVelocity`                                                   |
| `sensation` | -1..1, meaning depends on the pattern                                   |
| `tracking`  | Torque settings and its handling of resistance, see below. Only on boards with position feedback |

`tracking` holds the settings of the `tracking` message (see [Control](#control)) and where Torque
is in handling resistance. A change of the phase or a setting is sent right away:

```json
"tracking":{"output":100,"speed":25,"accel":100,"error":6,"stall":300,"give":12,"hold":1000,"attempts":3,"gspeed":60,"rspeed":25,"rforce":"same","after":"shorter","creep":0,"detect":300,"phase":"retry","attempt":2,"limit":null}
```

| Field | Description |
|---|---|
| `phase` | `push` (following the pattern), `give` (giving way), `hold` or `retry`. See [Resistance](#resistance) |
| `attempt` | Retries started for the current resistance, 0 while pushing |
| `limit` | Turn point of a shortened stroke in mm (same coordinates as `position` in `motion`), `null` without one |
| `speed`, `stall` | Same as `rspeed` and `detect`, for clients made for firmware before 2.2.14 |

### `status`

The machine. Sent when the motor phase, calibration, a fault, the number of clients or control
changes (checked 10 times per second), and at least once per second.

```json
{"type":"status","motor":"moving","homing":"homed","homingCount":1,"homingMs":4210,"fault":null,"torque":1.00,"uptime":754,"clients":2,"control":"other"}
```

| Field         | Description |
|---------------|-------------|
| `motor`       | `disabled` (off), `enabled`, `ready`, `moving`, `stopping` or `paused` |
| `homing`      | Calibration: `not_homed`, `homing`, `homed` or `failed`. Positions are only meaningful while `homed`; switching the motor off (Stop) loses it, the next Play homes again |
| `homingCount` | Successful homing runs since the start |
| `homingMs`    | Duration of the last successful homing run (ms) |
| `minPosition`, `maxPosition` | Only once homing measured the rail (both ends): the usable range in mm, 15 mm from each end. Replaces the range from `hello` |
| `fault`       | `null`, or a fault that needs a restart: `motor_unresponsive`, `motor_power_cycle`, `board_setup`, `tracking`. After a fault at start-up (e.g. the motor's power is off) the machine still joins the WiFi, so the fault can be read here and firmware installed |
| `torque`      | The motor's torque limit, 0..1 |
| `uptime`      | Seconds since the machine started |
| `heapFree`, `heapMin` | Free memory in bytes, now and the lowest since the start (when the platform reports it) |
| `lastReset`   | Why the previous run ended: `reason` (`power on`, `panic`, `watchdog`, `brownout`, `software`, `usb`, `glitch`, `other`), and when known `uptime` (s) and `heapMin` of that run. A panic or a hang restarts the machine |
| `stackUnused`, `stackSize` | Bytes of the motion core's stack never used since the start, and its size |
| `mainStackUnused`, `mainStackSize` | The same for the main stack (core 0) |
| `core1`       | Start-up of the motion core: `stage` (4 = running, 9 = not started: safe mode after a start that crashed or hung), the motion loop's `motion` stage and its `ticks` |
| `clients`     | Connected WebSocket clients (at most 3) |
| `control`     | `free`, `you` (this client controls) or `other` |

Open **Debug** to see the machine status.

![Machine status in the viewer](images/websocket-telemetry/8-status.png)

## Control

After the encrypted handshake, a client can request control with a six-digit code.
The startup log prints `Control code`. Paired clients can read it over the encrypted
OSSM BLE service while Bluetooth is available. The M5 viewer QR code can carry both
credentials in the URL fragment (`#key=<key>&code=<code>`).

From version 2.2.0 the machine makes a random code at its first start and keeps it, like the
access key: restarts and firmware updates do not change it, so you read it once (for example
in the console of the [web flasher](web-flashing.md#read-the-access-key-and-control-code))
and apps remember it. The controlling client can change it with
`{"type":"code","code":"271828"}` (answer `{"type":"code","ok":true}`, or `ok:false` with
`reason` `invalid`, `moving`, `fixed` or `store_failed`); `hello` then has `"codeChange":true`.
A build with `OSSM_CONTROL_CODE` set to exactly six digits uses that fixed code instead, which
cannot be changed. For a private OTA moving away from a fixed PIN, unset
`OSSM_CONTROL_CODE` and supply the previous PIN as `OSSM_INITIAL_CONTROL_CODE` for
that build only. This seeds an empty PIN slot and preserves any stored PIN. Keep
both variables unset for public builds. Never distribute a private image.

![Viewer in control](images/websocket-telemetry/7-control.png)

In **Live**, choose **Unlock controls** and enter the code.
With the machine stopped, use **Settings → Change PIN** to change it. The
browser waits for confirmation from the machine before updating a remembered PIN.
The main button switches between **Start**, **Pause** and **Resume**.
**Stop** is always separate. Pattern and setting
changes apply to the machine. In **Live**, drag the rod tip with a mouse or
finger to send `move` targets. Releasing sends the final position, which the machine
can finish moving to and hold. See [manual control](../README.md#move-the-rod-with-a-mouse-or-finger).

### Rules

- **One client** controls at a time; others get `busy`.
- **Heartbeat**: the controlling client must send a message at least every 2 seconds (e.g.
  `ping` every 500 ms). If it goes quiet, or disconnects, **the machine pauses** (it stops moving
  but stays homed, so `resume` continues) and the client loses control
  (`{"type":"control","state":"lost"}`). The viewer takes control back by itself.
- Every wrong code waits 1 second; after 3 wrong codes the connection is closed.
- Settings are limited to their ranges by the pattern engine, and the motion controller enforces
  the machine's motion limits, as for every remote.
- On boards with an RGB status LED (OSSM Alt Edition), the LED **breathes** in the machine's color
  while a client is in control, so you can see at the machine that an app can move it.

### Messages From The Client

| Message | |
|---|---|
| `{"type":"auth","code":"042137"}` | Take control. Answer: `{"type":"auth","ok":true}`, or `ok:false` with `reason` `code`, `busy` or `disabled` |
| `{"type":"ping"}` | Keeps control (any message does) |
| `{"type":"play","pattern":7}` | Play a pattern (`idx` from `hello`), also to switch patterns |
| `{"type":"pause"}`, `{"type":"resume"}`, `{"type":"stop"}` | |
| `{"type":"move","position":0.42}` | Move to a position (fraction of the range, 0–1) and hold it: manual control. The position is kept within the set depth and stroke (`depth - stroke` to `depth`), the range patterns move in. Stops a pattern; homes first if needed. Uses the current speed (at least 2% of the max velocity). A new position replaces the target of the move in progress right away, so the machine follows a drag smoothly (at most 10 updates per second are passed on). `play` returns to a pattern, `pause` stops following. The state then shows `"engine":"manual"` |
| `{"type":"set","speed":0.5,"depth":0.8,"stroke":0.4,"sensation":-0.2}` | Any of these: speed, depth, stroke 0..1, sensation -1..1 (same as in `state`) |
| `{"type":"tracking","give":12,"hold":1000,"after":"shorter"}` | Torque settings: any of the fields below, applied right away (also while moving) until the machine restarts. A field that is present must be valid, or nothing changes. The reply is `{"type":"tracking","ok":true}` or `ok:false`. The current settings are in `state.tracking`. Older clients may send `speed` for `rspeed` and `stall` for `detect` |
| `{"type":"update","size":1624608,"sha256":"<64 hex digits>"}` | Announce a firmware update image, see [Firmware Updates](#firmware-updates). Answer: `{"type":"update","ok":true,"token":"<32 hex digits>"}`, or `ok:false` with `reason` `motor_on`, `too_large`, `unavailable` or `unconfirmed` |
| `{"type":"code","code":"271828"}` | Change the control code to these 6 digits (kept across restarts). Not while moving. Answer: `{"type":"code","ok":true}` or `ok:false` with `reason` |
| `{"type":"set","acceleration":0.05}` | Acceleration limit of manual control (`move`) as a fraction of `maxAcceleration`, 0.01–1 (default 0.1). STOP still brakes with the full acceleration. Kept until the machine restarts |

Settings of the `tracking` message (defaults = the viewer's "Balanced" profile):

| Field | Range | Default | Meaning |
|---|---|---|---|
| `give` | 0–40 mm | 12 | Distance to give way against the direction of travel. 0 stays where pushed |
| `hold` | 0–5000 ms, steps of 100 | 1000 | How long to hold before a retry |
| `attempts` | 1–6 | 3 | Retries per resistance; 6 keeps trying |
| `gspeed` | 10–120 mm/s | 60 | Speed while giving way |
| `rspeed` | 5–60 mm/s | 25 | Speed of a retry; also of the catch-up after a position error and of the check after turning |
| `rforce` | `softer`, `same`, `build` | `same` | Output of a retry: 70% of Force, Force, or from 50% up to Force (+10% every 400 ms) |
| `after` | `shorter`, `reverse`, `pause` | `shorter` | After the last retry: turn 5 mm before the blocked point from now on, reverse, or pause the pattern |
| `creep` | 0–10 mm | 0 | With `shorter`: move the turn point this much further each stroke until the full stroke is back |
| `detect` | 100–1000 ms | 300 | Time without progress that counts as blocked |
| `output` | 5–100% | 100 | Motor output ceiling of Torque |
| `accel` | 50–300 mm/s² | 100 | Acceleration while giving way, retrying and catching up |
| `error` | 2–10 mm | 6 | Position error that starts the check for resistance |

Without control, commands are answered with `{"type":"error","message":"not in control"}`, except
`move`, which is ignored silently (a client that just lost control may still send many).

```js
import { startSession, decodeKey } from "http://ossm.local/ossm-secure.js";

const key = decodeKey("<access key>");
const ws = new WebSocket("ws://ossm.local/ws");
ws.binaryType = "arraybuffer";
let session;
const send = (m) => ws.send(session.encrypt(JSON.stringify(m)));

ws.onmessage = (ev) => {
  if (typeof ev.data === "string") {          // the handshake
    session = startSession(key, JSON.parse(ev.data));
    ws.send(session.reply);
    return;
  }
  const m = JSON.parse(session.decrypt(ev.data));
  if (m.type === "hello") send({ type: "auth", code: "042137" });
  if (m.type === "status") console.log("calibration:", m.homing, "motor:", m.motor);
  if (m.type === "auth" && m.ok) {
    setInterval(() => send({ type: "ping" }), 500);
    send({ type: "set", speed: 0.3 });
    send({ type: "play", pattern: 0 });
  }
};
```

## Position feedback and recovery

On the RS485 build, the Live viewer shows **When it meets resistance** below the sliders while
Torque is selected, with the profiles Soft, Balanced (default), Firm and Persistent, and
**Advanced** for all the settings of the `tracking` message. Profiles are presets of the viewer: it
sends all their values. The settings apply live, only to the Torque pattern, until the OSSM
restarts. Torque's output uses the lower of the Force slider and the `output` ceiling. Other
patterns, manual control and homing are unaffected: they never read the encoder.

For Torque, Sensation (Force) from −100% to +100% maps to 0–100% motor output.
With effective output fraction `q` after the ceiling, the controller limits
requested speed to `floor(50 × sqrt(q))` percent of machine speed. Normal
acceleration is capped at `0.10 × q` of machine acceleration, with at least
100 ms to ramp up to that cap. The default machine limits give the following
initial tuning values.

| Effective output | Speed ceiling | Acceleration ceiling |
| --- | --- | --- |
| 25% | 25% | 750 mm/s² |
| 40% | 31% | 1,200 mm/s² |
| 50% | 35% | 1,500 mm/s² |
| 75% | 43% | 2,250 mm/s² |
| 100% | 50% | 3,000 mm/s² |

These limits are estimates. Load and friction can still trigger recovery.
When output drops mid-stroke, braking can temporarily use the previous ramp
to slow from the current velocity. Stop and fault handling remain independent.
The state message reports the requested speed. The web slider and Preview
apply the speed ceiling, while Preview uses a simplified acceleration model.

Torque reads the encoder before each position command. The extra supply current
read takes place only while paused, so it cannot periodically delay position
commands. Force at the rod is not measured: resistance is seen as a position error.

### Resistance

When the drive falls behind by `error` mm, the controller suspends the trajectory and follows
the measured position slowly (`rspeed`) with a command lead of at most 1 mm. Repeated
displacement resets the command to the measured position without resetting the progress timer.
If the rod catches up, the pattern continues. Without progress for `detect` ms, it counts as
resistance, and Torque:

1. **Gives way** `give` mm against the direction of travel at `gspeed`, within the machine range.
2. **Holds** that position for `hold` (a push by hand moves the held position along).
3. **Retries** towards the original target at `rspeed` with the `rforce` output, never above
   Force and the `output` ceiling.
4. Blocked again, it repeats 1–3 until `attempts` retries are used. When a retry reaches the
   target, the pattern continues and the count starts again.
5. After the last attempt, `after` decides: `shorter` keeps the pattern but turns 5 mm before
   the blocked point (with `creep`, a little further each stroke, until the full stroke is back;
   blocked again, a new count starts); `reverse` turns around and continues; `pause` pauses the
   pattern like the Pause button, and Resume continues it.

Resistance while retracting is handled the same way, mirrored. The drive's own speed and
acceleration limits follow the phase (they are written when a phase starts, never during it), and
so does the output: Force while giving way and holding, the retry force while retrying (with
`build`, at most six writes per retry). Lowering Force applies at once in every phase; raising it
waits for the next stroke.

After turning (`shorter` or `reverse`), the next half-stroke first checks up to 3 mm of travel
under the recovery limits. If that is blocked too, or giving way is blocked, there is no free
direction: the motor switches off without a fault, and Start works again without a reboot. The
same happens when a catch-up, give-way or retry takes much longer than its distance needs. Pause
(also when the controlling app goes quiet) ends any phase at once and holds where the rod is;
Resume continues the pattern. Stop, Home and leaving Torque during a phase switch the motor off.

Invalid or out-of-range feedback and position discrepancies over 30 mm still
latch a tracking fault. Communication failures report motor_unresponsive.
Check the drive and clear the obstruction before restarting after a fault.

## Firmware Updates

**Using the built-in viewer on v2.2.4 or later**

1. Open **Firmware** to see the running version and board. Select **Check for updates**
   to check the latest GitHub release. The browser needs internet access for this check.
2. Download the matching `-ota.bin` file or use a trusted local copy. Verify it against
   the release's `SHA256SUMS.txt`.
3. Unlock the controls in **Live**, return to **Firmware**, and choose the file.
4. Select **Stop and install OTA update** and confirm. The viewer waits for the motor
   to switch off before uploading. Keep the OSSM powered until it restarts and check
   the version shown in the viewer.

**Updating from earlier OTA-capable versions**

From version 2.1.0 the ESP32-S3 firmware updates itself over WiFi. The
[OSSM Streaming Tools](https://github.com/kinkyGameIndustry/ossmstreamingtools) app does it
from its settings (**OSSM firmware**), with the latest release or a file. The example app
does it from the command line:

```sh
python3 scripts/ossm-client.py ws://ossm.local/ws --key <access key> --code 042137 \
  --update ossm-v2.1.0-waveshare-ota.bin
```

Use the image ending in **`-ota.bin`** (the app alone). The other `.bin` of a release is the
whole flash for USB.

### Getting There Once

Firmware 2.0.0 and older has a single app partition. 2.1.0 needs a new partition table with two
app slots, which only a USB flash can write: flash the 2.1.0 image for your board once, as in the
[web flashing guide](web-flashing.md). That erases the saved WiFi and access key. Every update after
that goes over WiFi and keeps them.

| Partition | Offset | Size | |
|---|---|---|---|
| `nvs` | `0x9000` | 24 KB | WiFi settings and access key (unchanged) |
| `phy_init` | `0xf000` | 4 KB | |
| `otadata` | `0x10000` | 8 KB | Which slot starts (ESP-IDF format) |
| `ota_0` | `0x20000` | 1984 KB | App slot |
| `ota_1` | `0x210000` | 1984 KB | App slot |

This needs 4 MB of flash or more. `just flash` writes the partition table and clears `otadata`,
so the bootloader starts the image just flashed (`ota_0`).

### Protocol

1. The controlling client stops the machine (`stop`) and waits for `"motor":"disabled"` in
   `status`.
2. It announces the image over the encrypted WebSocket:
   `{"type":"update","size":<bytes>,"sha256":"<hex>"}`. The machine answers with a one-time
   token, valid for 60 s.
3. It sends the image: `POST /update?token=<token>` with `Content-Length: <size>` and the
   image as the body (plain HTTP on port 80, `Expect: 100-continue` is supported).
4. The machine writes it to the slot that does not run, checks it, and answers `200`
   `{"ok":true}`. Then it restarts into the new firmware. Errors are answered with
   `{"ok":false,"reason":"..."}`.

The image itself is not encrypted, but the machine only accepts it when its SHA-256 matches
the one announced over the authenticated connection, so only a client with the access key and
the control code can install firmware. It also refuses:

| `reason` | |
|---|---|
| `token` | Unknown, used or expired token |
| `size` | `Content-Length` differs from the announced size |
| `motor_on` | The motor is on (also when it is switched on during the upload) |
| `not_firmware` | Not an ESP app image (e.g. the merged USB image) |
| `wrong_chip` | Not for the ESP32-S3 |
| `wrong_board` | For another board: the app descriptor's project name must match `firmware.variant` |
| `too_old` | Older than 2.1.0, which could not update itself again |
| `unconfirmed` | The running firmware is an update still on trial (see below); try again a minute after the start |
| `checksum` | The SHA-256 does not match |

Writing pauses the motion core for tens of milliseconds per 4 KB, which is why the motor must be
off. An upload takes under a minute (about 40 s for 1.6 MB).

### Going Back

The new firmware starts on trial. It is confirmed once it has run for 20 s and is on the network
(so it can be updated again), while the machine is not moving. A motor fault does not count
against it: that is the hardware, e.g. the motor's power being off. Until then:

- a crash or a watchdog restart within its first 20 s selects the previous firmware again and
  restarts
- a bootloader built with rollback support also goes back after any restart

The previous firmware then reports `"rolledBack":true` in `hello`, once.

### Making Release Images

```sh
scripts/release-images.sh v2.1.0   # dist/v2.1.0/: per board the USB image and the -ota.bin, and SHA256SUMS.txt
```

The version comes from `ossm/firmware/esp32s3/Cargo.toml`, the board name from the binary.
OSSM Streaming Tools looks for `ossm-v<version>-<board>-ota.bin` and `SHA256SUMS.txt` in the
latest release of this fork.

## Smooth Rendering

WiFi delivers messages in bursts. For smooth animation buffer the samples and render slightly in
the past using the timestamps `t`, instead of drawing each message when it arrives:

```js
const DELAY_MS = 80;   // playback delay
let offset = null;     // local clock - device clock
const samples = [];

function onMessage(m) {   // a decrypted message
  if (m.type !== "motion") return;
  const now = performance.now(), dev = m.t / 1000;
  // the smallest observed difference is the least delayed message
  offset = offset === null ? now - dev : Math.min(offset + 0.001, now - dev);
  samples.push({ t: dev, position: m.position });
}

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
