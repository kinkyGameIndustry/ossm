# Install OSSM Firmware v2.2.4 from your browser

Use a desktop Chrome or Edge browser, a USB data cable and the firmware image for your
exact controller board. Keep the OSSM stationary and close any serial monitor or
other flasher before connecting.

| Controller board | Download |
|---|---|
| OSSM Alt Edition (ESP32-S3) | [ossm-v2.2.4-ossm-alt.bin](https://github.com/kinkyGameIndustry/ossm/releases/download/v2.2.4/ossm-v2.2.4-ossm-alt.bin) |
| Waveshare Industrial ESP32-S3-RS485-CAN | [ossm-v2.2.4-waveshare.bin](https://github.com/kinkyGameIndustry/ossm/releases/download/v2.2.4/ossm-v2.2.4-waveshare.bin) |
| Seeed Studio XIAO ESP32-S3 with RS485 breakout | [ossm-v2.2.4-seeed-xiao.bin](https://github.com/kinkyGameIndustry/ossm/releases/download/v2.2.4/ossm-v2.2.4-seeed-xiao.bin) |

These ESP32-S3 images include Wi-Fi, Improv via BLE, the local web interface and the
encrypted WebSocket. The original ESP32 OSSM Reference Board requires a different build.
The [release page](https://github.com/kinkyGameIndustry/ossm/releases/tag/v2.2.4) also
provides SHA-256 checksums.

## Flash over USB

1. Download your board's `.bin` from the table (not the `-ota.bin`, which is for updates over WiFi). The image includes the bootloader,
   partition table and application. Flashing it replaces saved settings, including
   Wi-Fi credentials and the stored WebSocket key. Have your network details ready.
2. Connect your controller over USB and open the
   [Espressif Web Flasher](https://espressif.github.io/esptool-js/index.html).
3. Click **Connect** and choose the serial port for the controller. Check that the log
   identifies an **ESP32-S3**. The chip name is shared by all three supported boards,
   so double-check that the filename matches your board.
4. Choose the downloaded `.bin` in the file row. Enter **`0x0`** in **Flash Address**.
   Use one file row and click **Program**. Wait for the upload to finish before unplugging.
5. Restart the board if it stays in download mode. If no port appears, try another data
   cable or USB port. If the flasher cannot connect, follow your board's BOOT and RESET
   procedure for entering its serial bootloader, then reconnect.

## Updates over WiFi

From v2.1.0 the OSSM installs later releases over WiFi, so this USB flash is needed only once.
On v2.2.4 and later, open **Firmware** in the [live viewer](http://ossm.local/) to
[check for a release and install an OTA file](websocket-telemetry.md#firmware-updates).

To update from v2.1.0 through v2.2.3, use **OSSM firmware** in the settings of
[OSSM Streaming Tools](https://github.com/kinkyGameIndustry/ossmstreamingtools), or the
[command-line example](websocket-telemetry.md#firmware-updates). Both use the release's
`-ota.bin` image for your board and keep your Wi-Fi settings and access key. If an update does
not start properly, the OSSM goes back to the previous firmware by itself.

Coming from v2.0.0 or older: those versions cannot update over WiFi. Flash v2.2.4 over USB
once, as described above. It brings a new partition table with two firmware slots.

## Pair after flashing

With the new viewer build, use **Koppelhulp downloaden** on the pairing screen or
download [ossm-setup.html](../ossm/crates/web-telemetry/assets/ossm-setup.html) from
the source tree using **Download raw file**. Open the saved file in Chrome or Edge.
The helper is separate from the Espressif flasher and works before Wi-Fi is configured.

1. Keep the motor stationary. Pick **Koppelen via Bluetooth** while the OSSM is
   advertising and accept the pairing request. Under **Wifi instellen via Bluetooth**,
   enter your network details if needed. This uses the paired OSSM service.
   Alternatively, close the flasher and any serial console, choose **Uitlezen via USB**,
   select the controller and briefly press RESET when prompted. USB users can set up
   Wi-Fi with [Improv](#set-up-wi-fi-from-a-phone-with-improv-via-ble).
2. The helper reads the device's existing key and six-digit PIN. Expand **Huidige
   pincode tonen** to see it. Once the OSSM has restarted on your network, choose
   **Open OSSM Live** on the same network. Only use this with your own trusted
   `ossm.local`. The private link contains both credentials in the URL fragment.
3. On the new viewer, choose a six-digit PIN and repeat it, or close the dialog
   to keep the current PIN. You can change it later under **Instellingen → Pincode
   wijzigen** while in control and stationary. Update the PIN in your other apps too.
   A firmware build with a fixed PIN does not offer this step.

The helper never sends a motion command. It does request control when you open Live.
Version 2.2.4 accepts a pairing link but lacks the PIN editor. The original manual
procedure below remains available, including when you need to open the viewer by IP.

## Connect after installation

1. Power the OSSM normally. Keep it stationary and configure Wi-Fi using one of the phone methods below or a compatible M5 remote.
2. After successful setup, let the firmware save its settings and restart. Open
   [ossm.local](http://ossm.local/) from the same network. Use the IP address from the
   serial startup log if the local name does not resolve.
3. Enter the WebSocket access key. To operate the OSSM, choose **Live → Bediening ontgrendelen** (unlock controls)
   and enter the six-digit control code. Read both as below, or use a compatible M5 viewer
   QR code. Keep those credentials private.

## Read the access key and control code

The OSSM makes both at its first start and keeps them: restarts and updates over WiFi do
not change them (the code since v2.2.0; older versions made a new one at every start). Read
them once:

1. Connect the controller over USB (the OSSM's own power supply may stay on) and open the
   [Espressif Web Flasher](https://espressif.github.io/esptool-js/index.html).
2. In the **Console** section, choose the serial port and click **Start**, then **Reset**.
3. The startup log shows `WebSocket access key: ...` and `Control code: ...`.

Apps such as OSSM Streaming Tools remember both. OSSM Streaming Tools can also set a code
of your choice.

See the [Wi-Fi and WebSocket guide](websocket-telemetry.md) for provisioning,
credential handling and live control.

## Set up Wi-Fi from a phone with Improv via BLE

Keep the OSSM stationary and start with Bluetooth setup available. A fresh installation
has no saved network. If the OSSM already has working Wi-Fi, Bluetooth can be off.
Improv sends Wi-Fi credentials over an unencrypted BLE link. Use it in a trusted location.

### Android with Chrome

1. Turn on Bluetooth and open the [Improv Wi-Fi page](https://www.improv-wifi.com/) in
   Chrome. Use its **Improv via BLE** section and allow nearby-device access if prompted.
2. Select the OSSM in the Bluetooth chooser. Enter your Wi-Fi network name and password
   and submit them.
3. Wait for setup to succeed and for the OSSM to restart with the motor off. Join the
   same Wi-Fi on your phone, then open [ossm.local](http://ossm.local/).

### iPhone with Home Assistant

The Improv website's Bluetooth setup does not work in iPhone browsers. Use a Home
Assistant installation with working Bluetooth. Its host or a supported Bluetooth
proxy must be in range of the OSSM.

1. Open your Home Assistant instance in the Companion app or Safari and navigate to
   **Settings → Devices & services**.
2. Under **Discovered**, select the OSSM's **Improv via BLE** entry and choose
   **Configure**. Enter the Wi-Fi network name and password when prompted.
3. Wait for setup and the automatic restart. Open [ossm.local](http://ossm.local/)
   on your phone from the same Wi-Fi. Without a Home Assistant installation, use
   Android Chrome, a desktop browser with Web Bluetooth, or the compatible M5 remote.

The Home Assistant method works from Android as well.
[Home Assistant Improv via BLE setup](https://www.home-assistant.io/integrations/improv_ble/)
