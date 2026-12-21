package com.franedv.remotedesk

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.view.Display
import androidx.core.app.NotificationCompat
import kotlin.math.max
import kotlin.math.roundToInt

/** Foreground service: screen → hardware H.264 encoder → Rust. */
class ScreenShareService : Service() {
    companion object {
        @Volatile var instance: ScreenShareService? = null
        private const val NOTIFY_ID = 7
        private const val ACTION_STOP = "stop"
    }

    private var projection: MediaProjection? = null
    private var display: VirtualDisplay? = null
    @Volatile private var codec: MediaCodec? = null
    @Volatile private var running = false
    private var maxDim = 1280
    @Volatile private var bitrate = 1_500_000
    private var fps = 24
    private var width = 0
    private var height = 0
    private var thread: Thread? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSharing()
            return START_NOT_STICKY
        }
        startForegroundNow()
        if (intent == null || running) return START_NOT_STICKY
        maxDim = intent.getIntExtra("maxDim", maxDim)
        bitrate = intent.getIntExtra("bitrate", bitrate)
        fps = intent.getIntExtra("fps", fps)
        val data: Intent? = if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra("data", Intent::class.java)
        else @Suppress("DEPRECATION") intent.getParcelableExtra("data")
        val mpm = getSystemService(MediaProjectionManager::class.java)
        val p = data?.let { mpm.getMediaProjection(intent.getIntExtra("resultCode", 0), it) }
        if (p == null) {
            stopSharing()
            return START_NOT_STICKY
        }
        projection = p
        p.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() = stopSharing()
        }, Handler(Looper.getMainLooper()))
        instance = this
        running = true
        thread = Thread({ encodeLoop() }, "remotedesk-encoder").also { it.start() }
        return START_NOT_STICKY
    }

    private fun startForegroundNow() {
        val nm = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= 26) {
            nm.createNotificationChannel(NotificationChannel("share", "Pantalla compartida", NotificationManager.IMPORTANCE_LOW))
        }
        val stop = PendingIntent.getService(this, 1, Intent(this, ScreenShareService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE)
        val open = PendingIntent.getActivity(this, 2, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val n: Notification = NotificationCompat.Builder(this, "share")
            .setSmallIcon(android.R.drawable.presence_video_online)
            .setContentTitle("Compartiendo pantalla con RemoteDesk")
            .setContentText("Otro equipo puede ver y controlar este celular.")
            .setOngoing(true)
            .setContentIntent(open)
            .addAction(0, "Terminar", stop)
            .build()
        if (Build.VERSION.SDK_INT >= 29) startForeground(NOTIFY_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        else startForeground(NOTIFY_ID, n)
    }

    /** Screen size in the current rotation, scaled so the long side is maxDim. */
    private fun targetSize(): Triple<Int, Int, Int> {
        val d = getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
        val p = Point()
        @Suppress("DEPRECATION") d.getRealSize(p)
        val scale = minOf(1f, maxDim.toFloat() / max(p.x, p.y))
        // Encoders want multiples of 16.
        val w = ((p.x * scale) / 16).roundToInt() * 16
        val h = ((p.y * scale) / 16).roundToInt() * 16
        return Triple(w, h, resources.displayMetrics.densityDpi)
    }

    private fun newCodec(w: Int, h: Int): MediaCodec {
        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, w, h).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 10)
            // A still screen produces no frames; repeat one so late keyframes still arrive.
            setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 500_000L)
        }
        return MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC).apply {
            configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        }
    }

    private fun encodeLoop() {
        val info = MediaCodec.BufferInfo()
        var config = ByteArray(0)
        var size = Triple(0, 0, 0)
        var lastCheck = 0L
        try {
            while (running) {
                // (Re)start on the first pass and whenever the phone rotates.
                val now = System.currentTimeMillis()
                if (codec == null || now - lastCheck > 500) {
                    lastCheck = now
                    val t = targetSize()
                    if (codec == null || t.first != size.first || t.second != size.second) {
                        size = t
                        restart(t)
                        config = ByteArray(0)
                    }
                }
                val c = codec ?: break
                val index = c.dequeueOutputBuffer(info, 100_000)
                if (index < 0) continue
                val buf = c.getOutputBuffer(index)
                val bytes = ByteArray(info.size)
                if (buf != null) {
                    buf.position(info.offset)
                    buf.get(bytes, 0, info.size)
                }
                c.releaseOutputBuffer(index, false)
                if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
                    config = bytes
                    continue
                }
                val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                val frame = if (key) config + bytes else bytes
                if (!NativeBridge.onFrame(frame, key, width, height)) break
            }
        } catch (e: Exception) {
            android.util.Log.w("RemoteDesk", "encoder", e)
        }
        Handler(Looper.getMainLooper()).post { stopSharing() }
    }

    private fun restart(t: Triple<Int, Int, Int>) {
        val (w, h, dpi) = t
        display?.surface = null
        codec?.let { runCatching { it.stop() }; it.release() }
        val c = newCodec(w, h)
        val surface = c.createInputSurface()
        c.start()
        width = w
        height = h
        codec = c
        val d = display
        if (d == null) {
            display = projection?.createVirtualDisplay("RemoteDesk", w, h, dpi, DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, surface, null, null)
        } else {
            d.resize(w, h, dpi)
            d.surface = surface
        }
    }

    fun setBitrate(bps: Int) {
        bitrate = bps
        runCatching { codec?.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, bps) }) }
    }

    fun requestKeyframe() {
        runCatching { codec?.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) }) }
    }

    fun stopSharing() {
        val wasRunning = running || instance != null
        running = false
        instance = null
        thread?.let { if (it !== Thread.currentThread()) runCatching { it.join(500) } }
        display?.release()
        display = null
        codec?.let { runCatching { it.stop() }; runCatching { it.release() } }
        codec = null
        projection?.stop()
        projection = null
        if (Build.VERSION.SDK_INT >= 24) stopForeground(STOP_FOREGROUND_REMOVE) else @Suppress("DEPRECATION") stopForeground(true)
        stopSelf()
        if (wasRunning) NativeBridge.onCaptureEnded()
    }

    override fun onDestroy() {
        if (running) stopSharing()
        super.onDestroy()
    }
}
