//! Minimal HTTP/1.1 + WebSocket (RFC 6455) server.

use core::cell::Cell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicU8, Ordering};

use base64::Engine as _;
use embassy_futures::select::{Either, Either4, select, select4};
use embassy_net::{
    Stack,
    tcp::{self, TcpReader, TcpSocket, TcpWriter},
};
use embassy_sync::{
    blocking_mutex::raw::NoopRawMutex, channel::Channel, pubsub::WaitResult, signal::Signal,
};
use embassy_time::{Duration, Instant, Ticker, Timer};
use heapless::{String, Vec};
use log::{debug, info, warn};
use modes::{ModeKey, OssmMode, PatternAction, Rejected};
use ossm::{MotionObserver, MotionPhase, MotionSampleSubscriber};
use pattern_engine::{
    EnginePhase, PatternEvent, PatternState, PatternUpdate, pattern_list,
};
use sha1::{Digest, Sha1};
use sha2::Sha256;

use crate::WebRemote;
use crate::control::{self, Command};
use crate::secure::{self, Cipher, PROOF_LENGTH, SALT_LENGTH, TAG_LENGTH};
use crate::update;
use crate::{CONNECTIONS, HTTP_PORT, MAX_CLIENTS, MachineInfo, Security, json};

struct Asset {
    path: &'static str,
    content_type: &'static str,
    /// Changes when the file changes, so browsers can keep their copy
    etag: &'static str,
    body: &'static [u8],
    /// `body` compressed with gzip, for browsers (they all accept it)
    gzip: &'static [u8],
}

// Files served over HTTP, made by `build.rs` from `assets/`.
// `trajectory_recorder.*` is the pattern-engine compiled to WebAssembly
// (`bindings/trajectory-recorder`), used by the viewer to draw the expected
// trajectory. Rebuild with `just build-web-telemetry`.
include!(concat!(env!("OUT_DIR"), "/assets.rs"));

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// How often the pattern state is checked for changes
const STATE_CHECK_INTERVAL_MS: u64 = 100;
/// The state is re-sent at least this often, even when unchanged
const STATE_RESEND_INTERVAL_MS: u64 = 1000;

const RX_BUFFER_SIZE: usize = 1024;
// ~300 ms of samples at 100 samples/s, to absorb WiFi power-save hiccups.
// Kept small since every client task holds its buffers in RAM.
const TX_BUFFER_SIZE: usize = 4096;

const OPCODE_CONTINUATION: u8 = 0x0;
const OPCODE_TEXT: u8 = 0x1;
const OPCODE_BINARY: u8 = 0x2;
const OPCODE_CLOSE: u8 = 0x8;
const OPCODE_PING: u8 = 0x9;
const OPCODE_PONG: u8 = 0xA;

/// Max payload of a control frame (RFC 6455 5.5)
const MAX_CONTROL_PAYLOAD: usize = 125;

/// Longest message from a client that is read (encrypted, with its tag)
const MAX_TEXT_PAYLOAD: usize = 256 + TAG_LENGTH;
/// Longest message to a client, except `hello`
const MAX_MESSAGE: usize = 448;
/// Log text per `bootlog` message (escaping can double it)
const BOOT_LOG_PART: usize = 180;
/// A client must finish the handshake within this time
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A connection must send its request within this time. Browsers open
/// connections ahead of time; one that stays idle must not hold a slot long.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

/// Connected WebSocket clients, reported in `status`
static CLIENTS: AtomicU8 = AtomicU8::new(0);

type PongSignal = Signal<NoopRawMutex, Vec<u8, MAX_CONTROL_PAYLOAD>>;
type Reply = String<96>;
type Message = String<MAX_MESSAGE>;
/// Replies to client messages, sent by the writer
type Replies = Channel<NoopRawMutex, Reply, 4>;

/// One WebSocket connection, shared by its reader and writer
struct Session {
    id: usize,
    failures: Cell<u8>,
    /// Whether this connection controls the machine
    controlling: Cell<bool>,
    last_message: Cell<Instant>,
}

#[derive(Debug)]
#[allow(dead_code, reason = "The fields are only read through Debug when logging")]
enum ServerError {
    Tcp(tcp::Error),
    /// The connection was closed by the peer
    Closed,
    /// The client does not know the access key, or sent a message that does
    /// not decrypt
    Unauthorized,
    /// The peer violated the HTTP or WebSocket protocol
    Protocol(&'static str),
}

impl From<tcp::Error> for ServerError {
    fn from(err: tcp::Error) -> Self {
        Self::Tcp(err)
    }
}

/// Logs where apps can connect to
#[embassy_executor::task]
pub async fn status_task(stack: Stack<'static>) {
    loop {
        stack.wait_config_up().await;
        if let Some(config) = stack.config_v4() {
            let ip = config.address.address();
            info!("Telemetry viewer: http://{}:{}/", ip, HTTP_PORT);
            info!("Telemetry stream: ws://{}:{}/ws", ip, HTTP_PORT);
        }
        stack.wait_config_down().await;
        warn!("Network down");
    }
}

/// One instance handles one connection at a time.
#[embassy_executor::task(pool_size = CONNECTIONS)]
pub async fn connection_task(
    id: usize,
    stack: Stack<'static>,
    motion: MotionObserver,
    remote: &'static WebRemote,
    info: MachineInfo,
    security: Security,
) {
    let mut rx_buffer = [0u8; RX_BUFFER_SIZE];
    let mut tx_buffer = [0u8; TX_BUFFER_SIZE];

    stack.wait_config_up().await;

    loop {
        let mut socket = TcpSocket::new(stack, &mut rx_buffer, &mut tx_buffer);
        // Drop clients that stop acknowledging data
        socket.set_timeout(Some(Duration::from_secs(10)));
        socket.set_keep_alive(Some(Duration::from_secs(3)));

        if let Err(err) = socket.accept(HTTP_PORT).await {
            warn!("[web {}] accept error: {:?}", id, err);
            Timer::after(Duration::from_millis(500)).await;
            continue;
        }

        let endpoint = socket.remote_endpoint();
        debug!("[web {}] connection from {:?}", id, endpoint);

        match handle_connection(&mut socket, &motion, remote, &info, id, &security).await {
            Ok(()) | Err(ServerError::Closed) => {}
            Err(err) => info!("[web {}] connection {:?} ended: {:?}", id, endpoint, err),
        }

        socket.close();
        // Give the close a moment to be sent before the socket is reset
        let _ = embassy_time::with_timeout(Duration::from_millis(500), socket.flush()).await;
        socket.abort();
    }
}

async fn handle_connection(
    socket: &mut TcpSocket<'_>,
    motion: &MotionObserver,
    remote: &WebRemote,
    info: &MachineInfo,
    id: usize,
    security: &Security,
) -> Result<(), ServerError> {
    let mut buf = [0u8; RX_BUFFER_SIZE];
    let mut len = 0;

    // Read until the end of the request headers
    let header_end = embassy_time::with_timeout(REQUEST_TIMEOUT, async {
        loop {
            if len == buf.len() {
                write_all_socket(socket, b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await?;
                break Err(ServerError::Protocol("headers too large"));
            }
            let n = socket.read(&mut buf[len..]).await?;
            if n == 0 {
                break Err(ServerError::Closed);
            }
            len += n;
            if let Some(pos) = find(&buf[..len], b"\r\n\r\n") {
                break Ok(pos);
            }
        }
    })
    .await
    .map_err(|_| ServerError::Closed)??;

    let request = core::str::from_utf8(&buf[..header_end])
        .map_err(|_| ServerError::Protocol("request is not utf-8"))?;
    let mut lines = request.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split(' ');
    let method = request_line.next().unwrap_or("");
    let path = request_line.next().unwrap_or("");

    let mut upgrade = false;
    let mut ws_key = None;
    let mut gzip = false;
    let mut cached_etag = None;
    let mut content_length = None;
    let mut expect_continue = false;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let (name, value) = (name.trim(), value.trim());
            if name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket") {
                upgrade = true;
            } else if name.eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(value);
            } else if name.eq_ignore_ascii_case("accept-encoding") {
                gzip = value.split(',').any(|coding| coding.trim().starts_with("gzip"));
            } else if name.eq_ignore_ascii_case("if-none-match") {
                cached_etag = Some(value);
            } else if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse::<u32>().ok();
            } else if name.eq_ignore_ascii_case("expect") {
                expect_continue = value.eq_ignore_ascii_case("100-continue");
            }
        }
    }

    if method == "POST" && path.split('?').next() == Some("/update") {
        // Copied: the request text lives in `buf`, which takes the image
        let token: Option<String<32>> = path
            .split_once('?')
            .and_then(|(_, query)| query.split('&').find_map(|pair| pair.strip_prefix("token=")))
            .and_then(|token| String::try_from(token).ok());
        let body_start = header_end + 4;
        return receive_update(
            socket,
            &mut buf,
            body_start..len,
            token.as_deref(),
            content_length,
            expect_continue,
            motion,
        )
        .await;
    }

    if method != "GET" {
        write_all_socket(socket, b"HTTP/1.1 405 Method Not Allowed\r\nAllow: GET\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await?;
        return Ok(());
    }

    if upgrade {
        let Some(key) = ws_key else {
            write_all_socket(
                socket,
                b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )
            .await?;
            return Err(ServerError::Protocol("missing Sec-WebSocket-Key"));
        };
        let accept = websocket_accept_key(key);

        // Reserve a sample subscription before accepting the upgrade. The
        // other connections stay free for loading the viewer.
        let samples = match CLIENTS.load(Ordering::Relaxed) < MAX_CLIENTS as u8 {
            true => motion.subscribe_samples().ok(),
            false => None,
        };
        let Some(samples) = samples else {
            write_all_socket(socket, b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await?;
            return Err(ServerError::Protocol("no free telemetry subscriber"));
        };

        let mut response: String<160> = String::new();
        let _ = write!(
            response,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            accept.as_str()
        );
        write_all_socket(socket, response.as_bytes()).await?;

        info!("Telemetry client connected ({:?})", socket.remote_endpoint());
        let session = Session {
            id,
            failures: Cell::new(0),
            controlling: Cell::new(false),
            last_message: Cell::new(Instant::now()),
        };
        let result = run_websocket(socket, samples, motion, remote, info, security, &session).await;
        info!("Telemetry client disconnected ({:?})", socket.remote_endpoint());
        return result;
    }

    let path = path.split('?').next().unwrap_or("");
    match ASSETS.iter().find(|asset| asset.path == path) {
        Some(asset) if cached_etag == Some(asset.etag) => {
            // The browser has this version: no need to send it again
            let mut header: String<160> = String::new();
            let _ = write!(
                header,
                "HTTP/1.1 304 Not Modified\r\nETag: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
                asset.etag
            );
            write_all_socket(socket, header.as_bytes()).await?;
        }
        Some(asset) => {
            let (body, encoding) = match gzip {
                true => (asset.gzip, "Content-Encoding: gzip\r\n"),
                false => (asset.body, ""),
            };
            let mut header: String<320> = String::new();
            let _ = write!(
                header,
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}ETag: {}\r\nVary: Accept-Encoding\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
                asset.content_type,
                body.len(),
                encoding,
                asset.etag,
            );
            write_all_socket(socket, header.as_bytes()).await?;
            write_all_socket(socket, body).await?;
        }
        None => {
            write_all_socket(
                socket,
                b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )
            .await?;
        }
    }

    Ok(())
}

/// Size of the parts a firmware image is written in (see [`update::Updater::write`])
const UPDATE_PART: usize = RX_BUFFER_SIZE;
/// The client must keep sending the image: a pause this long ends the update
const UPDATE_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// `POST /update?token=...`: receives a firmware image announced over the
/// WebSocket, see [`update`]. On success restarts into it.
async fn receive_update(
    socket: &mut TcpSocket<'_>,
    buf: &mut [u8; RX_BUFFER_SIZE],
    body: core::ops::Range<usize>,
    token: Option<&str>,
    content_length: Option<u32>,
    expect_continue: bool,
    motion: &MotionObserver,
) -> Result<(), ServerError> {
    let Some(updater) = update::updater() else {
        return update_response(socket, "404 Not Found", "unavailable").await;
    };
    let Some((size, sha256)) = token.and_then(update::redeem) else {
        warn!("Firmware update refused: unknown or expired token");
        return update_response(socket, "403 Forbidden", "token").await;
    };
    if content_length != Some(size) || body.len() > size as usize {
        return update_response(socket, "400 Bad Request", "size").await;
    }
    // From here on the client is known (it has the token): a refusal is
    // answered, then the rest of the image is read and dropped, so the client
    // gets the reason instead of a reset connection
    let unread = size as usize - body.len();
    let motor_off = || motion.state().phase == MotionPhase::Disabled;
    if !motor_off() {
        return refuse_upload(socket, buf, "409 Conflict", "motor_on", unread).await;
    }
    if let Err(reason) = (updater.begin)(size) {
        warn!("Firmware update could not start: {}", reason);
        return refuse_upload(socket, buf, "500 Internal Server Error", reason, unread).await;
    }
    if expect_continue {
        write_all_socket(socket, b"HTTP/1.1 100 Continue\r\n\r\n").await?;
    }
    info!("Receiving a firmware image of {} bytes", size);

    // The part of the body that came with the headers goes first
    let mut filled = body.len();
    buf.copy_within(body, 0);
    let mut hasher = Sha256::new();
    let mut offset = 0u32;
    while offset < size {
        let want = UPDATE_PART.min((size - offset) as usize);
        while filled < want {
            let n = embassy_time::with_timeout(UPDATE_READ_TIMEOUT, socket.read(&mut buf[filled..want]))
                .await
                .map_err(|_| ServerError::Protocol("firmware upload stalled"))??;
            if n == 0 {
                warn!("Firmware upload ended after {} of {} bytes", offset as usize + filled, size);
                return Err(ServerError::Closed);
            }
            filled += n;
        }
        let unread = (size - offset) as usize - want;
        if !motor_off() {
            warn!("Firmware update stopped: the motor was switched on");
            return refuse_upload(socket, buf, "409 Conflict", "motor_on", unread).await;
        }
        hasher.update(&buf[..want]);
        if let Err(reason) = (updater.write)(offset, &buf[..want]) {
            warn!("Firmware update failed at {} bytes: {}", offset, reason);
            return refuse_upload(socket, buf, "422 Unprocessable Content", reason, unread).await;
        }
        offset += want as u32;
        filled = 0;
    }

    if hasher.finalize().as_slice() != sha256 {
        warn!("Firmware update refused: the image does not match its SHA-256");
        return update_response(socket, "400 Bad Request", "checksum").await;
    }
    if let Err(reason) = (updater.activate)() {
        warn!("Firmware update could not be activated: {}", reason);
        return update_response(socket, "500 Internal Server Error", reason).await;
    }
    info!("Firmware update written, restarting into it");
    write_all_socket(
        socket,
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
    )
    .await?;
    let _ = embassy_time::with_timeout(Duration::from_secs(2), socket.flush()).await;
    socket.close();
    Timer::after(Duration::from_millis(500)).await;
    (updater.restart)()
}

/// Answers an update that is being received with `{"ok":false,"reason":...}`,
/// then reads and drops the `unread` rest of the image (while it keeps coming).
async fn refuse_upload(
    socket: &mut TcpSocket<'_>,
    buf: &mut [u8; RX_BUFFER_SIZE],
    status: &str,
    reason: &str,
    mut unread: usize,
) -> Result<(), ServerError> {
    update_response(socket, status, reason).await?;
    while unread > 0 {
        let take = unread.min(buf.len());
        match embassy_time::with_timeout(Duration::from_secs(5), socket.read(&mut buf[..take])).await {
            Ok(Ok(n)) if n > 0 => unread -= n,
            _ => break,
        }
    }
    Ok(())
}

/// Answers an update request with `{"ok":false,"reason":...}`
async fn update_response(socket: &mut TcpSocket<'_>, status: &str, reason: &str) -> Result<(), ServerError> {
    let mut body: String<96> = String::new();
    let _ = write!(body, r#"{{"ok":false,"reason":"{}"}}"#, reason);
    let mut header: String<160> = String::new();
    let _ = write!(
        header,
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        body.len()
    );
    write_all_socket(socket, header.as_bytes()).await?;
    write_all_socket(socket, body.as_bytes()).await?;
    Ok(())
}

/// `base64(sha1(key + GUID))` as described in RFC 6455 4.2.2
fn websocket_accept_key(key: &str) -> String<28> {
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    hasher.update(WS_GUID.as_bytes());
    let digest = hasher.finalize();

    let mut encoded = [0u8; 28];
    let len = base64::engine::general_purpose::STANDARD
        .encode_slice(digest, &mut encoded)
        .expect("SHA-1 digest always fits in 28 base64 characters");

    let mut out = String::new();
    // Base64 output is always ASCII
    let _ = out.push_str(core::str::from_utf8(&encoded[..len]).unwrap_or(""));
    out
}

async fn run_websocket(
    socket: &mut TcpSocket<'_>,
    mut samples: MotionSampleSubscriber,
    motion: &MotionObserver,
    remote: &WebRemote,
    info: &MachineInfo,
    security: &Security,
    session: &Session,
) -> Result<(), ServerError> {
    let pong = PongSignal::new();
    let replies = Replies::new();

    let (mut reader, mut writer) = socket.split();

    let handshake = embassy_time::with_timeout(
        HANDSHAKE_TIMEOUT,
        handshake(&mut reader, &mut writer, security),
    )
    .await;
    let (mut send, mut receive) = match handshake {
        Ok(Ok(ciphers)) => ciphers,
        Ok(Err(ServerError::Unauthorized)) => {
            warn!("Client {} does not know the access key", session.id);
            // Slows down guessing
            Timer::after(Duration::from_secs(1)).await;
            send_frame(&mut writer, OPCODE_TEXT, br#"{"type":"handshake","ok":false}"#).await?;
            send_frame(&mut writer, OPCODE_CLOSE, &CLOSE_UNAUTHORIZED.to_be_bytes()).await?;
            return Err(ServerError::Unauthorized);
        }
        Ok(Err(err)) => return Err(err),
        Err(_) => return Err(ServerError::Protocol("handshake timed out")),
    };

    // The first encrypted message: decrypting it proves the client talks to
    // the machine
    let mut hello = json::hello(info, control::code().is_some()).into_bytes();
    let len = hello.len();
    hello.resize(len + TAG_LENGTH, 0);
    send_sealed(&mut writer, &mut send, &mut hello, len).await?;

    // What the previous run logged last (e.g. one that hung and was restarted
    // by the watchdog), in parts that fit a message
    let previous_log = crate::diagnostics::previous_log();
    if !previous_log.is_empty() {
        let mut buf = [0u8; MAX_MESSAGE + TAG_LENGTH];
        let mut message: Message = String::new();
        let mut rest = previous_log;
        let mut part = 0u32;
        while !rest.is_empty() {
            let mut take = rest.len().min(BOOT_LOG_PART);
            while !rest.is_char_boundary(take) {
                take -= 1;
            }
            message.clear();
            let _ = write!(message, r#"{{"type":"bootlog","part":{},"text":""#, part);
            json::push_escaped(&mut message, &rest[..take]);
            let _ = message.push_str(r#""}"#);
            send_text(&mut writer, &mut send, &mut buf, &message).await?;
            rest = &rest[take..];
            part += 1;
        }
    }

    CLIENTS.fetch_add(1, Ordering::Relaxed);
    // The heartbeat check runs beside reading, not in the writer: a write
    // stuck on a slow network must not delay pausing a quiet controller
    let reading = async {
        match select(
            read_loop(&mut reader, &mut receive, &pong, session, remote, motion, security.random, &replies),
            heartbeat_loop(session, remote, &replies),
        )
        .await
        {
            Either::First(result) => result,
            Either::Second(never) => match never {},
        }
    };
    let result = select(
        reading,
        write_loop(&mut writer, &mut send, &mut samples, motion, remote, &pong, session, &replies),
    )
    .await;
    CLIENTS.fetch_sub(1, Ordering::Relaxed);

    // A controlling client that disconnects pauses the machine: it stops
    // moving but stays homed, so the next controller can resume
    if control::controller() == Some(session.id) {
        warn!("Controlling client disconnected, pausing");
        remote.lost().await;
        control::release(session.id);
        session.controlling.set(false);
    }

    match result {
        // The client sent a close frame: reply with a close frame (RFC 6455 5.5.1)
        Either::First(Ok(())) => {
            send_frame(&mut writer, OPCODE_CLOSE, &1000u16.to_be_bytes()).await?;
            Ok(())
        }
        Either::First(Err(ServerError::Unauthorized)) => {
            warn!("Message from client {} did not decrypt", session.id);
            send_frame(&mut writer, OPCODE_CLOSE, &CLOSE_UNAUTHORIZED.to_be_bytes()).await?;
            Err(ServerError::Unauthorized)
        }
        Either::First(Err(err)) | Either::Second(Err(err)) => Err(err),
        Either::Second(Ok(())) => Ok(()),
    }
}

/// Close code for clients without the access key (application range, RFC 6455 7.4.2)
const CLOSE_UNAUTHORIZED: u16 = 4001;

/// Authenticates the client and agrees on the session keys, see [`secure`].
/// Returns the `(send, receive)` ciphers.
async fn handshake(
    reader: &mut TcpReader<'_>,
    writer: &mut TcpWriter<'_>,
    security: &Security,
) -> Result<(Cipher, Cipher), ServerError> {
    let mut server_salt = [0u8; SALT_LENGTH];
    (security.random)(&mut server_salt);

    let mut message: Message = String::new();
    let _ = write!(
        message,
        r#"{{"type":"handshake","protocol":{},"cipher":"chacha20-poly1305","salt":""#,
        json::PROTOCOL_VERSION
    );
    push_base64(&mut message, &server_salt);
    let _ = message.push_str(r#""}"#);
    send_frame(writer, OPCODE_TEXT, message.as_bytes()).await?;

    let mut payload: Vec<u8, MAX_TEXT_PAYLOAD> = Vec::new();
    let frame = loop {
        let frame = read_frame(reader, &mut payload).await?;
        // Pings may come before the answer
        if frame.opcode == OPCODE_PING || frame.opcode == OPCODE_PONG {
            continue;
        }
        break frame;
    };
    if frame.opcode == OPCODE_CLOSE {
        return Err(ServerError::Closed);
    }
    if frame.opcode != OPCODE_TEXT || !frame.complete {
        return Err(ServerError::Unauthorized);
    }

    let text = core::str::from_utf8(&payload).map_err(|_| ServerError::Unauthorized)?;
    if control::string_field(text, "type") != Some("handshake") {
        return Err(ServerError::Unauthorized);
    }
    let client_salt: [u8; SALT_LENGTH] = decode_base64(control::string_field(text, "salt"))
        .ok_or(ServerError::Unauthorized)?;
    let proof: [u8; PROOF_LENGTH] = decode_base64(control::string_field(text, "proof"))
        .ok_or(ServerError::Unauthorized)?;
    if !secure::verify_proof(&security.key, &server_salt, &client_salt, &proof) {
        return Err(ServerError::Unauthorized);
    }
    Ok(secure::server_ciphers(&security.key, &server_salt, &client_salt))
}

fn push_base64<const N: usize>(out: &mut String<N>, bytes: &[u8]) {
    let mut buf = [0u8; 64];
    if let Ok(len) = base64::engine::general_purpose::STANDARD.encode_slice(bytes, &mut buf) {
        let _ = out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or(""));
    }
}

fn decode_base64<const N: usize>(text: Option<&str>) -> Option<[u8; N]> {
    let mut buf = [0u8; 48];
    let len = base64::engine::general_purpose::STANDARD
        .decode_slice(text?, &mut buf)
        .ok()?;
    buf[..len].try_into().ok()
}

struct Frame {
    opcode: u8,
    /// FIN set and the payload fit in the buffer
    complete: bool,
}

/// Reads one frame and unmasks its payload into `payload`. Payloads longer
/// than [`MAX_TEXT_PAYLOAD`] are skipped (`complete` is false).
async fn read_frame(
    reader: &mut TcpReader<'_>,
    payload: &mut Vec<u8, MAX_TEXT_PAYLOAD>,
) -> Result<Frame, ServerError> {
    payload.clear();
    let mut header = [0u8; 2];
    read_exact(reader, &mut header).await?;

    let fin = header[0] & 0x80 != 0;
    let opcode = header[0] & 0x0F;
    let masked = header[1] & 0x80 != 0;
    let mut payload_len = (header[1] & 0x7F) as u64;

    if payload_len == 126 {
        let mut ext = [0u8; 2];
        read_exact(reader, &mut ext).await?;
        payload_len = u16::from_be_bytes(ext) as u64;
    } else if payload_len == 127 {
        let mut ext = [0u8; 8];
        read_exact(reader, &mut ext).await?;
        payload_len = u64::from_be_bytes(ext);
    }

    if !masked {
        return Err(ServerError::Protocol("client frames must be masked"));
    }
    let is_control = opcode & 0x08 != 0;
    if is_control && payload_len > MAX_CONTROL_PAYLOAD as u64 {
        return Err(ServerError::Protocol("control frame too large"));
    }

    let mut mask = [0u8; 4];
    read_exact(reader, &mut mask).await?;

    // Read (and unmask) the payload in chunks. Longer messages are skipped.
    let keep = payload_len <= MAX_TEXT_PAYLOAD as u64;
    let mut remaining = payload_len;
    let mut index = 0usize;
    let mut chunk = [0u8; 64];
    while remaining > 0 {
        let n = remaining.min(chunk.len() as u64) as usize;
        read_exact(reader, &mut chunk[..n]).await?;
        if keep {
            for byte in &chunk[..n] {
                let _ = payload.push(byte ^ mask[index % 4]);
                index += 1;
            }
        }
        remaining -= n as u64;
    }

    Ok(Frame {
        opcode,
        complete: fin && keep,
    })
}

/// Reads client frames. Returns Ok when the client sends a close frame.
#[allow(clippy::too_many_arguments)]
async fn read_loop(
    reader: &mut TcpReader<'_>,
    receive: &mut Cipher,
    pong: &PongSignal,
    session: &Session,
    remote: &WebRemote,
    motion: &MotionObserver,
    random: fn(&mut [u8]),
    replies: &Replies,
) -> Result<(), ServerError> {
    let mut payload: Vec<u8, MAX_TEXT_PAYLOAD> = Vec::new();
    loop {
        let frame = read_frame(reader, &mut payload).await?;
        match frame.opcode {
            OPCODE_CLOSE => return Ok(()),
            OPCODE_PING => pong.signal(Vec::from_slice(&payload).unwrap_or_default()),
            OPCODE_PONG => session.last_message.set(Instant::now()),
            OPCODE_BINARY if frame.complete => {
                // Every message must decrypt, in order
                let text = receive.open(&mut payload).ok_or(ServerError::Unauthorized)?;
                handle_message(text, session, remote, motion, random, replies).await?;
            }
            OPCODE_BINARY => return Err(ServerError::Protocol("message too large")),
            OPCODE_TEXT | OPCODE_CONTINUATION => {
                // Only the handshake is plain text
                return Err(ServerError::Unauthorized);
            }
            _ => return Err(ServerError::Protocol("unknown opcode")),
        }
    }
}

/// Like [`reply`], but waits a little for room in the reply queue. Not
/// longer: meanwhile no command is read, STOP included. A client that gets
/// no answer asks again.
async fn reply_surely(replies: &Replies, text: &str) {
    let mut message = Reply::new();
    let _ = message.push_str(text);
    let _ = embassy_time::with_timeout(Duration::from_millis(200), replies.send(message)).await;
}

/// Pauses the machine when the controlling client goes quiet (it stays homed,
/// so the client can resume after a hiccup).
async fn heartbeat_loop(
    session: &Session,
    remote: &WebRemote,
    replies: &Replies,
) -> core::convert::Infallible {
    let mut ticker = Ticker::every(Duration::from_millis(HEARTBEAT_CHECK_INTERVAL_MS));
    loop {
        ticker.next().await;
        if session.controlling.get()
            && Instant::now() - session.last_message.get() > control::HEARTBEAT_TIMEOUT
        {
            warn!("Controlling client {} went quiet, pausing", session.id);
            // Reject late commands while the mode acknowledges the pause.
            // Keep the slot reserved until then, even if the socket closes.
            session.controlling.set(false);
            remote.lost().await;
            control::release(session.id);
            reply(replies, r#"{"type":"control","state":"lost"}"#);
        }
    }
}

/// How often the heartbeat of the controlling client is checked
const HEARTBEAT_CHECK_INTERVAL_MS: u64 = 250;

fn reply(replies: &Replies, text: &str) {
    let mut message = Reply::new();
    let _ = message.push_str(text);
    let _ = replies.try_send(message);
}

/// Handles a text message, see `control`. Errors close the connection.
async fn handle_message(
    payload: &[u8],
    session: &Session,
    remote: &WebRemote,
    motion: &MotionObserver,
    random: fn(&mut [u8]),
    replies: &Replies,
) -> Result<(), ServerError> {
    session.last_message.set(Instant::now());

    let Some(command) = core::str::from_utf8(payload).ok().and_then(control::parse) else {
        reply(replies, r#"{"type":"error","message":"unknown message"}"#);
        return Ok(());
    };

    match command {
        Command::Ping => {}
        Command::Auth(code) => {
            let Some(expected) = control::code() else {
                reply(replies, r#"{"type":"auth","ok":false,"reason":"disabled"}"#);
                return Ok(());
            };
            if control::code_matches(&expected, code) {
                let revoking = !session.controlling.get() && control::controller() == Some(session.id);
                if !revoking && control::take(session.id) {
                    session.controlling.set(true);
                    info!("Client {} controls the machine", session.id);
                    // Waits for room: a dropped "ok" left the client thinking
                    // it had no control while the machine listed it in control
                    reply_surely(replies, r#"{"type":"auth","ok":true}"#).await;
                } else {
                    reply(replies, r#"{"type":"auth","ok":false,"reason":"busy"}"#);
                }
            } else {
                let failures = session.failures.get() + 1;
                session.failures.set(failures);
                warn!("Wrong control code from client {}", session.id);
                // Slows down guessing
                Timer::after(Duration::from_secs(1)).await;
                reply(replies, r#"{"type":"auth","ok":false,"reason":"code"}"#);
                if failures >= control::MAX_CODE_FAILURES {
                    return Err(ServerError::Protocol("too many wrong control codes"));
                }
            }
        }
        // Moves keep coming at up to 20/s from a client that just lost control:
        // answering each filled the reply queue
        Command::Move(_) if !session.controlling.get() => {}
        _ if !session.controlling.get() => {
            reply(replies, r#"{"type":"error","message":"not in control"}"#);
        }
        // Applies live: the motion controller reads the settings every update
        Command::Tracking(update) => {
            let response = if ossm::tracking::configure(update.apply(ossm::tracking::settings())) {
                r#"{"type":"tracking","ok":true}"#
            } else {
                r#"{"type":"tracking","ok":false}"#
            };
            reply_surely(replies, response).await;
        }
        Command::SetCode(code) => {
            // Storing the code pauses the motion core briefly
            let moving = matches!(motion.state().phase, MotionPhase::Moving | MotionPhase::Stopping);
            let result = if moving { Err("moving") } else { control::change_code(code) };
            match result {
                Ok(()) => reply_surely(replies, r#"{"type":"code","ok":true}"#).await,
                Err(reason) => {
                    let mut text: Reply = String::new();
                    let _ = write!(text, r#"{{"type":"code","ok":false,"reason":"{}"}}"#, reason);
                    reply_surely(replies, &text).await;
                }
            }
        }
        Command::Update { size, sha256 } => {
            let motor_off = motion.state().phase == MotionPhase::Disabled;
            match update::announce(size, sha256, motor_off, random) {
                Ok(token) => {
                    info!("Firmware update of {} bytes announced by client {}", size, session.id);
                    let mut text: Reply = String::new();
                    let _ = write!(text, r#"{{"type":"update","ok":true,"token":"{}"}}"#, token);
                    reply_surely(replies, &text).await;
                }
                Err(refusal) => {
                    let mut text: Reply = String::new();
                    let _ = write!(text, r#"{{"type":"update","ok":false,"reason":"{}"}}"#, refusal.reason());
                    reply_surely(replies, &text).await;
                }
            }
        }
        Command::Play(pattern) if pattern >= pattern_list().len() => {
            reply(replies, r#"{"type":"error","message":"unknown pattern"}"#);
        }
        command => {
            if let Err(reason) = forward_command(remote, command).await {
                warn!("Web command rejected: {:?}", reason);
                reply(replies, r#"{"type":"error","message":"command rejected"}"#);
            }
        }
    }
    Ok(())
}

/// BLE can leave the machine in the built-in Idle mode. Only a new
/// target, pattern or setting should enter pattern mode again. Leave
/// recovery OTA and diagnostics available even if no mode is running.
async fn forward_command(remote: &WebRemote, command: Command<'_>) -> Result<(), Rejected> {
    if matches!(command, Command::Play(_) | Command::Move(_) | Command::Set { .. })
        && remote.status().mode == ModeKey::Idle
    {
        if ossm::fault::raised().is_some() {
            return Err(Rejected::NotAccepted);
        }
        remote.switch(OssmMode::Patterns).await?;
    }
    match command {
        Command::Play(pattern) => remote.send(PatternEvent::Play(pattern)).await,
        Command::Pause => remote.send(PatternEvent::Pause).await,
        Command::Resume => remote.send(PatternEvent::Resume).await,
        Command::Stop if remote.status().mode == ModeKey::Idle => Ok(()),
        Command::Stop => remote.send(PatternEvent::Stop).await,
        Command::Move(position) => remote.send(PatternAction::Move(position)).await,
        Command::Set { speed, depth, stroke, sensation, acceleration } => {
            if let Some(value) = acceleration {
                remote.send(PatternAction::ManualAcceleration(value)).await?;
            }
            for update in [
                speed.map(PatternUpdate::Speed),
                depth.map(PatternUpdate::Depth),
                stroke.map(PatternUpdate::Stroke),
                sensation.map(PatternUpdate::Sensation),
            ].into_iter().flatten() {
                remote.send(update).await?;
            }
            Ok(())
        }
        _ => Err(Rejected::NotAccepted),
    }
}

/// Streams motion samples, pattern state and machine status to the client
#[allow(clippy::too_many_arguments)]
async fn write_loop(
    writer: &mut TcpWriter<'_>,
    send: &mut Cipher,
    samples: &mut MotionSampleSubscriber,
    motion: &MotionObserver,
    remote: &WebRemote,
    pong: &PongSignal,
    session: &Session,
    replies: &Replies,
) -> Result<(), ServerError> {
    let mut state_ticker = Ticker::every(Duration::from_millis(STATE_CHECK_INTERVAL_MS));
    let resend_every = STATE_RESEND_INTERVAL_MS / STATE_CHECK_INTERVAL_MS;
    let mut ticks_since_state = u64::MAX;
    let mut ticks_since_status = u64::MAX;
    let mut last_state: Option<(EnginePhase, PatternState, ossm::tracking::Settings, ossm::tracking::Status)> = None;
    let mut last_status: Option<json::StatusKey> = None;
    let mut message: Message = String::new();
    let mut buf = [0u8; MAX_MESSAGE + TAG_LENGTH];

    loop {
        // `select4` takes the first ready branch, so the order is the priority.
        // Motion samples come last: at 100 per second they are ready whenever
        // sending is a little slow (e.g. WiFi sharing the radio with
        // Bluetooth), and first they starved replies ("ok", "control lost")
        // and the state and status messages completely.
        match select4(
            replies.receive(),
            state_ticker.next(),
            pong.wait(),
            samples.next_message(),
        )
        .await
        {
            Either4::Fourth(WaitResult::Message(sample)) => {
                json::motion(&sample, motion.state().torque, &mut message);
                send_text(writer, send, &mut buf, &message).await?;
            }
            Either4::Fourth(WaitResult::Lagged(missed)) => {
                debug!("Telemetry client lagging, skipped {} samples", missed);
            }
            Either4::Second(()) => {
                let status = remote.status();
                // A new Torque phase or setting is sent right away too
                let current = (status.engine, status.pattern, ossm::tracking::settings(), ossm::tracking::status());
                ticks_since_state = ticks_since_state.saturating_add(1);
                if last_state != Some(current) || ticks_since_state >= resend_every {
                    json::state(current.0, &current.1, &mut message);
                    send_text(writer, send, &mut buf, &message).await?;
                    last_state = Some(current);
                    ticks_since_state = 0;
                }

                let status = json::Status {
                    motion: motion.state(),
                    homing: ossm::homing::info(),
                    fault: ossm::fault::raised(),
                    uptime_ms: Instant::now().as_millis(),
                    clients: CLIENTS.load(Ordering::Relaxed),
                    control: match control::controller() {
                        None => "free",
                        Some(id) if id == session.id => "you",
                        Some(_) => "other",
                    },
                };
                ticks_since_status = ticks_since_status.saturating_add(1);
                if last_status != Some(status.key()) || ticks_since_status >= resend_every {
                    json::status(&status, &mut message);
                    send_text(writer, send, &mut buf, &message).await?;
                    last_status = Some(status.key());
                    ticks_since_status = 0;
                }
            }
            Either4::Third(payload) => {
                send_frame(writer, OPCODE_PONG, &payload).await?;
            }
            Either4::First(text) => {
                send_text(writer, send, &mut buf, &text).await?;
            }
        }
    }
}

/// Sends `text` encrypted, using `buf` as scratch space
async fn send_text(
    writer: &mut TcpWriter<'_>,
    send: &mut Cipher,
    buf: &mut [u8; MAX_MESSAGE + TAG_LENGTH],
    text: &str,
) -> Result<(), ServerError> {
    let len = text.len().min(MAX_MESSAGE);
    buf[..len].copy_from_slice(&text.as_bytes()[..len]);
    send_sealed(writer, send, buf, len).await
}

/// Encrypts `buf[..len]` in place and sends it as one binary frame. `buf`
/// needs [`TAG_LENGTH`] spare bytes.
async fn send_sealed(
    writer: &mut TcpWriter<'_>,
    send: &mut Cipher,
    buf: &mut [u8],
    len: usize,
) -> Result<(), ServerError> {
    let sealed = send
        .seal(buf, len)
        .ok_or(ServerError::Protocol("could not encrypt"))?;
    send_frame(writer, OPCODE_BINARY, &buf[..sealed]).await
}

/// Sends a single unmasked, unfragmented frame
async fn send_frame(
    writer: &mut TcpWriter<'_>,
    opcode: u8,
    payload: &[u8],
) -> Result<(), ServerError> {
    let mut header = [0u8; 4];
    header[0] = 0x80 | opcode; // FIN + opcode
    let header_len = if payload.len() < 126 {
        header[1] = payload.len() as u8;
        2
    } else if payload.len() <= u16::MAX as usize {
        header[1] = 126;
        header[2..4].copy_from_slice(&(payload.len() as u16).to_be_bytes());
        4
    } else {
        return Err(ServerError::Protocol("frame too large"));
    };

    write_all(writer, &header[..header_len]).await?;
    write_all(writer, payload).await
}

async fn write_all(writer: &mut TcpWriter<'_>, mut buf: &[u8]) -> Result<(), ServerError> {
    while !buf.is_empty() {
        let n = writer.write(buf).await?;
        if n == 0 {
            return Err(ServerError::Closed);
        }
        buf = &buf[n..];
    }
    Ok(())
}

async fn write_all_socket(socket: &mut TcpSocket<'_>, mut buf: &[u8]) -> Result<(), ServerError> {
    while !buf.is_empty() {
        let n = socket.write(buf).await?;
        if n == 0 {
            return Err(ServerError::Closed);
        }
        buf = &buf[n..];
    }
    Ok(())
}

async fn read_exact(reader: &mut TcpReader<'_>, buf: &mut [u8]) -> Result<(), ServerError> {
    let mut offset = 0;
    while offset < buf.len() {
        let n = reader.read(&mut buf[offset..]).await?;
        if n == 0 {
            return Err(ServerError::Closed);
        }
        offset += n;
    }
    Ok(())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::websocket_accept_key;

    #[test]
    fn accept_key_matches_rfc6455_example() {
        assert_eq!(
            websocket_accept_key("dGhlIHNhbXBsZSBub25jZQ==").as_str(),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }
}
