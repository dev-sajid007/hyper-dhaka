//! Shared harness for the end-to-end tests.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use game_protocol::*;
use game_server::{Server, ServerConfig, WorldChoice};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub struct TestServer {
    pub addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    pub async fn start() -> Self {
        Self::start_with(WorldChoice::TestYard).await
    }

    pub async fn start_with(world: WorldChoice) -> Self {
        Self::start_config(ServerConfig { world, ..test_config() }).await
    }

    pub async fn start_config(config: ServerConfig) -> Self {
        let server = Server::bind(config).await.expect("bind");
        let addr = server.addr;
        let (stop, rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run(async {
                    let _ = rx.await;
                })
                .await
                .unwrap();
        });
        let s = Self { addr, stop: Some(stop), task };
        s.wait_ready().await;
        s
    }

    pub async fn wait_ready(&self) {
        let t0 = Instant::now();
        loop {
            if let Ok(r) = reqwest::get(format!("http://{}/readyz", self.addr)).await {
                if r.status() == 200 {
                    return;
                }
            }
            assert!(t0.elapsed() < Duration::from_secs(5), "server never became ready");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn ws_url(&self) -> String {
        format!("ws://{}/ws", self.addr)
    }

    pub fn http(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    pub async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(Duration::from_secs(5), self.task).await.expect("shutdown timed out").unwrap();
    }
}

pub async fn connect(url: &str) -> Ws {
    tokio_tungstenite::connect_async(url).await.expect("connect").0
}

pub async fn send(ws: &mut Ws, msg: &ClientMessage) {
    ws.send(Message::Binary(encode_client(msg).unwrap().into())).await.unwrap();
}

/// Next server message, skipping nothing. Panics on timeout.
pub async fn recv(ws: &mut Ws) -> Option<ServerMessage> {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(3), ws.next()).await.expect("recv timed out");
        match m {
            None | Some(Err(_)) => return None,
            Some(Ok(Message::Binary(b))) => return Some(decode_server(&b).expect("decode server msg")),
            Some(Ok(Message::Close(_))) => return None,
            Some(Ok(_)) => continue,
        }
    }
}

/// Join as a fresh guest (tickets come from `POST /api/v1/auth/guest`).
pub async fn handshake(url: &str) -> (Ws, Welcome) {
    let http = url.replacen("ws://", "http://", 1).replace("/ws", "/api/v1/auth/guest");
    let session = post_json(&http, None).await;
    assert_eq!(session.0, 200, "guest session: {}", session.1);
    handshake_with(url, session.1["ticket"].as_str()).await
}

pub async fn handshake_with(url: &str, ticket: Option<&str>) -> (Ws, Welcome) {
    let mut ws = connect(url).await;
    let hello = Hello { version: PROTOCOL_VERSION, session_ticket: ticket.map(String::from) };
    send(&mut ws, &ClientMessage::Hello(hello)).await;
    match recv(&mut ws).await {
        Some(ServerMessage::Welcome(w)) => (ws, w),
        other => panic!("expected welcome, got {other:?}"),
    }
}

pub async fn next_snapshot(ws: &mut Ws) -> Snapshot {
    loop {
        match recv(ws).await {
            Some(ServerMessage::Snapshot(s)) => return s,
            Some(_) => continue,
            None => panic!("connection closed while waiting for snapshot"),
        }
    }
}

pub async fn snapshot_until(ws: &mut Ws, mut pred: impl FnMut(&Snapshot) -> bool) -> Snapshot {
    let t0 = Instant::now();
    loop {
        let s = next_snapshot(ws).await;
        if pred(&s) {
            return s;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "condition not met; last snapshot {s:?}");
    }
}

pub async fn expect_error(ws: &mut Ws, code: ErrorCode) {
    loop {
        match recv(ws).await {
            Some(ServerMessage::Error(e)) => {
                assert_eq!(e.code, code, "unexpected error {e:?}");
                return;
            }
            Some(_) => continue,
            None => panic!("closed without {code:?} error"),
        }
    }
}

pub async fn expect_closed(ws: &mut Ws) {
    let t0 = Instant::now();
    while recv(ws).await.is_some() {
        assert!(t0.elapsed() < Duration::from_secs(3), "connection was not closed");
    }
}

pub fn input(seq: u32, move_z: f32) -> ClientMessage {
    ClientMessage::Input(Input {
        seq,
        move_x: 0.0,
        move_z,
        yaw: 0.0,
        jump: false,
        sprint: false,
        interact: false,
        talk: false,
    })
}

pub fn test_config() -> ServerConfig {
    ServerConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        world: WorldChoice::TestYard,
        assets_dir: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets"),
        ..ServerConfig::default()
    }
}

/// POST with an optional JSON body; returns (status, JSON body or Null).
pub async fn post_json(url: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
    let (status, _, json) = request(reqwest::Client::new().post(url), body).await;
    (status, json)
}

/// Send a request; returns (status, Set-Cookie values, JSON body or Null).
pub async fn request(
    req: reqwest::RequestBuilder,
    body: Option<serde_json::Value>,
) -> (u16, Vec<String>, serde_json::Value) {
    let req = match body {
        Some(b) => req.header("content-type", "application/json").body(b.to_string()),
        None => req,
    };
    let res = req.send().await.expect("request");
    let status = res.status().as_u16();
    let cookies = res.headers().get_all("set-cookie").iter().map(|v| v.to_str().unwrap().to_string()).collect();
    let text = res.text().await.unwrap();
    (status, cookies, serde_json::from_str(&text).unwrap_or(serde_json::Value::Null))
}
