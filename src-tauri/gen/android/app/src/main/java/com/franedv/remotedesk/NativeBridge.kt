package com.franedv.remotedesk

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.provider.Settings

/** Calls between the Rust core and the Android screen-sharing pieces. */
@SuppressLint("StaticFieldLeak")
object NativeBridge {
    init {
        System.loadLibrary("remotedesk_lib")
    }

    lateinit var app: Context
    private val main = Handler(Looper.getMainLooper())

    // ---- Kotlin → Rust ----
    @JvmStatic external fun nativeInit()
    /** One encoded H.264 frame (Annex B). False when nobody wants it any more. */
    @JvmStatic external fun onFrame(data: ByteArray, key: Boolean, width: Int, height: Int): Boolean
    @JvmStatic external fun onCaptureEnded()

    // ---- Rust → Kotlin ----
    @JvmStatic
    fun startCapture(maxDim: Int, bitrate: Int, fps: Int) {
        main.post { ConsentActivity.request(app, maxDim, bitrate, fps) }
    }

    @JvmStatic
    fun stopCapture() {
        main.post { ScreenShareService.instance?.stopSharing() }
    }

    @JvmStatic
    fun setBitrate(bps: Int) {
        ScreenShareService.instance?.setBitrate(bps)
    }

    @JvmStatic
    fun requestKeyframe() {
        ScreenShareService.instance?.requestKeyframe()
    }

    /** Input only acts while a share is running, so its notification is visible. */
    private fun input(): InputService? =
        if (ScreenShareService.instance != null) InputService.instance else null

    /** Normalised points x0,y0,x1,y1… replayed over durationMs. */
    @JvmStatic
    fun gesture(points: FloatArray, durationMs: Int) {
        main.post { input()?.gesture(points, durationMs.toLong()) }
    }

    @JvmStatic
    fun scroll(x: Float, y: Float, dx: Int, dy: Int) {
        main.post { input()?.scroll(x, y, dx, dy) }
    }

    @JvmStatic
    fun key(name: String) {
        main.post { input()?.key(name) }
    }

    @JvmStatic
    fun typeText(text: String) {
        main.post { input()?.typeText(text) }
    }

    @JvmStatic
    fun accessibilityEnabled(): Boolean = InputService.instance != null

    @JvmStatic
    fun openAccessibilitySettings() {
        main.post {
            app.startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
    }
}
