package io.github.sokolcloud.rustket.app

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Source guards of what no JVM test runs of the uploads' job and notifications
 * (mobile/android/README.md, Files sent after the app is left).
 */
class UploadGuardTest {
    private fun file(path: String): File =
        listOf(File(path), File("app/$path")).firstOrNull { it.exists() } ?: error("$path not found")

    private val main = "src/main/kotlin/io/github/sokolcloud/rustket/"

    private fun source(path: String) = SourceGuard.stripComments(file("$main$path").readText())

    private val manifest = file("src/main/AndroidManifest.xml").readText().replace(Regex("""<!--[\s\S]*?-->"""), "")

    private fun tag(kind: String, name: String) =
        Regex("""<$kind\b[^>]*>""").findAll(manifest).map { it.value }.single { "android:name=\"$name\"" in it }

    @Test
    fun theAppAsksForThesePermissionsOnly() {
        val asked = Regex("""<uses-permission\b[^>]*android:name="([^"]+)"""").findAll(manifest).map { it.groupValues[1] }.toList()
        assertEquals(
            listOf("INTERNET", "ACCESS_NETWORK_STATE", "POST_NOTIFICATIONS", "RUN_USER_INITIATED_JOBS").map { "android.permission.$it" },
            asked,
        )
    }

    @Test
    fun onlyTheSystemStartsTheJobAndNoOtherAppCancels() {
        val job = tag("service", ".uploads.UploadJob")
        assertTrue(job, "android:exported=\"false\"" in job && "android:permission=\"android.permission.BIND_JOB_SERVICE\"" in job)
        val receiver = tag("receiver", ".uploads.UploadCancelReceiver")
        assertTrue(receiver, "android:exported=\"false\"" in receiver)
    }

    /** Google Play wants a type and a form for each foreground service. */
    @Test
    fun thereIsNoForegroundService() {
        assertFalse(manifest.contains("foregroundServiceType"))
        for (f in file("src/main/kotlin").walk().filter { it.extension == "kt" }) {
            assertFalse(f.name, SourceGuard.stripComments(f.readText()).contains("startForeground"))
        }
    }

    @Test
    fun theJobIsTheUsersAndWaitsForNoInternet() {
        val job = source("uploads/UploadJob.kt")
        assertTrue(job.contains(".setUserInitiated(true)"))
        assertTrue(job.contains(".addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)"))
        assertTrue(job.contains(".removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)"))
        // An estimate can keep it from starting; the network type asks for a checked Internet.
        assertFalse(job.contains("setEstimatedNetworkBytes") || job.contains("setRequiredNetworkType") || job.contains("VALIDATED"))
        assertTrue(job.contains("JOB_END_NOTIFICATION_POLICY_REMOVE"))
    }

    /** What decides is `JobRun`'s (JobRunTest); the system's classes only hand over. */
    @Test
    fun theSystemsCallsReachWhatDecides() {
        val job = source("uploads/UploadJob.kt")
        assertTrue(job.contains("return run.started(core.uploads, StartedJob(this, params), hold(params), ownProcess = params.extras.getString(EXTRA_PROCESS) == PROCESS_ID)"))
        assertTrue(job.contains("return run.stopped(core.uploads, hold(params))"))
        assertTrue(source("uploads/UploadCancelReceiver.kt").contains(".core.uploads.cancelAll()"))
        val notices = source("uploads/UploadNotices.kt")
        // Finished for good: true would start it again.
        assertTrue(notices.contains("job.service.jobFinished(job.params, false)"))
        assertTrue(notices.contains("override fun unschedule() = scheduler.cancel(UploadJob.JOB_ID)"))
        assertTrue(Regex("""mayNotify\(\): Boolean =\s+ContextCompat\.checkSelfPermission\(context, Manifest\.permission\.POST_NOTIFICATIONS\) == PackageManager\.PERMISSION_GRANTED""").containsMatchIn(notices))
        assertTrue(notices.contains("manager.activeNotifications.any { it.id == NOTE_NOT_SENT }"))
    }

    /** Quiet, and no mark on the app's icon. */
    @Test
    fun theChannelIsQuiet() {
        val notices = source("uploads/UploadNotices.kt")
        assertTrue(notices.contains("NotificationManager.IMPORTANCE_LOW") && notices.contains("setShowBadge(false)"))
    }

    /** The system ends an app whose started job shows no line within 10 s. */
    @Test
    fun theLineComesInTime() {
        val quiet = Regex("""QUIET_MS = (\d+)L""").find(source("uploads/UploadNotices.kt"))!!.groupValues[1].toLong()
        assertTrue("$quiet", quiet in 1000..5000)
    }

    @Test
    fun theAppHoldsItsUploads() {
        val app = source("RustketApp.kt").substringAfter("core = AppCore(").substringBefore("core.launch()")
        assertTrue(app.contains("uploadHold = UploadNotices.of(this)"))
    }

    /** Push clears by id 0 only, so it never takes these lines. */
    @Test
    fun pushLeavesTheirLinesAlone() {
        val notices = source("uploads/UploadNotices.kt")
        val ids = Regex("""const val NOTE_\w+ = (\d+)""").findAll(notices).map { it.groupValues[1].toInt() }.toList()
        assertEquals(listOf(1, 2), ids)
        val push = source("push/AndroidPush.kt")
        assertTrue(push.contains("manager.activeNotifications.filter { it.id == 0 }"))
        assertTrue(push.contains("manager.cancel(tag, 0)"))
        assertEquals(1, Regex("""manager\.cancel""").findAll(push).count())
    }

    /** Nothing of a file, a room or a person: the target goes into the tap alone. */
    @Test
    fun theLinesNameNothing() {
        val notices = source("uploads/UploadNotices.kt")
        assertEquals(
            setOf("mobile.uploads.title", "app.cancel", "mobile.uploads.not_sent_hint"),
            Regex("""text\("([^"]+)"\)""").findAll(notices).map { it.groupValues[1] }.toSet(),
        )
        val uses = Regex("""[^\n]*\btarget\b[^\n]*""").findAll(notices).map { it.value.trim() }.toList()
        assertEquals(
            listOf(
                "val target = failed.target",
                ".setContentIntent(if (target != null) TapIntents.room(context, TAP_TAG, target) else TapIntents.app(context))",
            ),
            uses,
        )
        assertFalse(Regex("""Log\.\w\([^\n]*(\.message|target|params|, e\))""").containsMatchIn(notices))
        assertTrue(source("push/TapIntents.kt").contains("PendingIntent.FLAG_IMMUTABLE"))
    }
}
