package io.github.sokolcloud.rustket.push

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.net.toUri
import io.github.sokolcloud.rustket.MainActivity
import io.github.sokolcloud.rustket.app.PushTap
import io.github.sokolcloud.rustket.app.PushTarget

/** What a tap on a notification does. Explicit and immutable. */
object TapIntents {
    /**
     * Opens `MainActivity` with the app's action and the ids of [target]'s room and thread. The data address
     * carries [tag] ([PushTap.dataFor]), so the intents of two rooms or threads differ by `filterEquals` and never
     * share one pending intent (request code 0 for all).
     */
    fun room(context: Context, tag: String, target: PushTarget?): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).setAction(PushTap.ACTION).setData(PushTap.dataFor(tag).toUri())
        target?.let { t ->
            intent.putExtra(PushTap.EXTRA_ACCOUNT, t.accountId)
            t.roomId?.let { intent.putExtra(PushTap.EXTRA_ROOM, it) }
            t.threadId?.let { intent.putExtra(PushTap.EXTRA_THREAD, it) }
        }
        return activity(context, intent)
    }

    /** Brings the app to the front as it was, as its icon does. */
    fun app(context: Context): PendingIntent = activity(
        context,
        Intent(context, MainActivity::class.java).setAction(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER),
    )

    private fun activity(context: Context, intent: Intent): PendingIntent =
        PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
}
