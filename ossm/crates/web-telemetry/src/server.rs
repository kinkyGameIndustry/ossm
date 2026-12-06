//! Minimal HTTP/1.1 + WebSocket (RFC 6455) server.

use core::cell::Cell;
use core::fmt::Write as _;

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
use ossm::{MotionObserver, MotionSampleSubscriber};
use pattern_engine::{
    EnginePhase, PatternEvent, PatternSender, PatternState, PatternUpdate, pattern_list,
};
use sha1::{Digest, Sha1};

use crate::control::{self, Command};
use crate::{ControlCode, HTTP_PORT, MAX_CLIENTS, MachineInfo, json};

struct Asset {
    path: &'static str,
    content_type: &'static str,
    body: &'static [u8],
}

/// Files served over HTTP. `trajectory_recorder.*` is the pattern-engine
/// compiled to WebAssembly (`bindings/trajectory-recorder`), used by the
/// viewer to draw the expected trajectory. Rebuild with `just build-web-telemetry`.
const ASSETS: &[Asset] = &[
    Asset {
        path: "/",
        content_type: "text/html; charset=utf-8",
        body: include_bytes!("../assets/index.html"),
    },
    Asset {
        path: "/index.html",
        content_type: "text/html; charset=utf-8",
        body: include_bytes!("../assets/index.html"),
    },
    Asset {
        path: "/trajectory_recorder.js",
        content_type: "text/javascript; charset=utf-8",
        body: include_bytes!("../assets/trajectory_recorder.js"),
    },
    Asset {
        path: "/trajectory_recorder_bg.wasm",
        content_type: "application/wasm",
        body: include_bytes!("../assets/trajectory_recorder_bg.wasm"),
    },
];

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

/// Longest text message from a client that is read
const MAX_TEXT_PAYLOAD: usize = 256;

type PongSignal = Signal<NoopRawMutex, Vec<u8, MAX_CONTROL_PAYLOAD>>;
type Reply = String<96>;
/// Replies to client messages, sent by the writer
type Replies = Channel<NoopRawMutex, Reply, 4>;

/// One WebSocket connection, shared by its reader and writer
struct Session {
    id: usize,
    code: Option<ControlCode>,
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
#[embassy_executor::task(pool_size = MAX_CLIENTS)]
pub async fn connection_task(
    id: usize,
    stack: Stack<'static>,
    motion: MotionObserver,
    patterns: &'static PatternSender,
    info: MachineInfo,
    code: Option<ControlCode>,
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

        let remote = socket.remote_endpoint();
        debug!("[web {}] connection from {:?}", id, remote);

        match handle_connection(&mut socket, &motion, patterns, &info, id, code).await {
            Ok(()) | Err(ServerError::Closed) => {}
            Err(err) => info!("[web {}] connection {:?} ended: {:?}", id, remote, err),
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
    patterns: &PatternSender,
    info: &MachineInfo,
    id: usize,
    code: Option<ControlCode>,
) -> Result<(), ServerError> {
    let mut buf = [0u8; RX_BUFFER_SIZE];
    let mut len = 0;

    // Read until the end of the request headers
    let header_end = loop {
        if len == buf.len() {
            write_all_socket(socket, b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await?;
            return Err(ServerError::Protocol("headers too large"));
        }
        let n = socket.read(&mut buf[len..]).await?;
        if n == 0 {
            return Err(ServerError::Closed);
        }
        len += n;
        if let Some(pos) = find(&buf[..len], b"\r\n\r\n") {
            break pos;
        }
    };

    let request = core::str::from_utf8(&buf[..header_end])
        .map_err(|_| ServerError::Protocol("request is not utf-8"))?;
    let mut lines = request.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split(' ');
    let method = request_line.next().unwrap_or("");
    let path = request_line.next().unwrap_or("");

    let mut upgrade = false;
    let mut ws_key = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let (name, value) = (name.trim(), value.trim());
            if name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket") {
                upgrade = true;
            } else if name.eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(value);
            }
        }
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

        // Reserve a sample subscription before accepting the upgrade
        let Ok(samples) = motion.subscribe_samples() else {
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
            code,
            failures: Cell::new(0),
            controlling: Cell::new(false),
            last_message: Cell::new(Instant::now()),
        };
        let result = run_websocket(socket, samples, patterns, info, &session).await;
        info!("Telemetry client disconnected ({:?})", socket.remote_endpoint());
        return result;
    }

    let path = path.split('?').next().unwrap_or("");
    match ASSETS.iter().find(|asset| asset.path == path) {
        Some(asset) => {
            let mut header: String<192> = String::new();
            let _ = write!(
                header,
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n",
                asset.content_type,
                asset.body.len()
            );
            write_all_socket(socket, header.as_bytes()).await?;
            write_all_socket(socket, asset.body).await?;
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
    patterns: &PatternSender,
    info: &MachineInfo,
    session: &Session,
) -> Result<(), ServerError> {
    let pong = PongSignal::new();
    let replies = Replies::new();

    let (mut reader, mut writer) = socket.split();

    let hello = json::hello(info, session.code.is_some());
    send_frame(&mut writer, OPCODE_TEXT, hello.as_bytes()).await?;

    let result = select(
        read_loop(&mut reader, &pong, session, patterns, &replies),
        write_loop(&mut writer, &mut samples, patterns, &pong, session, &replies),
    )
    .await;

    // A controlling client that disconnects stops the machine
    if session.controlling.get() {
        warn!("Controlling client disconnected, stopping");
        patterns.send(PatternEvent::Stop);
        control::release(session.id);
        session.controlling.set(false);
    }

    match result {
        // The client sent a close frame: reply with a close frame (RFC 6455 5.5.1)
        Either::First(Ok(())) => {
            send_frame(&mut writer, OPCODE_CLOSE, &1000u16.to_be_bytes()).await?;
            Ok(())
        }
        Either::First(Err(err)) | Either::Second(Err(err)) => Err(err),
        Either::Second(Ok(())) => Ok(()),
    }
}

/// Reads client frames. Returns Ok when the client sends a close frame.
async fn read_loop(
    reader: &mut TcpReader<'_>,
    pong: &PongSignal,
    session: &Session,
    patterns: &PatternSender,
    replies: &Replies,
) -> Result<(), ServerError> {
    loop {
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
        let mut kept: Vec<u8, MAX_TEXT_PAYLOAD> = Vec::new();
        let mut remaining = payload_len;
        let mut index = 0usize;
        let mut chunk = [0u8; 64];
        while remaining > 0 {
            let n = remaining.min(chunk.len() as u64) as usize;
            read_exact(reader, &mut chunk[..n]).await?;
            if keep {
                for byte in &chunk[..n] {
                    let _ = kept.push(byte ^ mask[index % 4]);
                    index += 1;
                }
            }
            remaining -= n as u64;
        }

        match opcode {
            OPCODE_CLOSE => return Ok(()),
            OPCODE_PING => pong.signal(Vec::from_slice(&kept).unwrap_or_default()),
            OPCODE_PONG => session.last_message.set(Instant::now()),
            OPCODE_TEXT if fin && keep => {
                handle_message(&kept, session, patterns, replies).await?;
            }
            OPCODE_TEXT | OPCODE_BINARY | OPCODE_CONTINUATION => {
                debug!("Ignoring WebSocket message from client");
            }
            _ => return Err(ServerError::Protocol("unknown opcode")),
        }
    }
}

fn reply(replies: &Replies, text: &str) {
    let mut message = Reply::new();
    let _ = message.push_str(text);
    let _ = replies.try_send(message);
}

/// Handles a text message, see `control`. Errors close the connection.
async fn handle_message(
    payload: &[u8],
    session: &Session,
    patterns: &PatternSender,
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
            let Some(expected) = session.code else {
                reply(replies, r#"{"type":"auth","ok":false,"reason":"disabled"}"#);
                return Ok(());
            };
            if control::code_matches(&expected, code) {
                if control::take(session.id) {
                    session.controlling.set(true);
                    info!("Client {} controls the machine", session.id);
                    reply(replies, r#"{"type":"auth","ok":true}"#);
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
        _ if !session.controlling.get() => {
            reply(replies, r#"{"type":"error","message":"not in control"}"#);
        }
        Command::Play(pattern) if pattern < pattern_list().len() => {
            patterns.send(PatternEvent::Play(pattern));
        }
        Command::Play(_) => reply(replies, r#"{"type":"error","message":"unknown pattern"}"#),
        Command::Pause => patterns.send(PatternEvent::Pause),
        Command::Resume => patterns.send(PatternEvent::Resume),
        Command::Stop => patterns.send(PatternEvent::Stop),
        Command::Set {
            speed,
            depth,
            stroke,
            sensation,
        } => {
            // Clamped to their ranges by the pattern engine
            if let Some(value) = speed {
                patterns.update(PatternUpdate::Speed(value));
            }
            if let Some(value) = depth {
                patterns.update(PatternUpdate::Depth(value));
            }
            if let Some(value) = stroke {
                patterns.update(PatternUpdate::Stroke(value));
            }
            if let Some(value) = sensation {
                patterns.update(PatternUpdate::Sensation(value));
            }
        }
    }
    Ok(())
}

/// Streams motion samples and pattern state changes to the client
async fn write_loop(
    writer: &mut TcpWriter<'_>,
    samples: &mut MotionSampleSubscriber,
    patterns: &PatternSender,
    pong: &PongSignal,
    session: &Session,
    replies: &Replies,
) -> Result<(), ServerError> {
    let mut state_ticker = Ticker::every(Duration::from_millis(STATE_CHECK_INTERVAL_MS));
    let resend_every = STATE_RESEND_INTERVAL_MS / STATE_CHECK_INTERVAL_MS;
    let mut ticks_since_state = u64::MAX;
    let mut last_state: Option<(EnginePhase, PatternState)> = None;
    let mut message: String<256> = String::new();

    loop {
        match select4(
            samples.next_message(),
            state_ticker.next(),
            pong.wait(),
            replies.receive(),
        )
        .await
        {
            Either4::First(WaitResult::Message(sample)) => {
                json::motion(&sample, &mut message);
                send_frame(writer, OPCODE_TEXT, message.as_bytes()).await?;
            }
            Either4::First(WaitResult::Lagged(missed)) => {
                debug!("Telemetry client lagging, skipped {} samples", missed);
            }
            Either4::Second(()) => {
                // A controlling client that goes quiet stops the machine
                if session.controlling.get()
                    && Instant::now() - session.last_message.get() > control::HEARTBEAT_TIMEOUT
                {
                    warn!("Controlling client {} went quiet, stopping", session.id);
                    patterns.send(PatternEvent::Stop);
                    control::release(session.id);
                    session.controlling.set(false);
                    send_frame(writer, OPCODE_TEXT, br#"{"type":"control","state":"lost"}"#).await?;
                }

                let current = (patterns.phase(), patterns.state());
                ticks_since_state = ticks_since_state.saturating_add(1);
                if last_state != Some(current) || ticks_since_state >= resend_every {
                    json::state(current.0, &current.1, &mut message);
                    send_frame(writer, OPCODE_TEXT, message.as_bytes()).await?;
                    last_state = Some(current);
                    ticks_since_state = 0;
                }
            }
            Either4::Third(payload) => {
                send_frame(writer, OPCODE_PONG, &payload).await?;
            }
            Either4::Fourth(text) => {
                send_frame(writer, OPCODE_TEXT, text.as_bytes()).await?;
            }
        }
    }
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
