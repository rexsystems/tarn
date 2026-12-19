package app.tarn.desktop

import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.View
import android.view.ViewGroup
import androidx.appcompat.app.AppCompatActivity
import androidx.mediarouter.app.MediaRouteButton
import androidx.mediarouter.media.MediaRouter
import androidx.mediarouter.media.MediaRouterParams
import com.google.android.gms.cast.MediaInfo
import com.google.android.gms.cast.MediaLoadRequestData
import com.google.android.gms.cast.MediaMetadata
import com.google.android.gms.cast.MediaSeekOptions
import com.google.android.gms.cast.MediaStatus
import com.google.android.gms.cast.framework.CastButtonFactory
import com.google.android.gms.cast.framework.CastContext
import com.google.android.gms.cast.framework.CastSession
import com.google.android.gms.cast.framework.SessionManagerListener
import com.google.android.gms.cast.framework.media.RemoteMediaClient
import com.google.android.gms.common.images.WebImage
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.net.Inet4Address
import java.net.NetworkInterface
import java.util.concurrent.Executors

object CastManager {
  private const val TAG = "TarnCast"
  private val handler = Handler(Looper.getMainLooper())
  private val executor = Executors.newSingleThreadExecutor()
  private var initialized = false
  private var castContext: CastContext? = null
  private var session: CastSession? = null
  private var activityRef: WeakReference<AppCompatActivity>? = null
  private var routeButtonRef: WeakReference<MediaRouteButton>? = null
  private var currentTrackId = ""
  private var finishedSentForId = ""
  private var discoveryRegistered = false
  private val routeCallback = object : MediaRouter.Callback() {}

  private val progressListener = RemoteMediaClient.ProgressListener { posMs, durMs ->
    pushState(posMs / 1000.0, durMs / 1000.0)
  }

  private val mediaCallback = object : RemoteMediaClient.Callback() {
    override fun onStatusUpdated() {
      val client = session?.remoteMediaClient ?: return
      val status = client.mediaStatus
      val pos = client.approximateStreamPosition / 1000.0
      val dur = client.streamDuration / 1000.0
      pushState(pos, dur)
      if (
        status != null &&
        status.playerState == MediaStatus.PLAYER_STATE_IDLE &&
        status.idleReason == MediaStatus.IDLE_REASON_FINISHED &&
        currentTrackId.isNotEmpty() &&
        finishedSentForId != currentTrackId
      ) {
        finishedSentForId = currentTrackId
        try {
          MediaBridge.nativeAction("next")
        } catch (_: Throwable) {
        }
      }
    }
  }

  private val sessionListener = object : SessionManagerListener<CastSession> {
    override fun onSessionStarting(s: CastSession) {}
    override fun onSessionStarted(s: CastSession, sessionId: String) = attachSession(s)
    override fun onSessionStartFailed(s: CastSession, error: Int) {
      Log.w(TAG, "Cast session start failed: $error")
      detachSession()
    }
    override fun onSessionEnding(s: CastSession) {}
    override fun onSessionEnded(s: CastSession, error: Int) = detachSession()
    override fun onSessionResuming(s: CastSession, sessionId: String) {}
    override fun onSessionResumed(s: CastSession, wasSuspended: Boolean) = attachSession(s)
    override fun onSessionResumeFailed(s: CastSession, error: Int) = detachSession()
    override fun onSessionSuspended(s: CastSession, reason: Int) = pushState(0.0, 0.0)
  }

  private val pollRunnable = object : Runnable {
    override fun run() {
      try {
        while (true) {
          val raw = MediaBridge.nativeCastPoll()
          if (raw.isEmpty()) break
          handleCommand(JSONObject(raw))
        }
      } catch (_: Throwable) {
      }
      handler.postDelayed(this, 250)
    }
  }

  fun init(context: Context) {
    if (initialized) return
    initialized = true
    handler.post {
      try {
        val appCtx = context.applicationContext
        val mr = MediaRouter.getInstance(appCtx)
        mr.setRouterParams(
          MediaRouterParams.Builder()
            .setMediaTransferReceiverEnabled(true)
            .setOutputSwitcherEnabled(true)
            .setTransferToLocalEnabled(true)
            .build()
        )
        CastContext.getSharedInstance(appCtx, executor)
          .addOnSuccessListener { ctx ->
            handler.post {
              castContext = ctx
              ctx.sessionManager.addSessionManagerListener(sessionListener, CastSession::class.java)
              ctx.sessionManager.currentCastSession?.let { attachSession(it) }
              if (!discoveryRegistered) {
                ctx.mergedSelector?.let { sel ->
                  mr.addCallback(sel, routeCallback, MediaRouter.CALLBACK_FLAG_REQUEST_DISCOVERY)
                  discoveryRegistered = true
                }
              }
              activityRef?.get()?.let { ensureRouteButton(it) }
            }
          }
          .addOnFailureListener { e ->
            Log.e(TAG, "CastContext init failed", e)
            castContext = null
          }
      } catch (e: Throwable) {
        Log.e(TAG, "Cast init error", e)
        castContext = null
      }
      handler.post(pollRunnable)
    }
  }

  fun attachActivity(activity: AppCompatActivity) {
    activityRef = WeakReference(activity)
    init(activity)
    handler.post { ensureRouteButton(activity) }
  }

  fun detachActivity(activity: AppCompatActivity) {
    if (activityRef?.get() === activity) {
      activityRef = null
      routeButtonRef = null
    }
  }

  private fun ensureRouteButton(activity: AppCompatActivity): MediaRouteButton? {
    if (activity.isFinishing || activity.isDestroyed) return null
    val existing = routeButtonRef?.get()
    if (existing != null && existing.isAttachedToWindow) return existing
    return try {
      val btn = MediaRouteButton(activity).apply {
        visibility = View.GONE
      }
      val root = activity.findViewById<ViewGroup>(android.R.id.content) ?: return null
      root.addView(btn, ViewGroup.LayoutParams(1, 1))
      CastButtonFactory.setUpMediaRouteButton(activity.applicationContext, btn)
      routeButtonRef = WeakReference(btn)
      btn
    } catch (e: Throwable) {
      Log.e(TAG, "Failed to attach MediaRouteButton", e)
      null
    }
  }

  private fun attachSession(s: CastSession) {
    if (session !== s) {
      session?.remoteMediaClient?.unregisterCallback(mediaCallback)
      session?.remoteMediaClient?.removeProgressListener(progressListener)
    }
    session = s
    s.remoteMediaClient?.registerCallback(mediaCallback)
    s.remoteMediaClient?.addProgressListener(progressListener, 1000)
    pushState(
      (s.remoteMediaClient?.approximateStreamPosition ?: 0L) / 1000.0,
      (s.remoteMediaClient?.streamDuration ?: 0L) / 1000.0,
    )
  }

  private fun detachSession() {
    session?.remoteMediaClient?.unregisterCallback(mediaCallback)
    session?.remoteMediaClient?.removeProgressListener(progressListener)
    session = null
    currentTrackId = ""
    finishedSentForId = ""
    pushState(0.0, 0.0)
  }

  private fun pushState(posSec: Double, durSec: Double) {
    val s = session
    val connected = s != null && s.isConnected
    val device = if (connected) (s?.castDevice?.friendlyName ?: "Cast device") else ""
    val playing = connected && (s?.remoteMediaClient?.isPlaying == true)
    try {
      MediaBridge.nativeCastState(connected, device, playing, posSec.coerceAtLeast(0.0), durSec.coerceAtLeast(0.0))
    } catch (_: Throwable) {
    }
  }

  private fun handleCommand(cmd: JSONObject) {
    when (cmd.optString("cmd")) {
      "open" -> openPicker()
      "play" -> session?.remoteMediaClient?.play()
      "pause" -> session?.remoteMediaClient?.pause()
      "seek" -> {
        val posMs = (cmd.optDouble("position", 0.0) * 1000.0).toLong().coerceAtLeast(0L)
        session?.remoteMediaClient?.seek(
          MediaSeekOptions.Builder().setPosition(posMs).build()
        )
      }
      "load" -> loadTrack(cmd)
    }
  }

  private fun openPicker() {
    val act = activityRef?.get() ?: return
    if (act.isFinishing || act.isDestroyed) return
    try {
      castContext?.mergedSelector?.let { sel ->
        MediaRouter.getInstance(act.applicationContext)
          .addCallback(sel, routeCallback, MediaRouter.CALLBACK_FLAG_PERFORM_ACTIVE_SCAN)
      }
      val btn = ensureRouteButton(act) ?: return
      btn.showDialog()
    } catch (e: Throwable) {
      Log.e(TAG, "openPicker failed", e)
    }
  }

  private fun loadTrack(cmd: JSONObject) {
    val client = session?.remoteMediaClient ?: return
    val ip = getLocalIpAddress() ?: return
    val port = cmd.optInt("port", 0)
    val path = cmd.optString("path", "")
    if (port <= 0 || path.isEmpty()) return
    val streamUrl = "http://$ip:$port$path"

    val id = cmd.optString("id", "")
    currentTrackId = id
    finishedSentForId = ""
    val mime = cmd.optString("mime", "audio/mp4").ifEmpty { "audio/mp4" }
    val title = cmd.optString("title", "Tarn")
    val artist = cmd.optString("artist", "")
    val album = cmd.optString("album", "")
    val cover = cmd.optString("cover", "")
    val posMs = (cmd.optDouble("position", 0.0) * 1000.0).toLong().coerceAtLeast(0L)
    val durMs = (cmd.optDouble("duration", 0.0) * 1000.0).toLong().coerceAtLeast(0L)
    val playing = cmd.optBoolean("playing", true)

    val metadata = MediaMetadata(MediaMetadata.MEDIA_TYPE_MUSIC_TRACK).apply {
      putString(MediaMetadata.KEY_TITLE, title)
      if (artist.isNotEmpty()) putString(MediaMetadata.KEY_ARTIST, artist)
      if (album.isNotEmpty()) putString(MediaMetadata.KEY_ALBUM_TITLE, album)
      if (cover.startsWith("http")) {
        addImage(WebImage(Uri.parse(cover)))
      }
    }
    val infoBuilder = MediaInfo.Builder(streamUrl)
      .setStreamType(MediaInfo.STREAM_TYPE_BUFFERED)
      .setContentType(mime)
      .setMetadata(metadata)
    if (durMs > 0) {
      infoBuilder.setStreamDuration(durMs)
    }

    val loadReq = MediaLoadRequestData.Builder()
      .setMediaInfo(infoBuilder.build())
      .setAutoplay(playing)
      .setCurrentTime(posMs)
      .build()
    Log.i(TAG, "Loading cast stream: $streamUrl mime=$mime autoplay=$playing")
    client.load(loadReq).setResultCallback { res ->
      if (!res.status.isSuccess) {
        Log.e(TAG, "Cast load failed: ${res.status.statusCode} ${res.status.statusMessage}")
      }
    }
  }

  private fun getLocalIpAddress(): String? {
    try {
      var fallback: String? = null
      val ifaces = NetworkInterface.getNetworkInterfaces() ?: return null
      for (iface in ifaces) {
        if (!iface.isUp || iface.isLoopback) continue
        val isWlan = iface.name.startsWith("wlan") || iface.name.startsWith("eth")
        for (addr in iface.inetAddresses) {
          if (addr is Inet4Address && !addr.isLoopbackAddress) {
            val host = addr.hostAddress ?: continue
            if (isWlan) return host
            if (fallback == null) fallback = host
          }
        }
      }
      return fallback
    } catch (_: Throwable) {
      return null
    }
  }
}
