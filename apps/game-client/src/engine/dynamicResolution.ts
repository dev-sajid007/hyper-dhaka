// Frame-time driven render scaling. Lowers resolution quickly when frames are
// slow and raises it back slowly when there is headroom, within the active
// preset's bounds.

export class DynamicResolution {
  private ema: number | null = null;
  private sinceChange = 0;
  scaling: number;

  constructor(
    private targetFps: number,
    private min: number,
    private max: number,
    /** Seconds between adjustments. */
    private readonly interval = 0.5,
  ) {
    this.scaling = min;
  }

  configure(targetFps: number, min: number, max: number): void {
    this.targetFps = targetFps;
    this.min = min;
    this.max = max;
    this.scaling = Math.min(Math.max(this.scaling, min), max);
    this.ema = null;
  }

  /** Feed one frame's duration; returns the new scaling when it changes. */
  sample(frameMs: number): number | null {
    if (!(frameMs > 0) || frameMs > 1000) return null; // ignore stalls and tab switches
    this.ema = this.ema === null ? frameMs : this.ema + (frameMs - this.ema) * 0.1;
    this.sinceChange += frameMs / 1000;
    if (this.sinceChange < this.interval) return null;
    const budget = 1000 / this.targetFps;
    let next = this.scaling;
    if (this.ema > budget * 1.15) next = Math.min(this.max, this.scaling + 0.1);
    else if (this.ema < budget * 0.75) next = Math.max(this.min, this.scaling - 0.05);
    this.sinceChange = 0;
    if (Math.abs(next - this.scaling) < 1e-6) return null;
    this.scaling = Math.round(next * 100) / 100;
    return this.scaling;
  }
}
