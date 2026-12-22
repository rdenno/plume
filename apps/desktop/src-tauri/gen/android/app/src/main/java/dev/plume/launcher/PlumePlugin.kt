package dev.plume.launcher

import android.Manifest
import android.app.Activity
import android.app.PendingIntent
import android.content.ClipData
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import android.view.WindowManager
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.content.pm.PackageInfoCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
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
class KeepScreenOnArgs {
  var on: Boolean = false
}

@InvokeArg
class ShareArgs {
  lateinit var path: String
}

/**
 * The Android side of Plume: package installs, compatibility app detection and launch, and
 * storage permissions. Called from Rust only (see `src/android.rs`).
 */
@TauriPlugin
class PlumePlugin(private val activity: Activity) : Plugin(activity) {
  private val packages: PackageManager
    get() = activity.packageManager

  private fun hasStorageAccess(): Boolean =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      Environment.isExternalStorageManager()
    } else {
      ContextCompat.checkSelfPermission(activity, Manifest.permission.WRITE_EXTERNAL_STORAGE) ==
        PackageManager.PERMISSION_GRANTED
    }

  private fun canInstallPackages(): Boolean =
    Build.VERSION.SDK_INT < Build.VERSION_CODES.O || packages.canRequestPackageInstalls()

  private fun vulkanVersion(): String? {
    val feature =
      packages.systemAvailableFeatures.firstOrNull {
        it.name == PackageManager.FEATURE_VULKAN_HARDWARE_VERSION
      } ?: return null
    val v = feature.version
    return "${v shr 22}.${(v shr 12) and 0x3ff}.${v and 0xfff}"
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
    info.put("targetSdk", activity.applicationInfo.targetSdkVersion)
    vulkanVersion()?.let { info.put("vulkan", it) }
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
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      openSettings(
        invoke,
        Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, appUri()),
        Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION),
      )
    } else {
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

  @Command
  fun keepScreenOn(invoke: Invoke) {
    val args = invoke.parseArgs(KeepScreenOnArgs::class.java)
    activity.runOnUiThread {
      val flag = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
      if (args.on) activity.window.addFlags(flag) else activity.window.clearFlags(flag)
      invoke.resolve()
    }
  }

  /** Offers a copy of a private log file to other apps through the share sheet. */
  @Command
  fun shareLog(invoke: Invoke) {
    val args = invoke.parseArgs(ShareArgs::class.java)
    try {
      val copy = File(activity.cacheDir, "share/plume-windows-selftest.txt")
      File(args.path).copyTo(copy, overwrite = true)
      val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", copy)
      val send =
        Intent(Intent.ACTION_SEND).apply {
          type = "text/plain"
          putExtra(Intent.EXTRA_STREAM, uri)
          putExtra(Intent.EXTRA_SUBJECT, "Plume Windows support self test")
          clipData = ClipData.newRawUri(null, uri)
          addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
      activity.startActivity(Intent.createChooser(send, "Share the log"))
      invoke.resolve()
    } catch (e: Exception) {
      invoke.reject("Could not share the log: ${e.message}")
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
