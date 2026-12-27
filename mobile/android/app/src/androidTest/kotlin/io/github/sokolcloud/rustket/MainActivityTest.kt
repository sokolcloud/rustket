package io.github.sokolcloud.rustket

import android.app.Activity
import android.app.ActivityManager
import android.os.ParcelFileDescriptor
import android.content.Intent
import androidx.core.net.toUri
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import io.github.sokolcloud.rustket.app.PushTap
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The activity's wiring that the JVM tests cannot reach: a `rocketchat://` link handed on once
 * across recreations, a recreation (what a rotation does) not taken for a move to the
 * background, and the app's one task.
 */
@RunWith(AndroidJUnit4::class)
class MainActivityTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as RustketApp

    /** A made-up login link nothing waits for: the core answers `Ignored`. */
    private fun linkIntent() = Intent(app, MainActivity::class.java)
        .setAction(Intent.ACTION_VIEW)
        .setData("rocketchat://auth?host=https://madeup.invalid&userId=madeupUSER&token=madeupTOKEN".toUri())
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)

    private fun resumedMain(): Activity? {
        var found: Activity? = null
        instrumentation.runOnMainSync {
            found = ActivityLifecycleMonitorRegistry.getInstance()
                .getActivitiesInStage(Stage.RESUMED)
                .firstOrNull { it is MainActivity }
        }
        return found
    }

    /** Recreates [old] (as a rotation does) and returns its successor once it is resumed. */
    private fun recreate(old: Activity): Activity {
        instrumentation.runOnMainSync { old.recreate() }
        val deadline = System.nanoTime() + 10_000_000_000L
        while (true) {
            resumedMain()?.takeIf { it !== old }?.let { return it }
            check(System.nanoTime() < deadline) { "the activity was not recreated within 10 s" }
            Thread.sleep(20)
        }
    }

    // Not ActivityScenario: it follows an activity by its intent, which MainActivity replaces
    // with a marked copy once it has handed the link on.
    @Test
    fun aLinkIsHandedOnOnceAcrossRecreations() {
        // Pending terms drop a link from outside before it is counted.
        app.acceptTermsForTest()
        val before = app.core.linksTaken.get()
        var activity = instrumentation.startActivitySync(linkIntent())
        try {
            assertEquals(before + 1, app.core.linksTaken.get())
            activity = recreate(activity)
            activity = recreate(activity)
            assertEquals("a recreated activity handed the link on again", before + 1, app.core.linksTaken.get())
        } finally {
            val last = activity
            instrumentation.runOnMainSync { last.finish() }
        }
    }

    private fun tasks() = app.getSystemService(ActivityManager::class.java).appTasks

    private fun await(what: String, holds: () -> Boolean) {
        val deadline = System.nanoTime() + 30_000_000_000L
        while (!holds()) {
            check(System.nanoTime() < deadline) { "$what: not within 30 s" }
            Thread.sleep(20)
        }
    }

    private fun end(activity: Activity) {
        instrumentation.runOnMainSync { activity.finish() }
        await("the activity's end") { activity.isDestroyed }
    }

    /** Each notification's tap has an address of its own, and the launcher's start has none. */
    @Test
    fun theAppIsOneCardInRecents() {
        app.acceptTermsForTest()
        val starts = listOf(
            Intent(app, MainActivity::class.java).setAction(PushTap.ACTION).setData("rustket-test:one".toUri()),
            Intent(app, MainActivity::class.java).setAction(PushTap.ACTION).setData("rustket-test:two".toUri()),
            Intent(app, MainActivity::class.java).setAction(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER),
        )
        for ((i, start) in starts.withIndex()) {
            val activity = instrumentation.startActivitySync(start.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            await("one task after start $i") { tasks().size == 1 }
            end(activity)
        }
    }

    /** Started for a result by another app, the activity goes on in the app's own task, link and all. */
    @Test
    fun anotherAppsTaskDoesNotKeepTheActivity() {
        app.acceptTermsForTest()
        val before = app.core.linksTaken.get()
        val link = "rocketchat://auth?host=madeup.invalid"
        val command = "am start -n ${instrumentation.context.packageName}/io.github.sokolcloud.rustket.OtherApp -d $link"
        ParcelFileDescriptor.AutoCloseInputStream(instrumentation.uiAutomation.executeShellCommand(command)).use { it.readBytes() }
        await("the activity") { resumedMain() != null }
        val activity = resumedMain()!!
        try {
            assertTrue("the activity stayed in the other app's task", activity.isTaskRoot)
            await("the app's own task") { tasks().size == 1 }
            assertEquals("the link", before + 1, app.core.linksTaken.get())
        } finally {
            end(activity)
        }
    }

    /** A share comes to the app's own task without its intent, and leaves no card in Recents; nobody is signed in here, which is said. */
    @Test
    fun aShareReachesTheCoreAndNotTheTasksIntent() {
        app.acceptTermsForTest()
        fun said() = app.core.messages.value.count { it.text.key == "mobile.share_in.again" }
        val before = said()
        val command = "am start -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT madeup -n ${app.packageName}/${ShareActivity::class.java.name}"
        ParcelFileDescriptor.AutoCloseInputStream(instrumentation.uiAutomation.executeShellCommand(command)).use { it.readBytes() }
        await("the activity") { resumedMain() != null }
        val activity = resumedMain()!!
        try {
            await("the sentence") { said() == before + 1 }
            assertTrue(activity.isTaskRoot)
            assertEquals(Intent.ACTION_MAIN, activity.intent.action)
            assertTrue(activity.intent.extras?.isEmpty != false)
            await("the app's own task alone") { tasks().size == 1 }
        } finally {
            end(activity)
        }
    }

    @Test
    fun aRecreationIsNotAMoveToTheBackground() {
        app.acceptTermsForTest()
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            val before = app.core.lifecycle.backgroundMoves.get()
            scenario.recreate()
            scenario.recreate()
            assertEquals("a recreation suspended the app", before, app.core.lifecycle.backgroundMoves.get())
        }
    }
}
