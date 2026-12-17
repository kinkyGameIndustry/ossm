# OSSM-rs

An alternative firmware for the [OSSM](https://github.com/KinkyMakers/OSSM-hardware), written in
Rust: smooth, jerk-limited motion, 15 patterns you can shape while they play, and remotes over
ESP-NOW and Bluetooth.

## What this firmware adds

This fork of [OSSM-rs](https://github.com/ossm-rs/ossm) adds the `feat/websocket-telemetry` branch. It
lets you **watch and control the machine from a phone or computer**. The ESP32-S3 serves
the interface itself. Once the OSSM is on your Wi-Fi, open [ossm.local](http://ossm.local/)
on the same network. The built-in viewer needs no separate server or cloud account.

| Feature | What you can do |
|---|---|
| [Wi-Fi and Bluetooth setup](#getting-the-machine-on-your-wifi) | Join your home network with Home Assistant's **Improv via BLE**, a compatible M5 remote or build settings. If the network is unavailable, the machine falls back to direct control. |
| [Live web interface](#the-live-viewer) | Compare movement with the expected pattern, check calibration and faults, or try a pattern in **Preview** without moving the machine. |
| [Mouse and touch control](#move-the-rod-with-a-mouse-or-finger) | Drag the rod tip in **Live** to set a position. The firmware updates the target during motion and holds the final position. |
| [Encrypted WebSocket](#building-apps) | Stream motion samples at 100 Hz, read machine status and build a controller using the same commands as the viewer. |
| [M5 remote](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel) | Read the machine's pattern list, select patterns by name and open the viewer from a QR code. Several remotes at once; a paired remote is taken back after the machine restarts ([notes](docs/websocket-telemetry.md#notes)). ⚠️ Not tested on hardware yet. |
| 🆕 [Updates over WiFi](docs/websocket-telemetry.md#firmware-updates) | Open **Firmware** in the viewer to check for releases and install an OTA file. OSSM Streaming Tools and the example script also support Wi-Fi updates. |
| [Status LED](#status-led-colors) | On OSSM Alt, see when Wi-Fi is connecting, setup is available or an app has control. |

> [!WARNING]
> The M5 remote firmware for this fork has not been tested on hardware yet. It builds, but
> pairing, ESP-NOW control, home WiFi and the viewer QR code are unverified on a real remote.

The optional [Tip Control app](apps/ossm-tip-control/README.md) runs on your computer.
It uses the WebSocket for tip actions, an OBS overlay and temporary viewer controls.
The app has its own settings and access links.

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

Download the pre-built image for your ESP32-S3 board from
[OSSM Firmware v2.2.7](https://github.com/kinkyGameIndustry/ossm/releases/tag/v2.2.7).
The [web flashing guide](docs/web-flashing.md) shows how to upload it over USB and
configure Wi-Fi from Android or iPhone.

**Coming from v2.0.0 or older?** Flash v2.2.7 once over USB. It brings a new partition table with
two firmware slots, which only a USB flash can write. After that,
[updates go over WiFi](docs/websocket-telemetry.md#firmware-updates).

### Build and flash from source

1. Set up the tools once, see [Set up your environment](#set-up-your-environment).
2. To enable Wi-Fi, create a local `.env` file next to the `justfile` before building.

   ```sh
   OSSM_WEBSOCKET=1                 # build in WiFi, the viewer and the WebSocket
   # Optional: network credentials instead of Bluetooth setup
   # OSSM_WIFI_SSID=MyNetwork
   # OSSM_WIFI_PASSWORD=secret
   # Optional: your own access key for apps (43 characters, see the docs)
   # OSSM_WS_KEY=...
   ```

   Leave the network credentials out to set up Wi-Fi over Bluetooth. Keep `.env` and any
   firmware images built with private credentials out of public repositories.

3. Connect the board over USB and run the following command with your board name.

   ```sh
   just flash ossm-alt        # build, flash and show the log
   ```

   `just build ossm-alt` only builds. `just flash ossm-alt sim` flashes a simulated motor, to
   try things without the machine moving.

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
| 14 | Torque | Sensation limits output. Speed and acceleration scale with the available output. On RS485 a blocked stroke reverses early. |

Try them without a machine in the [web simulator](https://web-tools.ossm.rs/simulator) or in the
viewer's *Preview* tab.

## 🆕 WiFi, Live Viewer And Apps

Everything below needs a build with `OSSM_WEBSOCKET=1`. The full description, with every
message, is in [docs/websocket-telemetry.md](docs/websocket-telemetry.md).

### Getting The Machine On Your WiFi

Choose one setup method. The firmware remembers the network in flash. Saved settings take
precedence over credentials supplied at build time.

| Method | How to connect |
|---|---|
| **[Pairing helper](docs/web-flashing.md#pair-after-flashing)** | Open the downloaded HTML file in Chrome or Edge. Use Bluetooth to set up Wi-Fi and pair Live, or read the pairing details over USB. |
| **Improv via BLE** | With the machine stationary and Bluetooth available, select the OSSM in Home Assistant's **Improv via BLE** integration or another Improv client. Choose the network and submit its password. |
| **M5 remote** | Configure the network on the [compatible remote](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel), select **WiFi** and press **Save**. The remote uses the router's channel for ESP-NOW. |
| **Build settings** | Set `OSSM_WIFI_SSID` and `OSSM_WIFI_PASSWORD` in `.env` before flashing. |

**Improv sends Wi-Fi credentials over an unencrypted Bluetooth link.** Use it in a trusted
location. The M5 remote's OSSM service uses an encrypted BLE link. Improv configures Wi-Fi
only and grants no motion control.

After successful Bluetooth setup, the firmware waits at least five seconds and restarts
once the settings are saved and the motor is off. This frees Bluetooth memory and reduces
radio contention during live dragging. On a normal boot with working Wi-Fi, the OSSM can
therefore disappear from Bluetooth discovery. Open [ossm.local](http://ossm.local/) instead.

If no network is configured, Bluetooth is available for setup. If the saved network remains
unreachable for 30 seconds, the OSSM enables Bluetooth and switches to direct ESP-NOW on
channel 1. It retries the saved network every two minutes while stationary.

### The Live Viewer

1. On the same network, open [http://ossm.local/](http://ossm.local/). If the name does
   not resolve, use the IP address shown by the remote or serial log.
2. Use **Download pairing helper** to [pair over USB or Bluetooth](docs/web-flashing.md#pair-after-flashing),
   scan the M5 remote's viewer QR code, or paste the private link or key.
   **Live** shows the rod and the last ten seconds of motion. Expand the chart to see the
   expected trajectory. **Preview** simulates a pattern locally. Switching to Preview leaves
   any running motion on the machine active.
3. Choose **Live → Unlock controls** and enter the six-digit
   control code if needed. When stopped, choose **Settings → Change PIN** to set your own PIN.
   Use **Start**, **Pause** or **Resume** and the separate
   **Stop** button. Changes to the four sliders in Live apply to the machine.
4. Open **Debug** for machine status, calibration and telemetry. The **Firmware** button
   shows the installed version and opens [Wi-Fi updates](docs/websocket-telemetry.md#firmware-updates).

**Missing buttons?** Check that the page says **Connected** and **Live** is selected.
A connected viewer can be read-only. If another tab or Tip Control owns the session,
release control there first. See [access and control codes](#security).

### Move the rod with a mouse or finger

**Dragging in Live moves the physical machine.** The first move after power-up or Stop can
start homing. Check the travel path and settings before touching the drawing.

1. With the controls unlocked, set speed, depth and stroke. Grab the **tip of the rod**
   in the drawing and drag horizontally. On a touchscreen, press and slide the tip.
2. The firmware replaces the current target as you drag. Depth sets the deepest point
   and stroke sets how far back you can move. For example, 70% depth and 30% stroke
   give a range of 40–70% of travel.
3. Release to send the final target. The machine can finish moving to it and hold there.
   **Pause** interrupts motion while keeping calibration. **Start** starts the selected
   pattern. **Stop** disables the motor and the next start requires homing.

<img src="docs/images/websocket-telemetry/6-phone.png" alt="Touch controls in Live" width="300">

### Security

| | |
|---|---|
| **Access key** | Every viewer and app needs the machine's access key. The machine makes it at its first start and keeps it. Without it the connection is refused |
| **Encryption** | After a handshake that proves the key (the key itself is never sent), every message is encrypted and authenticated (ChaCha20-Poly1305) |
| **Control code** | Only one WebSocket client can control the machine at a time. If it disconnects or stays silent for two seconds, the firmware pauses motion and releases control. |

The serial startup log prints **WebSocket access key** and **Control code**. A compatible M5
remote can also include both in its viewer QR code. From v2.2.0 both stay the same across
restarts and firmware updates, so you read them once, for example in the
[web flasher's console](docs/web-flashing.md#read-the-access-key-and-control-code). An app in
control can change the code.

Keep the QR code, logs and keys private. The viewer remembers the accepted key. When
entering a PIN you can choose to remember it too. Existing M5 links with a PIN still
enable automatic control on reload. Use **Settings → Forget pairing** to clear
this browser's credentials. Use a trusted local network because the viewer loads over HTTP.
See [security and credential handling](docs/websocket-telemetry.md#security).

### Building Apps

Connect to `ws://ossm.local/ws`, do the handshake, and you receive:

| Message | When | Contents |
|---|---|---|
| `hello` | Once | Machine range, maximum speed and acceleration, all patterns |
| `motion` | 100 times per second | Position, velocity, acceleration, target, torque |
| `state` | On change, at least every second | Pattern, speed, depth, stroke, sensation, engine state |
| `status` | On change, at least every second | Motor, calibration, faults, torque, uptime, clients, who controls |

After authentication, send `play`, `pause`, `resume`, `stop` or `set`. If `hello.manual` is
true, `{"type":"move","position":0.42}` requests 42% of travel within the active range.
See the [command reference](docs/websocket-telemetry.md#messages-from-the-client) for
manual acceleration, heartbeat and authentication details.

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
| 1 | The motor did not respond during startup or operation. Check motor power and wiring, then restart. |
| 2 | The motor was configured for this firmware. Power cycle the motor and the board. |
| 3 | The board could not set up its hardware. Check that the firmware matches the board, then restart. |
| 4 | Torque tracking fault. The controller requested motor shutdown. Check for an obstruction or failed drive communication before restarting. |

🆕 With WiFi (the `websocket` feature), the RGB LED also shows the network. The machine's color
always stays the main color: the WiFi and setup hints are short blips that only appear while the
machine stands still (blue, green when ready, yellow), never while it homes, stops or moves, and
never in red. Without WiFi in the build, the LED behaves exactly as above.

| Pattern | Meaning |
| --- | --- |
| One cyan blip every second | Joining the home WiFi. |
| Steady cyan for one second | Just joined the home WiFi; after that only the machine's color shows. |
| Two cyan blips every three seconds | The home WiFi could not be joined within 30 seconds: direct mode while waiting to retry. |
| One white blip every two seconds | A remote may send WiFi settings now (while stationary during the first two minutes or while home Wi-Fi is unavailable). WiFi blips take precedence. |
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
