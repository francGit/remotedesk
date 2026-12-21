package com.franedv.remotedesk

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Display
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo

/** Turns the remote's clicks and keys into touches on this phone. */
class InputService : AccessibilityService() {
    companion object {
        @Volatile var instance: InputService? = null
    }

    private val handler = Handler(Looper.getMainLooper())
    private var scrollX = 0f
    private var scrollY = 0f
    private var scrollDx = 0
    private var scrollDy = 0
    private val flushScroll = Runnable { doScroll() }

    override fun onServiceConnected() {
        instance = this
    }

    override fun onUnbind(intent: android.content.Intent?): Boolean {
        instance = null
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        instance = null
        super.onDestroy()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}
    override fun onInterrupt() {}

    private fun screen(): Point {
        val p = Point()
        @Suppress("DEPRECATION")
        getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY).getRealSize(p)
        return p
    }

    fun gesture(points: FloatArray, durationMs: Long) {
        if (points.size < 2) return
        val s = screen()
        val path = Path()
        path.moveTo(points[0].coerceIn(0f, 1f) * s.x, points[1].coerceIn(0f, 1f) * s.y)
        var i = 2
        while (i + 1 < points.size) {
            path.lineTo(points[i].coerceIn(0f, 1f) * s.x, points[i + 1].coerceIn(0f, 1f) * s.y)
            i += 2
        }
        val d = durationMs.coerceIn(1, GestureDescription.getMaxGestureDuration())
        dispatchGesture(GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(path, 0, d)).build(), null, null)
    }

    /** Mouse wheel → one swipe per burst of wheel steps. */
    fun scroll(x: Float, y: Float, dx: Int, dy: Int) {
        scrollX = x
        scrollY = y
        scrollDx += dx
        scrollDy += dy
        handler.removeCallbacks(flushScroll)
        handler.postDelayed(flushScroll, 90)
    }

    private fun doScroll() {
        val step = 0.09f
        val tx = (scrollX - scrollDx * step).coerceIn(0.03f, 0.97f)
        val ty = (scrollY - scrollDy * step).coerceIn(0.03f, 0.97f)
        scrollDx = 0
        scrollDy = 0
        gesture(floatArrayOf(scrollX, scrollY, tx, ty), 220)
    }

    fun key(name: String) {
        when (name) {
            "Escape", "AndroidBack", "BrowserBack" -> performGlobalAction(GLOBAL_ACTION_BACK)
            "AndroidHome", "Home" -> performGlobalAction(GLOBAL_ACTION_HOME)
            "AndroidRecents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            "Backspace" -> editText { it.dropLast(1) }
            "Enter" -> {
                val node = focused()
                if (Build.VERSION.SDK_INT >= 30 && node != null) {
                    node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
                } else {
                    editText { it + "\n" }
                }
            }
        }
    }

    fun typeText(text: String) = editText { it + text }

    private fun focused(): AccessibilityNodeInfo? = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)

    private fun editText(change: (String) -> String) {
        val node = focused() ?: return
        if (!node.isEditable) return
        val hint = Build.VERSION.SDK_INT >= 26 && node.isShowingHintText
        val current = if (hint) "" else node.text?.toString() ?: ""
        val next = change(current)
        node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, next)
        })
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, next.length)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, next.length)
        })
    }
}
