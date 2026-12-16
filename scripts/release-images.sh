#!/usr/bin/env bash
# Builds the ESP32-S3 release images of this fork, for every board:
#
#   ossm-<tag>-<board>.bin      the whole flash (bootloader, partition table,
#                               app), for USB / the web flasher at 0x0
#   ossm-<tag>-<board>-ota.bin  the app alone, for updates over WiFi
#   ossm-setup.html             offline USB and Bluetooth pairing helper
#   SHA256SUMS.txt              checksums of all of them
#
# All with WiFi and the WebSocket (`websocket` feature). Local folders such as
# the home folder are replaced in the binaries (scripts/rustc-strip-paths.sh)
# and the build fails if one remains.
#
#   scripts/release-images.sh v2.1.0 [output directory, default dist/v2.1.0]
set -euo pipefail

tag="${1:?usage: scripts/release-images.sh v<version> [output directory]}"
version="${tag#v}"
root="$(cd "$(dirname "$0")/.." && pwd)"
out="${2:-$root/dist/$tag}"
firmware="$root/ossm/firmware/esp32s3"

crate_version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$firmware/Cargo.toml" | head -1)"
if [[ "$crate_version" != "$version" ]]; then
  echo "The esp32s3 crate is version $crate_version, not $version: update ossm/firmware/esp32s3/Cargo.toml" >&2
  exit 1
fi

mkdir -p "$out"
cd "$root"
export RUSTC_WRAPPER="$root/scripts/rustc-strip-paths.sh"
for board in ossm-alt waveshare seeed-xiao; do
  OSSM_WEBSOCKET=1 OSSM_RELEASE_ID="$tag" just build "$board"
  elf="$firmware/target/xtensa-esp32s3-none-elf/release/$board"
  espflash save-image --merge --chip esp32s3 --partition-table "$firmware/partitions.csv" \
    "$elf" "$out/ossm-$tag-$board.bin"
  espflash save-image --chip esp32s3 --partition-table "$firmware/partitions.csv" \
    "$elf" "$out/ossm-$tag-$board-ota.bin"
done

cp ossm/crates/web-telemetry/assets/ossm-setup.html "$out/ossm-setup.html"
scripts/check-no-local-paths.sh "$out"/ossm-"$tag"-*.bin "$out/ossm-setup.html"

cd "$out"
shasum -a 256 ossm-*.bin ossm-setup.html > SHA256SUMS.txt
cat SHA256SUMS.txt
