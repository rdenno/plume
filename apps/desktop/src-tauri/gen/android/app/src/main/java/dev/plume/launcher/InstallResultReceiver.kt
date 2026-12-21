package dev.plume.launcher

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.widget.Toast

/** Receives the outcome of an install session started by [PlumePlugin.installApks]. */
class InstallResultReceiver : BroadcastReceiver() {
  companion object {
    const val ACTION = "dev.plume.launcher.INSTALL_RESULT"
  }

  override fun onReceive(context: Context, intent: Intent) {
    if (intent.action != ACTION) return
    when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
      PackageInstaller.STATUS_PENDING_USER_ACTION -> {
        val confirm =
          if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
          } else {
            @Suppress("DEPRECATION") intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
          }
        confirm?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        confirm?.let { context.startActivity(it) }
      }
      PackageInstaller.STATUS_SUCCESS -> toast(context, "Game installed")
      else -> {
        val message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)
        toast(context, "Install failed: ${message ?: "cancelled"}")
      }
    }
  }

  private fun toast(context: Context, text: String) {
    Toast.makeText(context, text, Toast.LENGTH_LONG).show()
  }
}
