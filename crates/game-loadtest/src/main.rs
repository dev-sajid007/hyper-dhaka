//! Load test: `cargo run -p game-loadtest --release -- --bots 50 --secs 60`.
//!
//! Each bot takes a guest ticket, joins over WebSocket, sends inputs at the
//! tick rate (random walk, sprinting now and then, occasional jumps), pings
//! once a second and counts what it receives. Server-side figures come from
//! `/metrics` (enabled by default in development). Needs a server with
//! guests allowed and `GAME_MAX_CONNECTIONS` ≥ the bot count.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use game_protocol::{decode_server, encode_client, ClientMessage, Hello, Input, Ping, ServerMessage, PROTOCOL_VERSION};
use rand::Rng;
use tokio_tungstenite::tungstenite::Message;

#[derive(Default)]
struct Totals {
    connected: AtomicU64,
    failed: AtomicU64,
    disconnected: AtomicU64,
    bytes: AtomicU64,
    snapshots: AtomicU64,
    entities: AtomicU64,
    max_snapshot: AtomicU64,
    rtt_us_total: AtomicU64,
    rtt_samples: AtomicU64,
    rtt_us_max: AtomicU64,
    errors: AtomicU64,
}

struct Args {
    server: String,
    bots: usize,
    secs: u64,
    ramp_ms: u64,
}

fn parse_args() -> Args {
    let mut a = Args { server: "http://127.0.0.1:8080".into(), bots: 50, secs: 60, ramp_ms: 20 };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().unwrap_or_else(|| panic!("{k} needs a value"));
        match k.as_str() {
            "--server" => a.server = v().trim_end_matches('/').to_string(),
            "--bots" => a.bots = v().parse().expect("--bots N"),
            "--secs" => a.secs = v().parse().expect("--secs N"),
            "--ramp-ms" => a.ramp_ms = v().parse().expect("--ramp-ms N"),
            "-h" | "--help" => {
                println!("game-loadtest [--server http://127.0.0.1:8080] [--bots 50] [--secs 60] [--ramp-ms 20]");
                std::process::exit(0);
            }
            other => panic!("unknown argument {other}"),
        }
    }
    a
}

async fn metrics(http: &reqwest::Client, server: &str) -> HashMap<String, f64> {
    let Ok(res) = http.get(format!("{server}/metrics")).send().await else { return HashMap::new() };
    let text = res.text().await.unwrap_or_default();
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(' '))
        .filter_map(|(k, v)| Some((k.to_string(), v.trim().parse().ok()?)))
        .collect()
}

async fn guest_ticket(http: &reqwest::Client, server: &str) -> Result<String, String> {
    for attempt in 0..20 {
        let res = http.post(format!("{server}/api/v1/auth/guest")).send().await.map_err(|e| e.to_string())?;
        if res.status() == 429 {
            tokio::time::sleep(Duration::from_millis(500 * (attempt + 1))).await;
            continue;
        }
        let body: serde_json::Value =
            serde_json::from_str(&res.text().await.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        return body["ticket"].as_str().map(String::from).ok_or_else(|| format!("no ticket: {body}"));
    }
    Err("rate limited".into())
}

async fn bot(server: String, http: reqwest::Client, totals: Arc<Totals>, until: Instant) {
    let ticket = match guest_ticket(&http, &server).await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("guest ticket: {e}");
            totals.failed.fetch_add(1, Relaxed);
            return;
        }
    };
    let ws_url = server.replacen("http", "ws", 1) + "/ws";
    let Ok((ws, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
        totals.failed.fetch_add(1, Relaxed);
        return;
    };
    let (mut tx, mut rx) = ws.split();
    let hello = ClientMessage::Hello(Hello { version: PROTOCOL_VERSION, session_ticket: Some(ticket) });
    if tx.send(Message::Binary(encode_client(&hello).unwrap().into())).await.is_err() {
        totals.failed.fetch_add(1, Relaxed);
        return;
    }
    let tick_hz = match rx.next().await {
        Some(Ok(Message::Binary(b))) => match decode_server(&b) {
            Ok(ServerMessage::Welcome(w)) => w.tick_rate.max(1),
            other => {
                eprintln!("expected welcome, got {other:?}");
                totals.failed.fetch_add(1, Relaxed);
                return;
            }
        },
        _ => {
            totals.failed.fetch_add(1, Relaxed);
            return;
        }
    };
    totals.connected.fetch_add(1, Relaxed);

    let pings: Arc<std::sync::Mutex<HashMap<u32, Instant>>> = Arc::default();
    let reader_totals = totals.clone();
    let reader_pings = pings.clone();
    let reader = tokio::spawn(async move {
        while let Some(Ok(msg)) = rx.next().await {
            let Message::Binary(b) = msg else { continue };
            let t = &reader_totals;
            t.bytes.fetch_add(b.len() as u64, Relaxed);
            match decode_server(&b) {
                Ok(ServerMessage::Snapshot(s)) => {
                    t.snapshots.fetch_add(1, Relaxed);
                    t.entities.fetch_add(s.entities.len() as u64, Relaxed);
                    t.max_snapshot.fetch_max(b.len() as u64, Relaxed);
                }
                Ok(ServerMessage::Pong(p)) => {
                    if let Some(sent) = reader_pings.lock().unwrap().remove(&p.nonce) {
                        let us = sent.elapsed().as_micros() as u64;
                        t.rtt_us_total.fetch_add(us, Relaxed);
                        t.rtt_samples.fetch_add(1, Relaxed);
                        t.rtt_us_max.fetch_max(us, Relaxed);
                    }
                }
                Ok(ServerMessage::Error(e)) => {
                    t.errors.fetch_add(1, Relaxed);
                    eprintln!("server error: {e:?}");
                }
                _ => {}
            }
        }
    });

    let mut every = tokio::time::interval(Duration::from_secs_f64(1.0 / f64::from(tick_hz)));
    let (mut seq, mut yaw, mut sprint, mut ping_at) = (0u32, 0f32, false, Instant::now());
    let mut turn_at = Instant::now();
    loop {
        every.tick().await;
        let now = Instant::now();
        if now >= until || reader.is_finished() {
            break;
        }
        if now >= turn_at {
            let mut rng = rand::thread_rng();
            yaw = rng.gen_range(-std::f32::consts::PI..std::f32::consts::PI);
            sprint = rng.gen_bool(0.3);
            turn_at = now + Duration::from_millis(rng.gen_range(1000..4000));
        }
        seq += 1;
        let jump = rand::thread_rng().gen_bool(0.01);
        let input = Input { seq, move_x: 0.0, move_z: -1.0, yaw, jump, sprint, interact: false, talk: false };
        if tx.send(Message::Binary(encode_client(&ClientMessage::Input(input)).unwrap().into())).await.is_err() {
            break;
        }
        if now >= ping_at {
            ping_at = now + Duration::from_secs(1);
            pings.lock().unwrap().insert(seq, now);
            let _ = tx
                .send(Message::Binary(encode_client(&ClientMessage::Ping(Ping { nonce: seq })).unwrap().into()))
                .await;
        }
    }
    if reader.is_finished() {
        totals.disconnected.fetch_add(1, Relaxed);
    }
    let _ = tx.close().await;
    reader.abort();
}

#[tokio::main]
async fn main() {
    let args = parse_args();
    let http = reqwest::Client::new();
    let totals = Arc::new(Totals::default());
    let before = metrics(&http, &args.server).await;
    if before.is_empty() {
        eprintln!("note: {}/metrics unavailable; server-side figures will be missing", args.server);
    }
    println!("{} bots → {} for {} s", args.bots, args.server, args.secs);

    let ramp = Duration::from_millis(args.ramp_ms * args.bots as u64);
    let until = Instant::now() + ramp + Duration::from_secs(args.secs);
    let mut tasks = Vec::new();
    for _ in 0..args.bots {
        tasks.push(tokio::spawn(bot(args.server.clone(), http.clone(), totals.clone(), until)));
        tokio::time::sleep(Duration::from_millis(args.ramp_ms)).await;
    }
    // Measure the steady state only: reset counters once everyone is in.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let t = &totals;
    let base = (t.bytes.load(Relaxed), t.snapshots.load(Relaxed), t.entities.load(Relaxed));
    let mid = metrics(&http, &args.server).await;
    let t0 = Instant::now();
    tokio::time::sleep(until.saturating_duration_since(Instant::now()).saturating_sub(Duration::from_millis(500)))
        .await;
    let secs = t0.elapsed().as_secs_f64();
    let after = metrics(&http, &args.server).await;
    let (bytes, snaps, ents) =
        (t.bytes.load(Relaxed) - base.0, t.snapshots.load(Relaxed) - base.1, t.entities.load(Relaxed) - base.2);
    for task in tasks {
        let _ = task.await;
    }

    let n = t.connected.load(Relaxed).max(1) as f64;
    println!(
        "\nclients: {} connected, {} failed, {} dropped early, {} error messages",
        t.connected.load(Relaxed),
        t.failed.load(Relaxed),
        t.disconnected.load(Relaxed),
        t.errors.load(Relaxed)
    );
    println!("measured over {secs:.1} s of steady state");
    println!(
        "downstream total: {:.1} KiB/s ({:.2} Mbit/s)",
        bytes as f64 / secs / 1024.0,
        bytes as f64 * 8.0 / secs / 1e6
    );
    println!("downstream per client: {:.2} KiB/s", bytes as f64 / secs / 1024.0 / n);
    println!(
        "snapshots per client: {:.1}/s, mean {:.0} B, max {} B, mean {:.1} entities",
        snaps as f64 / secs / n,
        bytes as f64 / snaps.max(1) as f64,
        t.max_snapshot.load(Relaxed),
        ents as f64 / snaps.max(1) as f64
    );
    let rs = t.rtt_samples.load(Relaxed).max(1);
    println!(
        "ping RTT: mean {:.2} ms, max {:.2} ms (loopback + server queueing)",
        t.rtt_us_total.load(Relaxed) as f64 / rs as f64 / 1000.0,
        t.rtt_us_max.load(Relaxed) as f64 / 1000.0
    );
    let d = |k: &str| after.get(k).copied().unwrap_or(0.0) - mid.get(k).copied().unwrap_or(0.0);
    if !after.is_empty() {
        let ticks = d("hd_tick").max(1.0);
        let broadcasts = d("hd_broadcasts_total").max(1.0);
        println!(
            "server tick: mean {:.0} µs/step, max since start {:.0} µs",
            d("hd_tick_us_total") / ticks,
            after["hd_tick_us_max"]
        );
        println!(
            "server snapshot fan-out: mean {:.0} µs per broadcast ({} clients)",
            d("hd_broadcast_us_total") / broadcasts,
            after["hd_connections"]
        );
        println!("server sent: {:.1} KiB/s; ticks dropped {}, slow-consumer kicks {}, inputs rejected {}, collision recoveries {}", d("hd_snapshot_bytes_total") / secs / 1024.0, d("hd_ticks_dropped_total"), d("hd_slow_consumer_kicks_total"), d("hd_inputs_rejected_total"), d("hd_collision_recoveries_total"));
        let budget = 1e6 / (ticks / secs);
        println!(
            "tick budget used: {:.1}% (step + fan-out at {:.0} Hz)",
            (d("hd_tick_us_total") + d("hd_broadcast_us_total")) / secs / 1e6 * 100.0,
            1e6 / budget
        );
    }
}
