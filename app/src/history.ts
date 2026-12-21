/** Seconds of samples on a chart. */
export const WINDOW_S = 10;

/** A jump in sample times longer than this is a gap: the line breaks there. */
const GAP_S = 0.1;
/** The fastest delivery seen in the last one to two of these sets the clock. */
const FASTEST_OVER_S = 5;
/** How quickly the clock eases onto a new estimate, and the error too big to ease. */
const EASE_S = 0.5;
const JUMP_S = 0.25;

/**
 * The last few seconds of samples, and what time it is at the lung. Shared by the charts and
 * mutated in place. Times are in seconds: `t` on the lung's clock (since it connected), `now`
 * on the browser's.
 */
export class History {
  /** Goes up on every change to the samples. */
  version = 0;
  readonly t: number[] = [];
  readonly series: Record<string, (number | null)[]>;
  /** Whether time is passing: false holds the charts still. */
  running = false;

  // Browser time minus lung time, for a message delivered without delay. Deliveries are only
  // ever late, so the smallest difference seen recently is the best estimate.
  private offset: number | null = null;
  private fastest = Infinity;
  private fastestBefore = Infinity;
  private since = -Infinity;
  private eased = 0;
  /** The right edge, kept while time isn't passing. */
  private last = 0;

  constructor(keys: string[]) {
    this.series = Object.fromEntries(keys.map(k => [k, []]));
  }

  /** Forget the samples and re-estimate the clock. */
  clear() {
    this.t.length = 0;
    for (const values of Object.values(this.series)) values.length = 0;
    this.fastest = this.fastestBefore = Infinity;
    this.since = -Infinity;
    this.last = 0;
    this.version++;
  }

  /** Note that a message sent at `t` was delivered at `now`. */
  arrived(t: number, now: number) {
    if (now - this.since > FASTEST_OVER_S) {
      this.fastestBefore = this.fastest;
      this.fastest = Infinity;
      this.since = now;
    }
    this.fastest = Math.min(this.fastest, now - t);
  }

  /** Add a sample. */
  push(t: number, values: Record<string, number | null>) {
    const before = this.t.at(-1);
    if (before !== undefined && t - before > GAP_S) this.append((before + t) / 2, {});
    this.append(t, values);
    if (!this.running) this.last = t;
    // Keep a little more than the window so the left edge never shows a gap.
    const cut = this.t.findIndex(x => x >= t - WINDOW_S - 0.5);
    if (cut > 0) {
      this.t.splice(0, cut);
      for (const kept of Object.values(this.series)) kept.splice(0, cut);
    }
    this.version++;
  }

  private append(t: number, values: Record<string, number | null>) {
    this.t.push(t);
    for (const [k, kept] of Object.entries(this.series)) kept.push(values[k] ?? null);
  }

  /** The lung's time at `now`, for the right edge of a chart. */
  end(now: number): number {
    const target = Math.min(this.fastest, this.fastestBefore);
    if (this.running && target < Infinity) {
      const error = this.offset === null ? Infinity : target - this.offset;
      this.offset =
        this.offset === null || Math.abs(error) > JUMP_S
          ? target
          : this.offset + error * (1 - Math.exp((this.eased - now) / EASE_S));
      this.last = now - this.offset;
    }
    this.eased = now;
    return this.last;
  }
}
