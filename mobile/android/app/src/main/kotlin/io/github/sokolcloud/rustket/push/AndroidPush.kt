package io.github.sokolcloud.rustket.push

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.NotificationShelf
import io.github.sokolcloud.rustket.app.PushChannel
import io.github.sokolcloud.rustket.app.PushLine
import io.github.sokolcloud.rustket.app.PushMessaging
import io.github.sokolcloud.rustket.app.PushPlatform
import io.github.sokolcloud.rustket.app.PushPrefs
import io.github.sokolcloud.rustket.app.PushRules
import io.github.sokolcloud.rustket.app.PushShown
import io.github.sokolcloud.rustket.app.PushText
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.l10n.inLanguage
import io.github.sokolcloud.rustket.l10n.textResolver

/**
 * Android's side of push: whether notifications are allowed, the permission's state, the
 * notifications themselves (one per room, tag `<account>|<room>`, and one per thread,
 * `<account>|<room>|<thread>`, id 0; a further message adds
 * a line to the messaging style read back from the active notification, whose lines carry their
 * message's id, so that a push delivered twice adds none) and Firebase's token
 * calls. Texts are the app's language ([language]); a push's own title and text are shown as
 * plain text.
 */
class AndroidPush(
    context: Context,
    private val language: () -> AppLanguage,
) : PushPlatform {
    private val context: Context = context.applicationContext
    private val manager: NotificationManager = this.context.getSystemService(NotificationManager::class.java)
    private val messaging by lazy { FirebasePush(this.context) }

    override val configured: Boolean = FirebasePush.config.configured

    override fun allowed(): Boolean = NotificationManagerCompat.from(context).areNotificationsEnabled()

    /**
     * The package Firebase itself looks up. Without it a token call fails too, but only after it
     * registered an installation ID.
     */
    override fun delivers(): Boolean = try {
        context.packageManager.getApplicationInfo(PLAY_SERVICES, 0).enabled
    } catch (_: PackageManager.NameNotFoundException) {
        false
    }

    override fun mayAsk(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED

    override fun messaging(): PushMessaging = messaging

    override val shelf: NotificationShelf = object : NotificationShelf {
        override fun activeTags(): List<String> = manager.activeNotifications.filter { it.id == 0 }.mapNotNull { it.tag }

        override fun newest(): Map<String, Long?> =
            manager.activeNotifications.filter { it.id == 0 && it.tag != null }.associate { it.tag to newestOf(it.notification) }

        override fun cancel(tag: String) = manager.cancel(tag, 0)
    }

    override val prefs: PushPrefs = object : PushPrefs {
        private val store = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

        override fun permissionAsked(): Boolean = store.getBoolean(KEY_ASKED, false)

        override fun markPermissionAsked() = store.edit { putBoolean(KEY_ASKED, true) }

        override fun mayHoldToken(): Boolean = store.getBoolean(KEY_MAY_HOLD_TOKEN, true)

        // Written at once: the mark must be there before Firebase is asked.
        override fun setMayHoldToken(may: Boolean) = store.edit(commit = true) { putBoolean(KEY_MAY_HOLD_TOKEN, may) }

        override fun clearPending(): Boolean = store.getBoolean(KEY_CLEAR_PENDING, false)

        // Written at once: the flag must outlive a process that dies before the delete.
        override fun setClearPending(pending: Boolean) = store.edit(commit = true) { putBoolean(KEY_CLEAR_PENDING, pending) }
    }

    override fun show(shown: PushShown) {
        if (!allowed()) return
        val local = context.inLanguage(language())
        val texts = textResolver(local)
        fun resolve(t: PushText): String = when (t) {
            is PushText.Plain -> t.text
            is PushText.Localized -> texts.resolve(t.text)
        }
        val title = shown.title?.let(::resolve)
        val line = resolve(shown.line)
        val appName = local.getString(R.string.app_name)
        val user = Person.Builder().setName(shown.accountName ?: appName).build()
        val sender = Person.Builder().setName(title ?: appName).build()
        // The lines the notification shows already, then this one.
        val before = manager.activeNotifications.firstOrNull { it.id == 0 && it.tag == shown.tag }?.notification
        val previous = before
            ?.let { NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(it) }
            ?.messages
            .orEmpty()
            .map { PushLine(it.text?.toString().orEmpty(), it.timestamp, it.extras.getString(EXTRA_MESSAGE_ID)) }
        val lines = PushRules.lines(previous, PushLine(line, shown.at, shown.lineId)) ?: return
        ensureChannel(shown.channel, texts.resolve(text(shown.channel.nameKey)))
        val style = NotificationCompat.MessagingStyle(user)
        for (l in lines) {
            val message = NotificationCompat.MessagingStyle.Message(l.text, l.at, sender)
            l.id?.let { message.extras.putString(EXTRA_MESSAGE_ID, it) }
            style.addMessage(message)
        }
        val hidden = texts.resolve(text("desktop.hidden_body"))
        val public = NotificationCompat.Builder(context, shown.channel.id)
            .setSmallIcon(R.drawable.ic_stat_notify)
            .setContentTitle(appName)
            .setContentText(hidden)
            .build()
        val notification = NotificationCompat.Builder(context, shown.channel.id)
            .setSmallIcon(R.drawable.ic_stat_notify)
            .setContentTitle(title)
            .setContentText(lines.last().text)
            .setStyle(style)
            .setWhen(PushRules.shownTime(lines, shown.now))
            .setCategory(if (shown.channel == PushChannel.MESSAGES) NotificationCompat.CATEGORY_MESSAGE else null)
            .setAutoCancel(true)
            // A notice of the app's own holds nothing private.
            .setVisibility(if (shown.kind == null) NotificationCompat.VISIBILITY_PUBLIC else NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .setContentIntent(TapIntents.room(context, shown.tag, shown.target))
            .addExtras(newestExtra(PushRules.newest(before != null, before?.let(::newestOf), shown.sent)))
            .build()
        notify(shown.tag, notification)
    }

    /** When the newest push [notification] holds was sent; null: not known (one of an earlier version of the app too). */
    private fun newestOf(notification: Notification): Long? =
        notification.extras.getLong(EXTRA_NEWEST, 0).takeIf { it > 0 }

    private fun newestExtra(sent: Long?): Bundle = Bundle().apply { sent?.let { putLong(EXTRA_NEWEST, it) } }

    private fun notify(tag: String, notification: Notification) {
        // Checked at the call: a permission withdrawn meanwhile makes the system drop it.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        manager.notify(tag, 0, notification)
    }

    /** Created when first needed; again only renames it (the system keeps the person's choices). */
    private fun ensureChannel(channel: PushChannel, name: String) {
        val importance = when (channel) {
            PushChannel.MESSAGES -> NotificationManager.IMPORTANCE_HIGH
            PushChannel.OTHER -> NotificationManager.IMPORTANCE_DEFAULT
        }
        manager.createNotificationChannel(NotificationChannel(channel.id, name, importance))
    }

    private companion object {
        /** A line's message, in the extras of its message in the style. */
        const val EXTRA_MESSAGE_ID = "io.github.sokolcloud.rustket.extra.PUSH_MESSAGE"

        /** When a notification's newest push was sent ([PushRules.newest]), in its own extras. */
        const val EXTRA_NEWEST = "io.github.sokolcloud.rustket.extra.PUSH_NEWEST"
        const val PLAY_SERVICES = "com.google.android.gms"
        const val PREFS = "push"
        const val KEY_ASKED = "permission_asked"
        const val KEY_CLEAR_PENDING = "clear_pending"
        const val KEY_MAY_HOLD_TOKEN = "may_hold_token"
    }
}
