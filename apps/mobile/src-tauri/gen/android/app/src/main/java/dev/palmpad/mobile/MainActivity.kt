package dev.palmpad.mobile

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Bundle
import android.view.View
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  /**
   * Many Wi-Fi drivers drop multicast frames unless the app holds this lock,
   * which makes mDNS discovery look broken while unicast still works. Keep it
   * only while the activity is resumed; the beacon and deep scan do not need
   * it.
   */
  private var multicastLock: WifiManager.MulticastLock? = null

  override fun onResume() {
    super.onResume()
    val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
    multicastLock = try {
      wifi?.createMulticastLock("palmpad-discovery")?.apply {
        setReferenceCounted(false)
        acquire()
      }
    } catch (_: SecurityException) {
      // CHANGE_WIFI_MULTICAST_STATE missing; discovery falls back to the
      // beacon probe, so this is not fatal.
      null
    }
  }

  override fun onPause() {
    multicastLock?.let { lock -> if (lock.isHeld) lock.release() }
    multicastLock = null
    super.onPause()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)

    // Android WebView does not expose the status bar, cutout or gesture bar
    // through env(safe-area-inset-*): on this phone the probe reports 0px even
    // with viewport-fit=cover, so the page header slides under the clock.
    // The shell stays edge-to-edge and insets the content frame itself, which
    // also covers Android 15+ where edge-to-edge is forced.
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
      insets
    }
  }
}
