package dev.plume.launcher

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/**
 * Keeps Plume's process alive while games install, so a download carries on with the app in
 * the background or closed. Its notification shows what is installing and how far it is.
 * Started and updated by [PlumePlugin.keepInstalling]; it stops itself when told nothing is
 * installing. An install the system ends anyway is resumed the next time Plume starts.
 */
class InstallService : Service() {
  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val notification = build(this, intent?.getStringExtra(EXTRA_TITLE), intent?.getStringExtra(EXTRA_TEXT), intent?.getIntExtra(EXTRA_PERCENT, -1) ?: -1)
    val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0
    ServiceCompat.startForeground(this, NOTIFICATION_ID, notification, type)
    // Not restarted by the system after it kills the process: Plume resumes installs itself
    // when it is opened again.
    return START_NOT_STICKY
  }

  /** Android 15 limits data sync services to 6 hours a day; stop cleanly when told to. */
  override fun onTimeout(startId: Int, fgsType: Int) {
    stopSelf()
  }

  companion object {
    private const val CHANNEL_ID = "installs"
    private const val NOTIFICATION_ID = 7301
    private const val EXTRA_TITLE = "title"
    private const val EXTRA_TEXT = "text"
    private const val EXTRA_PERCENT = "percent"
    @Volatile private var running = false

    private fun channel(context: Context) {
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
      val nm = context.getSystemService(NotificationManager::class.java) ?: return
      if (nm.getNotificationChannel(CHANNEL_ID) == null) {
        val ch = NotificationChannel(CHANNEL_ID, "Game installs", NotificationManager.IMPORTANCE_LOW)
        ch.description = "Shown while Plume downloads a game"
        ch.setShowBadge(false)
        nm.createNotificationChannel(ch)
      }
    }

    private fun build(context: Context, title: String?, text: String?, percent: Int): Notification {
      channel(context)
      val open = context.packageManager.getLaunchIntentForPackage(context.packageName)
      val tap = open?.let {
        PendingIntent.getActivity(context, 0, it, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
      }
      return NotificationCompat.Builder(context, CHANNEL_ID)
        .setSmallIcon(android.R.drawable.stat_sys_download)
        .setContentTitle(title ?: "Installing a game")
        .setContentText(text)
        .setProgress(100, percent.coerceIn(0, 100), percent < 0)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setSilent(true)
        .setCategory(NotificationCompat.CATEGORY_PROGRESS)
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .setContentIntent(tap)
        .build()
    }

    /** Start the service, or update its notification when it already runs. */
    fun show(context: Context, title: String?, text: String?, percent: Int) {
      if (running) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        nm.notify(NOTIFICATION_ID, build(context, title, text, percent))
        return
      }
      val intent = Intent(context, InstallService::class.java)
        .putExtra(EXTRA_TITLE, title)
        .putExtra(EXTRA_TEXT, text)
        .putExtra(EXTRA_PERCENT, percent)
      ContextCompat.startForegroundService(context, intent)
      running = true
    }

    fun stop(context: Context) {
      if (!running) return
      running = false
      context.stopService(Intent(context, InstallService::class.java))
    }
  }
}
