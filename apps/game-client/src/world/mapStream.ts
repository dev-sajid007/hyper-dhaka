// Chunk streaming for generated maps: validates the manifest, loads chunks
// near the player (render GLB + collision prisms, both checksum-verified),
// and unloads distant ones.
import "@babylonjs/loaders/glTF";
import { Color3, LoadAssetContainerAsync, StandardMaterial, type AssetContainer, type Scene } from "@babylonjs/core";
import type { ChunkCollision, ChunkEntry, MapManifest, MapRef } from "@hyper-dhaka/game-types";
import { toCollisionPrism, type CollisionPrism } from "../player/movement";

export const MAP_FORMAT_VERSION = 1;
/** Start loading chunks whose nearest edge is within this distance (m). */
export const LOAD_RADIUS = 200;
/** Unload chunks once they are farther than this (m). */
export const UNLOAD_RADIUS = 260;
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
  if (!Array.isArray(o.chunks)) return fail("chunks");
  for (const c of o.chunks) {
    if (!Number.isInteger(c.x) || !Number.isInteger(c.z)) fail("chunk coordinates");
    if (!SAFE_NAME.test(c.render) || !SAFE_NAME.test(c.collision)) fail(`unsafe file name in chunk ${c.x},${c.z}`);
    if (!SHA256.test(c.renderSha256) || !SHA256.test(c.collisionSha256)) fail("checksum format");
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
  const res = await fetch(url);
  if (!res.ok) throw new ManifestError(`GET ${url.pathname} failed: ${res.status}`);
  return { manifest: validateManifest(await res.json()), base: new URL(".", url) };
}

interface Loaded {
  container: AssetContainer;
  prisms: CollisionPrism[];
}

export class MapStreamer {
  private loaded = new Map<string, Loaded>();
  private pending = new Set<string>();
  private failed = new Set<string>();
  private readonly materials: { base: StandardMaterial; glass: StandardMaterial };
  /** All prisms of loaded chunks; replaced (not mutated) on every change. */
  prisms: CollisionPrism[] = [];

  constructor(
    private readonly scene: Scene,
    private readonly manifest: MapManifest,
    private readonly base: URL,
    private readonly onChange: () => void,
  ) {
    const mat = (name: string, spec: number) => {
      const m = new StandardMaterial(name, scene);
      m.diffuseColor = Color3.White();
      m.specularColor = new Color3(spec, spec, spec);
      return m;
    };
    this.materials = { base: mat("map-vc", 0.04), glass: mat("map-glass", 0.35) };
    this.materials.glass.specularPower = 64;
  }

  get loadedCount(): number {
    return this.loaded.size;
  }

  get pendingCount(): number {
    return this.pending.size;
  }

  /** Request/unload chunks for a viewer at (x, z). Call a few times per second. */
  update(x: number, z: number): void {
    const size = this.manifest.chunkSize;
    for (const [key, l] of this.loaded) {
      const [cx, cz] = key.split(",").map(Number) as [number, number];
      if (chunkDistance({ x: cx, z: cz }, size, x, z) > UNLOAD_RADIUS) {
        l.container.removeAllFromScene();
        l.container.dispose();
        this.loaded.delete(key);
        this.rebuild();
      }
    }
    const wanted = this.manifest.chunks
      .map((c) => ({ c, d: chunkDistance(c, size, x, z) }))
      .filter(({ c, d }) => d <= LOAD_RADIUS && !this.has(c))
      .sort((a, b) => a.d - b.d);
    for (const { c } of wanted) {
      if (this.pending.size >= MAX_CONCURRENT) break;
      void this.load(c);
    }
  }

  private has(c: ChunkEntry): boolean {
    const k = `${c.x},${c.z}`;
    return this.loaded.has(k) || this.pending.has(k) || this.failed.has(k);
  }

  private async load(c: ChunkEntry): Promise<void> {
    const key = `${c.x},${c.z}`;
    this.pending.add(key);
    try {
      const [glb, col] = await Promise.all([
        fetchVerified(new URL(c.render, this.base), c.renderSha256),
        fetchVerified(new URL(c.collision, this.base), c.collisionSha256),
      ]);
      const collision = JSON.parse(new TextDecoder().decode(col)) as ChunkCollision;
      if (collision.formatVersion !== MAP_FORMAT_VERSION || collision.chunk[0] !== c.x || collision.chunk[1] !== c.z) {
        throw new ManifestError(`collision file mismatch for chunk ${key}`);
      }
      const container = await LoadAssetContainerAsync(new Uint8Array(glb), this.scene, { pluginExtension: ".glb" });
      for (const mesh of container.meshes) {
        mesh.isPickable = false;
        mesh.receiveShadows = true;
        const name = mesh.name;
        if (mesh.getTotalVertices() > 0) {
          mesh.material = name.startsWith("windows") ? this.materials.glass : this.materials.base;
        }
        mesh.freezeWorldMatrix();
        mesh.doNotSyncBoundingInfo = true;
      }
      container.addAllToScene();
      this.loaded.set(key, { container, prisms: collision.prisms.map(toCollisionPrism) });
      this.rebuild();
    } catch (err) {
      console.error(`chunk ${key} failed to load`, err);
      this.failed.add(key);
    } finally {
      this.pending.delete(key);
    }
  }

  private rebuild(): void {
    this.prisms = [...this.loaded.values()].flatMap((l) => l.prisms);
    this.onChange();
  }

  dispose(): void {
    for (const l of this.loaded.values()) l.container.dispose();
    this.loaded.clear();
    this.prisms = [];
  }
}
