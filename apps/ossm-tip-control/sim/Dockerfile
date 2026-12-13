# Virtual test environment.
#
#   Stage "wasm": the OSSM firmware core (from the firmware repo) compiled to WebAssembly
#   Stage "pkg":  only the WebAssembly package, for `docker build --output`
#   Stage "app":  Node.js with the tip control app, the virtual OSSM and the fake cam site
#
# Built from the repository root: docker build -f sim/Dockerfile .

ARG FIRMWARE_REPO=https://github.com/kinkyGameIndustry/ossm.git
ARG FIRMWARE_REF=feat/websocket-telemetry

# The firmware source. Replace it with a local checkout to test firmware changes:
#   docker build --build-context firmware=firmware/ossm ...   (npm run sim:build:local)
FROM alpine/git:latest AS firmware-git
ARG FIRMWARE_REPO
ARG FIRMWARE_REF
RUN git clone --depth 1 --branch "$FIRMWARE_REF" "$FIRMWARE_REPO" /ossm
FROM scratch AS firmware
COPY --from=firmware-git /ossm /

FROM rust:1-bookworm AS wasm
# Installed before the firmware is copied in, so firmware changes do not reinstall it
ARG WASM_BINDGEN=0.2.118
RUN rustup target add wasm32-unknown-unknown \
 && cargo install wasm-bindgen-cli --locked --version "$WASM_BINDGEN"
COPY --from=firmware / /src/ossm
RUN rm -rf /src/ossm/bindings/virtual-ossm/target
COPY sim/virtual-ossm/wasm /src/ossm/bindings/virtual-ossm
WORKDIR /src/ossm/bindings/virtual-ossm
# Same dependency versions as the firmware's own web simulator; the
# wasm-bindgen CLI must match the locked wasm-bindgen exactly.
RUN cp ../web-simulator/Cargo.lock . \
 && wanted="$(bash ../../scripts/wasm-bindgen-version.sh)" \
 && { [ "$wanted" = "$WASM_BINDGEN" ] || cargo install wasm-bindgen-cli --locked --version "$wanted"; }
RUN cargo build --release --target wasm32-unknown-unknown \
 && wasm-bindgen --target web --out-dir /pkg target/wasm32-unknown-unknown/release/virtual_ossm.wasm \
 && { git -C /src/ossm log -1 --format='%H %s' 2>/dev/null || echo 'unknown'; } > /pkg/FIRMWARE_COMMIT \
 && { git -C /src/ossm diff --quiet HEAD 2>/dev/null || sed -i 's/$/ (+ local changes)/' /pkg/FIRMWARE_COMMIT; }

FROM scratch AS pkg
COPY --from=wasm /pkg /

FROM node:22-slim AS app
WORKDIR /app
COPY package.json config.example.json ./
COPY src ./src
COPY public ./public
COPY public-remote ./public-remote
COPY sim ./sim
COPY --from=wasm /pkg ./sim/virtual-ossm/pkg
ENV NODE_ENV=production
