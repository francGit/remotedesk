package com.franedv.remotedesk

import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import androidx.core.app.NotificationCompat

/** Invisible activity that shows Android's "start recording" consent. */
class ConsentActivity : Activity() {
    companion object {
        private const val REQ = 41
        private const val NOTIFY_ID = 42

        fun request(context: Context, maxDim: Int, bitrate: Int, fps: Int) {
            val intent = Intent(context, ConsentActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_NO_ANIMATION)
                .putExtra("maxDim", maxDim).putExtra("bitrate", bitrate).putExtra("fps", fps)
            if (MainActivity.visible) {
                context.startActivity(intent)
                return
            }
            // Android blocks activities from the background: ask through a notification.
            val nm = context.getSystemService(NotificationManager::class.java)
            if (Build.VERSION.SDK_INT >= 26) {
                nm.createNotificationChannel(NotificationChannel("ask", "Solicitudes de conexión", NotificationManager.IMPORTANCE_HIGH))
            }
            val pi = PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            nm.notify(
                NOTIFY_ID,
                NotificationCompat.Builder(context, "ask")
                    .setSmallIcon(android.R.drawable.presence_video_online)
                    .setContentTitle("Alguien quiere ver tu pantalla")
                    .setContentText("Toca para permitirlo con RemoteDesk")
                    .setPriority(NotificationCompat.PRIORITY_HIGH)
                    .setCategory(NotificationCompat.CATEGORY_CALL)
                    .setAutoCancel(true)
                    .setContentIntent(pi)
                    .build(),
            )
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        getSystemService(NotificationManager::class.java).cancel(NOTIFY_ID)
        val mpm = getSystemService(MediaProjectionManager::class.java)
        @Suppress("DEPRECATION")
        startActivityForResult(mpm.createScreenCaptureIntent(), REQ)
    }

    @Deprecated("Activity result API is not needed for one request")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ && resultCode == RESULT_OK && data != null) {
            val service = Intent(this, ScreenShareService::class.java)
                .putExtra("resultCode", resultCode)
                .putExtra("data", data)
                .putExtras(intent)
            if (Build.VERSION.SDK_INT >= 26) startForegroundService(service) else startService(service)
        } else {
            NativeBridge.onCaptureEnded()
        }
        finish()
    }
}
