// Player names drawn as HTML labels projected from world space. HTML keeps
// text crisp at any render scale and costs nothing on the GPU; a handful of
// transform writes per frame is cheap.
import { Matrix, Vector3, Viewport, type Camera, type Scene } from "@babylonjs/core";

/** Height of the label anchor above the feet (m). */
const HEAD_HEIGHT = 2.05;
const FADE_START = 28;
const MAX_DISTANCE = 42;

/** Visibility and opacity for a label at `distance` metres from the camera. */
export function plateOpacity(distance: number): number {
  if (!(distance >= 0) || distance > MAX_DISTANCE) return 0;
  if (distance <= FADE_START) return 1;
  return 1 - (distance - FADE_START) / (MAX_DISTANCE - FADE_START);
}

export class Nameplates {
  private readonly plates = new Map<number, { el: HTMLDivElement; name: string; shown: boolean }>();
  private readonly world = new Vector3();
  private readonly screen = new Vector3();
  private readonly viewport = new Viewport(0, 0, 1, 1);
  private seen = new Set<number>();

  constructor(private readonly container: HTMLElement) {}

  /** Call once per frame before `show`. */
  begin(): void {
    this.seen = new Set();
  }

  show(id: number, name: string, feet: { x: number; y: number; z: number }, scene: Scene, camera: Camera): void {
    this.world.set(feet.x, feet.y + HEAD_HEIGHT, feet.z);
    const opacity = plateOpacity(Vector3.Distance(camera.globalPosition, this.world));
    if (opacity <= 0) return;
    const w = this.container.clientWidth;
    const h = this.container.clientHeight;
    this.viewport.width = w;
    this.viewport.height = h;
    Vector3.ProjectToRef(this.world, Matrix.IdentityReadOnly, scene.getTransformMatrix(), this.viewport, this.screen);
    // Behind the camera or off screen.
    if (this.screen.z < 0 || this.screen.z > 1 || this.screen.x < -100 || this.screen.x > w + 100) return;
    if (this.screen.y < -40 || this.screen.y > h + 40) return;
    let p = this.plates.get(id);
    if (!p) {
      const el = document.createElement("div");
      el.className = "plate";
      this.container.appendChild(el);
      p = { el, name: "", shown: false };
      this.plates.set(id, p);
    }
    if (p.name !== name) {
      p.name = name;
      p.el.textContent = name;
    }
    p.el.style.transform = `translate(${this.screen.x.toFixed(1)}px, ${this.screen.y.toFixed(1)}px) translate(-50%, -100%)`;
    p.el.style.opacity = opacity.toFixed(2);
    if (!p.shown) {
      p.el.style.display = "";
      p.shown = true;
    }
    this.seen.add(id);
  }

  /** Call once per frame after the last `show`: hides labels not shown and drops departed ids. */
  end(alive: (id: number) => boolean): void {
    for (const [id, p] of this.plates) {
      if (!alive(id)) {
        p.el.remove();
        this.plates.delete(id);
      } else if (!this.seen.has(id) && p.shown) {
        p.el.style.display = "none";
        p.shown = false;
      }
    }
  }

  clear(): void {
    for (const p of this.plates.values()) p.el.remove();
    this.plates.clear();
  }
}
