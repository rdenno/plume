/** Android's Windows support: status, the running job and its live progress. The job itself
 * lives in Rust, so leaving and reopening a page picks it up again. */
import { listen } from "@tauri-apps/api/event";
import { api, errMsg } from "./api";
import { store } from "./store.svelte";
import type { WindowsProgress, WindowsReport, WindowsStage, WindowsStatus } from "./types";

class WindowsSupport {
  status = $state<WindowsStatus | null>(null);
  job = $state<"install" | "test" | "remove" | null>(null);
  progress = $state<WindowsProgress | null>(null);
  stages = $state<WindowsStage[]>([]);
  /** The last result of an install or test started here. */
  message = $state<{ ok: boolean; text: string } | null>(null);
  private listening: Promise<unknown> | null = null;

  private listenOnce() {
    this.listening ??= Promise.all([
      listen<WindowsProgress>("windows-progress", (e) => (this.progress = e.payload)),
      listen<WindowsStage>("windows-stage", (e) => {
        const at = this.stages.findIndex((s) => s.id === e.payload.id);
        if (at < 0) this.stages.push(e.payload);
        else this.stages[at] = e.payload;
      }),
    ]);
    return this.listening;
  }

  async refresh() {
    try {
      await this.listenOnce();
      const status = await api.windowsStatus();
      this.status = status;
      // A job started before the page was reloaded has no promise here to end it.
      this.job = status.job;
      if (status.job) {
        this.progress = status.progress;
        this.stages = status.stages;
        setTimeout(() => void this.refresh(), 2000);
      }
    } catch (e) {
      store.fail(e);
    }
  }

  async install() {
    await this.run("install", async () => {
      await api.windowsInstall();
      return { ok: true, text: "Windows support is installed. Run the self test to see whether it works on this device." };
    });
  }

  async test() {
    await this.run("test", async () => {
      const report: WindowsReport = await api.windowsTest();
      this.stages = report.stages;
      const failed = report.stages.filter((s) => s.state === "failed");
      return failed.length
        ? { ok: false, text: `Self test failed at: ${failed[0].title}. Share the log to find out why.` }
        : { ok: true, text: "Self test passed: Windows programs run on this device. Games still cannot be launched by Plume." };
    });
  }

  async remove() {
    await this.run("remove", async () => {
      await api.windowsRemove();
      this.stages = [];
      return { ok: true, text: "Windows support was removed." };
    });
  }

  cancel() {
    void api.windowsCancel().catch((e) => store.fail(e));
  }

  private async run(job: "install" | "test" | "remove", work: () => Promise<{ ok: boolean; text: string }>) {
    if (this.job) return;
    await this.listenOnce();
    this.job = job;
    this.progress = null;
    this.message = null;
    if (job === "test") this.stages = [];
    try {
      this.message = await work();
    } catch (e) {
      this.message = { ok: false, text: errMsg(e) };
    } finally {
      this.job = null;
      this.progress = null;
      await this.refresh();
    }
  }
}

export const windows = new WindowsSupport();
