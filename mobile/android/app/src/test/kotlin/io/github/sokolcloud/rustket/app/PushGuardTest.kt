package io.github.sokolcloud.rustket.app

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Source guards of what no JVM test runs and the promise about Firebase rests on
 * (mobile/android/README.md, What goes to Google, and when): Firebase does not start by itself,
 * a new installation is told from an updated one, no token is asked without Google Play
 * services, and Firebase is reached at one place.
 */
class PushGuardTest {
    private fun file(path: String): File =
        listOf(File(path), File("app/$path")).firstOrNull { it.exists() } ?: error("$path not found")

    private val main = "src/main/kotlin/io/github/sokolcloud/rustket/"

    private fun source(path: String) = SourceGuard.stripComments(file("$main$path").readText())

    @Test
    fun firebaseDoesNotStartByItself() {
        val manifest = file("src/main/AndroidManifest.xml").readText().replace(Regex("""<!--[\s\S]*?-->"""), "")
        val provider = Regex("""<provider\b[^>]*>""").findAll(manifest).map { it.value }
            .single { "\"com.google.firebase.provider.FirebaseInitProvider\"" in it }
        assertTrue(provider, "tools:node=\"remove\"" in provider)
        val auto = Regex("""<meta-data\b[^>]*>""").findAll(manifest).map { it.value }
            .single { "\"firebase_messaging_auto_init_enabled\"" in it }
        assertTrue(auto, "android:value=\"false\"" in auto)
    }

    @Test
    fun aNewInstallationIsToldBeforeTheCoresDirectoriesAreMade() {
        val app = source("RustketApp.kt")
        val told = app.indexOf("push.prefs.processStarted(ranBefore = File(filesDir, CONFIG_DIR).exists())")
        assertTrue("told", told >= 0)
        assertTrue("before the directories", told < app.indexOf("hostDirs()"))
        assertTrue(app.contains("configDir = dir(filesDir, CONFIG_DIR)"))
    }

    @Test
    fun aMissingMarkCountsAsHeld() {
        assertTrue(source("push/AndroidPush.kt").contains("store.getBoolean(KEY_MAY_HOLD_TOKEN, true)"))
    }

    @Test
    fun aTokenIsAskedOnlyWherePlayServicesAreEnabled() {
        val push = source("push/AndroidPush.kt")
        assertTrue(push.contains("getApplicationInfo(PLAY_SERVICES, 0).enabled"))
        assertTrue(push.contains("PLAY_SERVICES = \"com.google.android.gms\""))
    }

    @Test
    fun aMessagesTimeAndItsIdReachTheNotification() {
        val service = source("push/PushService.kt")
        assertTrue(service.contains("pushArrived(message.data, message.sentTime)"))
        assertTrue(Regex("""override fun onDeletedMessages\(\) \{[^}]*pushesDropped\(\)""").containsMatchIn(service))
        val push = source("push/AndroidPush.kt")
        assertTrue(push.contains("PushLine(line, shown.at, shown.lineId)) ?: return"))
        assertTrue(push.contains("m.extras.getString(EXTRA_MESSAGE_ID)"))
        assertTrue(push.contains("message.extras.putString(EXTRA_MESSAGE_ID, it)"))
        assertTrue(push.contains(".setWhen(PushRules.shownTime(lines, shown.now))"))
        assertTrue(push.contains(".setContentText(lines.last().text)"))
        assertTrue(push.contains("if (shown.kind == null) NotificationCompat.VISIBILITY_PUBLIC else NotificationCompat.VISIBILITY_PRIVATE"))
        assertFalse(push.substringAfter("override fun show(").substringBefore("override fun answer(").contains("currentTimeMillis"))
        // Only the messages' notifications (id 0): what else the app shows is no room's.
        assertTrue(push.contains("manager.activeNotifications.filter { it.id == 0 && it.tag != null }.associate { it.tag to newestOf(it.notification) }"))
        assertEquals(3, Regex("""activeNotifications\s*\.""").findAll(push).count())
        assertEquals(3, Regex("""activeNotifications\s*\.\w+ \{ it\.id == 0\b""").findAll(push).count())
        // What the rule of a room read elsewhere reads after the process ended.
        assertTrue(push.contains("PushRules.newest(before != null, before?.let(::newestOf), shown.sent)"))
        assertTrue(push.contains("putLong(EXTRA_NEWEST, it)") && push.contains("getLong(EXTRA_NEWEST, 0).takeIf { it > 0 }"))
    }

    /** What a locked phone shows in the notification's place says nothing of the push, the workspace's name included. */
    @Test
    fun thePublicVersionTakesNothingOfThePush() {
        val source = source("push/AndroidPush.kt")
        assertTrue(source.contains("val public = public(shown.channel, appName, hidden)"))
        val public = source.substringAfter("private fun public(channel: PushChannel, appName: String, hidden: String)").substringBefore(".build()")
        assertEquals(emptyList<String>(), Regex("""\b(shown|title|line|lines|sender|user|act)\b[\w.]*""").findAll(public).map { it.value }.toList())
        assertTrue(public.contains(".setContentTitle(appName)") && public.contains(".setContentText(hidden)"))
    }

    /** The buttons' receiver takes nothing from other apps, and only the reply's intent takes something from the system. */
    @Test
    fun theButtonsAreTheAppsOwn() {
        val manifest = file("src/main/AndroidManifest.xml").readText()
        val receiver = Regex("""<receiver\b[^>]*>""").findAll(manifest).map { it.value }.single { "\".push.ActionReceiver\"" in it }
        assertTrue(receiver, "android:exported=\"false\"" in receiver && receiver.endsWith("/>"))
        val intents = source("push/ActionIntents.kt")
        assertEquals(1, Regex("FLAG_MUTABLE").findAll(intents).count())
        assertTrue(intents.contains("intent(context, ActionExtras.READ, tag, act, PendingIntent.FLAG_IMMUTABLE)"))
        assertTrue(intents.contains("Intent(context, ActionReceiver::class.java)"))
        assertTrue(intents.contains(".setAuthenticationRequired(true)") && intents.contains(".setAllowGeneratedReplies(false)"))
    }

    /** One place says whether the phone is locked, at the press. */
    @Test
    fun aLockedPhoneIsAskedAtOnePlace() {
        val asks = file("src/main/kotlin").walk().filter { it.isFile && it.extension == "kt" }
            .filter { "isDeviceLocked" in SourceGuard.stripComments(it.readText()) }.map { it.name }.toList()
        assertEquals(listOf("ActionReceiver.kt"), asks)
        assertTrue(source("push/ActionReceiver.kt").contains("actions.reply(act, text, locked, bound)"))
    }

    /** What an action leaves in a notification is as private as the push's. */
    @Test
    fun anActionsLineIsPrivateAndSilent() {
        val answer = source("push/AndroidPush.kt").substringAfter("override fun answer(").substringBefore("notify(tag, notification)")
        assertTrue(answer.contains(".setVisibility(NotificationCompat.VISIBILITY_PRIVATE)"))
        assertTrue(answer.contains(".setPublicVersion(public(PushChannel.MESSAGES, appName, texts.resolve(text(\"desktop.hidden_body\"))))"))
        assertTrue(answer.contains(".setSilent(true)") && answer.contains(".setOnlyAlertOnce(true)"))
    }

    /** The person's own lines are "You", every other one names the notification's title; one writer at a time. */
    @Test
    fun aLineSaysWhoseItIs() {
        val push = source("push/AndroidPush.kt")
        assertTrue(push.contains("""setName(texts.resolve(text("mobile.push.you")))"""))
        assertTrue(push.contains("NotificationCompat.MessagingStyle(you)"))
        assertTrue(push.contains("val by = sender.takeIf { l.by != LineBy.ME }"))
        assertTrue(push.contains("style(texts, Person.Builder().setName(title).build(), lines)"))
        assertEquals(2, Regex("""= synchronized\(lock\) \{""").findAll(push).count())
        // The main thread cancels, and waits for no notification being built.
        assertTrue(push.contains("override fun cancel(tag: String) {"))
        assertTrue(push.indexOf("justPosted.put(tag, notification)") in 0..push.indexOf("manager.notify(tag, 0, notification)"))
        val receiver = source("push/ActionReceiver.kt")
        assertTrue(receiver.contains("ActionRules.age(app.ranBefore, now - Process.getStartElapsedRealtime(), now - app.madeAt)"))
        assertTrue(receiver.contains("withTimeoutOrNull(ActionRules.hold(age))"))
    }

    @Test
    fun firebaseIsReachedAtOnePlace() {
        val uses = mapOf(
            "FirebaseMessaging.getInstance" to setOf("FirebasePush.kt"),
            "FirebaseInstallations.getInstance" to setOf("FirebasePush.kt"),
            "FirebaseApp.initializeApp" to setOf("FirebasePush.kt"),
            "ensureApp(" to setOf("FirebasePush.kt", "PushService.kt"),
        )
        val sources = file("src/main/kotlin").walk().filter { it.isFile && it.extension == "kt" }
            .associate { it.name to SourceGuard.stripComments(it.readText()) }
        for ((call, files) in uses) assertEquals(call, files, sources.filterValues { call in it }.keys)
    }
}
