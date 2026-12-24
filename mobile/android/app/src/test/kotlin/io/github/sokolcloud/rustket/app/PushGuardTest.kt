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
        assertTrue(push.contains("it.extras.getString(EXTRA_MESSAGE_ID)"))
        assertTrue(push.contains("message.extras.putString(EXTRA_MESSAGE_ID, it)"))
        assertTrue(push.contains(".setWhen(PushRules.shownTime(lines, shown.now))"))
        assertTrue(push.contains(".setContentText(lines.last().text)"))
        assertTrue(push.contains("if (shown.kind == null) NotificationCompat.VISIBILITY_PUBLIC else NotificationCompat.VISIBILITY_PRIVATE"))
        assertFalse(push.contains("currentTimeMillis"))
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
        val public = source("push/AndroidPush.kt").substringAfter("val public = ").substringBefore(".build()")
        assertEquals(listOf("shown.channel.id"), Regex("""\b(shown|title|line|lines|sender|user)\b[\w.]*""").findAll(public).map { it.value }.toList())
        assertTrue(public.contains(".setContentTitle(appName)") && public.contains(".setContentText(hidden)"))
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
