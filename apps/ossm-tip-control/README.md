# OSSM Tip Control

Tip Control maps tips to OSSM actions, provides an OBS overlay and lets you grant a viewer
temporary control within your limits. The interface uses Dutch labels. This guide includes
those labels where you need to find a setting or button.

## Start the app

Install Node.js 22 or later. Run the command from this app's directory or open the
corresponding macOS launcher.

| Mode | macOS launcher | Command | Configuration |
|---|---|---|---|
| Physical OSSM with live tips | **Start OSSM Live.command** | `npm start` | `config.json` |
| Physical OSSM with simulated tips | **Start echte OSSM.command** | `npm run sim -- --real` | `sim/.runtime/real.json` |
| Simulated machine and tips | Terminal | `npm run sim` | `sim/.runtime/config.json` |

Both macOS launchers can move a physical OSSM. To try the app without hardware, use the
simulated machine and open the [test dashboard](http://127.0.0.1:8091/). This mode
regenerates its configuration at startup. Run one mode at a time because they share
viewer port 4849. Use **STOP** to disable the motor and **Ctrl+C** to exit the app.

## Connect a physical OSSM

1. Install the Wi-Fi firmware and put the OSSM and computer on the same local network.
   See the [firmware flashing and Wi-Fi guide](../../docs/web-flashing.md).
2. Start the selected mode once to create its configuration. Quit before editing that file.
3. Set the following values in the `ossm` object.

| Field | Value |
|---|---|
| `url` | `ws://ossm.local/ws` or the OSSM's local IP address with the same scheme and path |
| `key` | The 43-character access key from the serial startup log or M5 viewer QR link |
| `code` | The current six-digit control code, as a string to preserve leading zeroes |
| `reverseDepth` | Set to `true` if physical depth increases as the firmware position decreases |

4. Restart and open the full **Panel** URL from the terminal. Check that the app is
   connected and has control. Use **Instellen** to apply a new code for this session,
   and save it in the active configuration for future starts.
5. Check **Instellingen → Comfortgrenzen** (Settings → Comfort limits) and clear the
   motion path before confirming **START**. The OSSM can home with an empty queue.

When moving from simulation with a physical OSSM to live streaming, copy the machine
settings from `sim/.runtime/real.json` into `config.json` and review the comfort limits.
The live mode creates `config.json` from [config.example.json](config.example.json).
Set `sources.chaturbate.url` to your Chaturbate Events API URL and set
`sources.chaturbate.enabled` to `true`. Restart and look for `chaturbate: verbonden`
in the terminal. Keep configuration files, QR links, terminal logs and tokens private.

## Configure OBS

1. Open **Instellingen → OBS-overlay → OBS-URL kopiëren** (Copy OBS URL).
2. In OBS, add a **Browser** source. Paste the complete URL including `#token=…`.
   Set the source size to **1920 × 1080**.
3. Check the preview and copy a fresh URL when switching modes.

The default live overlay is `http://127.0.0.1:4747/overlay.html#token=YOUR_TOKEN`.
The simulation uses `http://127.0.0.1:4848/overlay.html#token=sim`.
Optional URL parameters include `&side=right&scale=1.2&menu=1`. The tip menu then appears
on all streams using that OBS source. If OBS runs on another computer, make the app
reachable on your trusted LAN with `server.host=0.0.0.0` and use the app computer's local IP.
This also exposes the performer panel to that network.

## Performer controls and limits

The app starts in **Hold**. **PAUZE** (Space) normally holds calibration and pauses timers.
**STOP** (Esc) disables the motor, so the next start homes again. A connection failure or
machine fault puts the app back in Hold. The firmware pauses on heartbeat loss. **HERVAT**
(Resume) applies the configured speed ramp. **Huidige overslaan** skips an ordinary action
or moves a viewer's remaining time to the back of the queue.

Open **Instellingen** (Settings). Hover over a button for two seconds to see help, or
tap **?** for a pattern preview. **Alles opslaan** saves all categories to the active file.

| Panel category | Settings |
|---|---|
| **Comfortgrenzen** | Speed, depth bounds, stroke, ramp and manual acceleration |
| **Gedrag & wachtrij** | Idle behavior, resuming, remote actions, queue and tips received during pauses |
| **Tipmenu** | Token ranges, patterns, motion, duration and repeat behavior |
| **Tipdoelen** | Token goals and optional rewards |
| **Kijkerslinks** | Approval, patterns, mouse control, limits and expiration |
| **Sites** | Per-site token conversions |
| **OBS-overlay** | Size, position, names, recent tips, stroke bar, tip menu and browser-source URL |

Use the two handles under **Comfortgrenzen** to set the depth range. **Live dieptetest**
moves the machine slowly to the selected minimum or maximum and homes first if necessary.
It pauses when you switch it off or leave the category. Both depth bounds apply to the
deepest point of a stroke. Stroke length determines how far the OSSM retracts. Millimetres
are relative to firmware zero.

## Give a viewer temporary control

A **Controle door tipper** (Viewer control) tip menu item can grant one viewer a timed turn.
With the example menu, a tip of at least 300 tokens buys three minutes.

1. Approve with **Goedkeuren**, or let automatic approval generate the link.
2. Use **Link kopiëren** and send the link privately. The first browser profile that opens
   it claims it. Unopened links expire.
3. The viewer can select an allowed pattern and a speed within the lower of the viewer
   limit and the comfort limit. The speed slider uses the allowed maximum as 100%.
   **Beweging** shows current speed in mm/s. **?** previews the pattern.
4. To offer manual movement, enable **Kijkerslinks → Muisbediening toestaan**. The viewer
   selects **Muisbediening** and drags inside the highlighted range. Firmware with
   `move` follows updated targets and holds the last one. Older firmware uses Simple
   Stroke and pauses when the pointer is released.
5. Use **Afpakken** to revoke control. Pause or Stop suspends the turn. Resume gives
   the same viewer their turn back. If a viewer is absent long enough, the queue advances.

### Share over the internet

Install [cloudflared](https://developers.cloudflare.com/tunnel/downloads/) and check
`cloudflared --version`. In **Kijkerslinks**, choose **Testtunnel starten** and wait for an
address on `trycloudflare.com`. Copy the personal `/c/…` link after approval. The separate
viewer server on port 4849 keeps the performer panel and OBS URLs private. The tunnel
requires no inbound router port. **Tunnel stoppen** revokes approved links.

[Cloudflare Quick Tunnels](https://developers.cloudflare.com/tunnel/get-started/quick-tunnels/)
are temporary. The viewer page polls on these tunnels. A slow or background tab can briefly
pause a turn. In the test dashboard, send a sample viewer-control tip, approve it and
open the newest control link as the viewer.

## Tip configuration

In `tipMenu`, use `min` and `max` for token thresholds, `pattern` for the firmware's
pattern name, `speed`, `depth` and `stroke` in the range 0–1, `sensation` in the range
−1–1 and `seconds` for duration. A `mode` of `queue` adds an action, `replace` changes the
current one and `stack` extends the same running action. Use `goals` for token targets,
`idle` for optional background motion and `sites.<site>.tokenValue` for token conversion.
The simulated Stripchat route demonstrates `POST /api/tip`. Live tips from other sites
require their own integration.

## Test and troubleshoot

| Symptom | Check |
|---|---|
| Test mode connects while live mode cannot | Copy the machine settings to `config.json` and quit the test session |
| The OSSM cannot be reached | Check Wi-Fi and try its IP with `ws://` and `/ws` |
| START is disabled | Release control in other apps, enter the current code and end any active depth test |
| `EADDRINUSE` | Close the other app session, including its viewer server |
| Blank OBS overlay | Copy the current overlay URL again, including its token |
| Viewer link starts with `127.0.0.1` | Start the tunnel first and copy the generated link again |
| Viewer mouse control is unavailable | Check its setting, usable depth range and firmware support for `move` |

The simulator provides the virtual machine on port 8090, fake site and dashboard on 8091
and the app on 4848. The virtual machine starts with code `123456` and issues a new one
after a simulated reboot.

```sh
npm run sim:docker          # Build and run the complete Docker simulation
npm run sim:build           # Build the WebAssembly firmware core with Docker
npm run sim                 # Run the local simulation
npm run sim -- --js         # Use the simple JavaScript model
npm run sim:build:local     # Build from a local firmware/ossm checkout
npm run sim:build:nextgen   # Build from ../ossm-nextgen/ossm-new
npm test                    # Unit tests
npm run sim:test            # End-to-end scenarios
```

Without a WebAssembly build the simulator falls back to the JavaScript model. Check the
test output for skipped firmware scenarios. To test a different firmware ref, pass
`--build-arg FIRMWARE_REF=...` to the [simulator Docker build](sim/Dockerfile).
