package dev.plume.launcher

import android.content.Context
import app.tauri.plugin.JSObject
import com.winlator.plume.PlumeRuntime
import kotlin.concurrent.thread

/**
 * The built-in Windows runtime's setup, run on a background thread and polled by Rust through
 * `runtimeStatus`. Setup survives the WebView reloading; it stops with Plume's process, and the
 * next `prepareRuntime` picks up where it stopped (the download resumes).
 */
class RuntimeState {
  @Volatile private var preparing = false
  @Volatile private var stage = ""
  @Volatile private var done = 0L
  @Volatile private var total = 0L
  @Volatile private var error: String? = null

  @Synchronized
  fun prepare(context: Context) {
    if (preparing) return
    preparing = true
    error = null
    stage = ""
    done = 0
    total = 0
    thread(name = "plume-runtime-setup") {
      try {
        PlumeRuntime.prepare(context) { s, d, t ->
          stage = s
          done = d
          total = t
        }
      } catch (e: Throwable) {
        error = e.message ?: e.toString()
      } finally {
        preparing = false
      }
    }
  }

  fun toJson(context: Context): JSObject {
    val json = JSObject()
    val unsupported = PlumeRuntime.unsupportedReason(context)
    json.put("supported", unsupported == null)
    json.put("unsupportedReason", unsupported)
    json.put("preparing", preparing)
    val ready = !preparing && unsupported == null && PlumeRuntime.isReady(context)
    json.put("ready", ready)
    // Where Windows games keep their saves, so they can be synced (only once set up).
    json.put("windowsPrefix", if (ready) PlumeRuntime.windowsPrefix(context)?.absolutePath else null)
    json.put("windowsUser", PlumeRuntime.WINDOWS_USER)
    json.put("stage", stage)
    json.put("done", done)
    json.put("total", total)
    json.put("error", error)
    json.put("running", PlumeRuntime.isRunning(context))
    return json
  }
}
