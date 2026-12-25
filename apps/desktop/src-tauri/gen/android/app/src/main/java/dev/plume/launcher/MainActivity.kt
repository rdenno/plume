package dev.plume.launcher

import android.annotation.SuppressLint
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.View
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // Light system bar icons: the app is dark in every theme, whatever the system is set to.
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
      navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
    )
    super.onCreate(savedInstanceState)
    keepOutOfSystemBars(findViewById(android.R.id.content))
  }

  /**
   * Pads the WebView away from the status bar, navigation bar, display cutout and keyboard.
   * Done here because CSS `env(safe-area-inset-*)` does not report the system bars in every
   * Android WebView.
   */
  private fun keepOutOfSystemBars(content: View) {
    content.setBackgroundColor(ContextCompat.getColor(this, R.color.plume_background))
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      val bottom = if (bars.bottom > 0) bars.bottom else unreportedNavBar()
      view.setPadding(bars.left, bars.top, bars.right, bottom)
      WindowInsetsCompat.CONSUMED
    }
  }

  /**
   * How far the navigation bar covers the bottom of this window when Android did not say so.
   * Android 11 gives a freeform window no navigation bar insets, even one that fills the screen
   * and reaches under the bar (the Steam Frame's Android container runs every app that way, and
   * reports no bar in the display's insets either), so the bottom of the page, such as Settings'
   * Save button, would sit under the bar's buttons. The bar is as tall as the system's
   * `navigation_bar_height`; this compares that with where the window ends.
   */
  @SuppressLint("DiscouragedApi", "InternalInsetResource")
  private fun unreportedNavBar(): Int {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R || !isInMultiWindowMode) return 0
    val id = resources.getIdentifier("navigation_bar_height", "dimen", "android")
    if (id == 0) return 0
    val bar = resources.getDimensionPixelSize(id)
    val below = windowManager.maximumWindowMetrics.bounds.bottom - windowManager.currentWindowMetrics.bounds.bottom
    val overlap = (bar - below).coerceAtLeast(0)
    Log.i("Plume", "freeform window: navigation bar $bar px, window ends $below px above the screen's bottom, padding $overlap px")
    return overlap
  }
}
