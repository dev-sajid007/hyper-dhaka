# Hyper Dhaka

**English** · [বাংলা](README.bn.md)

An original third-person open-world browser game inspired by Dhaka, with an authoritative Rust server. See [SPEC.md](SPEC.md) for the full specification.

**Current milestone: M11.** Money has somewhere to go. Every character has a wallet in taka (৳500 to start) and three shops near the spawn; press **F** to browse.
- **Tea stall:** cha, singara, jhalmuri, fuchka and biryani restore a new stamina meter that sprinting uses up.
- **Clothing stall:** shirts, a panjabi, trousers and a lungi that everyone sees you wearing.
- **Vehicle dealer:** buy your own CNG, car or bus, locked to you and called to your side from the inventory (**I**).

Errands now cost money up front (refunded with the pay). For signed-in players, everything is stored in PostgreSQL: balance, ledger, inventory, outfit, owned vehicles, and where you were standing (you resume there). Guests get a session-only wallet.

**M10:** there is work to do. Three people near the spawn offer jobs: walk up and press **F** to talk.
- **A shopkeeper:** parcel deliveries against the clock.
- **The CNG-stand dispatcher:** passenger rides. Stop next to the passenger, then drive them to their destination.
- **A neighbour:** market errands. Buy the shopping and bring it back.

Accepted jobs show in a job panel with a waypoint beacon, distance, timer and reward, and finishing quickly pays a bonus. Missions are private to each player and decided entirely by the server. Signed-in players' completed jobs and taka earned are stored in PostgreSQL (the M11 economy turns them into a balance).

**M09:** the district has people:
- **Daily routines:** several hundred residents keep routines on a shared game clock (one game day = 48 real minutes, shown on the HUD). Commuters go to work, students to school, shopkeepers open up, worshippers walk to the mosque at prayer times, and others run errands.
- **Navigation:** people walk a pedestrian graph generated from the map: sidewalks, footways and the middle of narrow lanes. They cross at zebra crossings, at the signal-controlled crossing in its pedestrian phase, or (about one in five) mid-block when traffic leaves a gap.
- **Reactions:** they keep apart from each other, step around players and get out of the way of vehicles. AI drivers brake for them.
- **Who is outdoors:** only people outdoors are simulated entities, so the streets are busiest at rush hour.

**M08:** the streets have traffic:
- **AI vehicles:** about 40 cars, CNGs and buses drive a left-hand-traffic lane graph generated from OpenStreetMap.
- **Junctions:** traffic stops at signalised stop lines (lights timed from the server tick, identical on every client), gives way at the Mirpur-10 roundabout and at minor junctions, and keeps junctions clear.
- **Players:** AI drivers brake for players and their vehicles. Walk up to a stopped AI vehicle and press **E** to take it.
- **New vehicle:** the city bus is drivable too.

**M07:** players sign in.
- **Accounts:** username and password accounts in PostgreSQL. Guest play stays available in development only.
- **Sessions:** a short-lived signed ticket opens the game connection. Signing in again elsewhere replaces the older session, and the client reconnects with backoff.
- **Interest management:** each client receives only the entities near it.
- **Nameplates** float over other players.
- **Load test:** a headless bot swarm measures the server ([results](docs/milestones/M07.md#load-test-2026-12-01)).

**M06:** there are drivable vehicles: a compact car and a CNG auto-rickshaw are parked near the spawns. Walk up, press **E** to drive (W/S throttle and brake, A/D steer, Space handbrake), and press **E** again to get out when slow. Driving is server-authoritative and client-predicted, with a chase camera and speedometer.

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

Notes, deviations and verification results: [M01](docs/milestones/M01.md), [M02](docs/milestones/M02.md), [M03](docs/milestones/M03.md), [M04](docs/milestones/M04.md), [M05](docs/milestones/M05.md), [M06](docs/milestones/M06.md), [M07](docs/milestones/M07.md), [M08](docs/milestones/M08.md), [M09](docs/milestones/M09.md), [M10](docs/milestones/M10.md), [M11](docs/milestones/M11.md).

## Requirements

| Tool | Version used | Notes |
|---|---|---|
| Rust | stable (verified on 1.100.1) | install via [rustup](https://rustup.rs) with `rustfmt` and `clippy` |
| Node.js | 24 | client tooling only |
| pnpm | 12 (`packageManager` pinned in `package.json`) | `corepack enable` installs it |
| Docker + Compose | optional | for `docker compose up --build` and the development database |
| PostgreSQL | 17 (any ≥ 13) | for accounts; without `DATABASE_URL` the server runs guests-only |

## Run natively

```bash
docker compose up -d postgres       # 127.0.0.1:55432 (development credentials)
cargo build --workspace
DATABASE_URL=postgres://hyper:hyper-dev-only@127.0.0.1:55432/hyper_dhaka \
  cargo run -p game-server          # http://127.0.0.1:8080 (run from the repo root)
```

Migrations run automatically at startup. Without `DATABASE_URL` the server starts guests-only.

In a second terminal:

```bash
pnpm install --frozen-lockfile
pnpm --filter game-client dev       # http://localhost:5173
```

Open http://localhost:5173, then create an account or choose **Play as guest**. Click the canvas to capture the mouse.

- **Returning visits** resume the session from an HttpOnly refresh cookie.
- **A second tab on the same account** replaces the first.
- **To see two players**, use two different accounts, or a guest at http://127.0.0.1:5173. That origin is a different site, so it does not share the cookie.

| Key | Action |
|---|---|
| W A S D / arrows | move |
| Mouse | orbit the camera (movement is relative to it) |
| Shift | sprint |
| Space | jump (handbrake while driving) |
| E | get into / out of a nearby vehicle; take a stopped AI vehicle |
| F | talk to a mission giver or shopkeeper; deliver, buy or hand over at a job's door |
| I | inventory: eat, wear, call your vehicle |
| 1 / 2, Esc | accept an offer / close the dialogue |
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
| `GAME_ENV` | `development` | `production` requires `GAME_AUTH_SECRET`, `DATABASE_URL`, secure cookies and `https://` origins, and refuses guests |
| `DATABASE_URL` | unset | PostgreSQL for accounts; unset = guests only |
| `GAME_AUTH_SECRET` | random per start | HMAC key for session tickets, at least 32 bytes (`openssl rand -base64 48`) |
| `GAME_ALLOW_GUESTS` | `true` (dev) / `false` (prod) | allow `POST /api/v1/auth/guest` |
| `GAME_COOKIE_SECURE` | `false` (dev) / `true` (prod) | mark the refresh cookie `Secure` |
| `GAME_TRUST_PROXY` | `false` | take the client IP for rate limits from `X-Forwarded-For` (behind a reverse proxy only) |
| `GAME_INTEREST_RADIUS` | `160` | metres around a player whose entities are sent to it (20–5000) |
| `GAME_TRAFFIC_VEHICLES` | `40` | AI vehicles kept on the roads of maps with a lane graph (0–500; 0 disables traffic) |
| `GAME_NPCS` | `120` | most pedestrians outdoors at once on maps with a walk graph (0–1000; 0 disables them); 5 residents per slot |
| `GAME_DAY_MINUTES` | `48` | real minutes per game day (1–1440) |
| `GAME_CLOCK_START` | `08:00` | game time of day when the server starts (`HH:MM`) |
| `GAME_METRICS` | `true` (dev) / `false` (prod) | serve `/metrics` |
| `RUST_LOG` | `info` | tracing filter |
| `VITE_WS_URL` | `ws://localhost:8080/ws` | client WebSocket URL; the HTTP API base is derived from it |

## HTTP endpoints

| Method | Path | Behavior |
|---|---|---|
| GET | `/healthz` | 200 while the process is up |
| GET | `/readyz` | 200 once the simulation thread runs, otherwise 503 |
| GET | `/api/v1/config` | protocol version, rates, movement rules, vehicles, auth options and the world layout (JSON) |
| POST | `/api/v1/auth/register` | `{username, password}` → session; sets the refresh cookie |
| POST | `/api/v1/auth/login` | same, for an existing account (rate-limited per IP and per username) |
| POST | `/api/v1/auth/refresh` | refresh cookie → new session ticket; rotates the cookie |
| POST | `/api/v1/auth/logout` | revokes the cookie's session family and clears it |
| POST | `/api/v1/auth/guest` | guest session (development only) |
| GET | `/api/v1/auth/me` | `Authorization: Bearer <ticket>` → user |
| GET | `/metrics` | simulation counters, Prometheus text (development) |
| GET | `/maps/<name>/…` | the active map's `manifest.json` and content-hashed chunk files |
| GET (upgrade) | `/ws` | realtime protocol (binary MessagePack); the `hello` must carry a session ticket |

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
- `traffic.<hash>.json`, the lane graph: lanes, junction connectors, conflicts, give-way priority and signal plans
- `walk.<hash>.json`, the pedestrian graph: sidewalks, shoulders, footways, marked, signal and informal crossings, and the doors of homes, workplaces, shops, schools, places of worship and transit stops

`cargo test` fails if the committed build is stale.

## Load test

```bash
cargo build --release -p game-server -p game-loadtest
GAME_MAX_CONNECTIONS=256 ./target/release/game-server &
./target/release/game-loadtest --bots 50 --secs 30
```

It joins N guest bots that random-walk. It then prints:

- bandwidth, snapshot size and entity counts per client
- ping RTT
- server step and snapshot fan-out time, read from `/metrics`

## Checks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
TEST_DATABASE_URL=postgres://hyper:hyper-dev-only@127.0.0.1:55432/hyper_dhaka cargo test --workspace
pnpm -r typecheck
pnpm -r test
pnpm --filter game-client build
```

Without `TEST_DATABASE_URL`, the PostgreSQL-backed tests print a notice and skip. CI always runs them.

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
  src/vehicle/           driving model, vehicle prediction, vehicle meshes (car, CNG, bus, lights)
  src/traffic/           signal timing and signal heads
  src/npc/               pedestrians: interpolation, nearest-first characters, outfits
  src/mission/           waypoint beacon and screen marker
  src/economy/           outfit colours, stamina gate, vehicle prompts
  src/network/           auth client, WebSocket transport with reconnect, config fetch, latency simulation
  src/ui/                sign-in screen, HUD, nameplates, mission dialogue / job panel / toasts
crates/
  game-protocol/         wire contracts, codec, validation, ts-rs export
  game-world/            test map, map loading/validation, polygon geometry
  game-gis/              OSM importer (UTM projection, procedural district, lane and walk graphs, GLB/chunk export)
  game-assets/           procedural PBR textures and HDR sky for the client
  game-physics/          Rapier colliders and character controller
  game-player/           movement rules
  game-vehicle/          vehicle specs and driving model
  game-traffic/          AI traffic: lane network, car following, junction rules, lane geometry
  game-npc/              pedestrians: walk-graph routing, daily schedules, crossing rules, avoidance
  game-mission/          missions: givers, job generation from map places, per-player stages
  game-economy/          catalogue, wallets, stamina, shop placement, persistence operations
  game-core/             ECS simulation, tick scheduler, simulation thread
  game-network/          sessions, ticket check, input admission, snapshot delivery
  game-auth/             Argon2id passwords, signed session tickets, refresh tokens, rate limits
  game-storage/          PostgreSQL: accounts, refresh tokens, missions, characters, ledger, inventory, vehicles (SQLx)
  game-server/           Axum entrypoint, auth endpoints, configuration
  game-loadtest/         headless bot swarm
migrations/              SQL migrations (embedded in the server binary)
packages/game-types/     generated TypeScript contracts
infrastructure/docker/   Dockerfiles
assets/maps/mirpur10/    pinned OSM source, generated chunks, ODbL notice
docs/milestones/         milestone notes
```
