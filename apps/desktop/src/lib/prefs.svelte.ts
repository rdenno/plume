// Per-device choices of the Android app.
export type Primary = "play" | "manage";

function read(key: string): string | null {
  try { return localStorage.getItem(key); } catch { return null; }
}
function write(key: string, value: string) {
  try { localStorage.setItem(key, value); } catch { /* not persisted */ }
}

class Prefs {
  /** What the app is mainly for here; `null` until asked at first run. */
  primary = $state<Primary | null>(read("plume.primary") as Primary | null);
  /** The device last chosen as an install target on a game page. */
  remoteDevice = $state<string | null>(read("plume.remoteDevice"));
  /** Install new builds of installed games by themselves, like Steam. `null` = the default. */
  autoUpdate = $state<boolean | null>(
    read("plume.autoUpdate") === null ? null : read("plume.autoUpdate") === "1",
  );

  /** Show ProtonDB and Steam Deck ratings. `null` = the default (on only on Linux). */
  showCompat = $state<boolean | null>(
    read("plume.showCompat") === null ? null : read("plume.showCompat") === "1",
  );

  setShowCompat(on: boolean) {
    this.showCompat = on;
    write("plume.showCompat", on ? "1" : "0");
  }
  setPrimary(p: Primary) {
    this.primary = p;
    write("plume.primary", p);
  }
  setAutoUpdate(on: boolean) {
    this.autoUpdate = on;
    write("plume.autoUpdate", on ? "1" : "0");
  }
  setRemoteDevice(id: string) {
    this.remoteDevice = id;
    write("plume.remoteDevice", id);
  }
}

export const prefs = new Prefs();
