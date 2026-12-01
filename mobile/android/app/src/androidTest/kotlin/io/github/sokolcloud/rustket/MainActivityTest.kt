package io.github.sokolcloud.rustket

import android.app.Activity
import android.content.Intent
import androidx.core.net.toUri
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The activity's wiring that the JVM tests cannot reach: a `rocketchat://` link handed on once
 * across recreations, and a recreation (what a rotation does) not taken for a move to the
 * background.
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

    @Test
    fun aRecreationIsNotAMoveToTheBackground() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            val before = app.core.lifecycle.backgroundMoves.get()
            scenario.recreate()
            scenario.recreate()
            assertEquals("a recreation suspended the app", before, app.core.lifecycle.backgroundMoves.get())
        }
    }
}
