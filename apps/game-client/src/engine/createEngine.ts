import { Engine, WebGPUEngine, type AbstractEngine } from "@babylonjs/core";

export type RendererKind = "WebGPU" | "WebGL2" | "WebGL1";

/** WebGPU when supported (and not disabled), otherwise WebGL 2. */
export async function createEngine(
  canvas: HTMLCanvasElement,
  forceWebGL: boolean,
): Promise<{ engine: AbstractEngine; renderer: RendererKind }> {
  if (!forceWebGL) {
    try {
      if (await WebGPUEngine.IsSupportedAsync) {
        const engine = new WebGPUEngine(canvas, { antialias: true, adaptToDeviceRatio: true });
        await engine.initAsync();
        return { engine, renderer: "WebGPU" };
      }
    } catch (err) {
      console.warn("WebGPU initialisation failed; falling back to WebGL 2", err);
    }
  }
  const engine = new Engine(canvas, true, { preserveDrawingBuffer: false, stencil: true }, true);
  return { engine, renderer: engine.webGLVersion >= 2 ? "WebGL2" : "WebGL1" };
}
