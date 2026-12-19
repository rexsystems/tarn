package app.tarn.desktop

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // Android 13+: media notification + nearby Wi-Fi + local network discovery for Cast.
    if (Build.VERSION.SDK_INT >= 33) {
      val wanted = mutableListOf(
        Manifest.permission.POST_NOTIFICATIONS,
        Manifest.permission.NEARBY_WIFI_DEVICES,
      )
      if (Build.VERSION.SDK_INT >= 36) {
        wanted.add("android.permission.ACCESS_LOCAL_NETWORK")
      }
      val needed = wanted.filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
      if (needed.isNotEmpty()) {
        requestPermissions(needed.toTypedArray(), 1)
      }
    }
    // Background playback + lock-screen controls.
    try {
      startForegroundService(Intent(this, PlaybackService::class.java))
    } catch (_: Throwable) {
    }
    CastManager.attachActivity(this)
  }

  override fun onResume() {
    super.onResume()
    CastManager.attachActivity(this)
  }

  override fun onDestroy() {
    CastManager.detachActivity(this)
    super.onDestroy()
  }
}
