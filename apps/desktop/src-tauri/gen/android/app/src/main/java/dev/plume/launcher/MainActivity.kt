package dev.plume.launcher

import android.graphics.Color
import android.os.Bundle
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
      view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
      WindowInsetsCompat.CONSUMED
    }
  }
}
