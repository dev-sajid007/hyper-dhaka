// Game orchestration: fixed-step input/prediction, snapshot handling, render.
import {
  DefaultRenderingPipeline,
  ImageProcessingConfiguration,
  Quaternion,
  SSAO2RenderingPipeline,
} from "@babylonjs/core";
import type { EntityState, Input, PublicConfig, ServerMessage, Snapshot, Welcome } from "@hyper-dhaka/game-types";
import { createEngine } from "./engine/createEngine";
import { DynamicResolution } from "./engine/dynamicResolution";
import { choosePreset, PRESETS, readStoredPreset, storePreset, type PresetName } from "./engine/graphics";
import { ShadowManager } from "./engine/shadows";
import { clientSettings, fetchPublicConfig } from "./network/config";
import { GameConnection } from "./network/connection";
import { Animator, MotionTracker, type AnimState } from "./player/animator";
import { CollisionBlocker, OrbitCamera } from "./player/camera";
import { Controls } from "./player/controls";
import { Humanoid, paletteFor } from "./player/humanoid";
import { InterpolationBuffer, ServerClock } from "./player/interpolation";
import { floorHeight, fromServer, wrapAngle, yawOfQuat, type CollisionPrism } from "./player/movement";
import { Predictor } from "./player/prediction";
import type { HudStore } from "./ui/hudStore";
import { fetchManifest, MapStreamer } from "./world/mapStream";
import { CASTER_LAYERS, fetchAssetIndex, layerOf } from "./world/materials";
import { createWorldScene } from "./world/scene";

const MAX_STEPS_PER_FRAME = 5;
const HUD_INTERVAL_MS = 250;
const PING_INTERVAL_MS = 1000;
const GROUND_EPS = 0.06;
const STREAM_INTERVAL_MS = 400;

interface Remote {
  avatar: Humanoid;
  buffer: InterpolationBuffer;
  animator: Animator;
  tracker: MotionTracker;
}

interface LocalAvatar {
  avatar: Humanoid;
  animator: Animator;
  lastFacing: number;
  lastSpeed: number;
}

export async function startGame(canvas: HTMLCanvasElement, hud: HudStore): Promise<() => void> {
  const settings = clientSettings();
  hud.set({ lagMs: settings.latency.lagMs });
  let config: PublicConfig;
  try {
    config = await fetchPublicConfig(settings.apiBase);
  } catch (err) {
    hud.set({ connection: "error", detail: `cannot reach server at ${settings.apiBase}` });
    throw err;
  }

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
  } = {
    groundHalfExtent: config.world.groundHalfExtent,
    obstacles: config.world.obstacles,
    prisms: [],
    // Remote players at their latest authoritative positions.
    players: [],
  };
  const orbit = new OrbitCamera(camera, new CollisionBlocker(() => collision));
  const footRadius = config.movement.capsuleRadius + config.movement.controllerOffset;

  let streamer: MapStreamer | null = null;
  if (config.world.map) {
    const { manifest, base } = await fetchManifest(settings.apiBase, config.world.map);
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
  const applyPreset = (name: PresetName) => {
    preset = name;
    const p = PRESETS[name];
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
  const clock = new ServerClock();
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
        welcome = w;
        stepDt = 1 / w.tickRate;
        interpDelayMs = (2 * 1000) / w.snapshotRate;
        hud.set({ playerId: w.playerId });
      },
      onMessage: (msg, at) => handleMessage(msg, at),
    },
    settings.latency,
  );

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
    collision.players = snap.entities.filter((e) => e.id !== welcome?.entityId).map((e) => e.position);
    for (const e of snap.entities) {
      present.add(e.id);
      if (e.id === welcome.entityId) applyLocal(e, snap.ackSeq);
      else applyRemote(e, serverMs);
    }
    for (const [id, r] of remotes) {
      if (!present.has(id) || snap.removed.includes(id)) {
        r.avatar.dispose();
        remotes.delete(id);
      }
    }
  }

  function applyLocal(e: EntityState, ackSeq: number): void {
    if (!predictor) {
      const facing = yawOfQuat(e.rotation);
      predictor = new Predictor(
        fromServer(e.position, e.velocity, facing, config.movement, collision),
        config.movement,
        collision,
        stepDt,
      );
      local = {
        avatar: new Humanoid(scene, shadows, "local", config.movement, paletteFor(e.id)),
        animator: new Animator(),
        lastFacing: facing,
        lastSpeed: 0,
      };
      // Start with the camera behind the character.
      controls.yaw = facing;
      return;
    }
    predictor.reconcile(e, ackSeq);
  }

  function applyRemote(e: EntityState, serverMs: number): void {
    let r = remotes.get(e.id);
    if (!r) {
      r = {
        avatar: new Humanoid(scene, shadows, `remote-${e.id}`, config.movement, paletteFor(e.id)),
        buffer: new InterpolationBuffer(),
        animator: new Animator(),
        tracker: new MotionTracker(),
      };
      remotes.set(e.id, r);
    }
    r.buffer.push(serverMs, e);
  }

  function fixedStep(): void {
    if (!predictor || connection.state !== "connected") return;
    const sample = controls.sample();
    seq += 1;
    const input: Input = { seq, ...sample };
    predictor.applyLocal(input);
    connection.send({ type: "input", ...input });
  }

  // Streaming runs on a timer, not the render loop, so a throttled or
  // stalled tab still loads the world around the player.
  const streamTimer = window.setInterval(() => {
    if (!streamer) return;
    const at = predictor?.state ?? config.world.spawnPoints[0];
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
    if (predictor && local) {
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
    if (serverNow !== null) {
      for (const r of remotes.values()) {
        const s = r.buffer.sample(serverNow - interpDelayMs);
        if (!s) continue;
        r.avatar.root.position.set(s.position.x, s.position.y, s.position.z);
        const facing = yawOfQuat(s.rotation);
        setFacing(r.avatar, facing);
        const sig = r.tracker.update(s.position, facing, frameDt);
        r.avatar.apply(r.animator.update({ ...sig, grounded: isGrounded(s.position, sig.vy) }, frameDt));
      }
    }

    scene.render();

    if (now - hudAt > HUD_INTERVAL_MS) {
      hudAt = now;
      hud.set({
        fps: engine.getFps(),
        serverTick: lastTick,
        rttMs: rtt,
        players: remotes.size + (predictor ? 1 : 0),
        pointerLocked: controls.pointerLocked,
        correctionM: predictor?.lastCorrection ?? 0,
        anim: localAnim,
        chunks: streamer
          ? `${streamer.lodCounts[0]}+${streamer.lodCounts[1]}${streamer.pendingCount ? ` (+${streamer.pendingCount})` : ""}`
          : "—",
        renderScale: 1 / dynres.scaling,
      });
    }
  });

  const onResize = () => engine.resize();
  window.addEventListener("resize", onResize);
  connection.connect();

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
  };

  return () => {
    window.clearInterval(pingTimer);
    window.clearInterval(streamTimer);
    window.removeEventListener("resize", onResize);
    connection.close();
    streamer?.dispose();
    shadows.dispose();
    controls.dispose();
    engine.dispose();
  };
}
