# Hyper Dhaka

**English** · [বাংলা](README.bn.md)

An original third-person open-world browser game inspired by Dhaka, with an authoritative Rust server. See [SPEC.md](SPEC.md) for the full specification.

**Current milestone: M06.** There are drivable vehicles: a compact car and a CNG auto-rickshaw are parked near the spawns. Walk up, press **E** to drive (W/S throttle and brake, A/D steer, Space handbrake), and press **E** again to get out when slow. Driving is server-authoritative and client-predicted, with a chase camera and speedometer.

**M05:** players collide with each other. Map colliders are validated and repaired, and the server checks collision invariants every tick, with recovery and metrics. Fuzz and parity tests run on the real map.

**M04:** the game runs in a 512 × 512 m Mirpur-10 district generated from OpenStreetMap data and streamed to the client in 128 m chunks.

- **Rendering:** procedurally generated PBR textures, HDR sky lighting, cascaded shadows, baked contact shadows and distant LODs.
- **Graphics presets:** Low, Medium, High and Ultra, with dynamic resolution.
- **Characters:** per-player outfits.

**M03** added the district itself: roads, sidewalks, about 1,200 extruded buildings, the elevated MRT Line 6 viaduct and the Mirpur-10 roundabout.

Map data © OpenStreetMap contributors, ODbL: see [assets/maps/mirpur10/LICENSE.md](assets/maps/mirpur10/LICENSE.md).

**M02** added a polished third-person controller on top of the M01 multiplayer foundation:

- camera-relative movement with acceleration
- a character that turns towards where it walks
- step-up onto curbs and stairs
- a procedurally animated humanoid
- an orbit camera with collision and zoom

Notes, deviations and verification results: [M01](docs/milestones/M01.md), [M02](docs/milestones/M02.md), [M03](docs/milestones/M03.md), [M04](docs/milestones/M04.md), [M05](docs/milestones/M05.md), [M06](docs/milestones/M06.md).

## Requirements

| Tool | Version used | Notes |
|---|---|---|
| Rust | stable (verified on 1.100.1) | install via [rustup](https://rustup.rs) with `rustfmt` and `clippy` |
| Node.js | 24 | client tooling only |
| pnpm | 12 (`packageManager` pinned in `package.json`) | `corepack enable` installs it |
| Docker + Compose | optional | for `docker compose up --build` |

No database or Redis is needed.

## Run natively

```bash
cargo build --workspace
cargo run -p game-server            # http://127.0.0.1:8080 (run from the repo root)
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
| Space | jump (handbrake while driving) |
| E | get into / out of a nearby vehicle |
| Mouse wheel | zoom the camera |
| Esc | release the mouse |

### Client URL options

| Query parameter | Effect |
|---|---|
| `?lag=150` | adds 150 ms one-way latency to both directions (artificial latency test) |
| `&jitter=40` | adds 0–40 ms random extra delay; message order is preserved |
| `?engine=webgl` | skips WebGPU and forces WebGL 2 |
| `?ws=ws://host:8080/ws` | overrides `VITE_WS_URL` |
| `?gfx=low\|medium\|high\|ultra` | graphics preset; otherwise the in-game *Graphics* menu choice is remembered per browser |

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
| `GAME_WORLD` | `mirpur10` | generated map name under `GAME_ASSETS_DIR/maps/`, or `test-yard` |
| `GAME_ASSETS_DIR` | `assets` | directory holding `maps/<name>/build` (relative to the working directory) |
| `RUST_LOG` | `info` | tracing filter |
| `VITE_WS_URL` | `ws://localhost:8080/ws` | client WebSocket URL; the HTTP API base is derived from it |

## HTTP endpoints

| Method | Path | Behavior |
|---|---|---|
| GET | `/healthz` | 200 while the process is up |
| GET | `/readyz` | 200 once the simulation thread runs, otherwise 503 |
| GET | `/api/v1/config` | protocol version, rates, movement rules and the world layout (JSON) |
| GET | `/maps/<name>/…` | the active map's `manifest.json` and content-hashed chunk files |
| GET (upgrade) | `/ws` | realtime protocol (binary MessagePack) |

## Client assets

```bash
cargo run -p game-assets --release
```

This generates every texture and the HDR sky into `apps/game-client/public/assets/`, together with an `index.json` holding checksums. It is deterministic, uses no third-party art, and `cargo test` fails if the committed files are stale.

## Map pipeline

```bash
cargo run -p game-gis --release
```

The importer reads only the pinned extract `assets/maps/mirpur10/source/overpass-2026-12-01.json`; see that folder's README for its checksum and query. It works offline and is deterministic, and writes `assets/maps/mirpur10/build/`:

- `manifest.json`
- per-chunk `*.glb` render meshes
- per-chunk `*.collision.json` prisms

`cargo test` fails if the committed build is stale.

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
  src/engine/            engine creation, graphics presets, dynamic resolution, shadows
  src/world/             scene, sky/IBL, materials, chunk streaming
  src/player/            controls, movement model, prediction, interpolation
  src/vehicle/           driving model, vehicle prediction, vehicle meshes
  src/network/           WebSocket transport, config fetch, latency simulation
  src/ui/                HUD
crates/
  game-protocol/         wire contracts, codec, validation, ts-rs export
  game-world/            test map, map loading/validation, polygon geometry
  game-gis/              OSM importer (UTM projection, procedural district, GLB/chunk export)
  game-assets/           procedural PBR textures and HDR sky for the client
  game-physics/          Rapier colliders and character controller
  game-player/           movement rules
  game-vehicle/          vehicle specs and driving model
  game-core/             ECS simulation, tick scheduler, simulation thread
  game-network/          sessions, input admission, snapshot delivery
  game-server/           Axum entrypoint, configuration
packages/game-types/     generated TypeScript contracts
infrastructure/docker/   Dockerfiles
assets/maps/mirpur10/    pinned OSM source, generated chunks, ODbL notice
docs/milestones/         milestone notes
```
