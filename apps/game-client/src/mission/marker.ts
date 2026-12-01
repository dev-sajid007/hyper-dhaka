// Waypoint for the active mission stage: a translucent beacon column in the
// world plus an on-screen label with the distance, clamped to the screen
// edge when the target is off-screen or behind the camera.
import {
  Color3,
  Matrix,
  MeshBuilder,
  StandardMaterial,
  Vector3,
  Viewport,
  type Camera,
  type Mesh,
  type Scene,
} from "@babylonjs/core";

export function formatDistance(m: number): string {
  return m >= 1000 ? `${(m / 1000).toFixed(1)} km` : `${Math.round(m)} m`;
}

/** Screen position for a world point, clamped inside the margins. */
export function clampToScreen(
  x: number,
  y: number,
  behind: boolean,
  w: number,
  h: number,
  margin = 40,
): { x: number; y: number; edge: boolean } {
  let px = x;
  let py = y;
  if (behind) {
    // Mirror through the centre so the label points the right way.
    px = w - px;
    py = h - margin;
  }
  const cx = Math.min(Math.max(px, margin), w - margin);
  const cy = Math.min(Math.max(py, margin), h - margin);
  return { x: cx, y: cy, edge: behind || cx !== px || cy !== py };
}

export class MissionMarker {
  private readonly beacon: Mesh;
  private readonly label: HTMLDivElement;
  private readonly world = new Vector3();
  private readonly screen = new Vector3();
  private readonly viewport = new Viewport(0, 0, 1, 1);
  private target: { x: number; z: number } | null = null;

  constructor(
    scene: Scene,
    private readonly layer: HTMLElement,
  ) {
    this.beacon = MeshBuilder.CreateCylinder("mission-beacon", { diameter: 1.4, height: 40, tessellation: 20 }, scene);
    const mat = new StandardMaterial("mission-beacon", scene);
    mat.emissiveColor = new Color3(1.0, 0.72, 0.15);
    mat.diffuseColor = Color3.Black();
    mat.alpha = 0.28;
    mat.disableLighting = true;
    mat.backFaceCulling = false;
    this.beacon.material = mat;
    this.beacon.isPickable = false;
    this.beacon.setEnabled(false);
    this.label = document.createElement("div");
    this.label.className = "waypoint";
    this.label.style.display = "none";
    layer.appendChild(this.label);
  }

  set(target: { x: number; z: number } | null): void {
    this.target = target;
    this.beacon.setEnabled(target !== null);
    if (target) this.beacon.position.set(target.x, 20, target.z);
    this.label.style.display = target ? "" : "none";
  }

  get active(): boolean {
    return this.target !== null;
  }

  update(scene: Scene, camera: Camera, from: { x: number; z: number }): void {
    if (!this.target) return;
    const w = this.layer.clientWidth;
    const h = this.layer.clientHeight;
    this.viewport.width = w;
    this.viewport.height = h;
    this.world.set(this.target.x, 2.5, this.target.z);
    Vector3.ProjectToRef(this.world, Matrix.IdentityReadOnly, scene.getTransformMatrix(), this.viewport, this.screen);
    const behind = this.screen.z < 0 || this.screen.z > 1;
    const p = clampToScreen(this.screen.x, this.screen.y, behind, w, h);
    const d = Math.hypot(this.target.x - from.x, this.target.z - from.z);
    this.label.textContent = `◆ ${formatDistance(d)}`;
    this.label.classList.toggle("edge", p.edge);
    this.label.style.transform = `translate(${p.x.toFixed(1)}px, ${p.y.toFixed(1)}px) translate(-50%, -50%)`;
  }

  dispose(): void {
    this.beacon.dispose(false, true);
    this.label.remove();
  }
}
