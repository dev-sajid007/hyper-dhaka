// Game orchestration: fixed-step input/prediction, snapshot handling, render.
import {
  DefaultRenderingPipeline,
  ImageProcessingConfiguration,
  Quaternion,
  SSAO2RenderingPipeline,
} from "@babylonjs/core";
import type {
  EntityState,
  Input,
  MissionState,
  PublicConfig,
  ServerMessage,
  Snapshot,
  VehicleInfo,
  VehicleSpec,
  Welcome,
} from "@hyper-dhaka/game-types";
import { createEngine } from "./engine/createEngine";
import { DynamicResolution } from "./engine/dynamicResolution";
import { choosePreset, PRESETS, readStoredPreset, storePreset, type PresetName } from "./engine/graphics";
import { ShadowManager } from "./engine/shadows";
import type { AuthClient } from "./network/auth";
import type { ClientSettings } from "./network/config";
import { GameConnection } from "./network/connection";
import { Animator, MotionTracker, type AnimState } from "./player/animator";
import { CollisionBlocker, OrbitCamera } from "./player/camera";
import { Controls } from "./player/controls";
import { Humanoid, paletteFor } from "./player/humanoid";
import { InterpolationBuffer, ServerClock } from "./player/interpolation";
import { floorHeight, fromServer, wrapAngle, yawOfQuat, type CollisionPrism } from "./player/movement";
import { Predictor } from "./player/prediction";
import type { HudStore, JobView } from "./ui/hudStore";
import { Nameplates } from "./ui/nameplates";
import { outfitKey, outfitPalette, StaminaGate, vehiclePrompt } from "./economy/client";
import { MissionMarker } from "./mission/marker";
import { NpcCrowd } from "./npc/crowd";
import { SignalHeads } from "./traffic/signals";
import { fetchManifest, fetchTraffic, MapStreamer } from "./world/mapStream";
import { CASTER_LAYERS, fetchAssetIndex, layerOf } from "./world/materials";
import { createWorldScene } from "./world/scene";
import { capsuleOf, vehicleStateOf, type VehicleFootprint, type VehicleState } from "./vehicle/drive";
import { modelLabel, VehicleMesh } from "./vehicle/meshes";
import { VehiclePredictor } from "./vehicle/predictor";

const MAX_STEPS_PER_FRAME = 5;
const HUD_INTERVAL_MS = 250;
const PING_INTERVAL_MS = 1000;
const GROUND_EPS = 0.06;
const STREAM_INTERVAL_MS = 400;

interface Remote {
  avatar: Humanoid;
  outfit: string;
  name: string | null;
  seated: boolean;
  buffer: InterpolationBuffer;
  animator: Animator;
  tracker: MotionTracker;
}

interface RemoteVehicle {
  mesh: VehicleMesh;
  buffer: InterpolationBuffer;
  info: VehicleInfo;
  latest: EntityState;
}

/** Must match `TALK_RADIUS` in crates/game-mission. */
const TALK_RADIUS = 3;
/** Must match `ENTER_RADIUS` in crates/game-core. */
const ENTER_RADIUS = 3.5;
/** Must match `EXIT_MAX_SPEED` in crates/game-core. */
const EXIT_MAX_SPEED = 2;
const CHASE_DISTANCE = 7;
/** Mouse idle time after which the chase camera swings behind the vehicle (ms). */
const CHASE_RECENTRE_MS = 1200;

interface LocalAvatar {
  avatar: Humanoid;
  animator: Animator;
  lastFacing: number;
  lastSpeed: number;
}

export interface GameSession {
  settings: ClientSettings;
  config: PublicConfig;
  auth: AuthClient;
  /** Container for HTML nameplates (covers the canvas). */
  nameplateLayer: HTMLElement;
}

export async function startGame(canvas: HTMLCanvasElement, hud: HudStore, session: GameSession): Promise<() => void> {
  const { settings, config, auth } = session;
  hud.set({ lagMs: settings.latency.lagMs });

  const { engine, renderer } = await createEngine(canvas, settings.forceWebGL);
  hud.set({ renderer });
  const assets = await fetchAssetIndex();
  const { scene, camera, sun, materials, staticCasters } = createWorldScene(engine, config.world, assets);
  // The GPU can drop the context (driver reset, memory pressure). Babylon
  // restores resources when it comes back; tell the player meanwhile.
  engine.onContextLostObservable.add(() => hud.set({ detail: "graphics context lost — waiting for the GPU" }));
  engine.onContextRestoredObservable.add(() => hud.set({ detail: null }));
  const shadows = new ShadowManager(sun);
  for (const m of staticCasters) shadows.addCaster(m);
  const pipeline = new DefaultRenderingPipeline("main", true, scene, [camera]);
  pipeline.imageProcessingEnabled = true;
  pipeline.imageProcessing.toneMappingEnabled = true;
  pipeline.imageProcessing.toneMappingType = ImageProcessingConfiguration.TONEMAPPING_ACES;
  pipeline.imageProcessing.exposure = 1.0;
  pipeline.imageProcessing.contrast = 1.08;
  let ssao: SSAO2RenderingPipeline | null = null;
  const dynres = new DynamicResolution(60, 1, 1.5);
  const controls = new Controls(canvas);
  // Static geometry for prediction and camera collision; map prisms are
  // swapped in as chunks stream.
  const collision: {
    groundHalfExtent: number;
    obstacles: typeof config.world.obstacles;
    prisms: CollisionPrism[];
    players: { x: number; y: number; z: number }[];
    vehicles: VehicleFootprint[];
  } = {
    groundHalfExtent: config.world.groundHalfExtent,
    obstacles: config.world.obstacles,
    prisms: [],
    // Remote players and vehicles at their latest authoritative positions.
    players: [],
    vehicles: [],
  };
  const specs = new Map<string, VehicleSpec>(config.vehicles.map((v) => [v.model, v]));
  const orbit = new OrbitCamera(camera, new CollisionBlocker(() => collision));
  const footRadius = config.movement.capsuleRadius + config.movement.controllerOffset;

  let streamer: MapStreamer | null = null;
  let signals: SignalHeads | null = null;
  if (config.world.map) {
    const { manifest, base } = await fetchManifest(settings.apiBase, config.world.map);
    // Signals are decoration plus timing: a failed fetch must not stop the game.
    fetchTraffic(manifest, base)
      .then((net) => {
        if (net) signals = new SignalHeads(scene, shadows, net.junctions);
      })
      .catch((err: unknown) => console.warn("traffic network unavailable", err));
    streamer = new MapStreamer(scene, manifest, base, {
      material: (name) => materials.forMesh(name),
      meshes: (meshes, added) => {
        if (!added) return; // disposal removes casters automatically
        for (const m of meshes) {
          const layer = layerOf(m.name);
          if (layer && CASTER_LAYERS.has(layer)) shadows.addCaster(m);
        }
      },
      collisionChanged: () => {
        collision.prisms = streamer?.prisms ?? [];
      },
    });
    hud.set({ attribution: manifest.attribution, mapName: manifest.name });
  }

  let preset: PresetName = "medium";
  const crowd = new NpcCrowd(scene, shadows, config.movement);
  const marker = new MissionMarker(scene, session.nameplateLayer);
  let missionState: MissionState | null = null;
  const catalog = new Map(config.catalog.map((i) => [i.id, i]));
  const stamina = new StaminaGate();
  let myVehicles = new Set<number>();
  let localOutfit = "";
  hud.set({ catalog: config.catalog });
  const applyPreset = (name: PresetName) => {
    preset = name;
    const p = PRESETS[name];
    crowd.limit = p.npcAvatars;
    shadows.apply(p.shadows);
    streamer?.configure({ loadRadius: p.loadRadius, lod0Radius: p.lod0Radius });
    camera.maxZ = p.drawDistance;
    scene.fogDensity = config.world.map ? p.fogDensity : 0.002;
    pipeline.fxaaEnabled = p.fxaa;
    pipeline.samples = p.msaaSamples;
    if (p.ssao && !ssao) {
      ssao = new SSAO2RenderingPipeline("ssao", scene, { ssaoRatio: 0.5, blurRatio: 0.5 }, [camera]);
      ssao.radius = 1.5;
      ssao.totalStrength = 1.1;
      ssao.samples = 16;
      ssao.maxZ = 120;
    } else if (!p.ssao && ssao) {
      ssao.dispose();
      ssao = null;
    }
    materials.setAnisotropy(p.anisotropy);
    dynres.configure(p.targetFps, p.minScaling, p.maxScaling);
    engine.setHardwareScalingLevel(dynres.scaling);
    storePreset(name);
    hud.set({ preset: name, renderScale: 1 / dynres.scaling });
  };
  const query = new URLSearchParams(window.location.search).get("gfx");
  applyPreset(
    choosePreset(query, readStoredPreset(), {
      cores: navigator.hardwareConcurrency || 4,
      mobile: /Mobi|Android/i.test(navigator.userAgent),
    }),
  );
  hud.onPreset((name) => applyPreset(name));
  if (streamer && config.world.map) {
    const spawn = config.world.spawnPoints[0];
    if (spawn) streamer.update(spawn.x, spawn.z);
  }

  const remotes = new Map<number, Remote>();
  const vehicles = new Map<number, RemoteVehicle>();
  /** Vehicle the local player is driving (from the latest snapshot). */
  let seat: number | null = null;
  let vehiclePredictor: VehiclePredictor | null = null;
  let footDistance = orbit.distance;
  let clock = new ServerClock();
  const nameplates = new Nameplates(session.nameplateLayer);
  let welcome: Welcome | null = null;
  let predictor: Predictor | null = null;
  let local: LocalAvatar | null = null;
  let seq = 0;
  let accumulator = 0;
  let stepDt = 1 / config.tickRate;
  let interpDelayMs = (2 * 1000) / config.snapshotRate;
  let lastTick: number | null = null;
  const pings = new Map<number, number>();
  let nonce = 0;
  let rtt: number | null = null;

  const connection = new GameConnection(
    settings.wsUrl,
    {
      onState: (state, detail) => hud.set({ connection: state, detail: detail ?? null }),
      onWelcome: (w) => {
        // A reconnect gets a fresh entity: rebuild everything from snapshots.
        if (welcome) resetSession();
        welcome = w;
        stepDt = 1 / w.tickRate;
        interpDelayMs = (2 * 1000) / w.snapshotRate;
        hud.set({ playerId: w.playerId, playerName: w.name, guest: w.guest });
      },
      onMessage: (msg, at) => handleMessage(msg, at),
    },
    (force) => auth.ticket(force),
    settings.latency,
  );

  function resetSession(): void {
    for (const r of remotes.values()) r.avatar.dispose();
    remotes.clear();
    for (const v of vehicles.values()) v.mesh.dispose();
    vehicles.clear();
    local?.avatar.dispose();
    local = null;
    predictor = null;
    if (seat !== null) orbit.distance = footDistance;
    seat = null;
    vehiclePredictor = null;
    lastTick = null;
    clock = new ServerClock();
    pings.clear();
    nameplates.clear();
    collision.players = [];
    collision.vehicles = [];
    crowd.clear();
    missionState = null;
    marker.set(null);
    localOutfit = "";
    hud.set({ job: null, dialogue: null, shop: null });
  }

  function handleMessage(msg: ServerMessage, at: number): void {
    switch (msg.type) {
      case "snapshot":
        applySnapshot(msg, at);
        break;
      case "pong": {
        const sent = pings.get(msg.nonce);
        if (sent !== undefined) {
          pings.delete(msg.nonce);
          const sample = at - sent;
          rtt = rtt === null ? sample : rtt + (sample - rtt) * 0.2;
        }
        break;
      }
      case "error":
        hud.set({ detail: `${msg.code}: ${msg.message}` });
        break;
      case "missions": {
        missionState = msg;
        const a = msg.active;
        const stage = a ? a.stages[a.current] : undefined;
        marker.set(stage ? { x: stage.target.x, z: stage.target.z } : null);
        hud.set({ wallet: { completed: msg.completed, earned: msg.earned } });
        if (a) hud.set({ dialogue: null });
        break;
      }
      case "wallet":
        stamina.update(msg.stamina);
        myVehicles = new Set(msg.vehicles.flatMap((v) => (v.entity != null ? [v.entity] : [])));
        hud.set({ purse: msg, myVehicles: [...myVehicles] });
        break;
      case "shop":
        hud.set({ shop: msg, inventoryOpen: false });
        if (document.pointerLockElement) document.exitPointerLock();
        break;
      case "toast":
        hud.pushToast(msg.text, msg.tone);
        break;
      case "dialogue":
        hud.set({ dialogue: msg });
        // Free the mouse so the player can click an offer.
        if (document.pointerLockElement) document.exitPointerLock();
        break;
      case "missionNotice":
        hud.set({ notice: { ...msg, at: performance.now() }, dialogue: null });
        break;
      case "welcome":
        break;
    }
  }

  function applySnapshot(snap: Snapshot, at: number): void {
    if (!welcome) return;
    if (lastTick !== null && snap.tick < lastTick) return;
    lastTick = snap.tick;
    const serverMs = (snap.tick * 1000) / welcome.tickRate;
    clock.observe(serverMs, at);

    const present = new Set<number>();
    collision.players = snap.entities
      .filter((e) => e.kind === "player" && e.id !== welcome?.entityId && e.seat == null)
      .map((e) => e.position);
    collision.vehicles = snap.entities
      .filter((e) => e.kind === "vehicle" && e.vehicle)
      .map((e) => {
        const spec = specs.get(e.vehicle!.model);
        const c = spec ? capsuleOf(spec) : { radius: 0.9, half: 1.2 };
        return { id: e.id, x: e.position.x, z: e.position.z, yaw: yawOfQuat(e.rotation), radius: c.radius, half: c.half };
      });
    for (const e of snap.entities) {
      present.add(e.id);
      if (e.kind === "npc") crowd.apply(e, serverMs);
      else if (e.kind === "vehicle") applyVehicle(e, serverMs, snap.ackSeq);
      else if (e.id === welcome.entityId) applyLocal(e, snap.ackSeq);
      else applyRemote(e, serverMs);
    }
    for (const [id, r] of remotes) {
      if (!present.has(id) || snap.removed.includes(id)) {
        r.avatar.dispose();
        remotes.delete(id);
      }
    }
    crowd.prune(present, snap.removed);
    // Pedestrians are solid for local prediction, like other players.
    collision.players = collision.players.concat(crowd.positions());
    for (const [id, v] of vehicles) {
      if (!present.has(id) || snap.removed.includes(id)) {
        v.mesh.dispose();
        vehicles.delete(id);
      }
    }
  }

  function applyVehicle(e: EntityState, serverMs: number, ackSeq: number): void {
    const info = e.vehicle;
    const spec = info ? specs.get(info.model) : undefined;
    if (!info || !spec) return;
    let v = vehicles.get(e.id);
    if (!v) {
      v = { mesh: new VehicleMesh(scene, shadows, e.id, spec, info.colour), buffer: new InterpolationBuffer(), info, latest: e };
      vehicles.set(e.id, v);
    }
    v.info = info;
    v.latest = e;
    v.buffer.push(serverMs, e);
    if (vehiclePredictor?.vehicleId === e.id) vehiclePredictor.reconcile(e, ackSeq);
  }

  function applyLocal(e: EntityState, ackSeq: number): void {
    // Seat changes are server-authoritative (not predicted): switch modes.
    const newSeat = e.seat ?? null;
    if (newSeat !== seat) {
      seat = newSeat;
      if (seat !== null) {
        const v = vehicles.get(seat);
        const spec = v ? specs.get(v.info.model) : undefined;
        vehiclePredictor = v && spec ? new VehiclePredictor(seat, spec, vehicleStateOf(v.latest), collision, stepDt) : null;
        if (local) local.avatar.root.setEnabled(false);
        footDistance = orbit.distance;
        orbit.distance = Math.max(orbit.distance, CHASE_DISTANCE);
      } else {
        vehiclePredictor = null;
        if (local) local.avatar.root.setEnabled(true);
        orbit.distance = footDistance;
        // Back on foot: restart prediction from where the server put us.
        predictor = new Predictor(
          fromServer(e.position, e.velocity, yawOfQuat(e.rotation), config.movement, collision),
          config.movement,
          collision,
          stepDt,
        );
        return;
      }
    }
    if (seat !== null) return; // the vehicle predictor reconciles from the vehicle entity
    if (!predictor) {
      const facing = yawOfQuat(e.rotation);
      predictor = new Predictor(
        fromServer(e.position, e.velocity, facing, config.movement, collision),
        config.movement,
        collision,
        stepDt,
      );
      local = {
        avatar: new Humanoid(scene, shadows, "local", config.movement, outfitPalette(paletteFor(e.id), e.outfit, catalog)),
        animator: new Animator(),
        lastFacing: facing,
        lastSpeed: 0,
      };
      // Start with the camera behind the character.
      controls.yaw = facing;
      return;
    }
    // New clothes: rebuild the character with the new colours.
    const key = outfitKey(e.outfit);
    if (local && key !== localOutfit) {
      localOutfit = key;
      local.avatar.dispose();
      local.avatar = new Humanoid(scene, shadows, "local", config.movement, outfitPalette(paletteFor(e.id), e.outfit, catalog));
    }
    predictor.reconcile(e, ackSeq);
  }

  function applyRemote(e: EntityState, serverMs: number): void {
    let r = remotes.get(e.id);
    if (!r) {
      r = {
        avatar: new Humanoid(scene, shadows, `remote-${e.id}`, config.movement, outfitPalette(paletteFor(e.id), e.outfit, catalog)),
        outfit: outfitKey(e.outfit),
        name: null,
        seated: false,
        buffer: new InterpolationBuffer(),
        animator: new Animator(),
        tracker: new MotionTracker(),
      };
      remotes.set(e.id, r);
    }
    const key = outfitKey(e.outfit);
    if (key !== r.outfit) {
      r.outfit = key;
      r.avatar.dispose();
      r.avatar = new Humanoid(scene, shadows, `remote-${e.id}`, config.movement, outfitPalette(paletteFor(e.id), e.outfit, catalog));
    }
    r.buffer.push(serverMs, e);
    r.name = e.name ?? null;
    // Passengers ride inside their vehicle: hide the walking figure.
    r.seated = e.seat != null;
    r.avatar.root.setEnabled(!r.seated);
  }

  function fixedStep(): void {
    if (!predictor || connection.state !== "connected") return;
    const sample = controls.sample();
    // Out of breath: the server ignores sprint, so do not predict it.
    if (!stamina.allows) sample.sprint = false;
    seq += 1;
    const input: Input = { seq, ...sample };
    if (vehiclePredictor) vehiclePredictor.applyLocal(input);
    else if (seat === null) predictor.applyLocal(input);
    connection.send({ type: "input", ...input });
  }

  /** Nearest free vehicle within reach of the local player, for the HUD prompt. */
  function nearbyVehicle(): RemoteVehicle | null {
    if (!predictor || seat !== null) return null;
    let best: RemoteVehicle | null = null;
    let bestD = ENTER_RADIUS;
    for (const v of vehicles.values()) {
      if (v.info.driver != null) continue;
      // Moving traffic cannot be boarded (mirrors the server rule).
      if (v.info.ai && Math.abs(v.info.speed) > EXIT_MAX_SPEED) continue;
      const d = Math.hypot(v.latest.position.x - predictor.state.x, v.latest.position.z - predictor.state.z);
      if (d <= bestD) {
        bestD = d;
        best = v;
      }
    }
    return best;
  }

  // Streaming runs on a timer, not the render loop, so a throttled or
  // stalled tab still loads the world around the player.
  const streamTimer = window.setInterval(() => {
    if (!streamer) return;
    const at = vehiclePredictor?.state ?? predictor?.state ?? config.world.spawnPoints[0];
    if (at) streamer.update(at.x, at.z);
  }, STREAM_INTERVAL_MS);

  const pingTimer = window.setInterval(() => {
    if (connection.state !== "connected") return;
    nonce = (nonce + 1) >>> 0;
    pings.set(nonce, performance.now());
    if (pings.size > 10) pings.delete(pings.keys().next().value as number);
    connection.send({ type: "ping", nonce });
  }, PING_INTERVAL_MS);

  let hudAt = 0;
  let localAnim: AnimState = "idle";
  const facingQuat = new Quaternion();
  const setFacing = (avatar: Humanoid, facing: number) => {
    Quaternion.RotationYawPitchRollToRef(facing, 0, 0, facingQuat);
    avatar.root.rotationQuaternion?.copyFrom(facingQuat);
  };
  const isGrounded = (p: { x: number; y: number; z: number }, vy: number) =>
    p.y - floorHeight(collision, p.x, p.z, footRadius, p.y + GROUND_EPS) <= GROUND_EPS && vy < 0.5;

  engine.runRenderLoop(() => {
    const frameDt = Math.min(engine.getDeltaTime() / 1000, 0.25);
    accumulator += frameDt;
    let steps = 0;
    while (accumulator >= stepDt && steps < MAX_STEPS_PER_FRAME) {
      fixedStep();
      accumulator -= stepDt;
      steps += 1;
    }
    if (steps === MAX_STEPS_PER_FRAME) accumulator = 0;

    const now = performance.now();
    const scaled = dynres.sample(engine.getDeltaTime());
    if (scaled !== null) engine.setHardwareScalingLevel(scaled);
    orbit.zoom(controls.consumeZoom());
    const alphaStep = accumulator / stepDt;
    let driving: VehicleState | null = null;
    if (vehiclePredictor) {
      driving = vehiclePredictor.renderPose(alphaStep, frameDt);
      // Chase camera: swing behind the vehicle when the mouse is idle.
      if (now - controls.lastLookAt > CHASE_RECENTRE_MS && Math.abs(driving.speed) > 1) {
        const behind = driving.speed >= 0 ? driving.yaw : driving.yaw + Math.PI;
        controls.yaw = wrapAngle(controls.yaw + wrapAngle(behind - controls.yaw) * (1 - Math.exp(-2.5 * frameDt)));
      }
      orbit.update({ x: driving.x, y: 0.3, z: driving.z }, controls.yaw, controls.pitch, frameDt);
    } else if (predictor && local && seat === null) {
      const alpha = accumulator / stepDt;
      const p = predictor.renderPosition(alpha, frameDt);
      const facing = predictor.renderFacing(alpha);
      local.avatar.root.position.set(p.x, p.y, p.z);
      setFacing(local.avatar, facing);
      const v = predictor.velocity;
      const speed = Math.hypot(v.x, v.z);
      const dt = Math.max(frameDt, 1e-4);
      const pose = local.animator.update(
        {
          speed,
          vy: v.y,
          grounded: predictor.state.grounded,
          turnRate: wrapAngle(facing - local.lastFacing) / dt,
          accel: (speed - local.lastSpeed) / dt,
        },
        frameDt,
      );
      local.lastFacing = facing;
      local.lastSpeed = speed;
      local.avatar.apply(pose);
      localAnim = local.animator.state;
      orbit.update(p, controls.yaw, controls.pitch, frameDt);
      // Fade the character out as the camera is pushed into it by walls.
      local.avatar.setOpacity((orbit.boomLength - 0.7) / 0.9);
    }
    const serverNow = clock.now(now);
    for (const [id, v] of vehicles) {
      if (driving && id === vehiclePredictor?.vehicleId) {
        v.mesh.update(driving.x, driving.z, driving.yaw, driving.steer, driving.speed, frameDt);
        continue;
      }
      const s = serverNow !== null ? v.buffer.sample(serverNow - interpDelayMs) : null;
      if (!s) continue;
      v.mesh.update(s.position.x, s.position.z, yawOfQuat(s.rotation), v.info.steer, v.info.speed, frameDt);
      v.mesh.setLights(v.info.brake ?? false, v.info.indicator ?? 0, now);
    }
    // Lights follow the (interpolated) server clock everyone shares.
    if (signals && serverNow !== null) signals.update(serverNow - interpDelayMs);
    nameplates.begin();
    if (serverNow !== null) {
      for (const [id, r] of remotes) {
        const s = r.buffer.sample(serverNow - interpDelayMs);
        if (!s) continue;
        if (r.name && !r.seated) nameplates.show(id, r.name, s.position, scene, camera);
        r.avatar.root.position.set(s.position.x, s.position.y, s.position.z);
        const facing = yawOfQuat(s.rotation);
        setFacing(r.avatar, facing);
        const sig = r.tracker.update(s.position, facing, frameDt);
        r.avatar.apply(r.animator.update({ ...sig, grounded: isGrounded(s.position, sig.vy) }, frameDt));
      }
    }

    const focus = vehiclePredictor?.state ?? predictor?.state ?? { x: 0, z: 0 };
    crowd.update(now, serverNow !== null ? serverNow - interpDelayMs : null, focus, frameDt, isGrounded);
    if (serverNow !== null) {
      for (const n of crowd.named(serverNow - interpDelayMs)) nameplates.show(n.id, n.name, n.pos, scene, camera);
    }
    marker.update(scene, camera, focus);
    nameplates.end((id) => remotes.has(id) || crowd.has(id));
    scene.render();

    if (now - hudAt > HUD_INTERVAL_MS) {
      hudAt = now;
      hud.set({
        fps: engine.getFps(),
        serverTick: lastTick,
        rttMs: rtt,
        players: remotes.size + (predictor ? 1 : 0),
        npcs: crowd.count,
        clock: serverNow !== null ? clockText(serverNow) : null,
        pointerLocked: controls.pointerLocked,
        correctionM: predictor?.lastCorrection ?? 0,
        anim: localAnim,
        chunks: streamer
          ? `${streamer.lodCounts[0]}+${streamer.lodCounts[1]}${streamer.pendingCount ? ` (+${streamer.pendingCount})` : ""}`
          : "—",
        renderScale: 1 / dynres.scaling,
        job: jobView(serverNow),
        ...vehicleHud(),
      });
    }
  });

  /** Game time of day as HH:MM (from the shared server clock). */
  function clockText(serverMs: number): string {
    const c = config.clock;
    const minute = Math.floor((c.startMinute + (serverMs / c.dayLengthMs) * 1440) % 1440);
    return `${String(Math.floor(minute / 60)).padStart(2, "0")}:${String(minute % 60).padStart(2, "0")}`;
  }

  /** The active job for the HUD: stages, distance to the target, time left. */
  function jobView(serverNow: number | null): JobView | null {
    const a = missionState?.active;
    if (!a) return null;
    const stage = a.stages[a.current];
    const at = vehiclePredictor?.state ?? predictor?.state;
    return {
      kind: a.kind,
      title: a.title,
      stages: a.stages.map((st, i) => ({ text: st.text, done: i < a.current, current: i === a.current })),
      distanceM: stage && at ? Math.hypot(stage.target.x - at.x, stage.target.z - at.z) : null,
      secondsLeft: a.deadlineMs != null && serverNow !== null ? (a.deadlineMs - serverNow) / 1000 : null,
      reward: a.reward,
      bonus: a.bonus,
      cargo: a.cargo ?? null,
    };
  }

  /** "F — …" when a giver or a talk target is in reach on foot. */
  function talkPrompt(): string | null {
    if (!predictor || seat !== null) return null;
    const me = predictor.state;
    const a = missionState?.active;
    const stage = a?.stages[a.current];
    if (stage && stage.goal === "interact" && Math.hypot(stage.target.x - me.x, stage.target.z - me.z) <= stage.radius) {
      return `F — ${stage.text.replace(/ \(F\)$/, "")}`;
    }
    for (const g of crowd.givers()) {
      if (Math.hypot(g.x - me.x, g.z - me.z) <= TALK_RADIUS) return `F — Talk to ${g.name}`;
    }
    return null;
  }

  function vehicleHud(): { prompt: string | null; speedKmh: number | null } {
    const talk = talkPrompt();
    if (talk) return { prompt: talk, speedKmh: null };
    if (vehiclePredictor) {
      const kmh = Math.abs(vehiclePredictor.state.speed) * 3.6;
      const prompt = Math.abs(vehiclePredictor.state.speed) <= EXIT_MAX_SPEED ? "E — Get out" : null;
      return { prompt, speedKmh: kmh };
    }
    const near = nearbyVehicle();
    if (!near) return { prompt: null, speedKmh: null };
    const label = modelLabel(near.info.model);
    if (near.info.ai) return { prompt: `E — Take ${label}`, speedKmh: null };
    return { prompt: vehiclePrompt(label, near.info.owned ?? false, myVehicles.has(near.mesh.id)), speedKmh: null };
  }

  const onResize = () => engine.resize();
  window.addEventListener("resize", onResize);
  connection.connect();
  hud.setActions({
    accept: (offer) => connection.send({ type: "mission", action: "accept", offer }),
    decline: () => {
      hud.set({ dialogue: null });
      connection.send({ type: "mission", action: "decline", offer: null });
    },
    abandon: () => connection.send({ type: "mission", action: "abandon", offer: null }),
    buy: (item, qty) => connection.send({ type: "shop", action: "buy", item, qty, vehicle: null }),
    useItem: (item) => connection.send({ type: "shop", action: "use", item, qty: null, vehicle: null }),
    equip: (item) => connection.send({ type: "shop", action: "equip", item, qty: null, vehicle: null }),
    callVehicle: (vehicle) => connection.send({ type: "shop", action: "callVehicle", item: null, qty: null, vehicle }),
    closeShop: () => {
      hud.set({ shop: null });
      connection.send({ type: "shop", action: "close", item: null, qty: null, vehicle: null });
    },
    reconnect: () => connection.connect(),
    logout: () => {
      connection.close();
      void auth.logout().finally(() => window.location.reload());
    },
  });

  // Debug hook for manual and automated verification in the browser.
  (window as unknown as { __hyperDhaka?: unknown }).__hyperDhaka = {
    scene,
    get predicted() {
      return predictor?.state ?? null;
    },
    get remotes() {
      return [...remotes.keys()];
    },
    get correction() {
      return predictor?.lastCorrection ?? null;
    },
    get streaming() {
      return streamer
        ? { loaded: streamer.loadedCount, pending: streamer.pendingCount, lods: streamer.lodCounts, prisms: collision.prisms.length }
        : null;
    },
    get graphics() {
      return { preset, scaling: dynres.scaling, casters: shadows.casterCount };
    },
    setPreset(name: PresetName) {
      applyPreset(name);
    },
    get anim() {
      return local?.animator.state ?? null;
    },
    get camera() {
      return { distance: orbit.distance, boom: orbit.boomLength, yaw: controls.yaw, pitch: controls.pitch };
    },
    setCamera(yaw: number, pitch: number) {
      controls.yaw = yaw;
      controls.pitch = pitch;
    },
    get welcome() {
      return welcome;
    },
    get seat() {
      return seat;
    },
    get vehicles() {
      return [...vehicles.values()].map((v) => ({ id: v.mesh.id, model: v.info.model, driver: v.info.driver, x: v.latest.position.x, z: v.latest.position.z }));
    },
    get driving() {
      return vehiclePredictor?.state ?? null;
    },
    get signals() {
      return signals ? { heads: signals.count, shown: signals.shown() } : null;
    },
    get missions() {
      return missionState;
    },
    get givers() {
      return crowd.givers();
    },
    get npcs() {
      return { known: crowd.count, rendered: crowd.rendered };
    },
    get traffic() {
      return [...vehicles.values()].filter((v) => v.info.ai).length;
    },
  };

  return () => {
    window.clearInterval(pingTimer);
    window.clearInterval(streamTimer);
    window.removeEventListener("resize", onResize);
    connection.close();
    nameplates.clear();
    streamer?.dispose();
    signals?.dispose();
    marker.dispose();
    shadows.dispose();
    controls.dispose();
    engine.dispose();
  };
}
