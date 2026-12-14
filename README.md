# OSSM-rs

An alternative firmware for OSSM written in rust.

## OSSM Firmware v2.2.0

This fork adds Wi-Fi, a built-in browser interface and an encrypted WebSocket to
OSSM-rs. The release runs on the OSSM Alt Edition, Waveshare ESP32-S3-RS485-CAN and
Seeed XIAO ESP32-S3 with an RS485 breakout. The release source and active firmware
development are on the [firmware branch](https://github.com/kinkyGameIndustry/ossm/tree/feat/websocket-telemetry).

### Install from your browser

Download the `.bin` for your exact board from the
[v2.2.0 release](https://github.com/kinkyGameIndustry/ossm/releases/tag/v2.2.0)
(not the `-ota.bin` files, which are for updates over Wi-Fi).
Connect the controller with a USB data cable and open the
[Espressif Web Flasher](https://espressif.github.io/esptool-js/index.html) in desktop Chrome
or Edge. Click **Connect**, choose the controller's serial port and select the image
at flash address `0x0`. Click **Program** and wait for it to finish. These full images
replace saved Wi-Fi settings and the WebSocket key.

The [installation guide](https://github.com/kinkyGameIndustry/ossm/blob/feat/websocket-telemetry/docs/web-flashing.md)
lists the filenames, USB troubleshooting steps and phone setup instructions.

![Espressif Web Flasher with the Connect button in the Program section](docs/images/websocket-telemetry/espressif-web-flasher.png)

*Espressif Web Flasher before connecting. Click **Connect** under **Program** to select the USB serial port.*

### Updates over Wi-Fi

From v2.1.0 the OSSM installs later releases over Wi-Fi, so the USB flash is needed only
once. Use **Settings → OSSM firmware** in
[OSSM Streaming Tools](https://github.com/kinkyGameIndustry/ossmstreamingtools), or
`scripts/ossm-client.py --update` on the firmware branch. Updates keep your Wi-Fi settings
and WebSocket key. If an update does not start properly, the OSSM goes back to the previous
firmware by itself.

Coming from v2.0.0 or older: flash v2.2.0 over USB once. It brings a new partition table with
two firmware slots. See
[firmware updates](https://github.com/kinkyGameIndustry/ossm/blob/feat/websocket-telemetry/docs/websocket-telemetry.md#firmware-updates).

### Wi-Fi and network fallback

Once the OSSM joins your local network, open [ossm.local](http://ossm.local/) from a
device on that network. If the name does not resolve, use the IP address from the
serial log or M5 remote. If the saved network remains unreachable for 30 seconds,
the firmware falls back to direct ESP-NOW on channel 1, enables Bluetooth setup
and retries the saved network every two minutes while stationary.

### Bluetooth Improv and Home Assistant

Improv via BLE sends Wi-Fi credentials to a stationary OSSM while Bluetooth setup
is available. On **Android**, open [Improv Wi-Fi](https://www.improv-wifi.com/) in
Chrome, choose **Improv via BLE**, select the OSSM and enter your network details.
On **iPhone**, open Home Assistant in the Companion app or Safari and find the
discovered **Improv via BLE** device under **Settings → Devices & services**.
Home Assistant's Bluetooth host or proxy needs to be within range of the OSSM.
The Improv website's Bluetooth setup is unavailable in iPhone browsers.

Improv transmits Wi-Fi credentials without BLE encryption. Use it in a trusted
location or use the encrypted M5 provisioning method below. After successful
Bluetooth setup, the OSSM saves the network and restarts once the motor is off.
Booting with a working network leaves Bluetooth off to free memory and reduce
radio contention. Open the viewer once the OSSM rejoins Wi-Fi.

### Built-in web interface

Enter the access key when prompted or scan the private M5 viewer QR code. **Live**
shows the rod's position, recent motion, the expected pattern and machine status,
including homing and faults. **Preview** simulates patterns in the browser.

To move the machine, choose **Live → Control** and enter the six-digit control
code. **Play**, **Pause** and **Stop** appear once the page shows **In control**.
Pause preserves calibration. Stop disables the motor, so the next start homes
again. The startup log prints the key and control code. From v2.2.0 the OSSM makes its
control code once and keeps it across restarts and updates; the app in control can change
it, for example under **Settings → Control code** in
[OSSM Streaming Tools](https://github.com/kinkyGameIndustry/ossmstreamingtools). Read both
once in the serial log right after flashing, see the
[installation guide](https://github.com/kinkyGameIndustry/ossm/blob/feat/websocket-telemetry/docs/web-flashing.md).
Keep both credentials private.

![OSSM Live viewer with the rod, motion charts and Play, Pause and Stop controls](docs/images/websocket-telemetry/7-control.png)

*The OSSM Live viewer after taking control. Play, Pause and Stop appear below the rod.*

### Live mouse and touch movement

While **In control**, grab the tip of the rod in the drawing and drag it
horizontally with a mouse or finger. **This moves the physical machine.** The
firmware updates the target during motion and keeps travel within the selected
depth and stroke. At 70% depth and 30% stroke, the allowed range is 40–70%.
Releasing sends the final target, which the rod can finish moving to and hold.
The first move after power-up or Stop can start homing. Use **Pause** to interrupt
movement or **Play** to return to a pattern.

### Encrypted WebSocket and live telemetry

Apps connect to `ws://ossm.local/ws` and authenticate with the access key before
receiving encrypted motion samples at 100 Hz, pattern settings and machine status.
To send commands such as `play`, `pause`, `stop` or `move`, also authenticate with
the six-digit code. One client at a time holds control. If it disconnects or goes
silent for two seconds, the firmware pauses motion and releases control.

See the [protocol guide and client examples](https://github.com/kinkyGameIndustry/ossm/blob/feat/websocket-telemetry/docs/websocket-telemetry.md).

### M5 remote and status LED

The [compatible M5 remote](https://github.com/kinkyGameIndustry/OSSM-M5-Remote/tree/home-wifi-channel)
can provision Wi-Fi over encrypted BLE, open the viewer from a QR code and read the
machine's pattern list. For Wi-Fi setup, configure the network on the remote, select
**WiFi** and press **Save** while Bluetooth setup is available on the stationary OSSM.
The remote uses the router's channel for ESP-NOW when both devices are on Wi-Fi.

On the OSSM Alt Edition, cyan LED signals show Wi-Fi joining or unavailable,
white blips show when setup is available and a breathing LED indicates app control.
The [firmware LED guide](https://github.com/kinkyGameIndustry/ossm/blob/feat/websocket-telemetry/README.md#status-led-colors)
explains the signals.

### Optional Tip Control companion app

Tip Control runs on a separate computer. It connects through the firmware's
WebSocket to map streaming tips to patterns, show an OBS overlay and grant
temporary viewer control within performer-defined limits.
[Tip Control setup guide](https://github.com/kinkyGameIndustry/ossm/blob/feat/websocket-telemetry/apps/ossm-tip-control/README.md)

## Quick Links

- [Why](#why)
- [Supported hardware](#supported-hardware)
- [Installing firmware](#installing-firmware)
- [Status LED colors](#status-led-colors)
- [Safety and disclaimers](#safety-and-disclaimers)
- [Features](#features)
  - [Under the hood](#under-the-hood)
- [Anatomy](#anatomy)
- [Contributing](#contributing)
- [Shoulders of giants](#shoulders-of-giants)

## Why

While the original OSSM firmware does the job, rebuilding in Rust gives us a stronger foundation to grow from:

- **Safety** - Rust's type system and ownership model catch entire classes of bugs at compile time. For a project like this, that matters.
- **Modularity** - The codebase is split into small, focused crates (core library, motor drivers, board support, features) that can be developed and tested independently.
- **Testability** - Trait-based abstractions mean the motion controller, patterns, and drivers can all be tested without real hardware.
- **Portability** - The core library is `no_std` and platform-agnostic. It can target ESP32, other microcontrollers, or even compile to WebAssembly for simulation and tooling in the browser.
- **Telemetry** - Using RS485 for motor communication lets us read back real-time data like position, current draw, voltage, and temperature. This telemetry opens the door to smarter safety checks — detecting stalls, overcurrent, or overheating before they become a problem.

Together, these make the project easier to understand, safer to modify, and more welcoming to contributions from everyone - whether you're writing a new pattern, adding a motor driver, or building a web-based remote.

## Supported hardware

Boards:

- [OSSM-ALT-Edition](https://github.com/jollydodo/OSSM-ALT-Edition) by [@jollydodo](https://github.com/jollydodo).

  A cheap, compact, powerful s3 board with built in 28v USB-PD.

- [OSSM Reference Board](https://github.com/KinkyMakers/OSSM-hardware) (ESP32, step/dir)
  The original OSSM PCB with step/dir motor control and current-sensing homing.

- [Industrial ESP32-S3-RS485-CAN](https://www.waveshare.com/esp32-s3-rs485-can.htm) by WaveShare

- Seeed Studio's Xiao ESP32-S3

  You'll need:
  - [XIAO ESP32-S3](https://www.seeedstudio.com/XIAO-ESP32S3-p-5627.html) MCU
  - [RS384 Breakout board](https://www.seeedstudio.com/RS485-Breakout-Board-for-XIAO-p-6306.html) for the XIAO ESP32-S3
  - A power supply for the motor

Motors:

- 57AIM series motor (RS485/Modbus or step/dir)

## Installing firmware

For a pre-built release image on a supported ESP32-S3 board, see [Install from your browser](#install-from-your-browser). To build from this branch or target the original ESP32 Reference Board, see [Set up your environment](#set-up-your-environment).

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

On boards with a single-color user LED, such as the Seeed XIAO ESP32S3, the LED stays off during normal operation. It blinks the same codes, and stays on steadily after an error.

## Safety and disclaimers

While every precaution has been taken to make this software as safe as possible, the authors and contributors accept no responsibility or liability for any damage, injury, or harm that may result from the use or misuse of this software. This software is provided "as is", without warranty of any kind, express or implied. Use at your own risk.

## Features

- Smooth, jerk-limited motion profiles for safe predictable operation
- Hardware homing with automatic position reset
- Configurable motion limits (velocity, acceleration, jerk) per machine
- Position clamping to prevent over-travel beyond mechanical bounds
- Pattern engine with live user input (depth, stroke, velocity, sensation)
- 6 built-in patterns: Simple, Deeper, Half'n'Half, Stop'n'Go, Teasing Pounding, and Torque
- Extensible - add custom patterns, motors, or boards by implementing a trait

### Under the hood

- Real-time motion control on a high-priority interrupt executor with fixed time-step updates
- Jerk-limited trajectory planning powered by Ruckig (S-curve acceleration profiles)
- Simple fractional API - positions and velocities expressed as 0.0-1.0, decoupled from machine geometry
- Motion state machine with safe transitions (Disabled → Enabled → Ready → Moving)
- Trait-based hardware abstraction for motors and boards
- Optional motor telemetry (position, speed, current, voltage, temperature)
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
