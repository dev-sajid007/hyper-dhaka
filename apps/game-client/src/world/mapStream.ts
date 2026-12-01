// Chunk streaming for generated maps: validates the manifest, loads chunks
// near the player (render GLB + collision prisms, all checksum-verified),
// picks full detail (LOD0) or the distant mesh (LOD1) by distance, and
// unloads chunks that fall out of range.
import "@babylonjs/loaders/glTF";
import { LoadAssetContainerAsync, type AbstractMesh, type AssetContainer, type Material, type Scene } from "@babylonjs/core";
import type { ChunkCollision, ChunkEntry, MapManifest, MapRef, TrafficNetwork } from "@hyper-dhaka/game-types";
import { toCollisionPrism, type CollisionPrism } from "../player/movement";

export const MAP_FORMAT_VERSION = 4;
/** Extra distance before unloading or downgrading, to avoid thrashing (m). */
export const HYSTERESIS = 40;
const MAX_CONCURRENT = 2;
const SAFE_NAME = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/;
const SHA256 = /^[0-9a-f]{64}$/;

export class ManifestError extends Error {}

/** Structural validation of an untrusted manifest. */
export function validateManifest(m: unknown): MapManifest {
  const fail = (why: string): never => {
    throw new ManifestError(`invalid map manifest: ${why}`);
  };
  if (!m || typeof m !== "object") return fail("not an object");
  const o = m as Partial<MapManifest>;
  if (o.formatVersion !== MAP_FORMAT_VERSION) fail(`format version ${String(o.formatVersion)}`);
  if (typeof o.chunkSize !== "number" || !(o.chunkSize > 0)) fail("chunk size");
  if (typeof o.halfExtent !== "number" || !(o.halfExtent > 0)) fail("half extent");
  if (typeof o.attribution !== "string" || !o.attribution) fail("attribution");
  if (o.traffic != null && (typeof o.traffic !== "string" || !SAFE_NAME.test(o.traffic))) fail("traffic file name");
  if (o.walk != null && (typeof o.walk !== "string" || !SAFE_NAME.test(o.walk))) fail("walk file name");
  if (!Array.isArray(o.chunks)) return fail("chunks");
  for (const c of o.chunks) {
    if (!Number.isInteger(c.x) || !Number.isInteger(c.z)) fail("chunk coordinates");
    if (![c.render, c.collision, c.lod1].every((n) => typeof n === "string" && SAFE_NAME.test(n))) {
      fail(`unsafe file name in chunk ${c.x},${c.z}`);
    }
    if (![c.renderSha256, c.collisionSha256, c.lod1Sha256].every((h) => typeof h === "string" && SHA256.test(h))) {
      fail("checksum format");
    }
  }
  return o as MapManifest;
}

/** Resolve the manifest URL against the API base, refusing other origins. */
export function resolveMapUrl(apiBase: string, ref: MapRef): URL {
  const url = new URL(ref.manifestUrl, apiBase);
  if (url.origin !== new URL(apiBase).origin) throw new ManifestError(`map manifest on foreign origin ${url.origin}`);
  return url;
}

/** Distance from (x, z) to the nearest point of a chunk square. */
export function chunkDistance(c: Pick<ChunkEntry, "x" | "z">, size: number, x: number, z: number): number {
  const cx = Math.min(Math.max(x, c.x * size), (c.x + 1) * size);
  const cz = Math.min(Math.max(z, c.z * size), (c.z + 1) * size);
  return Math.hypot(x - cx, z - cz);
}

async function sha256Hex(data: ArrayBuffer): Promise<string | null> {
  if (!globalThis.crypto?.subtle) return null;
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  return Array.from(d, (b) => b.toString(16).padStart(2, "0")).join("");
}

async function fetchVerified(url: URL, sha: string): Promise<ArrayBuffer> {
  const res = await fetch(url);
  if (!res.ok) throw new ManifestError(`GET ${url.pathname} failed: ${res.status}`);
  const buf = await res.arrayBuffer();
  const got = await sha256Hex(buf);
  if (got !== null && got !== sha) throw new ManifestError(`checksum mismatch for ${url.pathname}`);
  return buf;
}

export async function fetchManifest(apiBase: string, ref: MapRef): Promise<{ manifest: MapManifest; base: URL }> {
  const url = resolveMapUrl(apiBase, ref);
  // Chunk files are content-hashed and immutable; the manifest is not, so
  // always revalidate it.
  const res = await fetch(url, { cache: "no-cache" });
  if (!res.ok) throw new ManifestError(`GET ${url.pathname} failed: ${res.status}`);
  return { manifest: validateManifest(await res.json()), base: new URL(".", url) };
}

/** The map's traffic lane graph (signal heads and timing), if it has one. */
export async function fetchTraffic(manifest: MapManifest, base: URL): Promise<TrafficNetwork | null> {
  if (!manifest.traffic) return null;
  const res = await fetch(new URL(manifest.traffic, base));
  if (!res.ok) throw new ManifestError(`GET ${manifest.traffic} failed: ${res.status}`);
  const net = (await res.json()) as TrafficNetwork;
  if (!Array.isArray(net.junctions) || !Array.isArray(net.lanes)) throw new ManifestError("invalid traffic network");
  return net;
}

export type Lod = 0 | 1;

/**
 * Desired detail for a chunk at distance `d`, given what is loaded now.
 * Upgrades as soon as the chunk is within `lod0Radius`; downgrades only past
 * `lod0Radius + HYSTERESIS`. Returns null when the chunk should not be loaded.
 */
export function desiredLod(d: number, current: Lod | null, cfg: StreamConfig): Lod | null {
  const unload = cfg.loadRadius + HYSTERESIS;
  if (current === null ? d > cfg.loadRadius : d > unload) return null;
  if (d <= cfg.lod0Radius) return 0;
  if (current === 0 && d <= cfg.lod0Radius + HYSTERESIS) return 0;
  return 1;
}

export interface StreamConfig {
  loadRadius: number;
  lod0Radius: number;
}

export interface StreamHooks {
  material(meshName: string): Material | null;
  /** Called with the meshes of a chunk when it enters or leaves the scene. */
  meshes(meshes: AbstractMesh[], added: boolean): void;
  /** Collision prisms changed. */
  collisionChanged(): void;
}

interface Loaded {
  lod: Lod;
  container: AssetContainer;
  prisms: CollisionPrism[];
}

export class MapStreamer {
  private loaded = new Map<string, Loaded>();
  private pending = new Set<string>();
  private failed = new Set<string>();
  private config: StreamConfig = { loadRadius: 200, lod0Radius: 120 };
  /** All prisms of loaded chunks; replaced (not mutated) on every change. */
  prisms: CollisionPrism[] = [];

  constructor(
    private readonly scene: Scene,
    private readonly manifest: MapManifest,
    private readonly base: URL,
    private readonly hooks: StreamHooks,
  ) {}

  configure(cfg: StreamConfig): void {
    this.config = cfg;
  }

  get loadedCount(): number {
    return this.loaded.size;
  }

  get pendingCount(): number {
    return this.pending.size;
  }

  /** Number of loaded chunks at each LOD. */
  get lodCounts(): [number, number] {
    let a = 0;
    for (const l of this.loaded.values()) if (l.lod === 0) a++;
    return [a, this.loaded.size - a];
  }

  /** Request/unload/re-LOD chunks for a viewer at (x, z). Call a few times per second. */
  update(x: number, z: number): void {
    const size = this.manifest.chunkSize;
    const work: { c: ChunkEntry; lod: Lod; d: number }[] = [];
    for (const c of this.manifest.chunks) {
      const key = `${c.x},${c.z}`;
      const d = chunkDistance(c, size, x, z);
      const current = this.loaded.get(key);
      const want = desiredLod(d, current?.lod ?? null, this.config);
      if (want === null) {
        if (current) {
          this.detach(current);
          this.loaded.delete(key);
          this.rebuild();
        }
        continue;
      }
      if (current?.lod === want || this.pending.has(key) || this.failed.has(key)) continue;
      work.push({ c, lod: want, d });
    }
    work.sort((a, b) => a.d - b.d);
    for (const w of work) {
      if (this.pending.size >= MAX_CONCURRENT) break;
      void this.load(w.c, w.lod);
    }
  }

  private detach(l: Loaded): void {
    this.hooks.meshes(l.container.meshes, false);
    l.container.removeAllFromScene();
    l.container.dispose();
  }

  private async load(c: ChunkEntry, lod: Lod): Promise<void> {
    const key = `${c.x},${c.z}`;
    this.pending.add(key);
    try {
      const existing = this.loaded.get(key);
      const [file, sha] = lod === 0 ? [c.render, c.renderSha256] : [c.lod1, c.lod1Sha256];
      const glbP = fetchVerified(new URL(file, this.base), sha);
      glbP.catch(() => undefined); // awaited below; avoid an unhandled-rejection report meanwhile
      let prisms = existing?.prisms;
      if (!prisms) {
        const col = await fetchVerified(new URL(c.collision, this.base), c.collisionSha256);
        const collision = JSON.parse(new TextDecoder().decode(col)) as ChunkCollision;
        if (collision.formatVersion !== MAP_FORMAT_VERSION || collision.chunk[0] !== c.x || collision.chunk[1] !== c.z) {
          throw new ManifestError(`collision file mismatch for chunk ${key}`);
        }
        prisms = collision.prisms.map(toCollisionPrism);
      }
      const container = await LoadAssetContainerAsync(new Uint8Array(await glbP), this.scene, { pluginExtension: ".glb" });
      for (const mesh of container.meshes) {
        mesh.isPickable = false;
        mesh.receiveShadows = true;
        if (mesh.getTotalVertices() > 0) {
          const mat = this.hooks.material(mesh.name);
          if (mat) mesh.material = mat;
          // Vertex alpha is unused (contact shadows multiply their RGB instead).
          mesh.hasVertexAlpha = false;
        }
        mesh.freezeWorldMatrix();
        mesh.doNotSyncBoundingInfo = true;
      }
      // The chunk may have been unloaded while we were fetching.
      const still = this.loaded.get(key);
      if (existing && still !== existing) {
        container.dispose();
        return;
      }
      container.addAllToScene();
      this.hooks.meshes(container.meshes, true);
      if (existing) this.detach(existing);
      this.loaded.set(key, { lod, container, prisms });
      if (!existing) this.rebuild();
    } catch (err) {
      console.error(`chunk ${key} failed to load`, err);
      this.failed.add(key);
    } finally {
      this.pending.delete(key);
    }
  }

  private rebuild(): void {
    this.prisms = [...this.loaded.values()].flatMap((l) => l.prisms);
    this.hooks.collisionChanged();
  }

  dispose(): void {
    for (const l of this.loaded.values()) l.container.dispose();
    this.loaded.clear();
    this.prisms = [];
  }
}
