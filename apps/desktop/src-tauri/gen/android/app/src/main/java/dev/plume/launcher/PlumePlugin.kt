package dev.plume.launcher

import android.Manifest
import android.app.Activity
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.content.pm.PackageInfoCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.winlator.plume.PlumeLog
import com.winlator.plume.PlumeRuntime
import java.io.File
import kotlin.concurrent.thread

@InvokeArg
class PackageQuery {
  lateinit var packageName: String
  var activity: String? = null
}

@InvokeArg
class QueryAppsArgs {
  var packages: Array<PackageQuery> = emptyArray()
}

@InvokeArg
class PathsArgs {
  var paths: Array<String> = emptyArray()
}

@InvokeArg
class InstallArgs {
  lateinit var packageName: String
  var paths: Array<String> = emptyArray()
}

@InvokeArg
class PackageArgs {
  lateinit var packageName: String
}

@InvokeArg
class LaunchArgs {
  lateinit var packageName: String
  var activity: String? = null
  var action: String? = null
  var stringExtras: Map<String, String> = emptyMap()
  var intExtras: Map<String, Int> = emptyMap()
}

@InvokeArg
class UrlArgs {
  lateinit var url: String
}

@InvokeArg
class RuntimeLaunchArgs {
  lateinit var exePath: String
  var args: String = ""
  lateinit var gameId: String
  var box64Preset: String? = null
  var unity6PointerFix: Boolean = false
}

@InvokeArg
class KeepInstallingArgs {
  var active: Boolean = false
  var title: String? = null
  var text: String? = null
  var percent: Int = -1
}

/**
 * The Android side of Plume: package installs, compatibility app detection and launch, and
 * storage permissions. Called from Rust only (see `src/android.rs`).
 */
@TauriPlugin
class PlumePlugin(private val activity: Activity) : Plugin(activity) {
  private val packages: PackageManager
    get() = activity.packageManager

  /**
   * Plume targets API 28 (Winlator needs it), so it keeps the storage model from before scoped
   * storage: the storage permission gives access to shared storage on every Android version.
   * "All files access", which earlier versions asked for, counts as well.
   */
  private fun hasStorageAccess(): Boolean {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && Environment.isExternalStorageManager()) {
      return true
    }
    val legacy = activity.applicationInfo.targetSdkVersion < Build.VERSION_CODES.R ||
      Build.VERSION.SDK_INT < Build.VERSION_CODES.R
    return legacy &&
      ContextCompat.checkSelfPermission(activity, Manifest.permission.WRITE_EXTERNAL_STORAGE) ==
      PackageManager.PERMISSION_GRANTED
  }

  private fun canInstallPackages(): Boolean =
    Build.VERSION.SDK_INT < Build.VERSION_CODES.O || packages.canRequestPackageInstalls()

  private var askedNotifications = false

  /** Keep the process alive (with a progress notification) while games install. */
  @Command
  fun keepInstalling(invoke: Invoke) {
    val args = invoke.parseArgs(KeepInstallingArgs::class.java)
    if (args.active) {
      // Android 13+: the notification needs permission; installs carry on without it.
      if (Build.VERSION.SDK_INT >= 33 && !askedNotifications &&
        ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
      ) {
        askedNotifications = true
        ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 7302)
      }
      try {
        InstallService.show(activity, args.title, args.text, args.percent)
      } catch (e: Exception) {
        // Starting it is refused while Plume is in the background: the install goes on as
        // long as the system lets it.
        invoke.reject("could not keep installing in the background: ${e.message}")
        return
      }
    } else {
      InstallService.stop(activity)
    }
    invoke.resolve()
  }

  @Command
  fun deviceInfo(invoke: Invoke) {
    val info = JSObject()
    info.put("storageAccess", hasStorageAccess())
    info.put("canInstallPackages", canInstallPackages())
    @Suppress("DEPRECATION")
    val downloads = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
    info.put("downloadsDir", downloads.absolutePath)
    info.put("deviceName", "${Build.MANUFACTURER} ${Build.MODEL}".trim())
    // Unlike anything Plume stores itself, this survives a reinstall of the app.
    info.put(
      "androidId",
      Settings.Secure.getString(activity.contentResolver, Settings.Secure.ANDROID_ID),
    )
    invoke.resolve(info)
  }

  private fun openSettings(invoke: Invoke, vararg intents: Intent) {
    for (intent in intents) {
      try {
        activity.startActivity(intent)
        invoke.resolve()
        return
      } catch (e: Exception) {
        // Try the next, less specific screen.
      }
    }
    invoke.reject("This device has no settings screen for that permission")
  }

  private fun appUri(): Uri = Uri.parse("package:${activity.packageName}")

  @Command
  fun requestStorageAccess(invoke: Invoke) {
    val legacy = activity.applicationInfo.targetSdkVersion < Build.VERSION_CODES.R
    val denied = ActivityCompat.shouldShowRequestPermissionRationale(activity, Manifest.permission.WRITE_EXTERNAL_STORAGE)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && (!legacy || askedStorage && !denied)) {
      // Android does not ask again once refused for good; "All files access" also gives access.
      openSettings(
        invoke,
        Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, appUri()),
        Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION),
      )
    } else {
      askedStorage = true
      ActivityCompat.requestPermissions(
        activity,
        arrayOf(
          Manifest.permission.READ_EXTERNAL_STORAGE,
          Manifest.permission.WRITE_EXTERNAL_STORAGE,
        ),
        1001,
      )
      invoke.resolve()
    }
  }

  private var askedStorage = false

  @Command
  fun requestInstallPermission(invoke: Invoke) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      openSettings(invoke, Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, appUri()))
    } else {
      openSettings(invoke, Intent(Settings.ACTION_SECURITY_SETTINGS))
    }
  }

  private fun versionOf(packageName: String): Long? =
    try {
      PackageInfoCompat.getLongVersionCode(packages.getPackageInfo(packageName, 0))
    } catch (e: PackageManager.NameNotFoundException) {
      null
    }

  /** Can another app start this activity? */
  private fun isLaunchable(packageName: String, activityName: String): Boolean =
    try {
      val info = packages.getActivityInfo(ComponentName(packageName, activityName), 0)
      info.exported && info.enabled && info.permission == null
    } catch (e: PackageManager.NameNotFoundException) {
      false
    }

  @Command
  fun queryApps(invoke: Invoke) {
    val args = invoke.parseArgs(QueryAppsArgs::class.java)
    val apps = JSArray()
    for (query in args.packages) {
      val version = versionOf(query.packageName) ?: continue
      val app = JSObject()
      app.put("packageName", query.packageName)
      app.put("versionCode", version)
      app.put("direct", query.activity?.let { isLaunchable(query.packageName, it) } ?: false)
      apps.put(app)
    }
    val result = JSObject()
    result.put("apps", apps)
    invoke.resolve(result)
  }

  @Command
  fun inspectApks(invoke: Invoke) {
    val args = invoke.parseArgs(PathsArgs::class.java)
    thread {
      val apks = JSArray()
      for (path in args.paths) {
        val apk = JSObject()
        apk.put("path", path)
        val info = packages.getPackageArchiveInfo(path, 0)
        if (info != null) {
          apk.put("package", info.packageName)
          apk.put("versionCode", PackageInfoCompat.getLongVersionCode(info))
        }
        apks.put(apk)
      }
      val result = JSObject()
      result.put("apks", apks)
      invoke.resolve(result)
    }
  }

  /** Streams the APKs into an install session; Android then asks the user to confirm. */
  @Command
  fun installApks(invoke: Invoke) {
    val args = invoke.parseArgs(InstallArgs::class.java)
    thread {
      val installer = packages.packageInstaller
      var sessionId: Int? = null
      try {
        val files = args.paths.map { File(it) }
        val params =
          PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setAppPackageName(args.packageName)
        params.setSize(files.sumOf { it.length() })
        val id = installer.createSession(params)
        sessionId = id
        installer.openSession(id).use { session ->
          files.forEachIndexed { index, file ->
            session.openWrite("part$index.apk", 0, file.length()).use { out ->
              file.inputStream().use { it.copyTo(out, 1 shl 16) }
              session.fsync(out)
            }
          }
          val intent =
            Intent(activity, InstallResultReceiver::class.java)
              .setAction(InstallResultReceiver.ACTION)
          // The installer adds its status extras to this intent, so it must be mutable.
          var flags = PendingIntent.FLAG_UPDATE_CURRENT
          if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            flags = flags or PendingIntent.FLAG_MUTABLE
          }
          session.commit(PendingIntent.getBroadcast(activity, id, intent, flags).intentSender)
        }
        invoke.resolve()
      } catch (e: Exception) {
        sessionId?.let { runCatching { installer.abandonSession(it) } }
        invoke.reject("Could not install: ${e.message}")
      }
    }
  }

  @Command
  fun uninstallPackage(invoke: Invoke) {
    val args = invoke.parseArgs(PackageArgs::class.java)
    try {
      activity.startActivity(Intent(Intent.ACTION_DELETE, Uri.parse("package:${args.packageName}")))
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject("Could not open the uninstaller: ${e.message}")
    }
  }

  @Command
  fun launch(invoke: Invoke) {
    val args = invoke.parseArgs(LaunchArgs::class.java)
    try {
      val intent: Intent =
        if (args.activity == null && args.action == null) {
          packages.getLaunchIntentForPackage(args.packageName)
            ?: return invoke.reject("${args.packageName} has nothing to launch")
        } else {
          Intent().apply {
            action = args.action
            val name = args.activity
            if (name != null) {
              component = ComponentName(args.packageName, name)
            } else {
              setPackage(args.packageName)
            }
          }
        }
      args.stringExtras.forEach { (key, value) -> intent.putExtra(key, value) }
      args.intExtras.forEach { (key, value) -> intent.putExtra(key, value) }
      intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      activity.startActivity(intent)
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject("Could not start ${args.packageName}: ${e.message}")
    }
  }

  // ---- Built-in Windows runtime (Winlator, see winlator/PLUME.md) -------------------------

  private val runtime = RuntimeState()

  /** What the built-in runtime is doing; `prepareRuntime` runs in the background. */
  @Command
  fun runtimeStatus(invoke: Invoke) {
    invoke.resolve(runtime.toJson(activity))
  }

  /** Download and set up the runtime, if needed, in the background. Poll `runtimeStatus`. */
  @Command
  fun prepareRuntime(invoke: Invoke) {
    runtime.prepare(activity.applicationContext)
    invoke.resolve(runtime.toJson(activity))
  }

  @Command
  fun launchRuntime(invoke: Invoke) {
    val args = invoke.parseArgs(RuntimeLaunchArgs::class.java)
    thread {
      try {
        val intent = PlumeRuntime.launchIntent(activity, args.exePath, args.args, args.gameId, args.box64Preset, args.unity6PointerFix)
        // A leftover game process carries Winlator's state from last time: start afresh.
        if (PlumeRuntime.stopIdleGameProcess(activity)) Thread.sleep(500)
        activity.startActivity(intent)
        invoke.resolve()
      } catch (e: Exception) {
        invoke.reject("Could not start the game: ${e.message}")
      }
    }
  }

  /**
   * What went on in the last game: the game process's own record (command, Wine and Box64
   * output, how it ended, any crash) and Android's log of Plume's processes (apps may read
   * their own), which also holds crashes of the game process.
   */
  @Command
  fun runtimeLog(invoke: Invoke) {
    thread {
      val text = StringBuilder()
      val game = PlumeLog.file(activity)
      text.append("===== Last game (").append(game.path).append(") =====\n")
      text.append(if (game.isFile) game.readText().takeLast(3_000_000) else "(none)\n")
      // Unity writes what went wrong (graphics device, crashes) to Player.log in the Windows
      // environment's AppData\LocalLow\<company>\<game>.
      // Listed level by level: the Windows drives are links to all of storage, never walked.
      val home = File(activity.dataDir, "rootfs/home")
      val recent = System.currentTimeMillis() - 3 * 3600 * 1000L
      fun dirs(of: List<File>) = of.flatMap { it.listFiles()?.filter { f -> f.isDirectory }.orEmpty() }
      val users = (home.listFiles()?.filter { it.name.startsWith("xuser-") }.orEmpty())
        .map { File(it, ".wine/drive_c/users") }
      val gameDirs = dirs(dirs(dirs(users).map { File(it, "AppData/LocalLow") }))
      gameDirs.flatMap { it.listFiles()?.toList().orEmpty() }
        .filter { it.isFile && it.name.startsWith("Player") && it.name.endsWith(".log") && it.lastModified() > recent }
        .sortedByDescending { it.lastModified() }
        .take(2)
        .forEach { f ->
          text.append("\n===== ").append(f.path).append(" =====\n")
          text.append(f.readText().takeLast(400_000))
        }
      text.append("\n===== Android log of Plume =====\n")
      try {
        val p = Runtime.getRuntime().exec(arrayOf("logcat", "-d", "-v", "threadtime", "-t", "4000"))
        text.append(p.inputStream.bufferedReader().readText().takeLast(1_000_000))
        p.waitFor()
      } catch (e: Exception) {
        text.append("(could not read: ${e.message})\n")
      }
      val result = JSObject()
      result.put("text", text.toString())
      invoke.resolve(result)
    }
  }

  /** Winlator's own settings: container, graphics driver, DXVK, Box64, input controls. */
  @Command
  fun openRuntimeSettings(invoke: Invoke) {
    if (!PlumeRuntime.isReady(activity)) {
      return invoke.reject("Play a Windows game once first: that sets up the runtime.")
    }
    try {
      activity.startActivity(PlumeRuntime.settingsIntent(activity))
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject("Could not open the runtime settings: ${e.message}")
    }
  }

  @Command
  fun openUrl(invoke: Invoke) {
    val args = invoke.parseArgs(UrlArgs::class.java)
    try {
      val intent = Intent(Intent.ACTION_VIEW, Uri.parse(args.url))
      intent.addCategory(Intent.CATEGORY_BROWSABLE)
      activity.startActivity(intent)
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject("No app can open that link")
    }
  }
}
