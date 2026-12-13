# OSSM-rs

An alternative firmware for the [OSSM](https://github.com/KinkyMakers/OSSM-hardware), written in
Rust: smooth, jerk-limited motion, 15 patterns you can shape while they play, and remotes over
ESP-NOW and Bluetooth.

This is a fork of [ossm-rs/ossm](https://github.com/ossm-rs/ossm). It adds an optional **WiFi
connection**: a live viewer in your browser, an encrypted WebSocket for your own apps, and
home WiFi set up from the [M5 remote](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel).
Everything marked 🆕 is new in this fork; without the WiFi feature the firmware behaves like
upstream.

![The live viewer](docs/images/websocket-telemetry/1-live.png)

**Contents**

- [What it does](#what-it-does)
- [Supported hardware](#supported-hardware)
- [Installing the firmware](#installing-the-firmware)
- [Using the machine](#using-the-machine)
- [🆕 WiFi, live viewer and apps](#-wifi-live-viewer-and-apps)
- [Status LED colors](#status-led-colors)
- [Safety and disclaimers](#safety-and-disclaimers)
- [Why Rust](#why)
- [Anatomy](#anatomy) and [Contributing](#contributing)

## What It Does

| | |
|---|---|
| **Motion** | Jerk-limited S-curve motion (Ruckig): smooth starts, stops and turns, never beyond the machine's limits for speed, acceleration and travel |
| **Homing** | Finds its zero point before the first stroke after it is switched on (and after every Stop) |
| **15 patterns** | From a simple stroke to Knot, Stutter and Humanize, see [Patterns](#patterns). Speed, depth, stroke and sensation change live while a pattern plays |
| **Remotes** | The [M5 remote](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel) over ESP-NOW, and Bluetooth (the OSSM Bluetooth service) |
| **Status LED** | One color per state, blink codes for faults, see [Status LED colors](#status-led-colors) |
| 🆕 **Live viewer** | http://ossm.local/ in your browser: the machine's movement in real time, the expected trajectory of the pattern, its settings and status (calibration, faults, torque), and optionally control |
| 🆕 **Apps** | An encrypted WebSocket with position (100 times per second), settings and status, and control with a code. Examples in JavaScript and Python |
| 🆕 **Home WiFi from the remote** | The M5 remote sends your WiFi to the machine over an encrypted Bluetooth link; no typing passwords into firmware |
| 🆕 **Every pattern on the M5 remote** | The remote reads the pattern list from the machine, and the chosen pattern is exactly the one that plays (older versions mixed up some patterns) |

## Supported Hardware

Boards:

- [OSSM-ALT-Edition](https://github.com/jollydodo/OSSM-ALT-Edition) by [@jollydodo](https://github.com/jollydodo)
  (`ossm-alt`): a cheap, compact, powerful ESP32-S3 board with built-in 28 V USB-PD.
- [OSSM Reference Board](https://github.com/KinkyMakers/OSSM-hardware) (`ossm-reference`, ESP32,
  step/dir): the original OSSM PCB with step/dir motor control and current-sensing homing.
- [Industrial ESP32-S3-RS485-CAN](https://www.waveshare.com/esp32-s3-rs485-can.htm) by WaveShare (`waveshare`).
- Seeed Studio's XIAO ESP32-S3 (`seeed-xiao`). You'll need the
  [XIAO ESP32-S3](https://www.seeedstudio.com/XIAO-ESP32S3-p-5627.html), the
  [RS485 breakout board](https://www.seeedstudio.com/RS485-Breakout-Board-for-XIAO-p-6306.html)
  and a power supply for the motor.

Motors: 57AIM series (RS485/Modbus or step/dir).

🆕 WiFi is available on the ESP32-S3 boards (`ossm-alt`, `waveshare`, `seeed-xiao`).

## Installing The Firmware

There are no pre-built binaries yet: build and flash from source.

1. Set up the tools once, see [Set up your environment](#set-up-your-environment).
2. Connect the board with USB and run, with your board's name:

   ```sh
   just flash ossm-alt        # build, flash and show the log
   ```

   `just build ossm-alt` only builds. `just flash ossm-alt sim` flashes a simulated motor, to
   try things without the machine moving.

3. 🆕 **With WiFi** (optional): create a file `.env` next to the `justfile` before step 2:

   ```sh
   OSSM_WEBSOCKET=1                 # build in WiFi, the viewer and the WebSocket
   # Optional: a fixed network instead of setting it from the M5 remote
   # OSSM_WIFI_SSID=MyNetwork
   # OSSM_WIFI_PASSWORD=secret
   # Optional: your own access key for apps (43 characters, see the docs)
   # OSSM_WS_KEY=...
   ```

   Without a network the machine works directly with its remotes, exactly as without WiFi,
   until you choose home WiFi on the M5 remote.

## Using The Machine

1. Switch the machine on. The LED is dim white while it starts, then blue (idle).
2. Connect a remote, e.g. press *Connect* on the M5 remote.
3. Set speed, depth and stroke, choose a pattern and press start. The first start **homes**
   the machine (LED purple): it moves to find its zero point, then plays (LED green).
4. Stop switches the motor off and sets the speed to 0, so the next start begins slowly. The
   next start homes again.

### Settings

| Setting | Range | Meaning |
|---|---|---|
| Speed | 0–100 % | Of the machine's maximum speed |
| Depth | 0–100 % | How far in the deepest point of each stroke is |
| Stroke | 0–100 % | How long each stroke is. The shallowest point is depth − stroke |
| Sensation | −100–100 % | Changes the pattern, see the table below. 0 is neutral |

### Patterns

| # | Pattern | What it does |
|---|---|---|
| 0 | Simple Stroke | Simple in and out. Sensation does nothing |
| 1 | Deeper | Goes deeper with every stroke. Sensation: number of steps |
| 2 | Half'n'Half | Alternates full and half strokes. Sensation: speed ratio |
| 3 | Hammerjack | Jackhammer, but backwards. Sensation: number of steps |
| 4 | Humanize | Makes each stroke a little different. Sensation: how much |
| 5 | Insist | Pulls out less with every stroke. Sensation: number of steps |
| 6 | Jackhammer | Moves progressively deeper. Sensation: number of steps |
| 7 | Knot | Sensation: the position of the knot transition |
| 8 | Pull | Stutters its way out. Sensation: number of steps |
| 9 | Push | Stutters its way in. Sensation: number of steps |
| 10 | Robo Stroke | Sensation: from smooth to robotic acceleration |
| 11 | Stop'n'Go | Stops after a series of strokes. Sensation: the delay |
| 12 | Stutter | Stutters in and out. Sensation: number of steps and jerk |
| 13 | Teasing Pounding | Alternating strokes. Sensation: speed ratio of in and out |
| 14 | Torque | Like Simple Stroke. Sensation: the torque applied |

Try them without a machine in the [web simulator](https://web-tools.ossm.rs/simulator) or in the
viewer's *Preview* tab.

## 🆕 WiFi, Live Viewer And Apps

Everything below needs a build with `OSSM_WEBSOCKET=1`. The full description, with every
message, is in [docs/websocket-telemetry.md](docs/websocket-telemetry.md).

### Getting The Machine On Your WiFi

ESP-NOW (the M5 remote) only works when both sides use the same radio channel, and on a WiFi
network the machine must use the router's channel. So the machine is either **direct**
(no WiFi, channel 1, the default) or on your **home WiFi** together with the remote.

| Way | How |
|---|---|
| **M5 remote** (recommended) | Set up the network on the remote, tick *WiFi* in its Settings and press Save within 2 minutes after switching the machine on. Step by step with screens in the [remote's README](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel#-home-wifi-and-the-live-viewer) |
| **`.env`** | `OSSM_WIFI_SSID` and `OSSM_WIFI_PASSWORD` at build time |
| **Any Bluetooth app** | The same Bluetooth characteristics the remote uses, see the [docs](docs/websocket-telemetry.md#from-the-m5-remote) |

The machine only accepts a new WiFi choice during the first 2 minutes after switching on, while
it stands still, and only over an encrypted (paired) Bluetooth link. If it can not reach the
network within 30 seconds (router off), it works directly until its next start.

### The Live Viewer

Open **http://ossm.local/** (or the IP address from the log or the remote). The easiest way is
the QR code on the M5 remote: it contains the access key and the control code.

| | |
|---|---|
| **Live** | The machine drawn in real time, a chart of the last 10 seconds, and the expected trajectory for the current settings |
| **Machine status** | Motor, calibration (not calibrated / calibrating / calibrated), faults, torque limit, position, uptime, connected apps |
| **Preview** | Try patterns and settings without changing the machine |
| **🔒 Control** | With the control code: play, pause, stop, choose patterns and change the settings. The machine stops when the page closes or loses the connection |

![Machine status and control](docs/images/websocket-telemetry/8-status.png)

### Security

| | |
|---|---|
| **Access key** | Every viewer and app needs the machine's access key. The machine makes it at its first start and keeps it. Without it the connection is refused |
| **Encryption** | After a handshake that proves the key (the key itself is never sent), every message is encrypted and authenticated (ChaCha20-Poly1305) |
| **Control code** | Controlling also needs a 6-digit code, new at every start. Only one app controls at a time; it must send a sign of life every 2 seconds or the machine stops |
| **Bluetooth** | The WiFi password, the key and the code only travel over an encrypted (paired) link |

Where to find the key: the M5 remote's QR code, the log at every start
(`WebSocket access key: …`), or your own `OSSM_WS_KEY`. Erase the flash to get a new one.

### Building Apps

Connect to `ws://ossm.local/ws`, do the handshake, and you receive:

| Message | When | Contents |
|---|---|---|
| `hello` | Once | Machine range, maximum speed and acceleration, all patterns |
| `motion` | 100 times per second | Position, velocity, acceleration, target, torque |
| `state` | On change, at least every second | Pattern, speed, depth, stroke, sensation, engine state |
| `status` | On change, at least every second | Motor, calibration, faults, torque, uptime, clients, who controls |

and with the control code you can send `play`, `pause`, `resume`, `stop` and `set`.

Ready-made code: [`ossm-secure.js`](ossm/crates/web-telemetry/assets/ossm-secure.js)
(JavaScript, no dependencies), [`scripts/ossm_secure.py`](scripts/ossm_secure.py) (Python) and
[`secure.rs`](ossm/crates/web-telemetry/src/secure.rs) (Rust). A complete example app:

```sh
python3 scripts/ossm-client.py ws://ossm.local/ws --key <access key>
```

No machine at hand? `just telemetry-mock` serves the viewer and a simulated machine on
http://localhost:8080/, with the same protocol and encryption.

## Status LED colors

On boards with a configured RGB status LED, such as the OSSM Alt Edition, the LED shows a steady color:

| Color | Meaning |
| --- | --- |
| Dim white | Booting — initial indication while the machine is starting up. |
| Blue | Idle — stopped and waiting for a command. |
| Purple | Homing |
| Orange | Stopping — decelerating the machine. |
| Green | Ready, moving, or playing a pattern. |
| Yellow | Paused |
| Red | An error has stopped the machine. Restart it to try again. |
| Blinking red (green on WaveShare) | A known problem has stopped the machine. Count the blinks, then restart it. |

Blinking red (green on WaveShare) LED repeats a group of blinks separated by a longer pause:

| Blinks | Meaning |
| --- | --- |
| 1 | The motor did not respond during startup. Check motor power and wiring, then restart. |
| 2 | The motor was configured for this firmware. Power cycle the motor and the board. |
| 3 | The board could not set up its hardware. Check that the firmware matches the board, then restart. |

🆕 With WiFi (the `websocket` feature), the RGB LED also shows the network. The machine's color
always stays the main color: the WiFi and setup hints are short blips that only appear while the
machine stands still (blue, green when ready, yellow), never while it homes, stops or moves, and
never in red. Without WiFi in the build, the LED behaves exactly as above.

| Pattern | Meaning |
| --- | --- |
| One cyan blip every second | Joining the home WiFi. |
| Steady cyan for one second | Just joined the home WiFi; after that only the machine's color shows. |
| Two cyan blips every three seconds | The home WiFi could not be joined within 30 seconds: working directly until the next start. |
| One white blip every two seconds | A remote may send WiFi settings now (the first 2 minutes after switching on, while the machine stands still). WiFi blips take precedence. |
| Slowly breathing (dimming and brightening) | An app or the viewer is in control and can move the machine. Shown in every state, in the state's own color. |

Too bright? Build with `OSSM_LED_BRIGHTNESS` set from 1 to 255 (default 255), e.g. in `.env`:
`OSSM_LED_BRIGHTNESS=40`. It dims every color, including fault red.

On boards with a single-color user LED, such as the Seeed XIAO ESP32S3, the LED stays off during normal operation. It blinks the same codes, and stays on steadily after an error.

## Safety and disclaimers

While every precaution has been taken to make this software as safe as possible, the authors and contributors accept no responsibility or liability for any damage, injury, or harm that may result from the use or misuse of this software. This software is provided "as is", without warranty of any kind, express or implied. Use at your own risk.

## Why

While the original OSSM firmware does the job, rebuilding in Rust gives us a stronger foundation to grow from:

- **Safety** - Rust's type system and ownership model catch entire classes of bugs at compile time. For a project like this, that matters.
- **Modularity** - The codebase is split into small, focused crates (core library, motor drivers, board support, features) that can be developed and tested independently.
- **Testability** - Trait-based abstractions mean the motion controller, patterns, and drivers can all be tested without real hardware.
- **Portability** - The core library is `no_std` and platform-agnostic. It can target ESP32, other microcontrollers, or even compile to WebAssembly for simulation and tooling in the browser.
- **Telemetry** - Using RS485 for motor communication lets us read back real-time data like position, current draw, voltage, and temperature. This telemetry opens the door to smarter safety checks — detecting stalls, overcurrent, or overheating before they become a problem.

Together, these make the project easier to understand, safer to modify, and more welcoming to contributions from everyone - whether you're writing a new pattern, adding a motor driver, or building a web-based remote.


### Under The Hood

- Real-time motion control on a high-priority interrupt executor with fixed time-step updates
- Jerk-limited trajectory planning powered by Ruckig (S-curve acceleration profiles)
- Simple fractional API - positions and velocities expressed as 0.0-1.0, decoupled from machine geometry
- Motion state machine with safe transitions (Disabled → Enabled → Ready → Moving)
- Trait-based hardware abstraction for motors and boards
- Optional motor telemetry (position, speed, current, voltage, temperature)
- 🆕 Optional WiFi: HTTP + WebSocket server with a live viewer, encrypted sessions, mDNS (`ossm.local`) and WiFi provisioning over Bluetooth ([docs](docs/websocket-telemetry.md))
- 🆕 Homing progress (`ossm::homing`) and motion samples for telemetry, published by the motion controller
- Fully async, lock-free architecture built on Embassy channels and signals
- no_std compatible - runs on bare-metal embedded targets like ESP32 and ESP32-S3

## Anatomy

The project is split into several layers, each with a clear responsibility. Here's how they fit together from the top down:

```
┌──────────────────────────────────────────┐
│                Firmware                  │
│   (A platform for each target + modes)   │
├──────────────────────────────────────────┤
│                  Ossm                    │
│    (Runtime: boot order and modes)       │
├───────────────────┬──────────────────────┤
│     Patterns      │     Controller       │
│     (Feature)     │      (Feature)       │
├───────────────────┴──────────────────────┤
│             Motion channels              │
│            (Public Control)              │
├──────────────────────────────────────────┤
│            Motion Controller             │
│      (Trajectory planning + state)       │
├────────────────────┬─────────────────────┤
│       Board        │    Motor Driver     │
│   (Pin/peripheral  │   (Hardware comms,  │
│       setup)       │    e.g. Modbus)     │
└────────────────────┴─────────────────────┘
```

### Ossm (Runtime)

`Ossm` is where firmware starts. A firmware registers the modes the machine can switch between, then hands `Ossm` a `Platform` for its target:

```rust
Ossm::new(Esp32s3::new(spawner, config))
    .mode(OssmMode::Patterns, patterns)
    .start_in(OssmMode::Patterns)
    .run()
    .await
```

`run()` owns the boot order: it sets up the hardware through the platform, starts the motion controller, starts the indicator and remotes, then runs the modes. Each mode is an async function whose arguments are the only capabilities it gets, such as permission to move the motor. An idle mode is always available.

### Motion channels (Public Control)

The motion channels are how features drive the machine. On their own they don't do anything - the `MotionSender` exposes methods like `enable()`, `disable()`, `home()`, `pause()`, `resume()`, `begin_motion()`, `update_motion()`, and `await_motion()` that forward commands over a lock-free channel to the motion controller. It's up to features (like the pattern engine or a controller) to call these methods and drive the machine.

### Motion Controller

The motion controller is the real-time engine that runs on a high-priority interrupt executor. It receives commands from the motion channels, manages a state machine (Disabled → Enabled → Ready → Moving), and uses Ruckig for jerk-limited trajectory planning. Each update cycle it converts the planned trajectory into motor step commands. It also handles mechanical configuration (pulley teeth, belt pitch, travel limits) and motion limits (max velocity, acceleration, jerk).

### Boards

A board crate handles the hardware-specific setup for a particular PCB - initialising UART peripherals, configuring GPIO pins, and providing any wrappers needed by the hardware (such as an RS485 half-duplex driver that toggles a direction-enable pin). The board produces a configured motor instance ready for use by the motion controller.

### Motors

The `Motor` trait defines a hardware-agnostic interface that the motion controller programs against: `enable`, `disable`, `home`, `set_absolute_position`, `set_speed`, etc. Concrete driver crates (e.g. the M57AIM driver) implement this trait using the appropriate protocol - in the case of the 57AIM series, Modbus RTU over UART. Adding support for a new motor means writing a new implementation of the `Motor` trait.

### Firmware

A firmware crate is the final integration point that ties a specific board and motor together into a flashable binary. It implements `Platform` for its target: setting up the board and motor, running the motion controller on a real-time executor, and starting the indicator and radios. Its binaries pick the modes and hand the platform to `Ossm`. Each supported chip gets its own firmware crate.

### Features

Features are optional higher-level capabilities built on top of the core motion control. The pattern engine is the primary feature today - it defines a `Pattern` trait whose implementations describe repeating motion sequences (simple stroking, stop-and-go, teasing/pounding, etc.). Patterns read live user input (depth, stroke, velocity, sensation) and translate it into motion commands via the motion channels. New patterns can be added by implementing the `Pattern` trait. Future features may include user remotes, mobile apps, or video game integrations - all built on top of the same public control layer.

## Contributing

### Set up your environment

#### On a host

1. **Install the tools**, any way you like. The versions that matter are pinned in the repo: `toolchain-versions.json` for the ESP toolchain, espflash, binaryen and the oldest `just` that works, `.nvmrc` for Node, each app's `packageManager` for pnpm, and the bindings' `Cargo.lock` for wasm-bindgen.

   - [Rust](https://rustup.rs/), [just](https://github.com/casey/just) and [jq](https://jqlang.org/download/)
   - For the firmware: the ESP Rust toolchain (`+esp`), installed with [espup](https://github.com/esp-rs/espup), and [espflash](https://github.com/esp-rs/espflash)
   - For the web simulator: [Node.js](https://nodejs.org/), [pnpm](https://pnpm.io/) (e.g. through corepack), the `wasm32-unknown-unknown` target, [wasm-bindgen-cli](https://crates.io/crates/wasm-bindgen-cli) and `wasm-opt` from [binaryen](https://github.com/WebAssembly/binaryen)

   If you use Nix, `nix develop` (or direnv) provides all of these except the ESP toolchain.

2. **Run `just doctor`.** It checks each tool against the pinned version. For anything missing or at the wrong version, it says what it found and suggests a way to install the right one. Re-run it until it passes.

3. Optionally, enable shell completions for `just` so you can tab-complete recipe names:

   ```sh
   # zsh (add to ~/.zshrc)
   eval "$(just --completions zsh)"

   # bash (add to ~/.bashrc)
   eval "$(just --completions bash)"

   # fish (add to ~/.config/fish/config.fish)
   just --completions fish | source
   ```

4. You should now be able to build and flash. The variant is the first argument; supported variants are `ossm-alt` (ESP32-S3, RS485), `waveshare` (ESP32-S3-RS485-CAN), `seeed-xiao` (XIAO ESP32-S3), and `ossm-reference` (ESP32, step/dir).

   ```sh
   just build ossm-alt        # build only
   just flash ossm-alt        # build + flash + monitor
   just flash seeed-xiao sim  # flash a build with the simulated motor
   ```

#### Configuring rust-analyzer

This project targets multiple architectures (ESP32-S3, ESP32, WASM), each with its own Rust target triple and toolchain settings. Since rust-analyzer can only analyze one target at a time, it needs to be told which one to use - otherwise it defaults to your host platform and will report false errors for embedded or WASM code.

The `just focus` command updates the VS Code and Zed rust-analyzer settings to select a firmware workspace and its features:

```sh
just focus esp32s3
just focus esp32
```

The ESP32-S3 focus enables the RS485 motor and WS2812B status-indicator modules used by the
default OSSM Alt build.

After running this, you may need to restart rust-analyzer (or reload your editor) to pick up the new settings. You only need to re-run it when switching to a different target.

The command regenerates editor settings from their templates. Put persistent customizations in the templates.

#### In a dev container

There's also a dev container with every tool `just doctor` checks for, at the pinned versions, built into its image. It's handy for pattern and web simulator work without installing anything on your machine, and it can build firmware too, but it can't reach the board's USB port: flash from the host. See [So You Want to Add a Pattern](docs/so-you-want-to-add-a-pattern.md#option-1-devcontainer) for how to open it.

The container works on your checkout directly, so `target/` and `node_modules` are shared with the host. Building in both works only from a Linux host on the same architecture as the container; otherwise, use one at a time.

## Shoulders of giants

This work would not be possible without the open source community, we thank you. Specifically help from the following made this project possible.

- [@orange_gem](https://github.com/orange-gem/) - Created the original [ossm-rs](https://github.com/orange-gem/ossm-rs) that this project is based on, proving that a Rust implementation of the OSSM firmware was viable.
- [@jollydodo](https://github.com/jollydodo) - Designed the [OSSM Alt Edition](https://github.com/jollydodo/OSSM-ALT-Edition) board that made Rust-based OSSM firmware possible in the first place.
- The R&D team - For pioneering the idea of an open source project like this.
