package io.github.sokolcloud.rustket.push

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.ActionExtras
import io.github.sokolcloud.rustket.app.ActionResult
import io.github.sokolcloud.rustket.app.JustPosted
import io.github.sokolcloud.rustket.app.LineBy
import io.github.sokolcloud.rustket.app.NotificationShelf
import io.github.sokolcloud.rustket.app.PushAct
import io.github.sokolcloud.rustket.app.PushChannel
import io.github.sokolcloud.rustket.app.PushLine
import io.github.sokolcloud.rustket.app.PushMessaging
import io.github.sokolcloud.rustket.app.PushPlatform
import io.github.sokolcloud.rustket.app.PushPrefs
import io.github.sokolcloud.rustket.app.PushRules
import io.github.sokolcloud.rustket.app.PushShown
import io.github.sokolcloud.rustket.app.PushTarget
import io.github.sokolcloud.rustket.app.PushText
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.l10n.TextResolver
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

    /** [show] and [answer] take turns: each reads the lines that stand there and posts them anew. No cancel waits for it. */
    private val lock = Any()
    private val justPosted = JustPosted<Notification>(SystemClock::elapsedRealtime)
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

        override fun cancel(tag: String) {
            justPosted.drop(tag)
            manager.cancel(tag, 0)
        }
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

        override fun renewPending(): Boolean = store.getBoolean(KEY_RENEW_PENDING, false)

        override fun setRenewPending(pending: Boolean) = store.edit(commit = true) { putBoolean(KEY_RENEW_PENDING, pending) }

        override fun replying(): Set<String> = store.getStringSet(KEY_REPLYING, null).orEmpty().toSet()

        override fun setReplying(tags: Set<String>) = store.edit(commit = true) { putStringSet(KEY_REPLYING, tags) }
    }

    override fun show(shown: PushShown) = synchronized(lock) { showNow(shown) }

    private fun showNow(shown: PushShown) {
        if (!allowed()) return
        val local = context.inLanguage(language())
        val texts = textResolver(local)
        val title = shown.title?.let { texts.resolve(it) }
        val line = texts.resolve(shown.line)
        val appName = local.getString(R.string.app_name)
        val sender = Person.Builder().setName(title ?: appName).build()
        // The lines the notification shows already, then this one.
        val before = active(shown.tag)
        val lines = PushRules.lines(linesOf(before), PushLine(line, shown.at, shown.lineId)) ?: return
        val act = PushAct.joined(before?.let(::actOf), shown.act)
        ensureChannel(shown.channel, texts.resolve(text(shown.channel.nameKey)))
        val style = style(texts, sender, lines)
        val hidden = texts.resolve(text("desktop.hidden_body"))
        val public = public(shown.channel, appName, hidden)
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
            .addExtras(ownExtras(title, act))
            .buttons(shown.tag, act, texts)
            .build()
        notify(shown.tag, notification)
    }

    /** Only the system's own silence and no second alert: the person has it in hand. */
    override fun answer(tag: String, act: PushAct?, line: ActionResult.Line) = synchronized(lock) { answerNow(tag, act, line) }

    private fun answerNow(tag: String, act: PushAct?, line: ActionResult.Line) {
        if (!allowed()) return
        val before = active(tag)
        // Taken away meanwhile: what was sent needs no word.
        if (before == null && (line.key == null || act == null)) return
        val local = context.inLanguage(language())
        val texts = textResolver(local)
        val appName = local.getString(R.string.app_name)
        val title = before?.extras?.getString(EXTRA_TITLE) ?: act?.let(PushRules::titleOf)?.let { texts.resolve(it) } ?: appName
        val words = line.key?.let { texts.resolve(text(it)) } ?: line.own.orEmpty()
        val now = System.currentTimeMillis()
        val lines = PushRules.answered(linesOf(before), PushLine(words, now, line.id, if (line.key == null) LineBy.ME else LineBy.APP))
        val buttons = before?.let(::actOf) ?: act
        val shows = if (line.id == null) buttons else buttons?.with(ownId = line.id)
        ensureChannel(PushChannel.MESSAGES, texts.resolve(text(PushChannel.MESSAGES.nameKey)))
        val notification = NotificationCompat.Builder(context, PushChannel.MESSAGES.id)
            .setSmallIcon(R.drawable.ic_stat_notify)
            .setContentTitle(title)
            .setContentText(lines.last().text)
            .setStyle(style(texts, Person.Builder().setName(title).build(), lines))
            .setWhen(PushRules.shownTime(lines, now))
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setAutoCancel(true)
            .setSilent(true)
            .setOnlyAlertOnce(true)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(public(PushChannel.MESSAGES, appName, texts.resolve(text("desktop.hidden_body"))))
            .setContentIntent(TapIntents.room(context, tag, buttons?.let { PushTarget(it.accountId, it.roomId, it.threadId) }))
            // The person's own words are nobody's unread message.
            .addExtras(newestExtra(before?.let(::newestOf)))
            .addExtras(ownExtras(title, shows))
            .buttons(tag, shows, texts)
            .build()
        notify(tag, notification)
    }

    private fun active(tag: String): Notification? =
        justPosted.of(tag, manager.activeNotifications.firstOrNull { it.id == 0 && it.tag == tag }?.notification)

    private fun TextResolver.resolve(t: PushText): String = when (t) {
        is PushText.Plain -> t.text
        is PushText.Localized -> resolve(t.text)
    }

    private fun linesOf(notification: Notification?): List<PushLine> = notification
        ?.let { NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(it) }
        ?.messages
        .orEmpty()
        .map { m ->
            val by = LineBy.entries.firstOrNull { it.name == m.extras.getString(EXTRA_BY) } ?: LineBy.OTHERS
            PushLine(m.text?.toString().orEmpty(), m.timestamp, m.extras.getString(EXTRA_MESSAGE_ID), by)
        }

    /**
     * [lines] under [sender], which is the notification's title, the app's own too: folded, the last line stands
     * alone and must name its room. The person's own are "You".
     */
    private fun style(texts: TextResolver, sender: Person, lines: List<PushLine>): NotificationCompat.MessagingStyle {
        val you = Person.Builder().setName(texts.resolve(text("mobile.push.you"))).build()
        val style = NotificationCompat.MessagingStyle(you)
        for (l in lines) {
            // The style shows a line without a sender as its user's.
            val by = sender.takeIf { l.by != LineBy.ME }
            val message = NotificationCompat.MessagingStyle.Message(l.text, l.at, by)
            l.id?.let { message.extras.putString(EXTRA_MESSAGE_ID, it) }
            message.extras.putString(EXTRA_BY, l.by.name)
            style.addMessage(message)
        }
        return style
    }

    private fun public(channel: PushChannel, appName: String, hidden: String): Notification =
        NotificationCompat.Builder(context, channel.id)
            .setSmallIcon(R.drawable.ic_stat_notify)
            .setContentTitle(appName)
            .setContentText(hidden)
            .build()

    private fun NotificationCompat.Builder.buttons(tag: String, act: PushAct?, texts: TextResolver): NotificationCompat.Builder = apply {
        act ?: return@apply
        val words = { key: String -> texts.resolve(text(key)) }
        ActionIntents.buttons(context, tag, act, words("inbox.reply"), words("room_composer.placeholder"), words("mobile.push.mark_read")).forEach(::addAction)
    }

    private fun actOf(notification: Notification): PushAct? = notification.extras.getBundle(EXTRA_ACT)?.let { ActionExtras.read(it::getString) }

    private fun ownExtras(title: String?, act: PushAct?): Bundle = Bundle().apply {
        title?.let { putString(EXTRA_TITLE, it) }
        act?.let { a -> putBundle(EXTRA_ACT, Bundle().apply { ActionExtras.of(a).forEach(::putString) }) }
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
        // Before it: a cancel right after it finds both.
        justPosted.put(tag, notification)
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

        /** Whose words a line has ([LineBy]), in the extras of its message in the style. */
        const val EXTRA_BY = "io.github.sokolcloud.rustket.extra.PUSH_BY"

        /** A notification's title and what its buttons act on, in its own extras. */
        const val EXTRA_TITLE = "io.github.sokolcloud.rustket.extra.PUSH_TITLE"
        const val EXTRA_ACT = "io.github.sokolcloud.rustket.extra.PUSH_ACT"
        const val PLAY_SERVICES = "com.google.android.gms"
        const val PREFS = "push"
        const val KEY_ASKED = "permission_asked"
        const val KEY_CLEAR_PENDING = "clear_pending"
        const val KEY_RENEW_PENDING = "renew_pending"
        const val KEY_REPLYING = "replying"
        const val KEY_MAY_HOLD_TOKEN = "may_hold_token"
    }
}
