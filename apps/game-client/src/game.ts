// Game orchestration: fixed-step input/prediction, snapshot handling, render.
import { Color3, Quaternion, Vector3, type TransformNode } from "@babylonjs/core";
import type { EntityState, Input, PublicConfig, ServerMessage, Snapshot, Welcome } from "@hyper-dhaka/game-types";
import { createEngine } from "./engine/createEngine";
import { clientSettings, fetchPublicConfig } from "./network/config";
import { GameConnection } from "./network/connection";
import { Controls } from "./player/controls";
import { InterpolationBuffer, ServerClock } from "./player/interpolation";
import { fromServer } from "./player/movement";
import { Predictor } from "./player/prediction";
import type { HudStore } from "./ui/hudStore";
import { createAvatar, createWorldScene } from "./world/scene";

const MAX_STEPS_PER_FRAME = 5;
const CAMERA_DISTANCE = 6;
const CAMERA_TARGET_HEIGHT = 1.6;
const HUD_INTERVAL_MS = 250;
const PING_INTERVAL_MS = 1000;

interface Remote {
  node: TransformNode;
  buffer: InterpolationBuffer;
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
  const { scene, camera, shadows } = createWorldScene(engine, config.world);
  const controls = new Controls(canvas);

  const remotes = new Map<number, Remote>();
  const clock = new ServerClock();
  let welcome: Welcome | null = null;
  let predictor: Predictor | null = null;
  let localNode: TransformNode | null = null;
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
    for (const e of snap.entities) {
      present.add(e.id);
      if (e.id === welcome.entityId) applyLocal(e, snap.ackSeq);
      else applyRemote(e, serverMs);
    }
    for (const [id, r] of remotes) {
      if (!present.has(id) || snap.removed.includes(id)) {
        r.node.dispose();
        remotes.delete(id);
      }
    }
  }

  function applyLocal(e: EntityState, ackSeq: number): void {
    if (!predictor) {
      predictor = new Predictor(fromServer(e.position, e.velocity, controls.yaw), config.movement, config.world, stepDt);
      localNode = createAvatar(scene, shadows, "local", config.movement, new Color3(0.86, 0.32, 0.22));
      return;
    }
    predictor.reconcile(e, ackSeq);
  }

  function applyRemote(e: EntityState, serverMs: number): void {
    let r = remotes.get(e.id);
    if (!r) {
      r = {
        node: createAvatar(scene, shadows, `remote-${e.id}`, config.movement, new Color3(0.18, 0.5, 0.72)),
        buffer: new InterpolationBuffer(),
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

  const pingTimer = window.setInterval(() => {
    if (connection.state !== "connected") return;
    nonce = (nonce + 1) >>> 0;
    pings.set(nonce, performance.now());
    if (pings.size > 10) pings.delete(pings.keys().next().value as number);
    connection.send({ type: "ping", nonce });
  }, PING_INTERVAL_MS);

  let hudAt = 0;
  const yawQuat = new Quaternion();
  const target = new Vector3();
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
    if (predictor && localNode) {
      const p = predictor.renderPosition(accumulator / stepDt, frameDt);
      localNode.position.set(p.x, p.y, p.z);
      Quaternion.RotationYawPitchRollToRef(controls.yaw, 0, 0, yawQuat);
      localNode.rotationQuaternion?.copyFrom(yawQuat);
      target.set(p.x, p.y + CAMERA_TARGET_HEIGHT, p.z);
    }
    const serverNow = clock.now(now);
    if (serverNow !== null) {
      for (const r of remotes.values()) {
        const s = r.buffer.sample(serverNow - interpDelayMs);
        if (!s) continue;
        r.node.position.set(s.position.x, s.position.y, s.position.z);
        r.node.rotationQuaternion?.set(s.rotation.x, s.rotation.y, s.rotation.z, s.rotation.w);
      }
    }

    // Third-person orbit behind the player's facing.
    const cp = Math.cos(controls.pitch);
    const fx = -Math.sin(controls.yaw);
    const fz = -Math.cos(controls.yaw);
    camera.position.set(
      target.x - fx * CAMERA_DISTANCE * cp,
      Math.max(0.3, target.y + CAMERA_DISTANCE * Math.sin(controls.pitch)),
      target.z - fz * CAMERA_DISTANCE * cp,
    );
    camera.setTarget(target);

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
    get welcome() {
      return welcome;
    },
  };

  return () => {
    window.clearInterval(pingTimer);
    window.removeEventListener("resize", onResize);
    connection.close();
    controls.dispose();
    engine.dispose();
  };
}
