package app.tarn.desktop

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.support.v4.media.MediaBrowserCompat
import android.support.v4.media.MediaDescriptionCompat
import android.support.v4.media.MediaMetadataCompat
import android.support.v4.media.session.MediaSessionCompat
import android.support.v4.media.session.PlaybackStateCompat
import androidx.core.app.NotificationCompat
import androidx.media.MediaBrowserServiceCompat
import androidx.media.app.NotificationCompat as MediaNotificationCompat
import androidx.mediarouter.media.MediaRouter
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/**
 * Keeps playback alive in the background, provides Android Auto browse/play
 * via MediaBrowserServiceCompat + MediaSessionCompat, manages AudioFocus, and
 * holds partial wake/Wi-Fi locks while playing.
 */
class PlaybackService : MediaBrowserServiceCompat() {
  private lateinit var session: MediaSessionCompat
  private val handler = Handler(Looper.getMainLooper())

  private var inForeground = false
  private var lastId = ""
  private var lastPlaying: Boolean? = null
  private var lastTitle = ""
  private var cover: Bitmap? = null
  private var coverFor = ""
  private var dirty = false
  private var wakeLock: PowerManager.WakeLock? = null
  private var wifiLock: WifiManager.WifiLock? = null
  private var focusRequest: AudioFocusRequest? = null
  private var hasAudioFocus = false
  private var pausedByFocusLoss = false
  private var notifiedReady = false
  private var lastFocusReqMs = 0L
  private var routeReady = false

  private val reopenAudioRunnable = Runnable {
    try {
      MediaBridge.nativeAudioRouteChanged()
    } catch (_: Throwable) {
    }
  }

  private val audioDeviceCallback = object : AudioDeviceCallback() {
    override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) {
      if (!routeReady) return
      handler.removeCallbacks(reopenAudioRunnable)
      handler.postDelayed(reopenAudioRunnable, 350)
    }

    override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>?) {
      if (!routeReady) return
      handler.removeCallbacks(reopenAudioRunnable)
      handler.postDelayed(reopenAudioRunnable, 350)
    }
  }

  private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
    when (change) {
      AudioManager.AUDIOFOCUS_GAIN -> {
        hasAudioFocus = true
        if (pausedByFocusLoss) {
          pausedByFocusLoss = false
          act("play")
        }
      }
      AudioManager.AUDIOFOCUS_LOSS -> {
        hasAudioFocus = false
        val sinceReq = System.currentTimeMillis() - lastFocusReqMs
        if (sinceReq < 4000L) {
          // Android Auto projection handoff briefly grabs AUDIOFOCUS_GAIN right after play.
          if (lastPlaying == true) {
            pausedByFocusLoss = true
          }
        } else {
          pausedByFocusLoss = false
          act("pause")
        }
      }
      AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
      AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
        hasAudioFocus = false
        if (lastPlaying == true) {
          pausedByFocusLoss = true
          act("pause")
        }
      }
    }
  }

  private val tick = object : Runnable {
    override fun run() {
      try {
        refresh()
      } catch (_: Throwable) {
      }
      handler.postDelayed(this, 1000)
    }
  }

  override fun onCreate() {
    super.onCreate()
    val nm = getSystemService(NotificationManager::class.java)
    nm.createNotificationChannel(
      NotificationChannel(CHANNEL, "Playback", NotificationManager.IMPORTANCE_LOW).apply {
        setShowBadge(false)
      }
    )
    session = MediaSessionCompat(this, "Tarn").apply {
      setCallback(object : MediaSessionCompat.Callback() {
        override fun onPlay() {
          requestFocus()
          act("play")
        }
        override fun onPause() = act("pause")
        override fun onSkipToNext() {
          requestFocus()
          act("next")
        }
        override fun onSkipToPrevious() {
          requestFocus()
          act("prev")
        }
        override fun onStop() {
          abandonFocus()
          act("stop")
        }
        override fun onSeekTo(pos: Long) = act("seek:" + (pos / 1000.0))
        override fun onPlayFromMediaId(mediaId: String?, extras: Bundle?) {
          if (mediaId.isNullOrEmpty()) return
          requestFocus()
          try {
            MediaBridge.nativePlayMediaId(mediaId)
          } catch (_: Throwable) {
          }
        }
        override fun onPlayFromSearch(query: String?, extras: Bundle?) {
          requestFocus()
          try {
            MediaBridge.nativePlayFromSearch(query ?: "")
          } catch (_: Throwable) {
          }
        }
      })
      isActive = true
    }
    sessionToken = session.sessionToken
    session.setPlaybackState(
      PlaybackStateCompat.Builder()
        .setActions(
          PlaybackStateCompat.ACTION_PLAY or PlaybackStateCompat.ACTION_PAUSE or
            PlaybackStateCompat.ACTION_PLAY_PAUSE or PlaybackStateCompat.ACTION_SKIP_TO_NEXT or
            PlaybackStateCompat.ACTION_SKIP_TO_PREVIOUS or PlaybackStateCompat.ACTION_SEEK_TO or
            PlaybackStateCompat.ACTION_STOP or PlaybackStateCompat.ACTION_PLAY_FROM_MEDIA_ID or
            PlaybackStateCompat.ACTION_PLAY_FROM_SEARCH
        )
        .setState(PlaybackStateCompat.STATE_NONE, 0L, 0f)
        .build()
    )
    CastManager.init(this)
    try {
      MediaRouter.getInstance(this).setMediaSessionCompat(session)
    } catch (_: Throwable) {
    }
    // Must call startForeground soon after startForegroundService().
    goForeground(buildNotification("Tarn", "", false))
    try {
      getSystemService(AudioManager::class.java)?.registerAudioDeviceCallback(audioDeviceCallback, handler)
      handler.postDelayed({ routeReady = true }, 1000)
    } catch (_: Throwable) {
    }
    handler.post(tick)
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    intent?.getStringExtra(EXTRA_ACTION)?.let {
      if (it == "play") requestFocus()
      act(it)
    }
    return START_STICKY
  }

  override fun onDestroy() {
    handler.removeCallbacks(tick)
    handler.removeCallbacks(reopenAudioRunnable)
    try {
      getSystemService(AudioManager::class.java)?.unregisterAudioDeviceCallback(audioDeviceCallback)
    } catch (_: Throwable) {
    }
    updateLocks(false)
    abandonFocus()
    try {
      MediaRouter.getInstance(this).setMediaSessionCompat(null)
    } catch (_: Throwable) {
    }
    session.release()
    super.onDestroy()
  }

  override fun onGetRoot(
    clientPackageName: String,
    clientUid: Int,
    rootHints: Bundle?,
  ): BrowserRoot {
    val extras = Bundle().apply {
      putBoolean("android.media.browse.CONTENT_STYLE_SUPPORTED", true)
      putInt("android.media.browse.CONTENT_STYLE_BROWSABLE_HINT", 1)
      putInt("android.media.browse.CONTENT_STYLE_PLAYABLE_HINT", 1)
    }
    return BrowserRoot("__ROOT__", extras)
  }

  override fun onLoadChildren(
    parentId: String,
    result: Result<MutableList<MediaBrowserCompat.MediaItem>>,
  ) {
    result.detach()
    Thread {
      val list = mutableListOf<MediaBrowserCompat.MediaItem>()
      try {
        val raw = MediaBridge.nativeBrowse(parentId)
        val arr = JSONArray(raw)
        for (i in 0 until arr.length()) {
          val o = arr.getJSONObject(i)
          val id = o.optString("id")
          val title = o.optString("title")
          val sub = o.optString("subtitle")
          val coverUrl = o.optString("cover")
          val browsable = o.optBoolean("browsable", false)
          val playable = o.optBoolean("playable", false)
          val db = MediaDescriptionCompat.Builder()
            .setMediaId(id)
            .setTitle(title)
            .setSubtitle(sub)
          if (coverUrl.startsWith("http")) {
            db.setIconUri(Uri.parse(coverUrl))
          }
          var flags = 0
          if (browsable) flags = flags or MediaBrowserCompat.MediaItem.FLAG_BROWSABLE
          if (playable) flags = flags or MediaBrowserCompat.MediaItem.FLAG_PLAYABLE
          list.add(MediaBrowserCompat.MediaItem(db.build(), flags))
        }
      } catch (_: Throwable) {
      }
      result.sendResult(list)
    }.start()
  }

  private fun act(a: String) {
    try {
      MediaBridge.nativeAction(a)
    } catch (_: Throwable) {
    }
  }

  private fun requestFocus() {
    if (hasAudioFocus) return
    try {
      val am = getSystemService(AudioManager::class.java) ?: return
      val res = if (Build.VERSION.SDK_INT >= 26) {
        val req = focusRequest ?: AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
          .setAudioAttributes(
            AudioAttributes.Builder()
              .setUsage(AudioAttributes.USAGE_MEDIA)
              .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
              .build()
          )
          .setOnAudioFocusChangeListener(focusListener, handler)
          .build().also { focusRequest = it }
        am.requestAudioFocus(req)
      } else {
        @Suppress("DEPRECATION")
        am.requestAudioFocus(focusListener, AudioManager.STREAM_MUSIC, AudioManager.AUDIOFOCUS_GAIN)
      }
      hasAudioFocus = res == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
      if (hasAudioFocus) lastFocusReqMs = System.currentTimeMillis()
    } catch (_: Throwable) {
    }
  }

  private fun abandonFocus() {
    if (!hasAudioFocus) return
    try {
      val am = getSystemService(AudioManager::class.java) ?: return
      if (Build.VERSION.SDK_INT >= 26) {
        focusRequest?.let { am.abandonAudioFocusRequest(it) }
      } else {
        @Suppress("DEPRECATION")
        am.abandonAudioFocus(focusListener)
      }
    } catch (_: Throwable) {
    }
    hasAudioFocus = false
  }

  private fun refresh() {
    val st = JSONObject(MediaBridge.nativeState())
    if (!notifiedReady && st.has("has")) {
      notifiedReady = true
      notifyChildrenChanged("__ROOT__")
    }
    if (st.optBoolean("login", false)) {
      startActivity(Intent(this, LoginActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
    if (!st.optBoolean("has", false)) {
      updateLocks(false)
      if (inForeground && lastId.isNotEmpty()) {
        stopForeground(STOP_FOREGROUND_REMOVE)
        inForeground = false
      }
      lastId = ""
      lastPlaying = null
      return
    }
    val id = st.optString("id")
    val title = st.optString("title")
    val artist = st.optString("artist")
    val playing = st.optBoolean("playing", false)
    val position = (st.optDouble("position", 0.0) * 1000).toLong()
    val duration = (st.optDouble("duration", 0.0) * 1000).toLong()
    val coverUrl = if (st.isNull("cover")) "" else st.optString("cover")

    if (playing) requestFocus()

    val changed = id != lastId || playing != lastPlaying || title != lastTitle || dirty
    dirty = false
    if (id != lastId) {
      cover = null
      coverFor = ""
      fetchCover(id, coverUrl)
      notifyChildrenChanged("__QUEUE__")
    }

    if (changed || duration > 0) {
      val md = MediaMetadataCompat.Builder()
        .putString(MediaMetadataCompat.METADATA_KEY_MEDIA_ID, id)
        .putString(MediaMetadataCompat.METADATA_KEY_TITLE, title)
        .putString(MediaMetadataCompat.METADATA_KEY_ARTIST, artist)
        .putString(MediaMetadataCompat.METADATA_KEY_ALBUM, if (st.isNull("album")) "" else st.optString("album"))
      if (duration > 0) md.putLong(MediaMetadataCompat.METADATA_KEY_DURATION, duration)
      cover?.let { md.putBitmap(MediaMetadataCompat.METADATA_KEY_ALBUM_ART, it) }
      session.setMetadata(md.build())
    }
    session.setPlaybackState(
      PlaybackStateCompat.Builder()
        .setActions(
          PlaybackStateCompat.ACTION_PLAY or PlaybackStateCompat.ACTION_PAUSE or
            PlaybackStateCompat.ACTION_PLAY_PAUSE or PlaybackStateCompat.ACTION_SKIP_TO_NEXT or
            PlaybackStateCompat.ACTION_SKIP_TO_PREVIOUS or PlaybackStateCompat.ACTION_SEEK_TO or
            PlaybackStateCompat.ACTION_STOP or PlaybackStateCompat.ACTION_PLAY_FROM_MEDIA_ID or
            PlaybackStateCompat.ACTION_PLAY_FROM_SEARCH
        )
        .setState(
          if (playing) PlaybackStateCompat.STATE_PLAYING else PlaybackStateCompat.STATE_PAUSED,
          position,
          if (playing) 1f else 0f
        )
        .build()
    )

    if (changed || !inForeground) {
      goForeground(buildNotification(title, artist, playing))
    }
    updateLocks(playing)
    lastId = id
    lastPlaying = playing
    lastTitle = title
  }

  private fun fetchCover(id: String, url: String) {
    if (!url.startsWith("http")) return
    Thread {
      try {
        val c = URL(url).openConnection() as HttpURLConnection
        c.connectTimeout = 8000
        c.readTimeout = 8000
        val bmp = c.inputStream.use { BitmapFactory.decodeStream(it) }
        handler.post {
          if (bmp != null && id == lastId) {
            cover = bmp
            coverFor = id
            dirty = true // re-send metadata + notification with the art
          }
        }
      } catch (_: Throwable) {
      }
    }.start()
  }

  private fun updateLocks(active: Boolean) {
    try {
      if (active) {
        if (wakeLock == null) {
          wakeLock = getSystemService(PowerManager::class.java)
            ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "tarn:playback")
            ?.apply { setReferenceCounted(false) }
        }
        if (wakeLock?.isHeld == false) wakeLock?.acquire()

        if (wifiLock == null) {
          val mode = if (Build.VERSION.SDK_INT >= 29) {
            WifiManager.WIFI_MODE_FULL_LOW_LATENCY
          } else {
            @Suppress("DEPRECATION")
            WifiManager.WIFI_MODE_FULL_HIGH_PERF
          }
          wifiLock = applicationContext.getSystemService(WifiManager::class.java)
            ?.createWifiLock(mode, "tarn:playback")
            ?.apply { setReferenceCounted(false) }
        }
        if (wifiLock?.isHeld == false) wifiLock?.acquire()
      } else {
        if (wakeLock?.isHeld == true) wakeLock?.release()
        if (wifiLock?.isHeld == true) wifiLock?.release()
      }
    } catch (_: Throwable) {
    }
  }

  private fun goForeground(n: Notification) {
    try {
      if (Build.VERSION.SDK_INT >= 29) {
        startForeground(NOTIF_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
      } else {
        startForeground(NOTIF_ID, n)
      }
      inForeground = true
    } catch (_: Throwable) {
    }
  }

  private fun action(icon: Int, label: String, a: String, code: Int): NotificationCompat.Action {
    val pi = PendingIntent.getService(
      this, code,
      Intent(this, PlaybackService::class.java).putExtra(EXTRA_ACTION, a),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    )
    return NotificationCompat.Action.Builder(icon, label, pi).build()
  }

  private fun buildNotification(title: String, artist: String, playing: Boolean): Notification {
    val open = PendingIntent.getActivity(
      this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    )
    val b = NotificationCompat.Builder(this, CHANNEL)
      .setSmallIcon(android.R.drawable.ic_media_play)
      .setContentTitle(title)
      .setContentText(artist)
      .setContentIntent(open)
      .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
      .setOnlyAlertOnce(true)
      .setOngoing(playing)
      .addAction(action(android.R.drawable.ic_media_previous, "Previous", "prev", 1))
      .addAction(
        if (playing) action(android.R.drawable.ic_media_pause, "Pause", "pause", 2)
        else action(android.R.drawable.ic_media_play, "Play", "play", 2)
      )
      .addAction(action(android.R.drawable.ic_media_next, "Next", "next", 3))
      .setStyle(
        MediaNotificationCompat.MediaStyle()
          .setMediaSession(session.sessionToken)
          .setShowActionsInCompactView(0, 1, 2)
      )
    cover?.let { b.setLargeIcon(it) }
    return b.build()
  }

  companion object {
    const val CHANNEL = "playback"
    const val NOTIF_ID = 4242
    const val EXTRA_ACTION = "tarn.action"
  }
}
