package io.github.sokolcloud.rustket.push

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import androidx.core.net.toUri
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.ActionExtras
import io.github.sokolcloud.rustket.app.PushAct
import io.github.sokolcloud.rustket.app.PushTap

/** The buttons of a room's or a thread's notification. */
object ActionIntents {
    /** [reply], [hint] and [read]: the buttons' words. */
    fun buttons(context: Context, tag: String, act: PushAct, reply: String, hint: String, read: String): List<NotificationCompat.Action> = buildList {
        if (act.reply) {
            // Mutable: the system puts the typed text into it.
            val flag = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
            val input = RemoteInput.Builder(ActionExtras.TEXT).setLabel(hint).build()
            add(
                NotificationCompat.Action.Builder(R.drawable.ic_stat_notify, reply, intent(context, ActionExtras.REPLY, tag, act, flag))
                    .addRemoteInput(input)
                    // Suggestions would show the conversation to the system's assistant, and go out at one touch.
                    .setAllowGeneratedReplies(false)
                    .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_REPLY)
                    .setShowsUserInterface(false)
                    // Android 12 and later ask for the unlock first; the receiver refuses everywhere.
                    .setAuthenticationRequired(true)
                    .build(),
            )
        }
        add(
            NotificationCompat.Action.Builder(R.drawable.ic_stat_notify, read, intent(context, ActionExtras.READ, tag, act, PendingIntent.FLAG_IMMUTABLE))
                .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_MARK_AS_READ)
                .setShowsUserInterface(false)
                .build(),
        )
    }

    /** The data address keeps two notifications' intents apart, as a tap's ([PushTap.dataFor]). */
    private fun intent(context: Context, action: String, tag: String, act: PushAct, flag: Int): PendingIntent {
        val intent = Intent(context, ActionReceiver::class.java)
            .setAction(action)
            .setData(PushTap.dataFor(tag).toUri())
            .addFlags(Intent.FLAG_RECEIVER_FOREGROUND)
        ActionExtras.of(act).forEach { (key, value) -> intent.putExtra(key, value) }
        return PendingIntent.getBroadcast(context, 0, intent, flag or PendingIntent.FLAG_UPDATE_CURRENT)
    }
}
