# Hyper Dhaka

An original third-person open-world browser game inspired by Dhaka, with an authoritative Rust server. See [SPEC.md](SPEC.md) for the full specification.

**Current milestone: M02.** This milestone adds a polished third-person controller on top of the M01 multiplayer foundation:

- camera-relative movement with acceleration
- a character that turns towards where it walks
- step-up onto curbs and stairs
- a procedurally animated humanoid
- an orbit camera with collision and zoom

Notes, deviations and verification results: [M01](docs/milestones/M01.md), [M02](docs/milestones/M02.md).

## Requirements

| Tool | Version used | Notes |
|---|---|---|
| Rust | stable (verified on 1.100.1) | install via [rustup](https://rustup.rs) with `rustfmt` and `clippy` |
| Node.js | 24 | client tooling only |
| pnpm | 12 (`packageManager` pinned in `package.json`) | `corepack enable` installs it |
| Docker + Compose | optional | for `docker compose up --build` |

No database or Redis is needed for M01.

## Run natively

```bash
cargo build --workspace
cargo run -p game-server            # http://127.0.0.1:8080
```

In a second terminal:

```bash
pnpm install --frozen-lockfile
pnpm --filter game-client dev       # http://localhost:5173
```

Open http://localhost:5173 in two browser tabs. Click the canvas to capture the mouse.

| Key | Action |
|---|---|
| W A S D / arrows | move |
| Mouse | orbit the camera (movement is relative to it) |
| Shift | sprint |
| Space | jump |
| Mouse wheel | zoom the camera |
| Esc | release the mouse |

### Client URL options

| Query parameter | Effect |
|---|---|
| `?lag=150` | adds 150 ms one-way latency to both directions (artificial latency test) |
| `&jitter=40` | adds 0–40 ms random extra delay; message order is preserved |
| `?engine=webgl` | skips WebGPU and forces WebGL 2 |
| `?ws=ws://host:8080/ws` | overrides `VITE_WS_URL` |

## Run with Docker Compose

```bash
docker compose up --build
```

The server and client are published on `127.0.0.1:8080` and `127.0.0.1:5173` only.

## Configuration

Copy `.env.example` to `.env`, or export the variables before running. The server validates every value at startup and exits with code 2 on invalid configuration.

| Variable | Default | Meaning |
|---|---|---|
| `GAME_BIND` | `127.0.0.1:8080` | HTTP/WebSocket listen address |
| `GAME_TICK_HZ` | `30` | fixed simulation rate |
| `GAME_SNAPSHOT_HZ` | `20` | snapshot rate (≤ tick rate, independent accumulator) |
| `GAME_ALLOWED_ORIGINS` | `http://localhost:5173,http://127.0.0.1:5173` | allowed `Origin` values for `/ws` and CORS |
| `GAME_MAX_CONNECTIONS` | `64` | concurrent WebSocket cap |
| `GAME_MAX_INPUT_RATE` | `60` | inputs/second per session (token bucket) |
| `RUST_LOG` | `info` | tracing filter |
| `VITE_WS_URL` | `ws://localhost:8080/ws` | client WebSocket URL; the HTTP API base is derived from it |

## HTTP endpoints

| Method | Path | Behavior |
|---|---|---|
| GET | `/healthz` | 200 while the process is up |
| GET | `/readyz` | 200 once the simulation thread runs, otherwise 503 |
| GET | `/api/v1/config` | protocol version, rates, movement rules and the world layout (JSON) |
| GET (upgrade) | `/ws` | realtime protocol v1 (binary MessagePack) |

## Checks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm -r typecheck
pnpm -r test
pnpm --filter game-client build
```

`cargo test -p game-protocol` regenerates the TypeScript contracts in `packages/game-types/src/generated` and checks the MessagePack fixtures in `crates/game-protocol/fixtures`. `crates/game-player/fixtures/parity_open_ground.json` is a server movement trajectory that the client test suite replays, so the two movement implementations cannot drift apart. After an intentional protocol change, regenerate the fixtures:

```bash
UPDATE_FIXTURES=1 cargo test -p game-protocol -p game-player
UPDATE_FIXTURES=1 pnpm --filter @hyper-dhaka/game-types test
```

## Layout

```text
apps/game-client/        Vite + Babylon.js + React HUD
  src/engine/            WebGPU / WebGL 2 engine creation
  src/world/             scene, lighting, avatars
  src/player/            controls, movement model, prediction, interpolation
  src/network/           WebSocket transport, config fetch, latency simulation
  src/ui/                HUD
crates/
  game-protocol/         wire contracts, codec, validation, ts-rs export
  game-world/            test map and validation
  game-physics/          Rapier colliders and character controller
  game-player/           movement rules
  game-core/             ECS simulation, tick scheduler, simulation thread
  game-network/          sessions, input admission, snapshot delivery
  game-server/           Axum entrypoint, configuration
packages/game-types/     generated TypeScript contracts
infrastructure/docker/   Dockerfiles
docs/milestones/         milestone notes
```
