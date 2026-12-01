use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use game_core::{Frame, Identity, KickReason, SimClient};
use game_protocol::{
    decode_client, encode_server, ClientMessage, DecodeError, ErrorCode, ErrorMessage, PlayerId, Pong, ServerMessage,
    Welcome, MAX_CLIENT_MESSAGE_BYTES, PROTOCOL_VERSION,
};
use tokio::sync::{mpsc, oneshot};

use crate::gate::{Admission, InputGate, Throttle};

/// Per-connection limits.
#[derive(Debug, Clone)]
pub struct NetLimits {
    pub max_message_bytes: usize,
    pub max_input_rate: u32,
    pub handshake_timeout: Duration,
    /// Invalid or rate-limited inputs tolerated before disconnecting.
    pub max_violations: u32,
    /// Outgoing frames buffered per client before snapshots are dropped.
    pub outbox_capacity: usize,
    /// Close the connection if nothing is received for this long.
    pub idle_timeout: Duration,
}

impl Default for NetLimits {
    fn default() -> Self {
        Self {
            max_message_bytes: MAX_CLIENT_MESSAGE_BYTES,
            max_input_rate: 60,
            handshake_timeout: Duration::from_secs(5),
            max_violations: 50,
            outbox_capacity: 16,
            idle_timeout: Duration::from_secs(30),
        }
    }
}

/// Resolves the `hello` session ticket to an identity (including stored
/// mission totals), or a rejection message (sent with
/// `ErrorCode::Unauthorized`).
pub type Authenticator = Arc<
    dyn Fn(Option<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Identity, String>> + Send>>
        + Send
        + Sync,
>;

type Sink = SplitSink<WebSocket, Message>;
type Stream = SplitStream<WebSocket>;

fn error_frame(code: ErrorCode, message: impl Into<String>) -> Option<Frame> {
    encode_server(&ServerMessage::Error(ErrorMessage { code, message: message.into() })).ok()
}

/// Close code: 1008 policy violation, 1002 protocol error, 1013 try again later.
fn close_code(code: ErrorCode) -> u16 {
    match code {
        ErrorCode::MalformedFrame | ErrorCode::ProtocolViolation | ErrorCode::UnsupportedVersion => 1002,
        ErrorCode::MessageTooLarge => 1009,
        ErrorCode::ServerUnavailable | ErrorCode::SlowConsumer => 1013,
        _ => 1008,
    }
}

async fn send_error_and_close(sink: &mut Sink, code: ErrorCode, message: &str) {
    if let Some(bytes) = error_frame(code, message) {
        let _ = sink.send(Message::Binary(bytes.into())).await;
    }
    let _ = sink.send(Message::Close(Some(CloseFrame { code: close_code(code), reason: message.into() }))).await;
}

enum Incoming {
    Message(ClientMessage),
    Closed,
    Reject(ErrorCode, String),
}

async fn read_message(stream: &mut Stream, limits: &NetLimits) -> Incoming {
    loop {
        match stream.next().await {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return Incoming::Closed,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Text(_))) => {
                return Incoming::Reject(ErrorCode::MalformedFrame, "text frames are not supported".into())
            }
            Some(Ok(Message::Binary(bytes))) => {
                if bytes.len() > limits.max_message_bytes {
                    return Incoming::Reject(
                        ErrorCode::MessageTooLarge,
                        format!("message exceeds {} bytes", limits.max_message_bytes),
                    );
                }
                return match decode_client(&bytes) {
                    Ok(msg) => Incoming::Message(msg),
                    Err(DecodeError::TooLarge(n)) => {
                        Incoming::Reject(ErrorCode::MessageTooLarge, format!("message of {n} bytes too large"))
                    }
                    Err(DecodeError::Malformed(_)) => {
                        Incoming::Reject(ErrorCode::MalformedFrame, "malformed frame".into())
                    }
                };
            }
        }
    }
}

/// Drive one WebSocket connection: handshake, join, input loop, cleanup.
pub async fn run_connection(socket: WebSocket, sim: SimClient, limits: NetLimits, auth: Authenticator) {
    let (mut sink, mut stream) = socket.split();

    // Handshake.
    let hello = match tokio::time::timeout(limits.handshake_timeout, read_message(&mut stream, &limits)).await {
        Err(_) => {
            send_error_and_close(&mut sink, ErrorCode::HandshakeTimeout, "no hello received").await;
            return;
        }
        Ok(Incoming::Closed) => return,
        Ok(Incoming::Reject(code, msg)) => {
            send_error_and_close(&mut sink, code, &msg).await;
            return;
        }
        Ok(Incoming::Message(ClientMessage::Hello(h))) => h,
        Ok(Incoming::Message(_)) => {
            send_error_and_close(&mut sink, ErrorCode::ProtocolViolation, "expected hello").await;
            return;
        }
    };
    if hello.version != PROTOCOL_VERSION {
        let msg = format!("server speaks protocol {PROTOCOL_VERSION}, client sent {}", hello.version);
        send_error_and_close(&mut sink, ErrorCode::UnsupportedVersion, &msg).await;
        return;
    }
    let identity = match auth(hello.session_ticket.clone()).await {
        Ok(identity) => identity,
        Err(msg) => {
            sim.metrics().auth_rejected.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            send_error_and_close(&mut sink, ErrorCode::Unauthorized, &msg).await;
            return;
        }
    };
    let (name, guest) = (identity.name.clone(), identity.guest);

    let (out_tx, mut out_rx) = mpsc::channel::<Frame>(limits.outbox_capacity);
    let (kick_tx, mut kick_rx) = oneshot::channel();
    let Ok(spawned) = sim.join(identity, out_tx.clone(), kick_tx).await else {
        send_error_and_close(&mut sink, ErrorCode::ServerUnavailable, "simulation unavailable").await;
        return;
    };
    let player = spawned.player;
    let welcome = ServerMessage::Welcome(Welcome {
        version: PROTOCOL_VERSION,
        player_id: player,
        entity_id: spawned.entity,
        tick_rate: u16::try_from(sim.tick_hz()).unwrap_or(u16::MAX),
        snapshot_rate: u16::try_from(sim.snapshot_hz()).unwrap_or(u16::MAX),
        name,
        guest,
    });
    let welcome_sent = match encode_server(&welcome) {
        Ok(bytes) => sink.send(Message::Binary(bytes.into())).await.is_ok(),
        Err(_) => false,
    };
    if !welcome_sent {
        sim.leave(player).await;
        return;
    }
    tracing::debug!(player, "session established");

    // Writer: forwards the outbox until every sender is dropped, then closes.
    let writer = tokio::spawn(async move {
        while let Some(bytes) = out_rx.recv().await {
            if sink.send(Message::Binary(bytes.into())).await.is_err() {
                return;
            }
        }
        let _ = sink.close().await;
    });

    let end = read_loop(&mut stream, &sim, player, &limits, &out_tx, &mut kick_rx).await;
    if let Some((code, msg)) = end {
        tracing::debug!(player, ?code, msg, "closing session");
        if let Some(bytes) = error_frame(code, msg) {
            let _ = out_tx.try_send(bytes);
        }
    }
    sim.leave(player).await;
    drop(out_tx);
    // The simulation drops its outbox clone when it processes `leave`.
    if tokio::time::timeout(Duration::from_secs(2), writer).await.is_err() {
        tracing::warn!(player, "writer did not finish in time");
    }
}

async fn read_loop(
    stream: &mut Stream,
    sim: &SimClient,
    player: PlayerId,
    limits: &NetLimits,
    out_tx: &mpsc::Sender<Frame>,
    kick_rx: &mut oneshot::Receiver<KickReason>,
) -> Option<(ErrorCode, String)> {
    let metrics = sim.metrics().clone();
    let mut gate = InputGate::new(limits.max_input_rate, Instant::now());
    // Mission commands come from UI clicks: a few per second at most.
    let mut mission_bucket = crate::gate::TokenBucket::new(5, Instant::now());
    let mut notice = Throttle::new(Duration::from_secs(1));
    let mut violations = 0u32;
    use std::sync::atomic::Ordering::Relaxed;

    loop {
        let incoming = tokio::select! {
            kicked = &mut *kick_rx => {
                return match kicked {
                    Ok(KickReason::SlowConsumer) => {
                        Some((ErrorCode::SlowConsumer, "connection too slow for snapshots".into()))
                    }
                    Ok(KickReason::SessionReplaced) => {
                        Some((ErrorCode::SessionReplaced, "signed in from another session".into()))
                    }
                    // Simulation dropped us (shutdown or removal).
                    Err(_) => None,
                };
            }
            r = tokio::time::timeout(limits.idle_timeout, read_message(stream, limits)) => match r {
                Ok(m) => m,
                Err(_) => return Some((ErrorCode::ProtocolViolation, "idle timeout".into())),
            },
        };
        let msg = match incoming {
            Incoming::Closed => return None,
            Incoming::Reject(code, msg) => return Some((code, msg)),
            Incoming::Message(m) => m,
        };
        match msg {
            ClientMessage::Hello(_) => return Some((ErrorCode::ProtocolViolation, "duplicate hello".into())),
            ClientMessage::Shop(cmd) => {
                if cmd.validate().is_err() {
                    violations += 1;
                    if violations > limits.max_violations {
                        return Some((ErrorCode::ProtocolViolation, "bad shop commands".into()));
                    }
                    continue;
                }
                if !mission_bucket.try_take(Instant::now()) {
                    violations += 1;
                    if violations > limits.max_violations {
                        return Some((ErrorCode::RateLimited, "too many shop commands".into()));
                    }
                    continue;
                }
                let _ = sim.try_shop(player, cmd);
            }
            ClientMessage::Mission(cmd) => {
                if !mission_bucket.try_take(Instant::now()) {
                    violations += 1;
                    if violations > limits.max_violations {
                        return Some((ErrorCode::RateLimited, "too many mission commands".into()));
                    }
                    continue;
                }
                let _ = sim.try_mission(player, cmd);
            }
            ClientMessage::Ping(p) => {
                if let Ok(bytes) = encode_server(&ServerMessage::Pong(Pong { nonce: p.nonce })) {
                    let _ = out_tx.try_send(bytes);
                }
            }
            ClientMessage::Input(input) => {
                let now = Instant::now();
                let (code, text) = match gate.admit(&input, now) {
                    Admission::Accept => {
                        if sim.try_input(player, input) {
                            metrics.inputs_accepted.fetch_add(1, Relaxed);
                        } else {
                            metrics.inputs_dropped_queue_full.fetch_add(1, Relaxed);
                        }
                        continue;
                    }
                    Admission::Stale => continue,
                    Admission::RateLimited => (ErrorCode::RateLimited, "input rate limit exceeded".to_string()),
                    Admission::Invalid(e) => (ErrorCode::InvalidInput, format!("invalid input: {e}")),
                };
                metrics.inputs_rejected.fetch_add(1, Relaxed);
                violations += 1;
                if violations > limits.max_violations {
                    return Some((code, "too many rejected inputs".into()));
                }
                if notice.ready(now) {
                    if let Some(bytes) = error_frame(code, text) {
                        let _ = out_tx.try_send(bytes);
                    }
                }
            }
        }
    }
}
