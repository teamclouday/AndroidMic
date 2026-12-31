package io.github.teamclouday.androidMic.domain.service


import android.app.Notification
import android.app.PendingIntent
import android.content.Intent
import android.widget.Toast
import androidx.core.app.NotificationCompat
import io.github.teamclouday.androidMic.R
import io.github.teamclouday.androidMic.ui.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

const val CHANNEL_ID = "Service"

const val NOTIF_ID = 3

class MessageUi(private val ctx: ForegroundService) {
    // show message on UI
    fun showMessage(message: String) {
        CoroutineScope(Dispatchers.Main).launch {
            Toast.makeText(ctx, message, Toast.LENGTH_SHORT).show()
        }
    }


    fun getNotification(isMuted: Boolean, waiting: Boolean = false): Notification {
        // launch activity
        val launchIntent = Intent(ctx, MainActivity::class.java).apply {
            flags =
                (Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_BROUGHT_TO_FRONT)
        }
        val pLaunchIntent =
            PendingIntent.getActivity(ctx, 0, launchIntent, PendingIntent.FLAG_IMMUTABLE)


        val pStopStreamingIntent = PendingIntent.getService(
            ctx, 0, Intent(ctx, ForegroundService::class.java)
                .setAction(STOP_STREAM_ACTION), PendingIntent.FLAG_IMMUTABLE
        )

        val pMuteIntent = PendingIntent.getService(
            ctx, 0, Intent(ctx, ForegroundService::class.java)
                .setAction(if (isMuted) UNMUTE_ACTION else MUTE_ACTION ), PendingIntent.FLAG_IMMUTABLE
        )

        val builder = NotificationCompat.Builder(ctx, CHANNEL_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(ctx.getString(R.string.app_name))
            .setOnlyAlertOnce(true)
            .setContentText(ctx.getString(if (waiting) R.string.retry_wait else R.string.notification_info))
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setContentIntent(pLaunchIntent)
            .setOngoing(true)
            .addAction(
                NotificationCompat.Action(
                    R.drawable.ic_launcher_foreground,
                    ctx.getString(R.string.stop_streaming),
                    pStopStreamingIntent
                )
            )
            .addAction(
                NotificationCompat.Action(
                    R.drawable.ic_launcher_foreground,
                    ctx.getString(if (isMuted) R.string.unmute else R.string.mute),
                    pMuteIntent
                )
            )

        return builder.build()
    }
}

