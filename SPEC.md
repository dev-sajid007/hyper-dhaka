# Hyper Dhaka — Technical Specification

**Version:** 0.1.0 | **Status:** Proposed | **Platform:** Desktop web browser

## 1. Product vision
Build an original, realistic, third-person open-world game inspired by Dhaka, Bangladesh. Players explore urban streets, drive local vehicles, interact with NPCs, complete missions and eventually participate in a persistent multiplayer economy. The game is inspired by open-world gameplay conventions, not a reproduction of GTA assets, branding or code.

## 2. Scope and priorities
- M01: playable multiplayer foundation with a small test scene, walking, camera, collisions and authoritative movement.
- Initial vertical slice: a roughly 500 × 500 m Mirpur-10-inspired district, one drivable car, pedestrian and traffic simulation, one delivery mission and day/night lighting.
- Later: larger districts, CNGs, buses, rickshaws, bikes, shops, economy, weather, voice chat and AI citizens.
- Non-goals for M01: full Dhaka map, photorealistic assets, production authentication, vehicles, AI LLM integration, microservices and mobile support.

## 3. Technology stack
| Layer | Choice |
|---|---|
| Client | TypeScript, Vite, Babylon.js, React HUD |
| Rendering | WebGPU when supported; WebGL 2 fallback |
| Server | Rust stable, Axum, Tokio |
| Simulation | bevy_ecs, rapier3d, fixed-step simulation |
| Networking | Secure WebSocket, MessagePack (rmp-serde) |
| Contracts | Serde, ts-rs for generated TypeScript types |
| Persistence | PostgreSQL, SQLx (introduced when persistent accounts are needed) |
| Optional infrastructure | Redis, S3-compatible asset storage, Nginx |
| Assets | Blender, glTF/GLB, KTX2 textures, licensed audio |
| Tooling | Cargo workspace, pnpm workspace, Docker Compose, GitHub Actions |

Use compatible stable dependency versions and commit Cargo.lock and pnpm-lock.yaml. Do not introduce Node.js as a game backend; Node.js is client tooling only.

## 4. Architecture
```mermaid
graph TD
  C[Browser: Babylon.js + React] -->|HTTPS / WSS| A[Axum gateway]
  A --> N[Session and protocol layer]
  N --> S[Authoritative simulation loop]
  S --> E[ECS world]
  E --> P[Rapier physics]
  S --> R[Snapshot replication]
  R --> C
  S --> D[Persistence adapter - later]
  D --> PG[(PostgreSQL)]
  C --> CDN[Static assets / CDN - later]
```

Start with a modular monolith. The simulation owns mutable world state on a dedicated task/thread; network tasks send bounded input commands and receive immutable snapshots. Avoid holding locks across await points. Separate persistence and expensive jobs from the simulation loop. Use spatial interest management before expanding player count.

## 5. Repository layout
```text
dhaka-world/
  apps/
    game-client/
      src/{engine,world,player,network,ui,assets}/
    admin-panel/                 # later
  crates/
    game-server/                 # Axum entrypoint, configuration
    game-core/                   # ECS, tick scheduling, entity lifecycle
    game-protocol/               # wire contracts, versioning
    game-network/                # connection, input queues, replication
    game-physics/                # Rapier integration
    game-world/                  # map/chunk definitions
    game-player/                 # movement and player lifecycle
    game-vehicle/                # later
    game-traffic/                # later
    game-npc/                    # later
    game-mission/                # later
    game-economy/                # later
    game-auth/                   # later
    game-storage/                # later
  packages/game-types/           # generated TS contracts
  assets/{maps,buildings,vehicles,characters,textures,audio}/
  infrastructure/{docker,nginx}/
  migrations/
  docs/milestones/
  Cargo.toml
  pnpm-workspace.yaml
  docker-compose.yml
  .env.example
  SPEC.md
```
Create only the crates needed by the current milestone. Keep dependencies acyclic; core logic must not depend on HTTP or database implementations.

## 6. Gameplay design
Third-person camera, WASD movement, mouse look, sprint, jump, interaction and vehicle entry/exit. Later missions include delivery, passenger pickup and market errands. Vehicle classes include car, motorcycle, CNG, bus and rickshaw. Local ambience includes Bangla signs, metro pillars, roadside stalls, horns and rain. NPCs use schedules, navigation and finite-state behavior first; optional LLM dialogue must never control authoritative physics or economy directly.

## 7. World and GIS pipeline
1. Import licensed OpenStreetMap extracts for an explicitly bounded district.
2. Transform WGS84 coordinates into a local metric coordinate frame (e.g. UTM zone 46N), with an origin near the district center.
3. Generate roads, intersections, building footprints, sidewalks and collision proxies.
4. Apply original or licensed facade assets, height estimates and manually authored landmarks.
5. Export versioned chunk manifests and GLB meshes; separate render meshes from colliders.
6. Stream nearby chunks and unload distant ones; use a floating origin if required at larger scales.

Proposed chunk size: 128 m; tune using profiling. Map data is not a photorealistic city model. Preserve OSM attribution and comply with ODbL obligations; use licensed extracts or a compliant provider rather than bulk downloading public map tiles. Review separate asset and imagery licenses before redistribution.

## 8. Graphics and performance
Use PBR materials, HDR environment lighting, cascaded or bounded shadow maps, baked ambient occlusion, LODs, instancing, frustum culling, compressed textures, dynamic resolution and graphics presets. Introduce rain, wet-road materials, reflections and bloom only after the basic scene is performant. Keep React outside the per-frame simulation/render loop.

Targets (not measured guarantees): 60 FPS on a suitable desktop GPU at 1080p medium, 30 FPS on low settings, 30 Hz server tick, 20 Hz snapshots, 20–50 players per zone after load testing. M01 requires only two simultaneous clients. Record hardware, browser, scene complexity, frame time and network conditions with each benchmark. Use a fixed physics timestep of 1/30 s and cap catch-up steps. Schedule 20 Hz snapshots using an independent accumulator (not integer tick division).

## 9. Authoritative networking
- Clients transmit inputs, never trusted positions, currency or rewards.
- Server validates session, monotonic sequence, finite values, input bounds and rate limits; applies input at fixed ticks.
- Client predicts local movement, reconciles acknowledged inputs and interpolates remote entities.
- Use the same movement rules and coordinate conventions on both sides. Rapier WASM may be introduced for client prediction; do not assume cross-platform bitwise determinism.
- M01 uses full snapshots; later add delta snapshots and interest management. WebSocket is reliable/ordered; use bounded queues and disconnect persistently slow consumers to prevent stale backlog.
- World coordinate convention: meters, Y-up, right-handed; configure Babylon.js accordingly. Angles in radians, time in milliseconds on the wire.

### 9.1 Protocol v1
MessagePack maps with string field names; protocol version is explicit. Integer IDs and counters must fit JavaScript safe-integer range or be represented as strings. UUIDs are strings.

| Direction | Type | Payload |
|---|---|---|
| C→S | hello | version, optional session ticket |
| S→C | welcome | version, playerId, tickRate, snapshotRate |
| C→S | input | seq, moveX, moveZ, yaw, jump, sprint |
| S→C | snapshot | tick, ackSeq, entities[] |
| S→C | error | code, message |
| C→S / S→C | ping / pong | nonce |

Entity state: id, kind, position{x,y,z}, rotation quaternion{x,y,z,w}, velocity{x,y,z}. Snapshot ackSeq is specific to the receiving client. Cap input message size at 4 KiB and input rate at 60/s per session (configurable). Reject malformed frames and incompatible versions. Define explicit disconnect and reconnect behavior; M01 reconnect creates a fresh guest entity.

### 9.2 HTTP endpoints
| Method | Path | Behavior |
|---|---|---|
| GET | /healthz | liveness |
| GET | /readyz | simulation readiness |
| GET | /api/v1/config | public protocol and world configuration |
| GET (upgrade) | /ws | realtime connection |

Production account, session, inventory and mission endpoints are deferred until their respective milestones.

## 10. Persistence model (future)
PostgreSQL tables: users, characters, character_state, vehicles, vehicle_ownership, items, inventory_entries, missions, mission_progress, economy_ledger, world_zones. Use UUID primary keys, foreign keys, UTC timestamps and transactional integer currency values. Economy operations require idempotency keys; balances must not be client-controlled. Persist checkpoint state asynchronously, not every tick. Redis is optional for distributed sessions and cache; it is not the source of truth for balances.

## 11. Security and operations
WSS/HTTPS in production; validate WebSocket Origin against configured allowed origins, use short-lived authenticated session tickets when accounts are introduced, cap connections and messages, isolate guest development mode from public production, sanitize logs, and never expose secrets to the browser. Validate asset manifests and restrict asset origins. Add structured tracing, tick duration, queue depth, snapshot size, connection counts and error metrics. Use graceful shutdown and explicit configuration validation. Deploy static client separately from Rust server behind Nginx; configure WebSocket upgrade and timeouts. Add backups when persistence is introduced.

## 12. Milestone roadmap
| ID | Deliverable |
|---|---|
| M01 | Rust + browser foundation, test map, two-player sync |
| M02 | Polished third-person controller, animations, camera collision |
| M03 | GIS import and procedural Dhaka district |
| M04 | Realistic environment assets and graphics presets |
| M05 | Expanded server physics and collision validation |
| M06 | Vehicles and enter/exit system |
| M07 | Production multiplayer, authentication, prediction and interest management |
| M08 | Traffic lanes, signals and vehicle AI |
| M09 | Pedestrian navigation and NPC schedules |
| M10 | Missions and interaction UI |
| M11 | Persistent economy, shops, inventory |
| M12 | Weather, day/night, environmental audio |
| M13 | Optional AI citizens and proximity voice |
| M14 | District streaming and performance/load optimization |
| M15 | Production deployment and operational readiness |

## 13. M01 implementation contract
### 13.1 Deliverables
- Cargo and pnpm workspaces; minimal crates and client application.
- Axum server on port 8080, Vite client on 5173; configurable bind addresses and WS URL.
- Headless ECS simulation with a flat ground plane, static obstacles and two distinct spawn locations.
- Rapier player capsule, gravity, ground collision, bounded movement; third-person camera and basic lighting.
- Guest session lifecycle, MessagePack protocol, entity spawn/despawn, input and full snapshots.
- Local input prediction (simple movement model), reconciliation and remote interpolation.
- React HUD: connection state, player ID, FPS and server tick.
- Docker Compose development setup and README with native commands; no database or Redis requirement.

### 13.2 Execution order
1. Scaffold workspaces and CI; add health endpoints.
2. Define protocol and generated TypeScript types; add round-trip fixtures.
3. Implement fixed-step world and collision test fixtures.
4. Add network sessions, bounded queues, validated inputs and snapshots.
5. Build Babylon scene and controls; connect HUD and networking.
6. Implement smoothing/reconciliation; test two clients, disconnects and malformed packets.
7. Document and verify fresh-clone setup.

### 13.3 Development commands (expected repository interface)
```bash
cargo build --workspace
cargo test --workspace
cargo run -p game-server
# separate terminal
pnpm install --frozen-lockfile
pnpm --filter game-client dev
# optional, after compose configuration exists
docker compose up --build
```
Environment example: GAME_BIND=127.0.0.1:8080, GAME_TICK_HZ=30, GAME_SNAPSHOT_HZ=20, GAME_ALLOWED_ORIGINS=http://localhost:5173, VITE_WS_URL=ws://localhost:8080/ws. Container bind may be 0.0.0.0; publish development ports to loopback by default.

### 13.4 Acceptance criteria
- Fresh clone builds using documented toolchain and commands.
- Health returns HTTP 200; readiness reflects simulation startup.
- Two browser tabs connect, receive distinct player IDs and see each other move.
- Players cannot pass through test walls or fall through ground during normal movement.
- Server ignores duplicate/out-of-order inputs and rejects invalid values, oversized messages and incompatible versions.
- Disconnect removes the entity and broadcasts removal in a subsequent snapshot.
- Artificial latency test demonstrates interpolation and correction without persistent divergence.
- Unit tests cover protocol, movement, tick scheduling and input validation; integration tests cover two sessions and disconnect.
- cargo fmt --check, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace, client typecheck and build pass.
- No TODO placeholders or mocked networking in the M01 critical path. Later milestone systems must not be implemented prematurely.

## 14. Risks and decisions
Realistic graphics depend primarily on assets, lighting and GPU budget rather than Rust backend performance. OSM coverage and building heights may be incomplete. A full GTA-scale city is outside the initial scope. Browser networking and device capabilities vary; test WebGPU and WebGL 2 independently. Initial district, title, ports, tick rates, chunk size, modular-monolith architecture and player targets are proposed defaults, subject to profiling and product approval.

## 15. Instructions for coding agents
Read this specification before editing. Implement M01 only. Produce a short implementation plan, then create runnable code, tests, configuration and documentation. Prefer small vertical slices, explicit errors, typed contracts and reproducible commands. Do not claim a test or benchmark passed unless actually executed. Document deviations and unresolved blockers. Stop after M01 acceptance criteria are satisfied or report precisely which criteria remain unmet.
