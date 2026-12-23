// Transfer speed and time left from successive byte counts, like Steam's download page.

const WINDOW_MS = 15_000;

type Sample = { t: number; b: number };

export type Rate = { bps: number | null; etaSecs: number | null };

/** Keeps the last few seconds of samples per key; speed is bytes over that window. */
export class RateMeter {
  private samples = new Map<string, Sample[]>();

  /** Records `done` of `total` bytes for `key`; returns the current speed and time left. */
  sample(key: string, done: number, total: number | null, now = Date.now()): Rate {
    const list = this.samples.get(key) ?? [];
    const last = list[list.length - 1];
    // Restarted (fewer bytes than before): start over.
    if (last && done < last.b) list.length = 0;
    if (!last || last.b !== done || now - last.t > 1000) list.push({ t: now, b: done });
    while (list.length > 2 && now - list[0].t > WINDOW_MS) list.shift();
    this.samples.set(key, list);
    return this.rate(list, done, total);
  }

  private rate(list: Sample[], done: number, total: number | null): Rate {
    const first = list[0];
    const last = list[list.length - 1];
    const ms = last.t - first.t;
    // Two samples a second apart at least, or the speed is noise.
    if (list.length < 2 || ms < 1000) return { bps: null, etaSecs: null };
    const bps = ((last.b - first.b) * 1000) / ms;
    const left = total != null && total > done ? total - done : null;
    return { bps, etaSecs: bps > 0 && left != null ? Math.round(left / bps) : null };
  }

  /** Forgets keys not in `keep` (finished transfers). */
  prune(keep: Set<string>) {
    for (const k of this.samples.keys()) if (!keep.has(k)) this.samples.delete(k);
  }
}
